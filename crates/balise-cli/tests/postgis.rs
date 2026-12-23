//! `balise add postgis` over a fake Docker: what it refuses, what it changes, and that a step
//! that fails leaves `compose.yaml` as it was and recreates `db` on the image it had. The
//! real database is in `tests/postgis_docker.rs`.

mod support;

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use balise_cli::{Context, Machine, run};

/// Answers docker as a healthy PostGIS database would, except at the call that `fail` names.
struct Docker {
    /// A part of the arguments of the call that fails, and which of its occurrences.
    fail: Option<(&'static str, usize)>,
    /// The recreation of `db` fails when the file has the previous image: the restore.
    fail_restore: bool,
    asked: RefCell<Vec<String>>,
}

impl Machine for Docker {
    fn installed(&self, _: &str) -> bool {
        true
    }
    fn docker_running(&self) -> bool {
        true
    }
    fn os(&self) -> String {
        "Linux".into()
    }
    fn run(&self, _: &str, _: &[&str], _: &Path) -> Result<(), String> {
        Ok(())
    }
    fn output(
        &self,
        _: &str,
        args: &[&str],
        dir: &Path,
        _: &[(String, String)],
    ) -> Result<String, String> {
        let line = args.join(" ");
        let seen = self
            .asked
            .borrow()
            .iter()
            .filter(|asked| asked.contains(self.fail.map_or("", |(part, _)| part)))
            .count();
        // What the file said when docker was asked.
        let image = std::fs::read_to_string(dir.join("compose.yaml"))
            .unwrap()
            .lines()
            .find(|l| l.contains("image: postg"))
            .unwrap_or("")
            .trim()
            .to_string();
        self.asked.borrow_mut().push(format!("{line} [{image}]"));
        if self.fail_restore && line.contains("--force-recreate") && image.contains("postgres:19") {
            return Err("injected failure of the restore".into());
        }
        if let Some((part, nth)) = self.fail
            && line.contains(part)
            && seen == nth
        {
            return Err(format!("injected failure of `{part}`"));
        }
        Ok(match () {
            _ if line.contains("pg_available_extensions") => "1".into(),
            _ if line.contains("to_regclass") => "t".into(),
            _ if line.contains("FROM balise_migrations") => "3".into(),
            _ => String::new(),
        })
    }
}

fn docker(fail: Option<(&'static str, usize)>) -> Docker {
    Docker {
        fail,
        fail_restore: false,
        asked: RefCell::new(Vec::new()),
    }
}

const PLAIN: &str = "services:\n  app:\n    image: app\n  db:\n    # kept\n    image: postgres:19@sha256:abc\n    volumes:\n      - db:/var/lib/postgresql\nvolumes:\n  db:\n";

fn project(test: &str, features: &str, compose: &str) -> PathBuf {
    let root = support::temp("balise-postgis-tests").join(test);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        format!(
            "[package]\nname = \"app\"\n\n[dependencies]\nbalise = {{ version = \"0.1\", features = [{features}] }}\n"
        ),
    )
    .unwrap();
    std::fs::write(root.join("balise.toml"), "").unwrap();
    std::fs::write(root.join("compose.yaml"), compose).unwrap();
    root
}

fn balise(root: &Path, args: &[&str], machine: &Docker) -> (String, u8) {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let mut input: &[u8] = b"";
    let mut said = Vec::new();
    let mut context = Context {
        cwd: root.to_path_buf(),
        interactive: false,
        input: &mut input,
        output: &mut said,
        color: false,
        machine,
        passthrough: false,
    };
    run(&args, &mut context)
}

fn compose(root: &Path) -> String {
    std::fs::read_to_string(root.join("compose.yaml")).unwrap()
}

#[test]
fn the_image_is_switched_checked_and_the_rest_of_the_file_is_kept() {
    let root = project("switched", "\"orm\", \"postgres\"", PLAIN);
    let machine = docker(None);
    let (out, code) = balise(&root, &["add", "postgis"], &machine);
    assert_eq!(code, 0, "{out}");
    let now = compose(&root);
    assert_eq!(
        now.replace("postgis/postgis:19-3.7", "postgres:19")
            .lines()
            .filter(|l| !l.contains("@sha256:"))
            .collect::<Vec<_>>(),
        PLAIN
            .lines()
            .filter(|l| !l.contains("@sha256:"))
            .collect::<Vec<_>>()
    );
    assert!(
        now.contains("    image: postgis/postgis:19-3.7@sha256:"),
        "{now}"
    );
    assert!(out.contains("`postgis/postgis:19-3.7`"), "{out}");
    assert!(out.contains("3 migrations applied"), "{out}");
    assert!(out.contains("CREATE EXTENSION postgis;"), "{out}");
    assert_eq!(out.matches("production server").count(), 1, "{out}");
    let asked = machine.asked.borrow();
    let steps: Vec<&str> = [
        "--force-recreate db",
        "pg_isready",
        "pg_available_extensions",
        "BEGIN; CREATE EXTENSION IF NOT EXISTS postgis; ROLLBACK;",
        "to_regclass",
        "count(*) FROM balise_migrations",
    ]
    .into();
    let at = |part: &str| asked.iter().position(|l| l.contains(part)).unwrap();
    assert!(steps.windows(2).all(|w| at(w[0]) < at(w[1])), "{asked:?}");
    assert!(!asked.iter().any(|l| l.contains("--volumes")), "{asked:?}");
}

#[test]
fn a_step_that_fails_puts_everything_back() {
    for (step, part, nth) in [
        ("recreate", "--force-recreate", 0),
        ("pg_isready", "pg_isready", 0),
        ("available", "pg_available_extensions", 0),
        ("create", "CREATE EXTENSION", 0),
        ("data", "FROM balise_migrations", 0),
    ] {
        let root = project(&format!("fails-{step}"), "\"orm\", \"postgres\"", PLAIN);
        let machine = docker(Some((part, nth)));
        let (out, code) = balise(&root, &["add", "postgis"], &machine);
        assert_eq!(code, 1, "{step}: {out}");
        assert!(out.contains("DEV0039"), "{step}: {out}");
        assert!(
            out.contains(&format!("stopped at the step `{step}`")),
            "{step}: {out}"
        );
        assert!(out.contains("injected failure"), "{step}: {out}");
        assert!(out.contains("are as they were"), "{step}: {out}");
        assert_eq!(compose(&root), PLAIN, "{step}");
        // The last call recreated `db` with the previous image in the file.
        let asked = machine.asked.borrow();
        let last = asked.last().unwrap();
        assert!(last.contains("--force-recreate db"), "{step}: {asked:?}");
        assert!(
            last.ends_with("[image: postgres:19@sha256:abc]"),
            "{step}: {last}"
        );
    }
}

#[test]
fn a_restore_that_fails_too_is_said() {
    let root = project("restore", "\"orm\", \"postgres\"", PLAIN);
    let mut machine = docker(Some(("pg_isready", 0)));
    machine.fail_restore = true;
    let (out, code) = balise(&root, &["add", "postgis"], &machine);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("stopped at the step `pg_isready`"), "{out}");
    assert!(
        out.contains("`compose.yaml` is as it was, but `db` could not be recreated"),
        "{out}"
    );
    assert_eq!(compose(&root), PLAIN);
}

#[test]
fn sqlite_and_no_orm_are_refused() {
    for (test, features) in [("sqlite", "\"orm\", \"sqlite\""), ("noorm", "")] {
        let root = project(test, features, PLAIN);
        let machine = docker(None);
        let (out, code) = balise(&root, &["add", "postgis"], &machine);
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("DEV0037"), "{out}");
        assert_eq!(compose(&root), PLAIN);
        assert!(machine.asked.borrow().is_empty());
    }
}

#[test]
fn another_image_is_refused_with_the_edit() {
    for (image, edit) in [
        (
            "postgres:19-alpine",
            "replace `image: postgres:19-alpine` with a `postgis/postgis`",
        ),
        ("postgres:18", "`postgis/postgis:18-<version>`"),
        ("ghcr.io/me/db:1", "replace `image: ghcr.io/me/db:1`"),
    ] {
        let text = PLAIN.replace("postgres:19@sha256:abc", image);
        let root = project("other", "\"orm\", \"postgres\"", &text);
        let machine = docker(None);
        let (out, code) = balise(&root, &["add", "postgis"], &machine);
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("DEV0038"), "{out}");
        assert!(out.contains(edit), "{image}: {out}");
        assert!(out.contains("image: postgis/postgis:19-3.7"), "{out}");
        assert_eq!(compose(&root), text);
        assert!(machine.asked.borrow().is_empty());
    }
}

#[test]
fn a_database_already_on_postgis_is_left_alone() {
    let text = PLAIN.replace("postgres:19@sha256:abc", "postgis/postgis:19-3.7");
    let root = project("already", "\"orm\", \"postgres\"", &text);
    let machine = docker(None);
    let (out, code) = balise(&root, &["add", "postgis"], &machine);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("already uses `postgis/postgis:19-3.7`"),
        "{out}"
    );
    assert_eq!(compose(&root), text);
    assert!(machine.asked.borrow().is_empty());
}

#[test]
fn postgis_takes_no_package() {
    let root = project("package", "\"orm\", \"postgres\"", PLAIN);
    let (out, code) = balise(&root, &["add", "postgis", "zod"], &docker(None));
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("CLI0004"), "{out}");
    assert_eq!(compose(&root), PLAIN);
}
