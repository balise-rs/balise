//! The settings the app declares reach the `app` container of `balise dev`, from the shell or
//! from `.env`. Needs Docker and the network: only when `TEST_BALISE_DOCKER` is set.

mod support;

use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;
use std::process::Command;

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

/// `balise dev start`, then `dev status` while the first build is still running.
fn started(root: &Path) {
    let (mut out, mut code) = balise(root, &["dev", "start"]);
    for _ in 0..40 {
        if code == 0 || !out.contains("still building") {
            break;
        }
        (out, code) = balise(root, &["dev", "status"]);
    }
    assert_eq!(code, 0, "{out}");
}

fn call(root: &Path) -> String {
    balise(root, &["call", "POST", "/api/cron/run"]).0
}

#[test]
fn the_declared_settings_reach_the_container_from_the_shell_and_from_env() {
    if std::env::var_os("TEST_BALISE_DOCKER").is_none() {
        eprintln!("skipped: set TEST_BALISE_DOCKER");
        return;
    }
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    // SAFETY: set before this test, the only one of its binary, runs cargo.
    unsafe {
        std::env::set_var("CARGO_TARGET_DIR", workspace.join("target/new-projects"));
        std::env::remove_var("BALISE_CRON_TOKEN");
    }
    // The name of the project is the name of the compose project: apart for each run, since
    // other checkouts may run Docker at the same time.
    let name = format!("fwd-settings-{}", std::process::id());
    let cwd = support::temp("balise-settings-docker");
    let _ = std::fs::remove_dir_all(&cwd);
    std::fs::create_dir_all(&cwd).unwrap();
    let (out, code) = balise(
        &cwd,
        &[
            "new",
            &name,
            "--db",
            "sqlite",
            "--no-front",
            "--no-auth",
            "--no-mail",
            "--no-example",
            "--balise-path",
            workspace.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "{out}");
    let root = cwd.join(&name);

    // Whatever happens, no container or volume stays behind.
    struct Cleanup<'a>(&'a Path);
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            let _ = Command::new("docker")
                .args(["compose", "down", "--volumes", "--remove-orphans"])
                .current_dir(self.0)
                .output();
        }
    }
    let _cleanup = Cleanup(&root);

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let config = std::fs::read_to_string(root.join("balise.toml")).unwrap();
    std::fs::write(
        root.join("balise.toml"),
        format!("port = {port}\n\n{config}"),
    )
    .unwrap();
    std::fs::create_dir_all(root.join("src/cron")).unwrap();
    std::fs::write(
        root.join("src/cron/mod.rs"),
        include_str!("fixtures/cron_mod.rs"),
    )
    .unwrap();
    std::fs::write(root.join("src/cron/tests.rs"), "").unwrap();
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    std::fs::write(root.join("src/main.rs"), format!("mod cron;\n{main}")).unwrap();

    // The first start builds the app, which is how the names are known: nothing is passed.
    started(&root);
    let out = call(&root);
    assert!(out.contains("CFG0016"), "{out}");
    let names = std::fs::read_to_string(root.join(".balise/dev/compose.app.yaml")).unwrap();
    assert!(names.contains("- BALISE_CRON_TOKEN\n"), "{names}");
    assert!(names.contains("- BALISE_CRON_TOKEN_FILE\n"), "{names}");

    // The variable is in the shell: a start passes it. The route now answers its own error
    // (no bearer token) instead of `CFG0016`.
    // SAFETY: single-test binary.
    unsafe { std::env::set_var("BALISE_CRON_TOKEN", "dev-secret") };
    started(&root);
    let out = call(&root);
    assert!(out.contains("CRN0001") && !out.contains("CFG0016"), "{out}");
    let env = std::fs::read_to_string(root.join(".env")).unwrap();
    assert!(
        env.contains("COMPOSE_FILE=compose.yaml:.balise/dev/compose.app.yaml"),
        "{env}"
    );
    assert!(!env.contains("dev-secret"), "{env}");

    // The variable is in `.env` only, after a stop that removes the container.
    let (out, code) = balise(&root, &["dev", "stop"]);
    assert_eq!(code, 0, "{out}");
    // SAFETY: single-test binary.
    unsafe { std::env::remove_var("BALISE_CRON_TOKEN") };
    let mut env = std::fs::read_to_string(root.join(".env")).unwrap();
    env.push_str("\nBALISE_CRON_TOKEN=dev-secret\n");
    std::fs::write(root.join(".env"), env).unwrap();
    started(&root);
    let out = call(&root);
    assert!(out.contains("CRN0001") && !out.contains("CFG0016"), "{out}");

    // The guard reads the token the call sends: refused when wrong, run when right.
    let run_cron = ["call", "POST", "/api/cron/run", "--bearer"];
    let (out, _) = balise(&root, &[&run_cron[..], &["wrong"]].concat());
    assert!(out.contains("CRN0001"), "{out}");
    let (out, code) = balise(&root, &[&run_cron[..], &["dev-secret"]].concat());
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with("POST /api/cron/run → 2"), "{out}");
    let header = "Authorization: Bearer dev-secret";
    let (out, _) = balise(&root, &["call", "POST", "/api/cron/run", "-H", header]);
    assert!(out.starts_with("POST /api/cron/run → 2"), "{out}");
}
