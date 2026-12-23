//! A project that is a member of a Cargo workspace: the compiler gives its files from the
//! workspace's root, and cargo writes in the workspace's `target/`. In its own file, since it
//! runs without `CARGO_TARGET_DIR`.

mod support;

use std::path::Path;

use balise_cli::{Context, Machine, run};

/// A machine with Rust only.
struct Rust;

impl Machine for Rust {
    fn installed(&self, program: &str) -> bool {
        program == "cargo"
    }
    fn docker_running(&self) -> bool {
        false
    }
    fn os(&self) -> String {
        "Linux".into()
    }
    fn run(&self, program: &str, args: &[&str], dir: &Path) -> Result<(), String> {
        self.output(program, args, dir, &[]).map(|_| ())
    }
    fn output(
        &self,
        program: &str,
        args: &[&str],
        dir: &Path,
        _: &[(String, String)],
    ) -> Result<String, String> {
        let output = std::process::Command::new(program)
            .args(args)
            .current_dir(dir)
            .output()
            .map_err(|e| e.to_string())?;
        match output.status.success() {
            true => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
            false => Err(String::from_utf8_lossy(&output.stderr).into_owned()),
        }
    }
}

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
        machine: &Rust,
        passthrough: false,
    };
    run(&args, &mut context)
}

const PRODUCTS: &str = r#"use balise::prelude::*;

#[derive(Output)]
pub struct Product {
    name: String,
}

#[get("/products")]
async fn list() -> Result<Vec<Product>> {
    Ok(Vec::new())
}

#[channel("/products/live")]
async fn live() -> Result<Channel<Product>> {
    Ok(Channel::open())
}
"#;

#[test]
fn a_member_of_a_workspace_is_read_as_a_project_alone() {
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    // SAFETY: the only test of this file.
    unsafe { std::env::remove_var("CARGO_TARGET_DIR") };
    let workspace = support::temp("balise-workspace-tests");
    let _ = std::fs::remove_dir_all(&workspace);
    let crates = workspace.join("crates");
    std::fs::create_dir_all(&crates).unwrap();
    let path = checkout.to_str().unwrap();
    let (out, code) = balise(
        &crates,
        &[
            "new",
            "app_workspace",
            "--balise-path",
            path,
            "--no-front",
            "--no-auth",
            "--no-mail",
            "--db",
            "sqlite",
        ],
    );
    assert_eq!(code, 0, "{out}");
    let root = crates.join("app_workspace");

    // A member as `cargo` wants it: the lockfile and the profiles at the workspace's root.
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let (member, profiles) = manifest.split_at(manifest.find("# Fast edit-compile").unwrap());
    std::fs::write(root.join("Cargo.toml"), member).unwrap();
    std::fs::write(
        workspace.join("Cargo.toml"),
        format!(
            "[workspace]\nmembers = [\"crates/app_workspace\"]\nresolver = \"3\"\n\n{profiles}"
        ),
    )
    .unwrap();
    std::fs::rename(root.join("Cargo.lock"), workspace.join("Cargo.lock")).unwrap();
    // The build cache the other tests share, named where only cargo reads it.
    std::fs::create_dir_all(workspace.join(".cargo")).unwrap();
    let target = checkout.join("target/new-projects");
    std::fs::write(
        workspace.join(".cargo/config.toml"),
        format!("[build]\ntarget-dir = '{}'\n", target.display()),
    )
    .unwrap();

    std::fs::create_dir_all(root.join("frontend")).unwrap();
    std::fs::create_dir_all(root.join("src/products")).unwrap();
    std::fs::write(root.join("src/products/mod.rs"), PRODUCTS).unwrap();
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    std::fs::write(
        root.join("src/main.rs"),
        main.replace("mod orders;", "mod orders;\nmod products;"),
    )
    .unwrap();

    // The dev build is found where cargo writes it.
    let (out, code) = balise(&root, &["check"]);
    assert_eq!(code, 0, "{out}");
    assert!(!root.join("target/debug").exists());

    // One group per resource, and a channel whose events are its resource's.
    let routes = std::fs::read_to_string(root.join("frontend/src/balise/routes.ts")).unwrap();
    for group in ["orders", "products"] {
        assert!(
            routes.contains(&format!("export const {group} = {{")),
            "{routes}"
        );
    }
    assert!(!routes.contains("crates"), "{routes}");
    assert!(routes.contains("CHANNEL "), "{routes}");
    let channel = &routes[routes.find("/products/live ·").unwrap()..];
    let resource = channel.split("resource: ").nth(1).unwrap();
    assert!(resource.starts_with("\"products\""), "{routes}");

    let (out, code) = balise(&root, &["routes"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("src/products/mod.rs:"), "{out}");
    assert!(!out.contains("crates/"), "{out}");

    let (out, code) = balise(&root, &["migrate"]);
    assert_eq!(code, 0, "{out}");

    // The compiler's errors are at the project's files, with their lines.
    std::fs::write(
        root.join("src/products/mod.rs"),
        format!("{PRODUCTS}\nfn broken() -> u32 {{\n    \"no\"\n}}\n"),
    )
    .unwrap();
    let (out, code) = balise(&root, &["check"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("src/products/mod.rs:"), "{out}");
    assert!(
        out.contains("fn broken() -> u32 {") || out.contains("\"no\""),
        "{out}"
    );
    assert!(!out.contains("crates/"), "{out}");

    std::fs::remove_dir_all(&workspace).unwrap();
}
