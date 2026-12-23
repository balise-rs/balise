//! `balise build` on a new project: the production image built with Docker, then run, and
//! the binary alone, run without Docker, serving and running a command. It needs Docker and the network, to download images
//! and packages: only when `TEST_BALISE_DOCKER` is set, `just test-build`.

mod support;

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Once;
use std::time::{Duration, Instant};

use balise_cli::{Context, System, run};

fn balise(cwd: &Path, args: &[&str]) -> (String, u8) {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let mut input: &[u8] = b"";
    let mut asked = Vec::new();
    let mut context = Context {
        cwd: cwd.to_path_buf(),
        interactive: false,
        input: &mut input,
        output: &mut asked,
        color: false,
        machine: &System,
        passthrough: false,
    };
    run(&args, &mut context)
}

/// The workspace of Balise, after naming the target folder its test projects share.
fn workspace() -> std::path::PathBuf {
    static TARGET: Once = Once::new();
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    TARGET.call_once(|| {
        // SAFETY: set once, before any test of this file runs cargo.
        unsafe { std::env::set_var("CARGO_TARGET_DIR", workspace.join("target/new-projects")) };
    });
    workspace
}

/// The response of `GET path` on `port`, headers and body, once the app answers.
fn get(port: u16, path: &str, headers: &str) -> String {
    let started = Instant::now();
    loop {
        if let Ok(mut stream) = TcpStream::connect((Ipv4Addr::LOCALHOST, port)) {
            let request = format!(
                "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{headers}\r\n"
            );
            let mut response = Vec::new();
            if stream.write_all(request.as_bytes()).is_ok()
                && stream.read_to_end(&mut response).is_ok()
                && !response.is_empty()
            {
                return String::from_utf8_lossy(&response).into_owned();
            }
        }
        assert!(started.elapsed() < Duration::from_secs(30), "no answer");
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
fn the_production_image_holds_the_app_and_its_front_end() {
    if std::env::var_os("TEST_BALISE_DOCKER").is_none() {
        eprintln!("skipped: set TEST_BALISE_DOCKER, or run `just test-build`");
        return;
    }
    let workspace = workspace();
    let cwd = support::temp("balise-build-tests").join("image");
    let _ = std::fs::remove_dir_all(&cwd);
    std::fs::create_dir_all(&cwd).unwrap();
    let path = workspace.to_str().unwrap();
    let args = [
        "new",
        "built",
        "--db",
        "sqlite",
        "--front",
        "react",
        "--no-auth",
        "--no-mail",
        "--balise-path",
        path,
    ];
    let (out, code) = balise(&cwd, &args);
    assert_eq!(code, 0, "{out}");
    let root = cwd.join("built");

    // A release build never embeds the draft migration.
    let (out, code) = balise(&root, &["build"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("CMP0031"), "{out}");
    let (out, code) = balise(&root, &["migrate", "freeze"]);
    assert_eq!(code, 0, "{out}");

    let (out, code) = balise(&root, &["build"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with("✓ Built `built:latest`"), "{out}");
    assert!(!out.contains("Secrets, from the environment:"), "{out}");
    assert!(!root.join("target/balise/built").exists());

    let port = free_port();
    let name = &support::unique("balise-build-test");
    let _ = Command::new("docker").args(["rm", "-fv", name]).output();
    let started = Command::new("docker")
        .args(["run", "-d", "--rm", "--name", name, "-e"])
        .arg(format!("BALISE_PORT={port}"))
        .arg("-p")
        .arg(format!("127.0.0.1:{port}:{port}"))
        .arg("built:latest")
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");

    let ready = get(port, "/ready", "");
    let page = get(port, "/orders/5", "");
    let script = page
        .split("src=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_default()
        .to_string();
    let asset = get(port, &script, "Accept-Encoding: br\r\n");
    let api = get(port, "/api/orders", "");
    let _ = Command::new("docker").args(["stop", name]).output();

    assert!(ready.starts_with("HTTP/1.1 200"), "{ready}");
    // The page, at any path of its routing, asked again each time.
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(page.contains("cache-control: no-cache"), "{page}");
    assert!(script.starts_with("/assets/index-"), "{page}");
    assert!(asset.contains("content-encoding: br"), "{asset}");
    assert!(asset.contains("immutable"), "{asset}");
    assert!(api.starts_with("HTTP/1.1 200"), "{api}");

    // The binary alone, run without Docker, from a folder of its own for `storage/`.
    // SAFETY: the other test of this file builds a binary too, as its `balise.toml` says.
    unsafe { std::env::set_var("BALISE_BUILD_OUTPUT", "binary") };
    let (out, code) = balise(&root, &["build"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with("✓ Built `target/balise/built`"), "{out}");
    let runs = cwd.join("runs");
    std::fs::create_dir_all(&runs).unwrap();
    let binary = root.join("target/balise/built");
    // Migrations applied apart: refused while one is pending, until `migrate` applies it.
    let apart = |args: &[&str]| {
        Command::new(&binary)
            .args(args)
            .current_dir(&runs)
            .env("BALISE_DATABASE_MIGRATIONS", "separate")
            .output()
            .unwrap()
    };
    let refused = apart(&[]);
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stdout).contains("DB0043"),
        "{refused:?}"
    );
    let migrated = apart(&["migrate"]);
    assert!(migrated.status.success(), "{migrated:?}");
    // What an agent needs of production: JSON on stdout, alone.
    let report = apart(&["report"]);
    assert!(report.status.success(), "{report:?}");
    let json = String::from_utf8_lossy(&report.stdout);
    let parsed = balise_core::json::parse(json.trim().as_bytes());
    assert!(parsed.is_ok(), "{json}");
    for part in [
        r#""environment":"prod""#,
        r#""name":"built""#,
        r#""findings":[]"#,
        r#""engine":"sqlite""#,
        r#""name":"orders""#,
    ] {
        assert!(json.contains(part), "{part} in {json}");
    }
    let port = free_port();
    let mut app = Command::new(&binary)
        .current_dir(&runs)
        .env("BALISE_PORT", port.to_string())
        .env("BALISE_DATABASE_MIGRATIONS", "separate")
        .spawn()
        .unwrap();
    let ready = get(port, "/ready", "");
    let page = get(port, "/", "");
    let _ = app.kill();
    let _ = app.wait();
    assert!(ready.starts_with("HTTP/1.1 200"), "{ready}");
    assert!(page.contains("src=\"/assets/index-"), "{page}");
    assert!(runs.join("storage").is_dir());
}

/// A command of the production binary, run while the app serves: what it writes, what the
/// task it spawned writes and what the job it queued does are read through a route.
#[test]
fn a_command_runs_beside_the_app() {
    if std::env::var_os("TEST_BALISE_DOCKER").is_none() {
        eprintln!("skipped: set TEST_BALISE_DOCKER, or run `just test-build`");
        return;
    }
    let workspace = workspace();
    let cwd = support::temp("balise-build-tests").join("command");
    let _ = std::fs::remove_dir_all(&cwd);
    std::fs::create_dir_all(&cwd).unwrap();
    let args = [
        "new",
        "beside",
        "--db",
        "sqlite",
        "--no-front",
        "--no-auth",
        "--no-mail",
        "--balise-path",
        workspace.to_str().unwrap(),
    ];
    let (out, code) = balise(&cwd, &args);
    assert_eq!(code, 0, "{out}");
    let root = cwd.join("beside");
    let manifest = root.join("balise.toml");
    let toml = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, toml + "\n[build]\noutput = \"binary\"\n").unwrap();
    let handlers = root.join("src/orders/mod.rs");
    let code_of = std::fs::read_to_string(&handlers).unwrap();
    std::fs::write(&handlers, code_of + ADD_ORDERS).unwrap();
    let (out, code) = balise(&root, &["migrate", "freeze"]);
    assert_eq!(code, 0, "{out}");
    let (out, code) = balise(&root, &["build"]);
    assert_eq!(code, 0, "{out}");

    let runs = cwd.join("runs");
    std::fs::create_dir_all(&runs).unwrap();
    let binary = root.join("target/balise/beside");
    let run = |args: &[&str]| {
        Command::new(&binary)
            .args(args)
            .current_dir(&runs)
            .output()
            .unwrap()
    };
    let help = run(&["--help"]);
    assert!(help.status.success(), "{help:?}");
    assert!(
        String::from_utf8_lossy(&help.stdout).contains("add-orders"),
        "{help:?}"
    );

    let port = free_port();
    let mut app = Command::new(&binary)
        .current_dir(&runs)
        .env("BALISE_PORT", port.to_string())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let ready = get(port, "/ready", "");
    let added = run(&["add-orders", "example.com"]);
    // The job waits for the app's next look at its queue.
    let started = Instant::now();
    let orders = loop {
        let orders = get(port, "/api/orders", "");
        let all = ["command", "task", "job"]
            .iter()
            .all(|by| orders.contains(&format!("{by}@example.com")));
        if all || started.elapsed() > Duration::from_secs(60) {
            break orders;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let _ = app.kill();
    let _ = app.wait();

    assert!(ready.starts_with("HTTP/1.1 200"), "{ready}");
    assert!(added.status.success(), "{added:?}");
    assert_eq!(String::from_utf8_lossy(&added.stdout), "added\n");
    for by in ["command", "task", "job"] {
        assert!(orders.contains(&format!("{by}@example.com")), "{orders}");
    }
}

/// A command that writes an order, spawns a task that writes one and queues a job that
/// writes one.
const ADD_ORDERS: &str = r#"
#[derive(CommandArgs)]
pub struct AddOrders {
    domain: String,
}

#[derive(balise::JobArgs)]
pub struct AddOrder {
    contact: String,
}

async fn add(db: Db, contact: String) -> Result<()> {
    Order::create(
        db,
        NewOrder {
            quantity: 1,
            unit_price_cents: 100,
            note: None,
            contact,
        },
    )
    .await?;
    Ok(())
}

#[balise::job]
async fn add_order(args: AddOrder, db: Db) -> Result<()> {
    add(db, args.contact).await
}

/// Adds three orders.
#[balise::command]
async fn add_orders(
    args: AddOrders,
    db: Db,
    jobs: balise::Jobs,
    console: balise::Console,
) -> Result<()> {
    add(db, format!("command@{}", args.domain)).await?;
    let contact = format!("job@{}", args.domain);
    jobs.enqueue(AddOrder { contact }).await?;
    let contact = format!("task@{}", args.domain);
    balise::spawn(async move |db: Db| add(db, contact).await);
    console.line("added");
    Ok(())
}
"#;

fn free_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}
