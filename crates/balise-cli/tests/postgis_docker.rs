//! `balise add postgis` on a real database: the data stays, the extension works, and a check
//! that fails puts the previous image back. Also the images of the template: the same Debian
//! release, so that the collations of the data do not change with the image. It needs Docker
//! and the images: only when `TEST_BALISE_DOCKER` is set, `just test-postgis`.

mod support;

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

/// `docker compose` in the project, with the variables its file reads.
fn compose(root: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new("docker")
        .arg("compose")
        .args(args)
        .current_dir(root)
        .env("BALISE_DEV_PORT", "3999")
        .env("BALISE_DEV_STOP_GRACE", "5s")
        .env("BALISE_DEV_USER", "1000:1000")
        .env("BALISE_VERSION", "0.0.0")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.success(), text.trim().to_string())
}

fn sql(root: &Path, query: &str) -> String {
    let args = [
        "exec", "-T", "db", "psql", "-U", "balise", "-d", "app", "-tA", "-c", query,
    ];
    let (ok, out) = compose(root, &args);
    assert!(ok, "{query}: {out}");
    out
}

fn image(root: &Path) -> String {
    let (ok, out) = compose(root, &["ps", "--format", "{{.Image}}", "db"]);
    assert!(ok, "{out}");
    out
}

/// The line of the pinned image `prefix` in the template: `postgres:19@sha256:…`.
fn pinned(prefix: &str) -> String {
    let template = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("template/compose.yaml.tpl"),
    )
    .unwrap();
    template
        .lines()
        .find_map(|line| line.trim().strip_prefix(&format!("image: {prefix}")))
        .map(|rest| format!("{prefix}{rest}"))
        .unwrap()
}

fn in_image(image: &str, script: &str) -> String {
    let output = Command::new("docker")
        .args(["run", "--rm", "--entrypoint", "sh", image, "-c", script])
        .output()
        .unwrap();
    assert!(output.status.success(), "{image}: {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

#[test]
fn the_two_images_of_the_template_are_on_the_same_debian_release() {
    if std::env::var_os("TEST_BALISE_DOCKER").is_none() {
        eprintln!("skipped: set TEST_BALISE_DOCKER, or run `just test-postgis`");
        return;
    }
    let script = ". /etc/os-release; echo \"$VERSION_ID\"; ldd --version | head -1";
    let postgres = in_image(&pinned("postgres:"), script);
    let postgis = in_image(&pinned("postgis/postgis:"), script);
    assert_eq!(
        postgres, postgis,
        "the PostgreSQL and PostGIS images are on different Debian releases or glibc versions: the collations of a database would change when it moves from one to the other"
    );
}

#[test]
fn the_dev_database_is_switched_with_its_data_and_a_failed_check_is_undone() {
    if std::env::var_os("TEST_BALISE_DOCKER").is_none() {
        eprintln!("skipped: set TEST_BALISE_DOCKER, or run `just test-postgis`");
        return;
    }
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let name = support::unique("postgis-switch");
    let cwd = support::temp("balise-postgis-docker-tests");
    let _ = std::fs::remove_dir_all(&cwd);
    std::fs::create_dir_all(&cwd).unwrap();
    let (out, code) = balise(
        &cwd,
        &[
            "new",
            &name,
            "--db",
            "postgres",
            "--no-front",
            "--no-auth",
            "--no-mail",
            "--balise-path",
            workspace.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "{out}");
    let root = cwd.join(&name);
    let original = std::fs::read_to_string(root.join("compose.yaml")).unwrap();
    assert!(
        original.contains("image: postgres:19@sha256:"),
        "{original}"
    );
    // Whatever happens, no container or volume stays.
    struct Down<'a>(&'a Path);
    impl Drop for Down<'_> {
        fn drop(&mut self) {
            compose(self.0, &["down", "--volumes", "--remove-orphans"]);
        }
    }
    let _down = Down(&root);

    let (ok, out) = compose(&root, &["up", "--detach", "--wait", "db"]);
    assert!(ok, "{out}");
    sql(
        &root,
        "CREATE TABLE balise_migrations (name text PRIMARY KEY, checksum text NOT NULL, applied_at text NOT NULL); \
         INSERT INTO balise_migrations VALUES ('001', 'a', 'now'), ('002', 'b', 'now'); \
         CREATE TABLE notes (id int PRIMARY KEY, body text); \
         INSERT INTO notes SELECT n, 'note ' || n FROM generate_series(1, 50) n",
    );
    assert!(image(&root).starts_with("postgres:19"), "{}", image(&root));

    // A check that fails: the migrations cannot be read. Everything is put back.
    sql(
        &root,
        "ALTER TABLE balise_migrations RENAME TO balise_migrations_kept; \
         CREATE FUNCTION boom() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'boom'; END $$; \
         CREATE VIEW balise_migrations AS SELECT boom() AS x",
    );
    let (out, code) = balise(&root, &["add", "postgis"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("DEV0039"), "{out}");
    assert!(out.contains("stopped at the step `data`"), "{out}");
    assert_eq!(
        std::fs::read_to_string(root.join("compose.yaml")).unwrap(),
        original
    );
    assert!(image(&root).starts_with("postgres:19"), "{}", image(&root));
    assert_eq!(sql(&root, "SELECT count(*) FROM notes"), "50");
    sql(
        &root,
        "DROP VIEW balise_migrations; DROP FUNCTION boom(); \
         ALTER TABLE balise_migrations_kept RENAME TO balise_migrations",
    );

    // The switch.
    let (out, code) = balise(&root, &["add", "postgis"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("2 migrations applied"), "{out}");
    assert!(
        image(&root).starts_with("postgis/postgis:19-"),
        "{}",
        image(&root)
    );
    assert_eq!(sql(&root, "SELECT count(*) FROM notes"), "50");
    // A model with a `Point` migrates.
    sql(
        &root,
        "CREATE EXTENSION IF NOT EXISTS postgis; \
         CREATE TABLE places (id int PRIMARY KEY, location geography(Point, 4326)); \
         INSERT INTO places VALUES (1, ST_SetSRID(ST_MakePoint(2.35, 48.85), 4326)::geography)",
    );
    assert_eq!(
        sql(&root, "SELECT ST_X(location::geometry) FROM places"),
        "2.35"
    );

    // Again: nothing to do.
    let (out, code) = balise(&root, &["add", "postgis"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("nothing to change"), "{out}");
}

#[test]
fn a_running_database_is_recreated_when_compose_yaml_names_another_image() {
    if std::env::var_os("TEST_BALISE_DOCKER").is_none() {
        eprintln!("skipped: set TEST_BALISE_DOCKER, or run `just test-postgis`");
        return;
    }
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let name = support::unique("image-change");
    let cwd = support::temp("balise-image-change-docker-tests");
    let _ = std::fs::remove_dir_all(&cwd);
    std::fs::create_dir_all(&cwd).unwrap();
    let (out, code) = balise(
        &cwd,
        &[
            "new",
            &name,
            "--db",
            "postgres",
            "--no-front",
            "--no-auth",
            "--no-mail",
            "--balise-path",
            workspace.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "{out}");
    let root = cwd.join(&name);
    let original = std::fs::read_to_string(root.join("compose.yaml")).unwrap();
    let postgres = pinned("postgres:");
    let postgis = pinned("postgis/postgis:");
    // Whatever happens, no container or volume stays.
    struct Down<'a>(&'a Path);
    impl Drop for Down<'_> {
        fn drop(&mut self) {
            compose(self.0, &["down", "--volumes", "--remove-orphans"]);
        }
    }
    let _down = Down(&root);

    let compose_up = balise_cli::dev::docker::Compose::new(&root, &System, false).unwrap();
    compose_up.database_up(&System).unwrap();
    assert!(image(&root).starts_with("postgres:19"), "{}", image(&root));
    sql(
        &root,
        "CREATE TABLE notes (id int PRIMARY KEY); INSERT INTO notes SELECT n FROM generate_series(1, 50) n",
    );
    let before = compose(&root, &["ps", "--quiet", "db"]).1;

    // The same image: the container is left alone.
    compose_up.database_up(&System).unwrap();
    assert_eq!(compose(&root, &["ps", "--quiet", "db"]).1, before);

    // A merge brings the PostGIS image: `balise test` recreates the container, on the same volume.
    let merged = original.replace(&postgres, &postgis);
    assert_ne!(merged, original);
    std::fs::write(root.join("compose.yaml"), &merged).unwrap();
    compose_up.database_up(&System).unwrap();
    assert!(
        image(&root).starts_with("postgis/postgis:19-"),
        "{}",
        image(&root)
    );
    assert_ne!(compose(&root, &["ps", "--quiet", "db"]).1, before);
    assert_eq!(sql(&root, "SELECT count(*) FROM notes"), "50");

    // What `balise dev start` runs for `db` (`up --detach --wait` of every service): the
    // same, back to the first image.
    std::fs::write(root.join("compose.yaml"), &original).unwrap();
    let (ok, out) = compose(&root, &["up", "--detach", "--wait", "db"]);
    assert!(ok, "{out}");
    assert!(image(&root).starts_with("postgres:19"), "{}", image(&root));
    assert_eq!(sql(&root, "SELECT count(*) FROM notes"), "50");
}
