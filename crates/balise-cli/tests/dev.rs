//! `balise dev --native` on a generated project: it builds, restarts on change, keeps the
//! last version running while the code does not compile, and stops the app with itself.
//! `balise dev` in Docker: what it checks before starting the container.

mod support;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use balise_cli::{Context, Machine, run};
use balise_core::json::Value;

/// A machine with Docker as the test says, and no container running; `holder` is the folder
/// of the project whose container holds a port.
struct Quiet {
    docker: Option<bool>,
    holder: Option<PathBuf>,
}

impl Machine for Quiet {
    fn installed(&self, program: &str) -> bool {
        program == "docker" && self.docker.is_some()
    }
    fn docker_running(&self) -> bool {
        self.docker == Some(true)
    }
    fn os(&self) -> String {
        "Linux".into()
    }
    fn run(&self, program: &str, args: &[&str], dir: &Path) -> Result<(), String> {
        let output = std::process::Command::new(program)
            .args(args)
            .current_dir(dir)
            .output()
            .map_err(|e| e.to_string())?;
        match output.status.success() {
            true => Ok(()),
            false => Err(String::from_utf8_lossy(&output.stderr).into_owned()),
        }
    }
    fn output(
        &self,
        _: &str,
        args: &[&str],
        _: &Path,
        _: &[(String, String)],
    ) -> Result<String, String> {
        match (args.first(), &self.holder) {
            (Some(&"ps"), Some(folder)) => Ok(format!("{}\n", folder.display())),
            _ => Ok(String::new()),
        }
    }
}

/// The supervisor of a test, stopped when the test ends, whether it passes or fails: a failed
/// assertion would otherwise leave the app it runs listening after the test process exits.
struct Supervisor<T> {
    stop: &'static AtomicBool,
    thread: Option<std::thread::JoinHandle<T>>,
}

impl<T> Supervisor<T> {
    /// Asks it to stop, and waits until it has stopped the app: what it returned.
    fn stop(mut self) -> T {
        self.stop.store(true, Ordering::SeqCst);
        let thread = self.thread.take().expect("the supervisor runs");
        thread.join().unwrap()
    }
}

impl<T> Drop for Supervisor<T> {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            self.stop.store(true, Ordering::SeqCst);
            let _ = thread.join();
        }
    }
}

/// Logs written by the supervisor, readable while it runs.
#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl Write for Logs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Logs {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

fn get(port: u16, path: &str) -> Option<String> {
    send(
        port,
        &format!("GET {path} HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n"),
    )
}

fn send(port: u16, request: &str) -> Option<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream.write_all(request.as_bytes()).ok()?;
    let mut response = String::new();
    stream.read_to_string(&mut response).ok()?;
    Some(response)
}

/// Waits until `check` holds, for `limit` at most.
fn wait(limit: Duration, what: &str, logs: &Logs, check: impl Fn() -> bool) {
    let started = Instant::now();
    while !check() {
        assert!(
            started.elapsed() < limit,
            "{what}\n--- logs:\n{}",
            logs.text()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn hello(text: &str) -> String {
    format!(
        "use balise::prelude::*;\n\n#[derive(Output)]\nstruct Hello {{\n    text: String,\n}}\n\n#[get(\"/hello\")]\nasync fn hello() -> Hello {{\n    Hello {{\n        text: \"{text}\".into(),\n    }}\n}}\n"
    )
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// Runs `balise <args>` in `cwd`, without a terminal.
fn balise(cwd: &Path, args: &[&str], machine: &Quiet) -> (String, u8) {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let mut input: &[u8] = b"";
    let mut asked = Vec::new();
    let mut context = Context {
        cwd: cwd.to_path_buf(),
        interactive: false,
        input: &mut input,
        output: &mut asked,
        color: false,
        machine,
        passthrough: false,
    };
    run(&args, &mut context)
}

/// The last `GET /api/hello` request in the journal. The supervisor and the front end write
/// their lines as they come, so it may not be the last event.
fn last_hello(root: &Path, machine: &Quiet) -> Value {
    let (out, _) = balise(root, &["logs", "--json", "--limit", "1000"], machine);
    let report = Value::parse(&out).unwrap();
    let is = |event: &Value, key: &str, expected: &str| {
        event.get(key).and_then(Value::as_str) == Some(expected)
    };
    report["events"]
        .as_array()
        .and_then(|events| {
            events
                .iter()
                .rfind(|event| is(event, "method", "GET") && is(event, "path", "/api/hello"))
        })
        .unwrap_or_else(|| panic!("{out}"))
        .clone()
}

/// A new project without the example, in a fresh folder named after the test.
fn project(test: &str) -> PathBuf {
    let cwd = support::temp("balise-dev-tests").join(test);
    let _ = std::fs::remove_dir_all(&cwd);
    std::fs::create_dir_all(&cwd).unwrap();
    let workspace = workspace();
    let args = [
        "new",
        "app",
        "--no-front",
        "--no-example",
        // The supervisor's tests need no users nor mails.
        "--no-auth",
        "--no-mail",
        // A database with nothing to run beside the app.
        "--db",
        "sqlite",
        "--balise-path",
        workspace.to_str().unwrap(),
    ];
    let (out, code) = balise(
        &cwd,
        &args,
        &Quiet {
            docker: None,
            holder: None,
        },
    );
    assert_eq!(code, 0, "{out}");
    cwd.join("app")
}

#[test]
fn docker_must_be_installed_and_running() {
    let root = project("docker");
    let (out, code) = balise(
        &root,
        &["dev"],
        &Quiet {
            docker: None,
            holder: None,
        },
    );
    assert_eq!(code, 1);
    assert!(out.starts_with("DEV0004: "), "{out}");
    let (out, code) = balise(
        &root,
        &["dev", "status"],
        &Quiet {
            docker: Some(false),
            holder: None,
        },
    );
    assert_eq!(code, 1);
    assert!(out.starts_with("DEV0005: "), "{out}");
}

#[test]
fn a_taken_port_is_reported_before_docker_starts() {
    let root = project("port");
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let config = std::fs::read_to_string(root.join("balise.toml")).unwrap();
    std::fs::write(root.join("balise.toml"), format!("port = {port}\n{config}")).unwrap();
    let (out, code) = balise(
        &root,
        &["dev"],
        &Quiet {
            docker: Some(true),
            holder: None,
        },
    );
    assert_eq!(code, 1);
    let expected = format!(
        "DEV0006: Port {port} is already used by another program\n  fix: Stop the program that uses it, or give this app another port in dev: `BALISE_PORT={next} balise dev`, or `port = {next}` under `[env.dev]` in `balise.toml`.",
        next = port + 1
    );
    assert!(out.starts_with(&expected), "{out}");

    // The app in dev of another project: its folder, and how to stop it.
    let other = project("port-holder");
    let held = Quiet {
        docker: Some(true),
        holder: Some(other.clone()),
    };
    let (out, _) = balise(&root, &["dev"], &held);
    let other = other.display();
    let expected = format!(
        "DEV0006: Port {port} is already used by the app in dev of `{other}`\n  fix: Stop it with `balise dev stop` in `{other}`, or give"
    );
    assert!(out.starts_with(&expected), "{out}");
}

#[test]
fn a_call_to_an_app_that_does_not_run_is_said() {
    let root = project("call-not-running");
    // A port nobody listens on.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config = std::fs::read_to_string(root.join("balise.toml")).unwrap();
    std::fs::write(root.join("balise.toml"), format!("port = {port}\n{config}")).unwrap();
    let none = Quiet {
        docker: None,
        holder: None,
    };
    let (out, code) = balise(&root, &["call", "GET", "/api/orders"], &none);
    assert_eq!(code, 1, "{out}");
    assert!(out.starts_with("DEV0023: "), "{out}");
    let (out, code) = balise(&root, &["call", "GET"], &none);
    assert_eq!(code, 2, "{out}");
    assert!(out.starts_with("CLI0003: "), "{out}");
    // A bad header is refused before the app is looked for.
    let args = ["call", "GET", "/api/orders", "-H", "s3cret"];
    let (out, code) = balise(&root, &args, &none);
    assert_eq!(code, 2, "{out}");
    assert!(out.starts_with("CLI0004: "), "{out}");
    assert!(!out.contains("s3cret"), "{out}");
}

#[test]
fn actions_and_options_are_checked() {
    let root = project("usage");
    let docker = Quiet {
        docker: Some(true),
        holder: None,
    };
    let (out, code) = balise(&root, &["dev", "restart"], &docker);
    assert_eq!(code, 2);
    assert!(
        out.starts_with("CLI0004: `restart` is not a valid value for `dev`"),
        "{out}"
    );
    let (out, code) = balise(&root, &["dev", "stop", "--native"], &docker);
    assert_eq!(code, 2);
    assert!(
        out.starts_with("CLI0005: `stop` and `--native` cannot be used together"),
        "{out}"
    );
    let (out, code) = balise(&root, &["dev", "--native", "--detach"], &docker);
    assert_eq!(code, 2, "{out}");
}

#[test]
fn the_supervisor_rebuilds_and_keeps_the_last_version_running() {
    let workspace = workspace();
    let root = project("supervisor");
    std::fs::write(
        root.join("src/main.rs"),
        "mod hello;\n\nfn main() {\n    balise::run!();\n}\n",
    )
    .unwrap();
    std::fs::write(root.join("src/hello.rs"), hello("v1")).unwrap();
    // With a front end, the client follows each build, and its dev server gets the
    // requests outside the API: here, a server that says what it was asked, with a page,
    // and a module whose line 2 is line 3 of its source.
    std::fs::create_dir_all(root.join("frontend")).unwrap();
    std::fs::write(
        root.join("frontend/package.json"),
        r#"{ "name": "front", "private": true, "scripts": { "dev": "node server.mjs" } }"#,
    )
    .unwrap();
    std::fs::write(
        root.join("frontend/server.mjs"),
        r#"import { createServer } from "node:http";
const map = Buffer.from(JSON.stringify({ version: 3, sources: ["boom.ts"], mappings: "AAAA;AAEA" })).toString("base64");
createServer((req, res) => {
  if (req.url === "/page") {
    res.setHeader("content-type", "text/html");
    return res.end("<html><head></head><body></body></html>");
  }
  if (req.url.startsWith("/src/boom.js")) {
    return res.end(`x;\nthrow new Error("boom");\n//# sourceMappingURL=data:application/json;base64,${map}\n`);
  }
  res.end(`front ${req.url}`);
}).listen(Number(process.env.BALISE_DEV_FRONT_PORT), "127.0.0.1");
"#,
    )
    .unwrap();
    let pnpm = std::process::Command::new("pnpm")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success());

    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    // In the project's file: a variable would reach the other tests of this process.
    let config = std::fs::read_to_string(root.join("balise.toml")).unwrap();
    std::fs::write(root.join("balise.toml"), format!("port = {port}\n{config}")).unwrap();
    // SAFETY: set before any thread of this test starts; the supervisor's children inherit it.
    unsafe { std::env::set_var("CARGO_TARGET_DIR", workspace.join("target/new-projects")) };
    static STOP: AtomicBool = AtomicBool::new(false);
    let logs = Logs::default();
    let supervisor = Supervisor {
        stop: &STOP,
        thread: Some({
            let root = root.clone();
            let mut logs = logs.clone();
            std::thread::spawn(move || {
                balise_cli::dev::supervise(&root, &mut logs, false, &|| STOP.load(Ordering::SeqCst))
            })
        }),
    };
    let answers = |text: &str| {
        let expected = format!(r#"{{"text":"{text}"}}"#);
        move || get(port, "/api/hello").is_some_and(|r| r.ends_with(&expected))
    };

    wait(
        Duration::from_secs(300),
        "first build",
        &logs,
        answers("v1"),
    );
    assert!(logs.text().contains("Building app"), "{}", logs.text());
    assert!(
        logs.text().contains("Client generated again: client.ts, types.ts, shapes.ts, rules.ts, routes.ts, index.ts in `frontend/src/balise/`"),
        "{}",
        logs.text()
    );
    let routes = std::fs::read_to_string(root.join("frontend/src/balise/routes.ts")).unwrap();
    assert!(
        routes.contains("export const app = {\n  /** GET /api/hello · src/hello.rs:"),
        "{routes}"
    );
    let ready = format!("Ready: http://localhost:{port}, the API under /api");
    wait(Duration::from_secs(5), "ready", &logs, || {
        logs.text().contains(&ready)
    });
    if pnpm {
        wait(Duration::from_secs(60), "the front end", &logs, || {
            get(port, "/orders/7").is_some_and(|r| r.ends_with("\r\n\r\nfront /orders/7"))
        });
        // The journal says it listens, so that `balise dev start` waits for it.
        wait(Duration::from_secs(5), "its readiness", &logs, || {
            logs.text().contains("Front end: ready on port ")
        });
    } else {
        // Without pnpm, the API runs, and the page says why it is not there.
        assert!(logs.text().contains("DEV0016"), "{}", logs.text());
        assert!(!logs.text().contains("Front end: ready"), "{}", logs.text());
        let page = get(port, "/orders/7").unwrap();
        assert!(page.starts_with("HTTP/1.1 502"), "{page}");
        assert!(page.contains("HTTP0016"), "{page}");
    }

    // The journal has the supervisor's events and the app's, with what routing decided.
    let missed = get(port, "/api/nope").unwrap();
    let id = missed
        .split("\"request_id\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    get(port, "/api/hello").unwrap();
    let quiet = Quiet {
        docker: None,
        holder: None,
    };
    // The whole journal: the supervisor's, the front end's and the app's lines have no
    // fixed order, and their number depends on pnpm.
    let (out, _) = balise(&root, &["logs", "--limit", "1000"], &quiet);
    assert!(out.contains("Ready: http://localhost:"), "{out}");
    assert!(out.contains("GET /api/nope → request"), "{out}");
    assert!(
        out.contains("HTTP0003  No route for GET /api/nope"),
        "{out}"
    );
    let (out, _) = balise(&root, &["logs", "--code", "HTTP0003"], &quiet);
    assert!(out.ends_with("1 events."), "{out}");
    let (out, _) = balise(&root, &["trace", id], &quiet);
    assert!(
        out.starts_with("No route matched this request: `balise why GET /api/nope` says why."),
        "{out}"
    );
    let last = last_hello(&root, &quiet);
    let hello_id = last["request_id"].as_str().unwrap();
    let (out, _) = balise(&root, &["trace", hello_id], &quiet);
    assert!(
        out.starts_with("GET /api/hello → hello::hello (src/hello.rs:"),
        "{out}"
    );
    // `balise call`: the status, the body and the `request_id`, an error status too.
    let (out, code) = balise(&root, &["call", "get", "/api/hello"], &quiet);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.starts_with("GET /api/hello → 200 OK, as a visitor\nrequest_id: req_"),
        "{out}"
    );
    assert!(out.ends_with("{\"text\":\"v1\"}"), "{out}");
    let call_id = out
        .split("request_id: ")
        .nth(1)
        .unwrap()
        .split(',')
        .next()
        .unwrap();
    let (traced, _) = balise(&root, &["trace", call_id], &quiet);
    assert!(
        traced.starts_with("GET /api/hello → hello::hello"),
        "{traced}"
    );
    let (out, code) = balise(&root, &["call", "GET", "/api/nope", "--json"], &quiet);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(r#""status":404"#), "{out}");
    assert!(out.contains("HTTP0003"), "{out}");
    let (out, code) = balise(
        &root,
        &["call", "POST", "/api/hello", "--body", "{\"a\":1}"],
        &quiet,
    );
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(" → 405 ") || out.contains(" → 404 "), "{out}");
    let (out, code) = balise(
        &root,
        &["call", "POST", "/api/hello", "--body", "{a"],
        &quiet,
    );
    assert_eq!(code, 2, "{out}");
    assert!(out.starts_with("DEV0028: "), "{out}");
    let (out, code) = balise(
        &root,
        &["call", "GET", "/api/hello", "--body", "{}"],
        &quiet,
    );
    assert_eq!(code, 2, "{out}");
    assert!(out.starts_with("DEV0029: "), "{out}");
    let (out, code) = balise(&root, &["call", "FETCH", "/api/hello"], &quiet);
    assert_eq!(code, 2, "{out}");
    assert!(out.starts_with("CLI0004: "), "{out}");
    // This project has no users.
    let (out, code) = balise(&root, &["call", "GET", "/api/hello", "--as", "ann"], &quiet);
    assert_eq!(code, 1, "{out}");
    assert!(out.starts_with("DEV0026: "), "{out}");

    if pnpm {
        // Its pages get the script that reports their errors.
        let page = get(port, "/page").unwrap();
        assert!(
            page.ends_with(
                "<head><script src=\"/__balise/dev.js\"></script></head><body></body></html>"
            ),
            "{page}"
        );
        let script = get(port, "/__balise/dev.js").unwrap();
        assert!(script.contains("const base = \"/api\";"), "{script}");
        let report = format!(
            r#"{{"page":"/orders","message":"boom","stack":"Error: boom\n    at http://localhost:{port}/src/boom.js?t=1:2:7"}}"#
        );
        let answer = send(
                port,
                &format!(
                    "POST /__balise/browser HTTP/1.1\r\nHost: test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{report}",
                    report.len()
                ),
            )
            .unwrap();
        assert!(answer.starts_with("HTTP/1.1 204"), "{answer}");
        let (out, _) = balise(&root, &["logs", "--code", "WEB0002"], &quiet);
        assert!(
            out.contains("WEB0002  The page `/orders` threw: boom"),
            "{out}"
        );
        assert!(out.contains("at frontend/src/boom.js:3"), "{out}");
        assert!(out.contains("at /src/boom.js?t=1:2:7"), "{out}");
        // The API's requests say the page that made them.
        send(
                port,
                "GET /api/hello HTTP/1.1\r\nHost: test\r\nX-Balise-Page: /orders\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
        let last = last_hello(&root, &quiet);
        assert_eq!(last["page"].as_str(), Some("/orders"), "{last}");
    }

    std::fs::write(root.join("src/hello.rs"), hello("v2")).unwrap();
    wait(Duration::from_secs(120), "rebuild", &logs, answers("v2"));
    assert!(
        logs.text().contains("Rebuilding: src/hello.rs changed"),
        "{}",
        logs.text()
    );
    // The API did not change: the client neither.
    assert_eq!(logs.text().matches("Client generated again").count(), 1);

    std::fs::write(root.join("src/hello.rs"), "fn broken( {}\n").unwrap();
    wait(Duration::from_secs(120), "failed build", &logs, || {
        logs.text().contains("DEV0002")
    });
    assert!(answers("v2")(), "the last version keeps running");

    std::fs::write(root.join("src/hello.rs"), hello("v3")).unwrap();
    wait(
        Duration::from_secs(120),
        "repaired build",
        &logs,
        answers("v3"),
    );

    // With models, the draft migration follows them after each build, and the app applies
    // it as it starts, read from `migrations/`.
    let shop = |field: &str| {
        format!(
            "use balise::prelude::*;\n\n#[derive(Model)]\npub struct Shop {{\n    pub id: ShopId,\n    pub {field}: String,\n}}\n"
        )
    };
    std::fs::write(root.join("src/shops.rs"), shop("name")).unwrap();
    std::fs::write(
        root.join("src/main.rs"),
        "mod hello;\nmod shops;\n\nfn main() {\n    balise::run!();\n}\n",
    )
    .unwrap();
    wait(Duration::from_secs(120), "draft migration", &logs, || {
        logs.text()
            .contains("Draft migration rewritten: create table `balise_job_rates`, create table `balise_job_schedules`, create table `balise_jobs`, create table `shops`")
    });
    // The app's events go to the journal of `balise logs`.
    let quiet = Quiet {
        docker: None,
        holder: None,
    };
    wait(
        Duration::from_secs(120),
        "draft migration applied",
        &logs,
        || {
            balise(&root, &["logs"], &quiet)
                .0
                .contains("Bringing the database to the draft migration: create table `shops`")
        },
    );
    let draft = std::fs::read_to_string(root.join("migrations/draft/up.sql")).unwrap();
    assert!(
        draft.contains(
            "CREATE TABLE shops (\n    id BLOB NOT NULL PRIMARY KEY,\n    name TEXT NOT NULL\n);"
        ),
        "{draft}"
    );
    // Jobs and schedules are said as they go, and found by name in `balise logs`.
    std::fs::write(
        root.join("src/work.rs"),
        r#"use balise::prelude::*;

#[derive(JobArgs)]
pub struct Greet;

#[balise::job]
async fn greet(_: Greet) -> Result<()> {
    Ok(())
}

#[balise::job(schedule = "0 3 * * *")]
async fn nightly() -> Result<()> {
    Ok(())
}

#[balise::startup]
async fn greet_at_start(jobs: Jobs) -> Result<()> {
    jobs.enqueue(Greet).await?;
    Ok(())
}
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/main.rs"),
        "mod hello;\nmod shops;\nmod work;\n\nfn main() {\n    balise::run!();\n}\n",
    )
    .unwrap();
    // The app prints them on the terminal; `balise logs` reads them from the journal.
    wait(Duration::from_secs(120), "the job lines", &logs, || {
        let (out, _) = balise(&root, &["logs", "--job", "greet"], &quiet);
        out.contains("Job `app::work::greet`") && out.contains("`) done in ")
    });
    wait(Duration::from_secs(30), "the schedule", &logs, || {
        let (out, _) = balise(&root, &["logs", "--job", "nightly"], &quiet);
        out.contains("Schedule `app::work::nightly` (0 3 * * * UTC): next run ")
    });
    // Frozen as `balise migrate freeze` would, then `name` becomes `title`: renamed, or
    // dropped? Said in the logs, with the options to give.
    std::fs::rename(
        root.join("migrations/draft"),
        root.join("migrations/0001_create_shops"),
    )
    .unwrap();
    std::fs::write(root.join("src/shops.rs"), shop("title")).unwrap();
    wait(Duration::from_secs(120), "a question", &logs, || {
        logs.text().contains("DB0005")
    });
    assert!(answers("v3")(), "the app runs while the question is asked");

    supervisor.stop().unwrap();
    assert!(
        get(port, "/api/hello").is_none(),
        "the app stops with the supervisor"
    );
}
