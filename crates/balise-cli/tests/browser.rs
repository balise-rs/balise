//! `balise page` on a new project: `balise dev` in Docker, then its pages rendered in the
//! headless browser of `compose.yaml`, signed in or not. It needs Docker and the network,
//! to download images and packages: only when `TEST_BALISE_BROWSER` is set, `just
//! test-browser`.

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
    };
    run(&args, &mut context)
}

#[test]
fn a_page_is_rendered_signed_in_or_not() {
    if std::env::var_os("TEST_BALISE_BROWSER").is_none() {
        eprintln!("skipped: set TEST_BALISE_BROWSER, or run `just test-browser`");
        return;
    }
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let cwd = std::env::temp_dir().join("balise-browser-tests");
    let _ = std::fs::remove_dir_all(&cwd);
    std::fs::create_dir_all(&cwd).unwrap();
    let args = [
        "new",
        "rendered",
        "--db",
        "sqlite",
        "--front",
        "react",
        "--no-mail",
        "--balise-path",
        workspace.to_str().unwrap(),
    ];
    let (out, code) = balise(&cwd, &args);
    assert_eq!(code, 0, "{out}");
    let root = cwd.join("rendered");
    // A port of its own, as `balise dev` reads it.
    let config = std::fs::read_to_string(root.join("balise.toml")).unwrap();
    std::fs::write(root.join("balise.toml"), format!("port = 3458\n\n{config}")).unwrap();

    let (out, code) = balise(&root, &["dev", "start"]);
    let rendered = (code == 0).then(|| {
        [
            balise(&root, &["page", "/orders", "--as", "ann"]),
            balise(&root, &["page", "/"]),
            balise(&root, &["page", "/", "--as", "eve"]),
            balise(&root, &["page", "/orders/new", "--as", "ann"]),
        ]
    });
    let _ = balise(&root, &["dev", "stop", "--volumes"]);
    let _ = Command::new("docker")
        .args(["rmi", "rendered-app"])
        .output();
    assert_eq!(code, 0, "{out}");
    let [
        (signed_in, code),
        (visitor, visitor_code),
        (nobody, nobody_code),
        (form, form_code),
    ] = rendered.unwrap();

    assert_eq!(code, 0, "{signed_in}");
    assert!(
        signed_in.starts_with("/orders, signed in as ann\n\nText:\n"),
        "{signed_in}"
    );
    assert!(signed_in.contains("  Orders\n"), "{signed_in}");
    assert!(signed_in.contains("Console errors: none"), "{signed_in}");
    assert!(
        signed_in.contains("\n  GET /api/orders → 200"),
        "{signed_in}"
    );
    // Where the page leads: the form, and each order of the dataset by its id.
    assert!(
        signed_in.contains("\nLinks (") && signed_in.contains("  New order → /orders/new\n"),
        "{signed_in}"
    );
    assert!(signed_in.contains(" → /orders/order_"), "{signed_in}");

    // What a form holds, as the page set it.
    assert_eq!(form_code, 0, "{form}");
    assert!(form.contains("\nFields ("), "{form}");
    assert!(form.contains("\n  Quantity: \"1\"\n"), "{form}");
    assert!(form.contains("\n  Note: (empty)\n"), "{form}");

    assert_eq!(visitor_code, 0, "{visitor}");
    assert!(visitor.starts_with("/, as a visitor\n"), "{visitor}");
    assert!(visitor.contains("  Sign in"), "{visitor}");
    assert!(
        visitor.contains("GET /api/auth/me → 401 AUTH0004, `balise trace req_"),
        "{visitor}"
    );

    assert_eq!(nobody_code, 1, "{nobody}");
    assert!(
        nobody.contains("DEV0025: `balise page --as eve`: no user has this username"),
        "{nobody}"
    );
}
