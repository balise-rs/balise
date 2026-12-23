//! A PostgreSQL project that is a member of a workspace the dev container cannot build: its
//! commands run with this machine's cargo, on the database of `DATABASE_URL`, without Docker.
//! When `TEST_BALISE_POSTGRES` holds the URL of a database the tests may empty, on this
//! machine (`just test-postgres`). In its own file, since it sets the variables of the
//! process.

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

#[test]
fn a_postgres_member_of_a_workspace_runs_its_commands_on_this_machine() {
    let Ok(url) = std::env::var("TEST_BALISE_POSTGRES") else {
        eprintln!("PostgreSQL skipped: set TEST_BALISE_POSTGRES, or run `just test-postgres`");
        return;
    };
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    // SAFETY: the only test of this file.
    unsafe {
        std::env::remove_var("CARGO_TARGET_DIR");
        std::env::remove_var("BALISE_DATABASE_URL");
        std::env::set_var("DATABASE_URL", &url);
    }
    let workspace = support::temp("balise-workspace-postgres-tests");
    let _ = std::fs::remove_dir_all(&workspace);
    let crates = workspace.join("crates");
    std::fs::create_dir_all(&crates).unwrap();
    let path = checkout.to_str().unwrap();
    let (out, code) = balise(
        &crates,
        &[
            "new",
            "member_postgres",
            "--balise-path",
            path,
            "--no-front",
            "--no-auth",
            "--no-mail",
            "--db",
            "postgres",
        ],
    );
    assert_eq!(code, 0, "{out}");
    let root = crates.join("member_postgres");

    // A member that inherits from the workspace, which the dev container does not see.
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let (member, profiles) = manifest.split_at(manifest.find("# Fast edit-compile").unwrap());
    let member = member.replace("edition = \"2024\"", "edition.workspace = true");
    assert!(member.contains("edition.workspace"), "{manifest}");
    std::fs::write(root.join("Cargo.toml"), member).unwrap();
    std::fs::write(
        workspace.join("Cargo.toml"),
        format!(
            "[workspace]\nmembers = [\"crates/member_postgres\"]\nresolver = \"3\"\n\n[workspace.package]\nedition = \"2024\"\n\n{profiles}"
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

    let (out, code) = balise(&root, &["test"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("database of `DATABASE_URL`"), "{out}");

    let (out, code) = balise(&root, &["seed", "dev"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("database of `DATABASE_URL`"), "{out}");

    // A database elsewhere is refused before anything connects to it.
    // SAFETY: the only test of this file.
    unsafe { std::env::set_var("DATABASE_URL", "postgres://u:s3cret@db.invalid/app") };
    for args in [&["seed", "dev"][..], &["run", "seed", "dev"]] {
        let (out, code) = balise(&root, args);
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("DEV0047"), "{out}");
        assert!(!out.contains("s3cret"), "{out}");
    }

    std::fs::remove_dir_all(&workspace).unwrap();
}
