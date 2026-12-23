//! Extra services declared in `compose.yaml`: `balise dev start` starts them, `balise dev
//! status` lists them, `balise dev stop` removes them, and `balise build` builds their image
//! (skipping them under `build.output = "binary"`, and failing with `CLI0032` if their build
//! fails). Needs Docker and the network: only when `TEST_BALISE_DOCKER` is set.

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

fn free_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn extra_service_starts_reports_stops_and_builds() {
    if std::env::var_os("TEST_BALISE_DOCKER").is_none() {
        eprintln!("skipped: set TEST_BALISE_DOCKER");
        return;
    }
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    // SAFETY: set before this test, the only one of its binary, runs cargo.
    unsafe { std::env::set_var("CARGO_TARGET_DIR", workspace.join("target/new-projects")) };

    let name = support::unique("extra-svc");
    let cwd = support::temp("balise-extra-services-docker");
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
            "--balise-path",
            workspace.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "{out}");
    let root = cwd.join(&name);

    let port = free_port();
    let config = std::fs::read_to_string(root.join("balise.toml")).unwrap();
    std::fs::write(
        root.join("balise.toml"),
        format!("port = {port}\n\n{config}"),
    )
    .unwrap();

    // Add a tiny companion service built from `services/render/`.
    let service_dir = root.join("services/render");
    std::fs::create_dir_all(&service_dir).unwrap();
    std::fs::write(
        service_dir.join("Dockerfile"),
        "FROM busybox:1.37\nEXPOSE 8080\nCMD [\"httpd\", \"-f\", \"-p\", \"8080\"]\n",
    )
    .unwrap();
    let compose = std::fs::read_to_string(root.join("compose.yaml")).unwrap();
    let extra =
        "\n  render:\n    build: ./services/render\n    expose:\n      - \"8080\"\n\nvolumes:\n";
    assert!(compose.contains("\nvolumes:\n"), "{compose}");
    std::fs::write(
        root.join("compose.yaml"),
        compose.replacen("\nvolumes:\n", extra, 1),
    )
    .unwrap();

    // Whatever happens, no container, volume or image stays behind.
    struct Cleanup<'a>(&'a Path, &'a str);
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            let _ = Command::new("docker")
                .args(["compose", "down", "--volumes", "--remove-orphans"])
                .current_dir(self.0)
                .output();
            let _ = Command::new("docker")
                .args([
                    "rmi",
                    "-f",
                    &format!("{}:latest", self.1),
                    &format!("{}-render:latest", self.1),
                ])
                .output();
        }
    }
    let _cleanup = Cleanup(&root, &name);

    let (mut out, mut code) = balise(&root, &["dev", "start"]);
    for _ in 0..10 {
        if code == 0 || !out.contains("still building") {
            break;
        }
        (out, code) = balise(&root, &["dev", "status"]);
    }
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Services: render (running)."), "{out}");

    let (status_json, code) = balise(&root, &["dev", "status", "--json"]);
    assert_eq!(code, 0, "{status_json}");
    assert!(
        status_json.contains(r#""name":"render","state":"running","healthy":false"#),
        "{status_json}"
    );

    let running = Command::new("docker")
        .args(["compose", "ps", "--status", "running", "--quiet", "render"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(
        !String::from_utf8_lossy(&running.stdout).trim().is_empty(),
        "render container is not running: {running:?}"
    );

    let (out, code) = balise(&root, &["dev", "stop"]);
    assert_eq!(code, 0, "{out}");
    let left = Command::new("docker")
        .args(["compose", "ps", "--all", "--quiet", "render"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&left.stdout).trim().is_empty(),
        "render container was not removed: {left:?}"
    );

    // Production build: freeze draft migration, then build both images.
    let (out, code) = balise(&root, &["migrate", "freeze"]);
    assert_eq!(code, 0, "{out}");

    let (out, code) = balise(&root, &["build"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains(&format!("Also built: `{name}-render:latest`")),
        "{out}"
    );
    assert!(out.contains("(service `render`)."), "{out}");

    let inspected = Command::new("docker")
        .args([
            "image",
            "inspect",
            "--format",
            "{{.Id}}",
            &format!("{name}-render:latest"),
        ])
        .output()
        .unwrap();
    assert!(
        inspected.status.success(),
        "{name}-render:latest image missing: {inspected:?}"
    );

    // With `build.output = "binary"`, extra services are skipped.
    // SAFETY: single-test binary.
    unsafe { std::env::set_var("BALISE_BUILD_OUTPUT", "binary") };
    let (out, code) = balise(&root, &["build", "--json"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains(r#""name":"render","skipped":"build.output is binary""#),
        "{out}"
    );

    // A failing extra service build reports CLI0032 (not CLI0024).
    // SAFETY: single-test binary.
    unsafe { std::env::set_var("BALISE_BUILD_OUTPUT", "image") };
    std::fs::write(
        service_dir.join("Dockerfile"),
        "FROM busybox:1.37\nRUN false\n",
    )
    .unwrap();
    let (out, code) = balise(&root, &["build"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.starts_with("CLI0032:"), "{out}");
    assert!(out.contains("`render`"), "{out}");
}
