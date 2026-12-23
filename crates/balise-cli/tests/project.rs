//! The commands that read a project, answered by its dev build: `routes`, `why`,
//! `introspect`, `config check`; and `explain config`, `policy set`, which need no build.

mod support;

use std::path::{Path, PathBuf};
use std::sync::Once;

use balise_cli::{Context, Machine, run};
use balise_core::json::{self, Value};

/// A machine with Rust.
struct Rust;

impl Machine for Rust {
    fn installed(&self, program: &str) -> bool {
        // pnpm installs packages from the network: in the front end's suite only.
        program == "cargo" || (program == "pnpm" && front_end_suite())
    }
    fn docker_running(&self) -> bool {
        false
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

fn balise(cwd: &Path, args: &[&str], interactive: bool) -> (String, u8) {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let mut input: &[u8] = b"";
    let mut asked = Vec::new();
    let mut context = Context {
        cwd: cwd.to_path_buf(),
        interactive,
        input: &mut input,
        output: &mut asked,
        color: false,
        machine: &Rust,
        passthrough: false,
    };
    run(&args, &mut context)
}

/// `balise audit --hook` at `cwd`: what it says to the agent, and its exit code.
fn hook(cwd: &Path) -> (String, u8) {
    let args = ["audit".to_string(), "--hook".to_string()];
    let mut input: &[u8] = b"";
    let mut said = Vec::new();
    let mut context = Context {
        cwd: cwd.to_path_buf(),
        interactive: false,
        input: &mut input,
        output: &mut said,
        color: false,
        machine: &Rust,
        passthrough: false,
    };
    let (_, code) = run(&args, &mut context);
    (String::from_utf8(said).unwrap(), code)
}

/// A new project with the example, named after the test, in a target folder shared by the
/// tests so that Balise compiles once.
fn project(test: &str) -> PathBuf {
    new_project(test, &[])
}

/// Whether the front end's suite runs: it needs Node, and pnpm, which installs packages
/// from the network.
fn front_end_suite() -> bool {
    std::env::var_os("TEST_BALISE_FRONTEND").is_some()
}

/// A new project created with `options`; without the `auth` and `mail` modules unless they
/// choose modules, since the tests that need them enable them.
fn new_project(test: &str, options: &[&str]) -> PathBuf {
    static TARGET: Once = Once::new();
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    TARGET.call_once(|| {
        // SAFETY: set once, before any test of this file runs cargo.
        unsafe { std::env::set_var("CARGO_TARGET_DIR", workspace.join("target/new-projects")) };
    });
    let cwd = support::temp("balise-project-tests").join(test);
    let _ = std::fs::remove_dir_all(&cwd);
    std::fs::create_dir_all(&cwd).unwrap();
    let name = format!("app_{test}");
    let path = workspace.to_str().unwrap();
    let mut args = vec!["new", &name, "--balise-path", path];
    if !options.contains(&"--front") {
        args.push("--no-front");
    }
    let modules = ["--auth", "--no-auth", "--no-mail", "--minimal"];
    if !options.iter().any(|option| modules.contains(option)) {
        args.extend(["--no-auth", "--no-mail"]);
    }
    args.extend(options);
    let (out, code) = balise(&cwd, &args, false);
    assert_eq!(code, 0, "{out}");
    cwd.join(name)
}

fn json_of(out: &str) -> Value {
    json::parse(out.as_bytes()).unwrap_or_else(|e| panic!("{e}: {out}"))
}

#[test]
fn routes_and_why_answer_as_the_app_routes() {
    let root = project("routes");
    let (out, code) = balise(&root, &["routes"], false);
    assert_eq!(code, 0, "{out}");
    let first = out.lines().next().unwrap();
    assert!(
        first.starts_with("GET     /api/orders       orders::list"),
        "{out}"
    );
    assert!(
        first.ends_with("body 2 MB · 30 s · page 20/100 · 10 queries · response 1 MB"),
        "{out}"
    );
    assert!(out.ends_with("5 routes under /api"), "{out}");
    assert!(!out.contains("HEAD"), "{out}");

    let (out, _) = balise(&root, &["why", "GET", "/api/orders/5"], false);
    assert!(
        out.starts_with("GET /api/orders/5 → orders::get (src/orders/mod.rs:"),
        "{out}"
    );
    assert!(out.contains("  params  id = 5\n"), "{out}");
    assert!(
        out.ends_with("a value of the wrong type answers `404` (HTTP0010)."),
        "{out}"
    );
    let (out, _) = balise(&root, &["why", "HEAD", "/api/orders/5"], false);
    assert!(
        out.starts_with("HEAD /api/orders/5 → orders::get (src/orders/mod.rs:"),
        "{out}"
    );
    assert!(out.contains("  params  id = 5\n"), "{out}");
    // A route without parameters has nothing to convert.
    let (out, _) = balise(&root, &["why", "GET", "/api/orders"], false);
    assert!(!out.contains("HTTP0010"), "{out}");

    let (out, _) = balise(&root, &["why", "GET", "/health"], false);
    assert_eq!(
        out,
        "GET /health → Balise (200 while the process runs, for orchestrators)"
    );
    let (out, _) = balise(&root, &["why", "HEAD", "/health"], false);
    assert_eq!(
        out,
        "HEAD /health → Balise (200 while the process runs, for orchestrators)"
    );
    let (out, _) = balise(&root, &["why", "GET", "/ready"], false);
    assert!(
        out.starts_with("GET /ready → Balise (200 while it accepts traffic"),
        "{out}"
    );
    let (out, _) = balise(&root, &["why", "HEAD", "/ready"], false);
    assert!(
        out.starts_with("HEAD /ready → Balise (200 while it accepts traffic"),
        "{out}"
    );

    let (out, code) = balise(&root, &["why", "get", "/orders/5"], false);
    assert_eq!(code, 0);
    assert_eq!(
        out,
        "HTTP0003  GET /orders/5 answers 404: no route matches\n  instead: GET /api/orders/5 (every route is under `/api`)"
    );
    let (out, _) = balise(&root, &["why", "DELETE", "/api/orders"], false);
    assert_eq!(
        out,
        "HTTP0008  DELETE /api/orders answers 405: the path exists, with GET, HEAD, POST only"
    );
    let (out, _) = balise(&root, &["why", "GET", "/api/ordres", "--json"], false);
    let value = json_of(&out);
    let Some(Value::Array(near)) = field(&value, "near") else {
        panic!("{out}")
    };
    assert_eq!(
        field(&near[0], "reason"),
        Some(&Value::Text("`ordres` is not `orders`".into()))
    );
}

#[test]
fn config_check_is_the_apps() {
    let root = project("config");
    std::fs::write(
        root.join("balise.toml"),
        "[database]\nengine = \"sqlite\"\n[env.prod]\nport = 4000\n",
    )
    .unwrap();
    let (out, code) = balise(&root, &["config", "check", "--env", "prod"], false);
    assert_eq!(code, 0, "{out}");
    // Each value, and where it comes from.
    assert!(
        out.starts_with("✓ The configuration is valid for prod\n  host = \"0.0.0.0\""),
        "{out}"
    );
    assert!(out.contains("\n  port = 4000 "), "{out}");
    assert!(out.contains(" balise.toml\n"), "{out}");
    assert!(out.contains("\n  api.prefix = \"/api\""), "{out}");
    assert!(out.lines().nth(3).unwrap().ends_with(" default"), "{out}");
    std::fs::write(root.join("balise.toml"), "port = \"many\"\n").unwrap();
    let (out, code) = balise(&root, &["config", "check"], false);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("CFG0002"), "{out}");
    assert!(
        out.ends_with("✗ 1 error in the configuration for dev"),
        "{out}"
    );
}

/// The mail module's requirements are the startup's: the sender is an error, the server, a
/// secret the deploy gives, is listed.
#[test]
fn config_check_asks_what_the_modules_need_in_production() {
    let root = new_project("config_mail", &["--no-example", "--db", "sqlite"]);
    welcome(&root, "\"mail\"");
    let (out, code) = balise(&root, &["config", "check", "--env", "prod"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("MAIL0004") && out.contains("`mail.from`"),
        "{out}"
    );
    assert!(!out.contains("Secrets not set here"), "{out}");
    std::fs::write(
        root.join("balise.toml"),
        "[database]\nengine = \"sqlite\"\n[mail]\nfrom = \"Shop <no-reply@example.com>\"\n",
    )
    .unwrap();
    let (out, code) = balise(&root, &["config", "check", "--env", "prod"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("Secrets not set here, to give the app when it runs: SMTP_URL"),
        "{out}"
    );
    // In dev, mails are captured: nothing is needed.
    let (out, code) = balise(&root, &["config", "check"], false);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("Secrets not set here"), "{out}");
}

/// With the `auth` module, an `http://` `app.url` outside bare loopback fails both
/// `config check --env prod` and production startup (`AUTH0007`). Without `auth`, it is
/// not checked.
#[test]
fn production_sessions_refuse_http_app_url_outside_localhost() {
    let root = new_project(
        "auth_https",
        &["--auth", "username", "--db", "sqlite", "--no-example"],
    );
    for toml in [
        "[database]\nengine = \"sqlite\"\n",
        "[database]\nengine = \"sqlite\"\n[app]\nurl = \"https://cada.test.localhost:18443\"\n",
        "[database]\nengine = \"sqlite\"\n[app]\nurl = \"http://localhost:8080\"\n",
    ] {
        std::fs::write(root.join("balise.toml"), toml).unwrap();
        let (out, code) = balise(&root, &["config", "check", "--env", "prod"], false);
        assert_eq!(code, 0, "{toml}\n{out}");
    }

    std::fs::write(
        root.join("balise.toml"),
        "[database]\nengine = \"sqlite\"\n[app]\nurl = \"http://cada.test.localhost:18080\"\n",
    )
    .unwrap();
    let (out, code) = balise(&root, &["config", "check", "--env", "prod"], false);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("AUTH0007"), "{out}");
    assert!(out.contains("http://cada.test.localhost:18080"), "{out}");
    assert!(out.contains("HTTPS"), "{out}");

    // Dev uses a non-Secure cookie, so HTTP is allowed there.
    let (out, code) = balise(&root, &["config", "check"], false);
    assert_eq!(code, 0, "{out}");

    // Production startup also refuses to start and logs AUTH0007 as JSON.
    std::fs::write(
        root.join("balise.toml"),
        "[database]\nengine = \"sqlite\"\n",
    )
    .unwrap();
    let built = std::process::Command::new("cargo")
        .args(["build", "--quiet"])
        .current_dir(&root)
        .status()
        .unwrap();
    assert!(built.success());
    let target = PathBuf::from(std::env::var_os("CARGO_TARGET_DIR").unwrap());
    let started = std::process::Command::new(target.join("debug/app_auth_https"))
        .current_dir(&root)
        .env("BALISE_ENV", "prod")
        .env("BALISE_APP_URL", "http://cada.test.localhost:18080")
        .output()
        .unwrap();
    assert!(!started.status.success(), "{started:?}");
    let stdout = String::from_utf8_lossy(&started.stdout);
    assert!(stdout.contains(r#""code":"AUTH0007""#), "{stdout}");

    // Without the `auth` feature, AUTH0007 is never raised (rule 5).
    let no_auth = new_project(
        "no_auth_https",
        &["--no-auth", "--no-mail", "--db", "sqlite", "--no-example"],
    );
    std::fs::write(
        no_auth.join("balise.toml"),
        "[database]\nengine = \"sqlite\"\n[app]\nurl = \"http://cada.test.localhost:18080\"\n",
    )
    .unwrap();
    let (out, code) = balise(&no_auth, &["config", "check", "--env", "prod"], false);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("AUTH0007"), "{out}");
}

#[test]
fn the_schema_is_the_models_with_the_engine_types() {
    // Without the example, whose model would be a table too.
    let root = new_project("schema", &["--no-example"]);
    // A project without the database module, as `--no-orm` makes it.
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let manifest = manifest
        .replacen("\"postgres\", ", "", 1)
        .replacen("\"jobs\", ", "", 1);
    std::fs::write(root.join("Cargo.toml"), manifest).unwrap();
    std::fs::write(root.join("balise.toml"), "").unwrap();
    let (out, code) = balise(&root, &["schema"], false);
    assert_eq!(code, 1);
    assert!(out.starts_with("DB0002: "), "{out}");

    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let manifest = manifest.replacen("features = [\"http\"]", "features = [\"orm\", \"http\"]", 1);
    std::fs::write(root.join("Cargo.toml"), manifest).unwrap();
    // The datasets of the template stay declared, for dev and test builds.
    let seeds = match root.join("src/seeds").is_dir() {
        true => "#[cfg(any(test, feature = \"dev\"))]\nmod seeds;\n",
        false => "",
    };
    std::fs::write(
        root.join("src/main.rs"),
        format!("mod shops;\n{seeds}\nfn main() {{\n    balise::run!();\n}}\n"),
    )
    .unwrap();
    std::fs::create_dir_all(root.join("src/shops")).unwrap();
    std::fs::write(
        root.join("src/shops/mod.rs"),
        "use balise::prelude::*;\n\n#[derive(Model)]\npub struct Shop {\n    pub id: ShopId,\n    pub name: String,\n    pub opened_on: Option<Date>,\n    pub created_at: DateTime,\n}\n",
    )
    .unwrap();
    let (out, code) = balise(&root, &["schema"], false);
    assert_eq!(code, 1, "{out}");
    assert!(out.starts_with("DB0001: "), "{out}");

    std::fs::write(
        root.join("balise.toml"),
        "[database]\nengine = \"postgres\"\n",
    )
    .unwrap();
    let (out, code) = balise(&root, &["schema"], false);
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        out,
        "shops  Shop · ids `shop_…` · public · src/shops/mod.rs:3\n  id          uuid\n  name        text\n  opened_on   date NULL\n  created_at  timestamptz\n\n1 table · postgres"
    );
    let (out, _) = balise(&root, &["schema", "--json"], false);
    assert!(
        out.starts_with(
            r#"{"engine":"postgres","tables":[{"columns":[{"name":"id","nullable":false,"type":"uuid"}"#
        ),
        "{out}"
    );
}

/// A project with the `orm` module on `engine`, and `models` in `src/shops/mod.rs`.
fn with_models(root: &Path, engine: &str, models: &str) {
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    if !manifest.contains("\"orm\"") {
        let manifest = manifest.replacen(
            "balise = { path = ",
            "balise = { features = [\"orm\"], path = ",
            1,
        );
        std::fs::write(root.join("Cargo.toml"), manifest).unwrap();
    }
    std::fs::write(
        root.join("balise.toml"),
        format!("[database]\nengine = \"{engine}\"\n"),
    )
    .unwrap();
    // The datasets of the template stay declared, for dev and test builds.
    let seeds = match root.join("src/seeds").is_dir() {
        true => "#[cfg(any(test, feature = \"dev\"))]\nmod seeds;\n",
        false => "",
    };
    std::fs::write(
        root.join("src/main.rs"),
        format!("mod shops;\n{seeds}\nfn main() {{\n    balise::run!();\n}}\n"),
    )
    .unwrap();
    std::fs::create_dir_all(root.join("src/shops")).unwrap();
    std::fs::write(
        root.join("src/shops/mod.rs"),
        format!("use balise::prelude::*;\n\n#[derive(Model)]\npub struct Shop {{\n    pub id: ShopId,\n{models}}}\n"),
    )
    .unwrap();
}

/// The table of the files of deleted rows exists with the first model that holds a
/// `StoredFile`, in the draft with its table, and a frozen migration is named after the app's.
#[test]
fn a_model_with_a_file_brings_the_table_of_deleted_files() {
    let root = new_project("migrate-files", &["--no-example"]);
    with_models(&root, "postgres", "    pub name: String,\n");
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    let sql = std::fs::read_to_string(root.join("migrations/draft/up.sql")).unwrap();
    assert!(!sql.contains("balise_file_trash"), "{sql}");

    with_models(
        &root,
        "postgres",
        "    pub name: String,\n    pub logo: Option<StoredFile>,\n",
    );
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("  create table `balise_file_trash`\n  create table `balise_job_rates`\n  create table `balise_job_schedules`\n  create table `balise_jobs`\n  create table `shops`\n"),
        "{out}"
    );
    let sql = std::fs::read_to_string(root.join("migrations/draft/up.sql")).unwrap();
    assert!(
        sql.contains("CREATE TABLE balise_file_trash (") && sql.contains("CREATE TABLE shops ("),
        "{sql}"
    );
    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.starts_with("Frozen: migrations/0001_create_shops/up.sql\n"),
        "{out}"
    );
}

/// Removing a module after a first freeze drops its internal table without a breaking change
/// or approval: the draft notes that remaining rows are dropped and freezes as-is.
#[test]
fn removing_a_module_drops_its_table_without_a_breaking_change() {
    let root = new_project("drop-mail", &["--no-example", "--db", "sqlite"]);
    with_models(&root, "sqlite", "    pub name: String,\n");
    let manifest_path = root.join("Cargo.toml");
    let manifest = std::fs::read_to_string(&manifest_path).unwrap();
    assert!(manifest.contains("features = [\""), "{manifest}");
    std::fs::write(
        &manifest_path,
        manifest.replacen("features = [\"", "features = [\"mail\", \"", 1),
    )
    .unwrap();

    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 0, "{out}");
    let first = std::fs::read_to_string(root.join("migrations/0001_create_shops/up.sql")).unwrap();
    assert!(first.contains("CREATE TABLE balise_outbox ("), "{first}");

    // Remove the `mail` module: `balise_outbox` is dropped as a compatible change.
    std::fs::write(&manifest_path, manifest).unwrap();
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("  drop table `balise_outbox`\n"), "{out}");
    assert!(!out.contains("breaking"), "{out}");

    let draft = std::fs::read_to_string(root.join("migrations/draft/up.sql")).unwrap();
    assert!(
        draft.contains(
            "-- internal table of Balise; any remaining rows (such as unsent mail) are dropped\nDROP TABLE balise_outbox;\n"
        ),
        "{draft}"
    );
    assert!(!draft.contains("-- before drop:"), "{draft}");

    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 0, "{out}");
    let second = "migrations/0002_drop_balise_outbox/up.sql";
    assert!(out.starts_with(&format!("Frozen: {second}\n")), "{out}");
    assert!(!out.contains("sensitive decision"), "{out}");
    assert!(!out.contains("approve"), "{out}");
    let frozen = std::fs::read_to_string(root.join(second)).unwrap();
    assert!(!frozen.contains("-- breaking:"), "{frozen}");
}

/// A frozen field retyped in place: `jsonb` to a `Polygon` is converted as GeoJSON, and a pair
/// that PostgreSQL has no cast for is refused by `balise check` and `balise migrate` (`DB0057`)
/// before any SQL runs, with the steps of the new column.
#[test]
fn a_column_retyped_in_place_is_converted_or_refused() {
    let root = new_project("migrate-retype", &["--no-example"]);
    let draft = root.join("migrations/draft/up.sql");
    let models = |outline: &str, open: &str| {
        format!(
            "    pub name: String,\n    pub outline: Option<{outline}>,\n    pub open: {open},\n"
        )
    };
    with_models(&root, "postgres", &models("Json<JsonValue>", "bool"));
    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 0, "{out}");

    // `Json<T>` to `Polygon`: the draft converts it, and writes it the same each time.
    with_models(&root, "postgres", &models("Polygon", "bool"));
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("type `jsonb` to `geography(MultiPolygon,4326)`"),
        "{out}"
    );
    let sql = std::fs::read_to_string(&draft).unwrap();
    assert!(
        sql.contains("-- jsonb to geography: the column is read as GeoJSON\nALTER TABLE shops ALTER COLUMN outline TYPE geography(MultiPolygon,4326) USING ST_Multi(ST_SetSRID(ST_GeomFromGeoJSON(NULLIF(outline, 'null'::jsonb)::text), 4326))::geography(MultiPolygon,4326);"),
        "{sql}"
    );
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    assert_eq!(std::fs::read_to_string(&draft).unwrap(), sql);
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 0, "{out}");

    // `bool` to `DateTime`: no cast, refused before anything runs.
    with_models(&root, "postgres", &models("Polygon", "DateTime"));
    for args in [&["check"][..], &["migrate"][..]] {
        let (out, code) = balise(&root, args, false);
        assert_eq!(code, 1, "{out}");
        assert!(
            out.contains("DB0057") && out.contains("The model changes `shops.open` from `boolean` to `timestamptz`, and PostgreSQL has no cast between them"),
            "{out}"
        );
        assert!(out.contains("#[field(column = \"open_date\")]"), "{out}");
        assert!(out.contains("balise migrate --drop shops.open"), "{out}");
    }
}

#[test]
fn migrations_follow_the_models() {
    let root = new_project("migrate", &["--no-example"]);
    let draft = root.join("migrations/draft/up.sql");
    with_models(&root, "postgres", "    pub name: String,\n");

    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        out,
        "Draft migration: migrations/draft/up.sql\n  create table `balise_job_rates`\n  create table `balise_job_schedules`\n  create table `balise_jobs`\n  create table `shops`\nNothing is frozen yet: the draft creates every table, and no database outside dev has rows to keep. To keep those of a deployed database, freeze what it has before a change: balise migrate freeze\nFreeze it once the change is done: balise migrate freeze"
    );
    let sql = std::fs::read_to_string(&draft).unwrap();
    assert!(
        sql.ends_with(
            "CREATE TABLE shops (\n    id uuid PRIMARY KEY,\n    name text NOT NULL\n);\n"
        ),
        "{sql}"
    );
    // Before anything is frozen, the check names the change since the draft, not every table.
    with_models(
        &root,
        "postgres",
        "    pub name: String,\n    pub note: Option<String>,\n",
    );
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("DB0004  The models differ from the last migration: add column `shops.note` (since the draft was written). Nothing is frozen yet"),
        "{out}"
    );
    with_models(&root, "postgres", "    pub name: String,\n");

    // Up to date, the draft passes the check, but not the check of CI.
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 0, "{out}");
    let (out, code) = balise(&root, &["check", "--ci"], false);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("DB0011"), "{out}");

    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.starts_with("Frozen: migrations/0001_create_shops/up.sql\n"),
        "{out}"
    );
    assert!(!draft.exists());
    let frozen = std::fs::read_to_string(root.join("migrations/0001_create_shops/up.sql")).unwrap();
    assert!(
        frozen.starts_with("-- Migration 0001_create_shops, frozen"),
        "{frozen}"
    );
    assert!(
        root.join("migrations/0001_create_shops/schema.json")
            .exists()
    );

    // `name` becomes `title`, and a required `city` appears: renamed, or dropped?
    with_models(
        &root,
        "postgres",
        "    pub title: String,\n    pub city: String,\n",
    );
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("DB0005"), "{out}");
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with("DB0005: `shops.name` disappears and `shops.title` appears: renamed, or dropped?\n  fix: Say which, and the draft is written: `balise migrate --rename shops.name=title`"),
        "{out}"
    );
    let (out, code) = balise(&root, &["migrate", "--rename", "shops.nom=title"], false);
    assert_eq!(code, 2, "{out}");
    assert!(
        out.starts_with("DB0006: `--rename shops.nom=title` matches no change"),
        "{out}"
    );

    let (out, code) = balise(&root, &["migrate", "--rename", "shops.name=title"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("  rename column `shops.name` to `title`  breaking\n"),
        "{out}"
    );
    assert!(
        out.contains("To write: the data step of `shops.city`"),
        "{out}"
    );
    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with("DB0007: The draft migration has 1 step to write"),
        "{out}"
    );

    // What is written by hand is kept when the draft is written again.
    let sql = std::fs::read_to_string(&draft).unwrap();
    assert!(sql.contains("-- rename: shops.name=title\n"), "{sql}");
    let written = sql.replace(
        "-- write: an UPDATE that fills `shops.city` on the existing rows, then delete this line",
        "UPDATE shops SET city = 'Paris';",
    );
    std::fs::write(&draft, &written).unwrap();
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    assert_eq!(std::fs::read_to_string(&draft).unwrap(), written);

    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 1, "{out}");
    assert!(out.starts_with("DB0008: "), "{out}");
    let (out, code) = balise(&root, &["migrate", "freeze", "--breaking"], false);
    assert_eq!(code, 0, "{out}");
    let name = "migrations/0002_rename_shops_name_and_more/up.sql";
    assert!(out.starts_with(&format!("Frozen: {name}\n")), "{out}");
    let frozen = std::fs::read_to_string(root.join(name)).unwrap();
    assert!(
        frozen.contains("-- breaking: deploy with downtime\n"),
        "{frozen}"
    );
    assert!(
        frozen.contains("UPDATE shops SET city = 'Paris';"),
        "{frozen}"
    );

    // A model changed without its migration.
    with_models(
        &root,
        "postgres",
        "    pub title: String,\n    pub city: String,\n    pub note: Option<String>,\n",
    );
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("DB0004  The models differ from the last migration: add column `shops.note`"),
        "{out}"
    );
    let (out, code) = balise(&root, &["migrate", "--breaking"], false);
    assert_eq!(code, 2, "{out}");
    assert!(out.starts_with("CLI0002: "), "{out}");
}

/// A draft written on older models, left on disk when a migration comes in (a `git pull`
/// while `balise dev` builds), is named as a leftover, and `balise migrate` clears it.
#[test]
fn a_leftover_draft_is_named_and_cleared_by_migrate() {
    let root = new_project("leftover", &["--no-example", "--db", "sqlite"]);
    with_models(&root, "sqlite", "    pub name: String,\n");
    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 0, "{out}");
    with_models(
        &root,
        "sqlite",
        "    pub name: String,\n    pub note: Option<String>,\n",
    );
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    let draft = root.join("migrations/draft");
    let schema = std::fs::read_to_string(draft.join("schema.json")).unwrap();
    assert!(schema.contains("\"base\": \"0001_"), "{schema}");
    let sql = std::fs::read_to_string(draft.join("up.sql")).unwrap();
    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 0, "{out}");
    assert!(!draft.exists());

    // The draft of the models before 0002, back on disk: with its base, then without, as
    // drafts written before it was recorded.
    for with_base in [true, false] {
        std::fs::create_dir_all(&draft).unwrap();
        std::fs::write(draft.join("up.sql"), &sql).unwrap();
        // Without the base, a draft of the models before 0002: its schema is 0001's.
        let first = std::fs::read_dir(root.join("migrations"))
            .unwrap()
            .flatten()
            .find(|entry| entry.file_name().to_string_lossy().starts_with("0001_"))
            .unwrap()
            .path();
        let old = match with_base {
            true => schema.clone(),
            false => std::fs::read_to_string(first.join("schema.json")).unwrap(),
        };
        std::fs::write(draft.join("schema.json"), old).unwrap();
        let (out, code) = balise(&root, &["check"], false);
        assert_eq!(code, 1, "{out}");
        assert!(
            out.contains("DB0004  The models differ from the last migration: ")
                && out.contains("The draft looks left over from a build on older models"),
            "{with_base}: {out}"
        );
        let (out, code) = balise(&root, &["migrate"], false);
        assert_eq!(code, 0, "{out}");
        assert!(!draft.exists(), "{with_base}: {out}");
        let (out, _) = balise(&root, &["check"], false);
        assert!(!out.contains("DB0004"), "{with_base}: {out}");
    }
}

/// SQL written by hand where the draft would be written over it, such as a backfill that no
/// column change asks for, is refused and left as it is; in the part for it, which the error
/// leads to, it is kept, checked and frozen.
#[test]
fn a_hand_written_backfill_is_never_erased() {
    let root = new_project("backfill", &["--no-example", "--db", "sqlite"]);
    with_models(&root, "sqlite", "    pub name: String,\n");
    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 0, "{out}");
    with_models(
        &root,
        "sqlite",
        "    pub name: String,\n    pub note: Option<String>,\n",
    );
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    let draft = root.join("migrations/draft/up.sql");
    let generated = std::fs::read_to_string(&draft).unwrap();
    let backfill = "UPDATE shops SET note = name;";

    // Appended to the generated part, or under a data step that no change asks for, with a
    // marker that names a column, or nothing.
    for (marker, line) in [
        ("", 1),
        ("\n-- data: shops.name\n", 3),
        ("\n-- data: written by hand\n", 3),
    ] {
        let written = format!("{generated}{marker}{backfill}\n");
        std::fs::write(&draft, &written).unwrap();
        let line = generated.lines().count() + line;
        for command in [
            &["migrate"][..],
            &["migrate", "--sql"],
            &["migrate", "freeze"],
            &["check"],
        ] {
            let (out, code) = balise(&root, command, false);
            assert_eq!(code, 1, "{command:?}: {out}");
            assert!(
                out.contains("DB0058")
                    && out.contains(&format!(
                        "`migrations/draft/up.sql` holds SQL written by hand, at line {line},"
                    ))
                    && out.contains("under a line that is exactly `-- sql: written by hand`"),
                "{command:?}: {out}"
            );
            assert_eq!(std::fs::read_to_string(&draft).unwrap(), written);
        }
    }

    // What the fix says: the SQL moved to the end, under the line.
    let moved = format!("{generated}\n-- sql: written by hand\n{backfill}\n");
    std::fs::write(&draft, &moved).unwrap();
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    assert_eq!(std::fs::read_to_string(&draft).unwrap(), moved);
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 0, "{out}");
    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 0, "{out}");
    let frozen = std::fs::read_dir(root.join("migrations"))
        .unwrap()
        .flatten()
        .find(|entry| entry.file_name().to_string_lossy().starts_with("0002_"))
        .unwrap()
        .path();
    let frozen = std::fs::read_to_string(frozen.join("up.sql")).unwrap();
    assert!(frozen.contains(backfill), "{frozen}");

    // A data step written for a field removed during development is left out, and said.
    with_models(
        &root,
        "sqlite",
        "    pub name: String,\n    pub note: Option<String>,\n    pub city: String,\n",
    );
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    let sql = std::fs::read_to_string(&draft).unwrap();
    let write =
        "-- write: an UPDATE that fills `shops.city` on the existing rows, then delete this line";
    assert!(sql.contains(write), "{sql}");
    std::fs::write(&draft, sql.replace(write, "UPDATE shops SET city = name;")).unwrap();
    with_models(
        &root,
        "sqlite",
        "    pub name: String,\n    pub note: Option<String>,\n",
    );
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("Not kept: the data step written for `shops.city`"),
        "{out}"
    );
    assert!(!draft.exists(), "{out}");
}

/// A draft is rehearsed on rows before it is frozen: a data step that leaves rows out fails
/// there, not at the deploy.
#[test]
fn a_draft_that_fails_on_rows_is_not_frozen() {
    let root = new_project("rehearse", &["--no-example", "--db", "sqlite"]);
    with_models(&root, "sqlite", "    pub name: String,\n");
    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("Rehearsed"), "nothing frozen had rows: {out}");

    with_models(
        &root,
        "sqlite",
        "    pub name: String,\n    pub city: String,\n",
    );
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    let draft = root.join("migrations/draft/up.sql");
    let sql = std::fs::read_to_string(&draft).unwrap();
    let write =
        "-- write: an UPDATE that fills `shops.city` on the existing rows, then delete this line";
    assert!(sql.contains(write), "{sql}");
    std::fs::write(
        &draft,
        sql.replace(write, "UPDATE shops SET city = name WHERE name = 'Lyon';"),
    )
    .unwrap();
    let (out, code) = balise(&root, &["migrate", "freeze", "--breaking"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with("DB0047: The draft migration fails on rows, at `migrations/draft/up.sql:"),
        "{out}"
    );
    assert!(
        out.contains(
            "`: a not null constraint refuses them (NOT NULL constraint failed: shops.city)\n"
        ),
        "{out}"
    );
    assert!(!root.join("migrations/0002_add_shops_city").exists());

    let sql = std::fs::read_to_string(&draft).unwrap();
    std::fs::write(&draft, sql.replace(" WHERE name = 'Lyon';", ";")).unwrap();
    let (out, code) = balise(&root, &["migrate", "freeze", "--breaking"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains(
            "\nRehearsed on 8 rows made from the last frozen schema: no constraint fails."
        ),
        "{out}"
    );
}

/// `balise rename` renames the field in its model and records the rename in the draft; the
/// uses of the old name left in the code are reported with the new one.
#[test]
fn a_renamed_field_is_recorded_then_reported() {
    let root = new_project("rename", &["--no-example"]);
    with_models(&root, "sqlite", "    pub name: String,\n");
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 0, "{out}");
    // A use of the field, outside the model.
    let models = root.join("src/shops/mod.rs");
    let source = std::fs::read_to_string(&models).unwrap()
        + "\npub fn label(shop: &Shop) -> &str {\n    &shop.name\n}\n";
    std::fs::write(&models, source).unwrap();

    let (out, code) = balise(&root, &["rename", "shops.nom", "title"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with("DB0033: `shops.nom` cannot be renamed: `Shop` has no field `nom`\n  fix: Name one of its fields: `id`, `name`."),
        "{out}"
    );
    let (out, code) = balise(&root, &["rename", "shops.name", "title"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.starts_with("Renamed `Shop.name` to `title` in src/shops/mod.rs:"),
        "{out}"
    );
    assert!(
        out.contains(
            "Recorded in the draft migration: --rename shops.name=title, which keeps the data"
        ),
        "{out}"
    );
    let source = std::fs::read_to_string(&models).unwrap();
    assert!(source.contains("    pub title: String,\n"), "{source}");
    assert!(source.contains("    &shop.name\n"), "{source}");
    let draft = std::fs::read_to_string(root.join("migrations/draft/up.sql")).unwrap();
    assert!(draft.contains("-- rename: shops.name=title\n"), "{draft}");
    assert!(
        draft.contains("ALTER TABLE shops RENAME COLUMN name TO title;"),
        "{draft}"
    );

    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("error CMP0041  `Shop` has no field `name`: it was renamed to `title` in the draft migration\n"),
        "{out}"
    );
    assert!(out.contains("fix: Use `title`, its name now."), "{out}");
}

#[test]
fn tests_and_datasets_have_databases_of_their_own() {
    let root = new_project("tests", &["--db", "sqlite"]);
    // The example's test, on a database of its own.
    let (out, code) = balise(&root, &["test"], false);
    assert_eq!((out.as_str(), code), ("✓ 3 tests pass", 0));

    // `TestApp::head` reaches GET routes and keeps their headers without a body.
    let tests = root.join("src/orders/tests.rs");
    let head_test = std::fs::read_to_string(&tests).unwrap()
        + r#"
#[balise::test]
async fn head_matches_get_headers_without_a_body(app: TestApp) {
    let get = app.get("/orders").send().await;
    get.assert_status(200);
    let head = app.head("/orders").send().await;
    head.assert_status(200);
    assert_eq!(head.header("content-type"), Some("application/json"));
    let expected_len = get.raw_body().len().to_string();
    assert_eq!(head.header("content-length"), Some(expected_len.as_str()));
    assert!(head.raw_body().is_empty());
}
"#;
    std::fs::write(&tests, head_test).unwrap();
    let (out, code) = balise(&root, &["test", "head_matches_get"], false);
    assert_eq!((out.as_str(), code), ("✓ 1 test passes", 0));

    // A failing test says how to draw its fake values again.
    let failing = std::fs::read_to_string(&tests).unwrap()
        + "\n#[balise::test]\nasync fn fails(db: Db) -> Result<()> {\n    let order = Order::fake().create(db).await?;\n    assert_eq!(order.quantity, 1000);\n    Ok(())\n}\n";
    std::fs::write(&tests, failing).unwrap();
    let output = std::process::Command::new("cargo")
        .args(["test", "fails"])
        .current_dir(&root)
        .output()
        .unwrap();
    // Printed with the test's output.
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!output.status.success());
    assert!(
        stdout.contains("cargo test orders::tests::fails` draws them again"),
        "{stdout}"
    );
    let (out, code) = balise(&root, &["test", "a_new_order"], false);
    assert_eq!((out.as_str(), code), ("✓ 1 test passes", 0));
    // A test that fails is named with its panic; a filter no test matches says so.
    let (out, code) = balise(&root, &["test", "fails"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with(
            "✗ 1 of 1 tests fail:\n  orders::tests::fails\n    thread 'orders::tests::fails' "
        ),
        "{out}"
    );
    assert!(out.contains(" panicked at src/orders/tests.rs:"), "{out}");
    assert!(out.contains("draws them again"), "{out}");
    let (out, code) = balise(&root, &["test", "no_such_test"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with("✗ No test matches `no_such_test`: none ran."),
        "{out}"
    );

    // The dev database holds a dataset, and nothing else.
    let (out, code) = balise(&root, &["seed", "dev"], false);
    assert_eq!(
        (out.as_str(), code),
        (
            "The dev database holds the dataset `dev`, and nothing else",
            0
        )
    );
    let (out, code) = balise(&root, &["seed", "demo"], false);
    assert_eq!(code, 1);
    assert!(
        out.starts_with("DEV0013: The app has no dataset `demo`: it has `dev`"),
        "{out}"
    );
}

#[test]
fn a_resource_is_removed_with_its_table() {
    let root = new_project("remove", &["--db", "sqlite"]);
    // Another resource uses the example: removing it first is refused.
    std::fs::create_dir_all(root.join("src/shops")).unwrap();
    std::fs::write(
        root.join("src/shops/mod.rs"),
        "#[allow(unused_imports)]\nuse crate::orders::model::Order;\n",
    )
    .unwrap();
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    std::fs::write(root.join("src/main.rs"), format!("mod shops;\n{main}")).unwrap();
    let (out, code) = balise(&root, &["remove", "resource", "orders"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with("CLI0015: `orders` is used outside its folder, at src/shops/mod.rs:2\n"),
        "{out}"
    );
    let (out, code) = balise(&root, &["remove", "resource", "carts"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with("CLI0014: The project has no resource `carts`: it has `orders`, `shops`"),
        "{out}"
    );
    let (out, code) = balise(&root, &["remove", "resource", "shops"], false);
    assert_eq!(code, 0, "{out}");

    // The example, its table, and its lines in the dataset.
    let (out, code) = balise(&root, &["remove", "resource", "orders"], false);
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        out,
        "Removed the resource `orders`: src/orders/, `mod orders;` in src/main.rs, its 2 blocks in src/seeds/dev.rs\nIts tables leave the draft migration: `orders`\nNext: balise check\nNo resource is left: balise generate resource <name> writes one to fill in"
    );
    assert!(!root.join("src/orders").exists());
    // Only the table of the jobs is left in the draft.
    let draft = std::fs::read_to_string(root.join("migrations/draft/up.sql")).unwrap();
    assert!(
        draft.contains("balise_jobs") && !draft.contains("orders"),
        "{draft}"
    );
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    assert!(!main.contains("orders"), "{main}");
    let dev = std::fs::read_to_string(root.join("src/seeds/dev.rs")).unwrap();
    assert!(!dev.contains("Order"), "{dev}");
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!((out.as_str(), code), ("✓ 0 errors · 0 warnings", 0));
}

/// Turns the `mail` module on by hand, as its recipe in `AGENTS.md` says: the feature, its
/// settings, and its commands allowed.
fn enable_mail(root: &Path) {
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let manifest = manifest.replacen("features = [\"", "features = [\"mail\", \"", 1);
    std::fs::write(root.join("Cargo.toml"), manifest).unwrap();
    let toml = std::fs::read_to_string(root.join("balise.toml")).unwrap();
    std::fs::write(
        root.join("balise.toml"),
        format!("{toml}\n[mail]\n# The sender.\nfrom = \"App <no-reply@example.com>\"\n"),
    )
    .unwrap();
    let settings = std::fs::read_to_string(root.join(".claude/settings.json")).unwrap();
    let settings = settings.replacen(
        "      \"Bash(balise logs:*)\",\n",
        "      \"Bash(balise logs:*)\",\n      \"Bash(balise mails)\",\n      \"Bash(balise mails:*)\",\n",
        1,
    );
    std::fs::write(root.join(".claude/settings.json"), settings).unwrap();
}

#[test]
fn a_module_is_removed_with_its_settings_and_its_table() {
    let root = new_project("remove_mail", &["--db", "sqlite", "--no-example"]);
    enable_mail(&root);
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    let draft = std::fs::read_to_string(root.join("migrations/draft/up.sql")).unwrap();
    assert!(draft.contains("balise_outbox"), "{draft}");
    // Frozen, the table is dropped by the draft, and freezing that is not a breaking change.
    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 0, "{out}");

    let (out, code) = balise(&root, &["remove", "module", "mail"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.starts_with("Removed the module `mail`: \"mail\" from the features of `balise`, `[mail]` in balise.toml, 2 allowed command(s) in .claude/settings.json"),
        "{out}"
    );
    assert!(
        out.contains("Its tables are dropped by the draft migration: `balise_outbox`"),
        "{out}"
    );
    assert!(out.contains("Next: balise check"), "{out}");
    assert!(!out.contains("breaking"), "{out}");
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    assert!(!manifest.contains("\"mail\""), "{manifest}");
    let toml = std::fs::read_to_string(root.join("balise.toml")).unwrap();
    assert!(
        !toml.contains("mail") && !toml.contains("# The sender"),
        "{toml}"
    );
    let settings = std::fs::read_to_string(root.join(".claude/settings.json")).unwrap();
    assert!(!settings.contains("balise mails"), "{settings}");
    let draft = std::fs::read_to_string(root.join("migrations/draft/up.sql")).unwrap();
    assert!(
        draft.contains("DROP TABLE") && draft.contains("balise_outbox"),
        "{draft}"
    );
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!((out.as_str(), code), ("✓ 0 errors · 0 warnings", 0));
    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("DB0008"), "{out}");
    // It is off now.
    let (out, code) = balise(&root, &["remove", "module", "mail"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with(
            "CLI0028: The project does not use the `mail` module: it has `http`, `jobs`\n"
        ),
        "{out}"
    );
}

#[test]
fn a_module_used_by_the_code_or_by_another_is_not_removed() {
    let root = new_project("remove_mail_used", &["--db", "sqlite", "--no-example"]);
    welcome(&root, "\"mail\"");
    let before = snapshot(&root);
    let (out, code) = balise(&root, &["remove", "module", "mail"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with("CLI0029: The `mail` module is used by the code, at src/welcome/mod.rs:"),
        "{out}"
    );
    assert!(out.contains("src/welcome/mod.rs:9"), "{out}");
    assert_eq!(snapshot(&root), before, "nothing was written");
    // The database is not a module, whatever stands on it.
    let (out, code) = balise(&root, &["remove", "module", "orm"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with("CLI0030: `orm` cannot be removed: "),
        "{out}"
    );
    let (out, code) = balise(&root, &["remove", "module", "realtime"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with("CLI0030: `realtime` cannot be removed"),
        "{out}"
    );
    let (out, code) = balise(&root, &["remove", "module", "jobs"], false);
    assert_eq!(code, 0, "{out}");
    let (out, code) = balise(&root, &["remove", "module", "orm"], false);
    assert_eq!(code, 1, "{out}");
    assert!(out.starts_with("CLI0030: `orm` cannot be removed"), "{out}");
    let (out, code) = balise(&root, &["remove", "module", "nothing"], false);
    assert_eq!(code, 2, "{out}");
}

#[test]
fn a_module_leaves_the_guide_it_marked() {
    let root = new_project("remove_jobs_guide", &["--db", "sqlite", "--no-example"]);
    let guide = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();
    assert!(guide.contains("<!-- balise:module jobs -->") && guide.contains("- Spawn or job:"));
    let (out, code) = balise(&root, &["remove", "module", "jobs"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("its 2 blocks in AGENTS.md"), "{out}");
    let guide = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();
    assert!(
        !guide.contains("balise:module jobs") && !guide.contains("Spawn or job"),
        "{guide}"
    );
    assert!(
        guide.contains("balise:module http"),
        "the other modules stay"
    );
    // A guide from before the marks: nothing is cut, the lines are listed.
    let root = new_project("remove_http_unmarked", &["--db", "sqlite", "--no-example"]);
    let guide = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();
    let unmarked: String = guide
        .lines()
        .filter(|l| !l.starts_with("<!--"))
        .map(|l| format!("{l}\n"))
        .collect();
    std::fs::write(root.join("AGENTS.md"), &unmarked).unwrap();
    let (out, code) = balise(&root, &["remove", "module", "http"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("AGENTS.md still names the module, edit these lines by hand:\n  AGENTS.md:"),
        "{out}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("AGENTS.md")).unwrap(),
        unmarked
    );
}

#[test]
fn check_reports_the_settings_of_a_module_that_is_off() {
    let root = new_project("remove_mail_left", &["--db", "sqlite", "--no-example"]);
    enable_mail(&root);
    // Only the feature goes, by hand: its table stays.
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    std::fs::write(root.join("Cargo.toml"), manifest.replace("\"mail\", ", "")).unwrap();
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("CFG0001") && out.contains("balise.toml:"),
        "{out}"
    );
    assert!(out.contains("balise remove module mail"), "{out}");
    assert!(out.contains("balise add module mail"), "{out}");
}

#[test]
fn adding_then_removing_mail_leaves_the_project_as_it_was() {
    let root = new_project(
        "add_remove_mail",
        &["--db", "sqlite", "--no-example", "--no-mail"],
    );
    let before = snapshot(&root);

    // Without --from, non-interactively: writes commented placeholder and a note.
    let (out, code) = balise(&root, &["add", "module", "mail"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Added the module `mail`:"), "{out}");
    assert!(out.contains("balise_outbox"), "{out}");
    assert!(out.contains("mail.from"), "{out}");

    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    assert!(manifest.contains("\"mail\""), "{manifest}");
    let toml = std::fs::read_to_string(root.join("balise.toml")).unwrap();
    assert!(
        toml.contains("[mail]")
            && toml.contains("# from = \"app_add_remove_mail <no-reply@example.com>\""),
        "{toml}"
    );
    let settings = std::fs::read_to_string(root.join(".claude/settings.json")).unwrap();
    assert!(
        settings.contains("\"Bash(balise mails)\"")
            && settings.contains("\"Bash(balise mails:*)\""),
        "{settings}"
    );
    let guide = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();
    assert!(guide.contains("<!-- balise:module mail -->"), "{guide}");
    let draft = std::fs::read_to_string(root.join("migrations/draft/up.sql")).unwrap();
    assert!(draft.contains("CREATE TABLE balise_outbox ("), "{draft}");
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!((out.as_str(), code), ("✓ 0 errors · 0 warnings", 0));

    // Removing mail restores every file byte-for-byte once cargo refreshes Cargo.lock.
    let (out, code) = balise(&root, &["remove", "module", "mail"], false);
    assert_eq!(code, 0, "{out}");
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!((out.as_str(), code), ("✓ 0 errors · 0 warnings", 0));
    assert_eq!(snapshot(&root), before);

    // With --from: writes the sender uncommented, no note, and still round-trips cleanly.
    let (out, code) = balise(
        &root,
        &[
            "add",
            "module",
            "mail",
            "--from",
            "Shop <no-reply@shop.example>",
        ],
        false,
    );
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("is not set in `balise.toml`"), "{out}");
    let toml = std::fs::read_to_string(root.join("balise.toml")).unwrap();
    assert!(
        toml.contains("from = \"Shop <no-reply@shop.example>\""),
        "{toml}"
    );
    let (out, code) = balise(&root, &["remove", "module", "mail"], false);
    assert_eq!(code, 0, "{out}");
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!((out.as_str(), code), ("✓ 0 errors · 0 warnings", 0));
    assert_eq!(snapshot(&root), before);
}

#[test]
fn adding_then_removing_auth_leaves_the_project_as_it_was() {
    let root = new_project("add_remove_auth", &["--db", "sqlite", "--no-example"]);
    let before = snapshot(&root);

    let (out, code) = balise(&root, &["add", "module", "auth"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Added the module `auth`:"), "{out}");
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    assert!(manifest.contains("\"auth\""), "{manifest}");
    let guide = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();
    assert!(
        guide.contains("<!-- balise:module auth -->") && guide.contains("## Users"),
        "{guide}"
    );
    let draft = std::fs::read_to_string(root.join("migrations/draft/up.sql")).unwrap();
    for table in [
        "balise_sessions",
        "balise_auth_tokens",
        "balise_sign_in_failures",
        "balise_devices",
    ] {
        assert!(
            draft.contains(&format!("CREATE TABLE {table} (")),
            "{table}: {draft}"
        );
    }
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!((out.as_str(), code), ("✓ 0 errors · 0 warnings", 0));

    let (out, code) = balise(&root, &["remove", "module", "auth"], false);
    assert_eq!(code, 0, "{out}");
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!((out.as_str(), code), ("✓ 0 errors · 0 warnings", 0));
    assert_eq!(snapshot(&root), before);
}

#[test]
fn adding_a_module_back_after_frozen_migrations_gives_a_correct_draft() {
    let root = new_project("add_mail_frozen", &["--db", "sqlite", "--no-example"]);
    let (out, code) = balise(&root, &["add", "module", "mail"], false);
    assert_eq!(code, 0, "{out}");
    // Freeze 0001 which includes balise_outbox.
    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 0, "{out}");

    // Case 1: frozen migration still has balise_outbox; remove wrote a draft dropping it.
    let (out, code) = balise(&root, &["remove", "module", "mail"], false);
    assert_eq!(code, 0, "{out}");
    let draft = std::fs::read_to_string(root.join("migrations/draft/up.sql")).unwrap();
    assert!(draft.contains("DROP TABLE balise_outbox"), "{draft}");

    let (out, code) = balise(&root, &["add", "module", "mail"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        !root.join("migrations/draft").exists(),
        "draft dropping balise_outbox should be removed when frozen migration still has it"
    );
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!((out.as_str(), code), ("✓ 0 errors · 0 warnings", 0));

    // Case 2: frozen migration dropped balise_outbox; adding mail back must recreate it in draft.
    let (out, code) = balise(&root, &["remove", "module", "mail"], false);
    assert_eq!(code, 0, "{out}");
    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 0, "{out}");
    assert!(!root.join("migrations/draft").exists());

    let (out, code) = balise(&root, &["add", "module", "mail"], false);
    assert_eq!(code, 0, "{out}");
    let draft = std::fs::read_to_string(root.join("migrations/draft/up.sql")).unwrap();
    assert!(draft.contains("CREATE TABLE balise_outbox ("), "{draft}");
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!((out.as_str(), code), ("✓ 0 errors · 0 warnings", 0));
    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 0, "{out}");
}

#[test]
fn adding_other_modules_and_refusals() {
    let root = new_project("add_modules_other", &["--db", "sqlite", "--no-example"]);
    // Remove and re-add jobs: 2 AGENTS.md blocks, 3 tables, allowed commands.
    let (out, code) = balise(&root, &["remove", "module", "jobs"], false);
    assert_eq!(code, 0, "{out}");
    let (out, code) = balise(&root, &["add", "module", "jobs"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("its 2 blocks in AGENTS.md"), "{out}");
    let draft = std::fs::read_to_string(root.join("migrations/draft/up.sql")).unwrap();
    assert!(
        draft.contains("CREATE TABLE balise_jobs (")
            && draft.contains("CREATE TABLE balise_job_schedules (")
            && draft.contains("CREATE TABLE balise_job_rates ("),
        "{draft}"
    );
    let settings = std::fs::read_to_string(root.join(".claude/settings.json")).unwrap();
    assert!(settings.contains("\"Bash(balise jobs)\""), "{settings}");
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!((out.as_str(), code), ("✓ 0 errors · 0 warnings", 0));

    // Remove and re-add http.
    let (out, code) = balise(&root, &["remove", "module", "http"], false);
    assert_eq!(code, 0, "{out}");
    let (out, code) = balise(&root, &["add", "module", "http"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("its block in AGENTS.md"), "{out}");
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!((out.as_str(), code), ("✓ 0 errors · 0 warnings", 0));

    // Refusals: nothing is written on any failure.
    let before = snapshot(&root);
    let (out, code) = balise(&root, &["add", "module", "http"], false);
    assert_eq!(code, 1, "{out}");
    assert!(out.starts_with("CLI0033:"), "{out}");

    // Base features already enabled on a SQLite project answer CLI0033, not CLI0034.
    for already in ["orm", "sqlite"] {
        let (out, code) = balise(&root, &["add", "module", already], false);
        assert_eq!(code, 1, "{already}: {out}");
        assert!(out.starts_with("CLI0033:"), "{already}: {out}");
        assert!(out.contains("Nothing to add."), "{already}: {out}");
    }
    // Another database engine on a SQLite project answers CLI0034 with matching fix.
    let (out, code) = balise(&root, &["add", "module", "postgres"], false);
    assert_eq!(code, 1, "{out}");
    assert!(out.starts_with("CLI0034:"), "{out}");
    assert!(
        out.contains("another engine") && out.contains("`--db postgres`"),
        "{out}"
    );

    let (out, code) = balise(&root, &["add", "module", "realtime"], false);
    assert_eq!(code, 1, "{out}");
    assert!(out.starts_with("CLI0034:"), "{out}");
    assert!(
        out.contains("Nothing to add: realtime channels are already part of Balise."),
        "{out}"
    );

    let (out, code) = balise(&root, &["add", "module", "nothing"], false);
    assert_eq!(code, 2, "{out}");
    assert!(out.starts_with("CLI0004:"), "{out}");

    let (out, code) = balise(
        &root,
        &["add", "module", "http", "--from", "a@b.example"],
        false,
    );
    assert_eq!(code, 2, "{out}");
    assert!(out.starts_with("CLI0002:"), "{out}");

    let (out, code) = balise(&root, &["add", "module", "mail", "--dev"], false);
    assert_eq!(code, 2, "{out}");
    assert!(out.starts_with("CLI0002:"), "{out}");
    assert_eq!(snapshot(&root), before, "nothing was written on refusals");

    // Refusal on invalid --from, and on existing [mail] or dotted mail.* with --from.
    let root_no_mail = new_project(
        "add_mail_refusals",
        &["--db", "sqlite", "--no-example", "--no-mail"],
    );
    let before = snapshot(&root_no_mail);
    let (out, code) = balise(
        &root_no_mail,
        &["add", "module", "mail", "--from", "not-an-email"],
        false,
    );
    assert_eq!(code, 2, "{out}");
    assert!(out.starts_with("CLI0004:"), "{out}");
    assert_eq!(snapshot(&root_no_mail), before);

    // Existing [mail] table + --from: refuses with CLI0036 naming the line, writes nothing.
    let toml_path = root_no_mail.join("balise.toml");
    let orig_toml = std::fs::read_to_string(&toml_path).unwrap();
    std::fs::write(&toml_path, format!("{orig_toml}\n[mail]\n# from = \"x\"\n")).unwrap();
    let before_table = snapshot(&root_no_mail);
    let (out, code) = balise(
        &root_no_mail,
        &["add", "module", "mail", "--from", "Shop <a@b.example>"],
        false,
    );
    assert_eq!(code, 1, "{out}");
    assert!(out.starts_with("CLI0036: `balise.toml:"), "{out}");
    assert_eq!(snapshot(&root_no_mail), before_table);

    // Existing dotted mail.* key at top level + --from: refuses with CLI0036 naming the line, writes nothing.
    std::fs::write(&toml_path, format!("mail.poll = \"2s\"\n{orig_toml}")).unwrap();
    let before_dotted = snapshot(&root_no_mail);
    let (out, code) = balise(
        &root_no_mail,
        &["add", "module", "mail", "--from", "Shop <a@b.example>"],
        false,
    );
    assert_eq!(code, 1, "{out}");
    assert!(out.starts_with("CLI0036: `balise.toml:"), "{out}");
    assert_eq!(snapshot(&root_no_mail), before_dotted);

    // Existing [mail] without `from` (and without --from): succeeds, does not duplicate `[mail]`,
    // and still prints the note that `mail.from` is required in production.
    std::fs::write(&toml_path, format!("{orig_toml}\n[mail]\n# from = \"x\"\n")).unwrap();
    let (out, code) = balise(&root_no_mail, &["add", "module", "mail"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("`mail.from` is not set in `balise.toml`"),
        "{out}"
    );
    let toml = std::fs::read_to_string(&toml_path).unwrap();
    assert_eq!(toml.matches("[mail]").count(), 1, "{toml}");
    let (out, code) = balise(&root_no_mail, &["remove", "module", "mail"], false);
    assert_eq!(code, 0, "{out}");

    // Existing dotted `mail.poll` without `from` (and without --from): also prints the note.
    std::fs::write(&toml_path, format!("mail.poll = \"2s\"\n{orig_toml}")).unwrap();
    let (out, code) = balise(&root_no_mail, &["add", "module", "mail"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("`mail.from` is not set in `balise.toml`"),
        "{out}"
    );
    let (out, code) = balise(&root_no_mail, &["remove", "module", "mail"], false);
    assert_eq!(code, 0, "{out}");

    // Existing `[mail]` with `from` set (and without --from): does NOT print the note.
    std::fs::write(
        &toml_path,
        format!("{orig_toml}\n[mail]\nfrom = \"Shop <a@b.example>\"\n"),
    )
    .unwrap();
    let (out, code) = balise(&root_no_mail, &["add", "module", "mail"], false);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("`mail.from` is not set"), "{out}");
    let (out, code) = balise(&root_no_mail, &["remove", "module", "mail"], false);
    assert_eq!(code, 0, "{out}");

    // Missing `.claude/settings.json` or no `"allow"` array reports the entries to add by hand.
    let settings_path = root_no_mail.join(".claude/settings.json");
    std::fs::write(&settings_path, "{\n  \"deny\": []\n}\n").unwrap();
    let (out, code) = balise(&root_no_mail, &["add", "module", "mail"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains(".claude/settings.json")
            && out.contains("Bash(balise mails)")
            && out.contains("Bash(balise mails:*)"),
        "{out}"
    );
    let (out, code) = balise(&root_no_mail, &["remove", "module", "mail"], false);
    assert_eq!(code, 0, "{out}");
    std::fs::remove_file(&settings_path).unwrap();
    let (out, code) = balise(&root_no_mail, &["add", "module", "mail"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains(".claude/settings.json")
            && out.contains("Bash(balise mails)")
            && out.contains("Bash(balise mails:*)"),
        "{out}"
    );

    // orm, jobs and auth cannot be added to a --no-orm project, with matching fixes.
    let no_orm = new_project("add_no_orm", &["--no-orm", "--no-example"]);
    let before_no_orm = snapshot(&no_orm);
    let (out, code) = balise(&no_orm, &["add", "module", "orm"], false);
    assert_eq!(code, 1, "{out}");
    assert!(out.starts_with("CLI0034:"), "{out}");
    assert!(
        out.contains("no database")
            && out.contains("Create a new project with a database using `balise new`."),
        "{out}"
    );
    for module in ["jobs", "auth"] {
        let (out, code) = balise(&no_orm, &["add", "module", module], false);
        assert_eq!(code, 1, "{module}: {out}");
        assert!(out.starts_with("CLI0034:"), "{module}: {out}");
        assert!(
            out.contains("Create a new project with a database using `balise new`."),
            "{module}: {out}"
        );
    }
    assert_eq!(snapshot(&no_orm), before_no_orm);
}

#[test]
fn agents_md_replaces_the_manual_mail_recipe_with_add_module() {
    for flags in [
        &["--db", "sqlite", "--no-example"][..],
        &["--db", "sqlite", "--no-example", "--no-mail"][..],
    ] {
        let name = if flags.contains(&"--no-mail") {
            "agents_recipe_no_mail"
        } else {
            "agents_recipe_mail"
        };
        let root = new_project(name, flags);
        let guide = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();
        assert!(guide.contains("`balise add module mail`"), "{guide}");
        assert!(
            !guide.contains("allow the command `balise mails`"),
            "{guide}"
        );
    }
}

/// The files of a project, but what builds and tools write: to compare before and after.
fn snapshot(root: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, files: &mut Vec<(String, Vec<u8>)>) {
        for entry in std::fs::read_dir(dir).unwrap().filter_map(Result::ok) {
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if [
                "target",
                ".balise",
                ".git",
                "frontend/src/balise",
                "frontend/node_modules",
                "storage",
            ]
            .contains(&relative.as_str())
            {
                continue;
            }
            if path.is_dir() {
                walk(root, &path, files);
            } else {
                files.push((relative, std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut files = Vec::new();
    walk(root, root, &mut files);
    files.sort();
    files
}

/// Whether the project is formatted as `cargo fmt` writes it.
fn formatted(root: &Path) {
    let output = std::process::Command::new("cargo")
        .args(["fmt", "--check"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

/// A new project with a front end starts with its client, so that an agent reads the API a
/// page imports before anything runs: `balise check` generates the same.
/// `UPDATE_TEMPLATE_CLIENT=1` writes what it generates into the template instead.
#[test]
fn a_new_project_starts_with_the_client_of_its_api() {
    let template = Path::new(env!("CARGO_MANIFEST_DIR")).join("template/client");
    let update = std::env::var_os("UPDATE_TEMPLATE_CLIENT").is_some();
    let variants: [(&str, &[&str]); 6] = [
        ("bare", &["--no-example"]),
        ("example", &[]),
        ("email", &["--auth", "email", "--no-example"]),
        ("email-example", &["--auth", "email"]),
        ("username", &["--auth", "username", "--no-example"]),
        ("username-example", &["--auth", "username"]),
    ];
    let mut differ = Vec::new();
    for (variant, options) in variants {
        let mut options = options.to_vec();
        options.extend(["--front", "react", "--db", "sqlite"]);
        let root = new_project(&format!("client_{}", variant.replace('-', "_")), &options);
        let dir = root.join("frontend/src/balise");
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).ok();
        let names = [
            "client.ts",
            "types.ts",
            "shapes.ts",
            "rules.ts",
            "routes.ts",
            "index.ts",
            "react.ts",
        ];
        let before: Vec<Option<String>> = names.iter().map(|name| read(name)).collect();
        let (out, code) = balise(&root, &["check"], false);
        assert_eq!(code, 0, "{variant}: {out}");
        for (name, before) in names.iter().zip(before) {
            let after = read(name);
            if after == before {
                continue;
            }
            differ.push(format!("{variant}/{name}"));
            if update && !matches!(*name, "client.ts" | "react.ts") {
                let folder = template.join(variant);
                std::fs::create_dir_all(&folder).unwrap();
                std::fs::write(folder.join(name), after.unwrap_or_default()).unwrap();
            }
        }
    }
    assert!(
        update || differ.is_empty(),
        "the client of the template differs from the generated one ({}): run `UPDATE_TEMPLATE_CLIENT=1 cargo test -p balise-cli --test project a_new_project_starts_with_the_client`",
        differ.join(", ")
    );
}

/// A generated resource compiles, is formatted, passes its tests, and goes with `remove`,
/// which leaves every file as it was.
#[test]
fn a_generated_resource_works_and_leaves_with_its_removal() {
    let root = new_project("generate", &["--db", "sqlite", "--front", "react"]);
    let before = snapshot(&root);

    let (out, code) = balise(&root, &["generate", "resource", "order_lines"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.starts_with("Generated the resource `order_lines`, its model `OrderLine`:\n  src/order_lines/mod.rs, src/order_lines/api.rs, src/order_lines/model.rs, src/order_lines/tests.rs, frontend/src/pages/order_lines/OrderLineList.tsx"),
        "{out}"
    );
    assert!(
        out.contains("  its lines in src/main.rs, src/seeds/dev.rs, frontend/src/App.tsx, frontend/src/pages/Home.tsx\nNext: balise migrate, which writes its table into the draft migration"),
        "{out}"
    );
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    assert!(
        main.starts_with("mod order_lines;\nmod orders;\n"),
        "{main}"
    );
    let app = std::fs::read_to_string(root.join("frontend/src/App.tsx")).unwrap();
    assert!(
        app.contains("        {/* balise:order_lines */}\n        <Route path=\"/order_lines\" element={<OrderLineList />} />\n"),
        "{app}"
    );

    // What it would write is taken, or cannot be named.
    let (out, code) = balise(&root, &["generate", "resource", "order_lines"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with("CLI0017: `order_lines` is taken: `src/order_lines/` is there"),
        "{out}"
    );
    let (out, code) = balise(&root, &["generate", "resource", "order_views"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with(
            "CLI0017: `order_views` is taken: `OrderView` is declared at src/orders/api.rs:"
        ),
        "{out}"
    );
    let (out, code) = balise(&root, &["generate", "resource", "people"], false);
    assert_eq!(code, 2, "{out}");
    assert!(
        out.contains(
            "give its model: `balise generate resource people --model …` (`--model Person` for `people`)."
        ),
        "{out}"
    );
    let (out, code) = balise(&root, &["generate", "model", "shop"], false);
    assert_eq!(code, 2, "{out}");
    assert!(out.starts_with("CLI0004: "), "{out}");

    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 0, "{out}");
    // TypeScript runs with the front end's packages, installed only where the suite has them.
    let last = out.lines().last().unwrap_or_default();
    assert!(
        last == "✓ 0 errors · 0 warnings"
            || (last == "✓ 0 errors · 1 warning · front end not checked"
                && out.contains("DEV0034")),
        "{out}"
    );
    formatted(&root);
    // No front-end test: the front end is not run, without its packages too.
    let (out, code) = balise(&root, &["test"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(" pass") && out.starts_with("✓ "), "{out}");

    // A mark alone stops the removal before anything goes.
    let dev = root.join("src/seeds/dev.rs");
    let seeds = std::fs::read_to_string(&dev).unwrap();
    std::fs::write(&dev, seeds.replacen("    // /balise:order_lines\n", "", 1)).unwrap();
    let (out, code) = balise(&root, &["remove", "resource", "order_lines"], false);
    assert_eq!(code, 1, "{out}");
    assert!(out.starts_with("CLI0020: `src/seeds/dev.rs:"), "{out}");
    assert!(
        out.contains(" opens `balise:order_lines` without its closing mark"),
        "{out}"
    );
    assert!(root.join("src/order_lines").exists());
    std::fs::write(&dev, seeds).unwrap();

    let (out, code) = balise(&root, &["remove", "resource", "order_lines"], false);
    assert_eq!(code, 0, "{out}");
    let after = snapshot(&root);
    let names =
        |files: &[(String, Vec<u8>)]| files.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    assert_eq!(names(&after), names(&before));
    for ((name, was), (_, is)) in before.iter().zip(&after) {
        assert!(
            was == is,
            "{name} changed:\n{}",
            String::from_utf8_lossy(is)
        );
    }
}

/// A test sends a form with files, as the route reads them: its fields, its files, and
/// those its limits refuse.
#[test]
fn a_test_sends_files() {
    let root = new_project("files", &["--no-orm"]);
    std::fs::create_dir_all(root.join("src/logos")).unwrap();
    std::fs::write(
        root.join("src/logos/mod.rs"),
        include_str!("fixtures/logos_mod.rs"),
    )
    .unwrap();
    std::fs::write(
        root.join("src/logos/tests.rs"),
        include_str!("fixtures/logos_tests.rs"),
    )
    .unwrap();
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    std::fs::write(root.join("src/main.rs"), format!("mod logos;\n{main}")).unwrap();
    let (out, code) = balise(&root, &["test"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(" pass") && out.starts_with("✓ "), "{out}");
}

/// A test subscribes to a channel as a page does: what a route publishes once it
/// succeeds, what a task publishes, and a subscription its handler refuses.
#[test]
fn a_test_subscribes_to_a_channel() {
    let root = new_project("live", &["--no-orm"]);
    std::fs::create_dir_all(root.join("src/live")).unwrap();
    std::fs::write(
        root.join("src/live/mod.rs"),
        include_str!("fixtures/live_mod.rs"),
    )
    .unwrap();
    std::fs::write(
        root.join("src/live/tests.rs"),
        include_str!("fixtures/live_tests.rs"),
    )
    .unwrap();
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    std::fs::write(root.join("src/main.rs"), format!("mod live;\n{main}")).unwrap();
    // Its source sends a mail, without a database.
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let manifest = manifest.replacen("features = [\"", "features = [\"mail\", \"", 1);
    std::fs::write(root.join("Cargo.toml"), manifest).unwrap();
    let (out, code) = balise(&root, &["test"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(" pass") && out.starts_with("✓ "), "{out}");
    let (out, code) = balise(&root, &["routes"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("CHANNEL  /api/rooms/{room}/notes  live::room_notes"),
        "{out}"
    );
}

/// With the `auth` module, the migrations create the table of sessions, and a test keeps
/// the cookies of its responses, as a browser does.
#[test]
fn a_test_keeps_its_session() {
    let root = new_project("sessions", &["--no-example", "--db", "sqlite"]);
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    assert!(manifest.contains("features = [\""), "{manifest}");
    let manifest = manifest.replace("features = [\"", "features = [\"auth\", \"");
    std::fs::write(root.join("Cargo.toml"), manifest).unwrap();
    std::fs::create_dir_all(root.join("src/accounts")).unwrap();
    std::fs::write(
        root.join("src/accounts/mod.rs"),
        include_str!("fixtures/accounts_mod.rs"),
    )
    .unwrap();
    std::fs::write(
        root.join("src/accounts/tests.rs"),
        include_str!("fixtures/accounts_tests.rs"),
    )
    .unwrap();
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    std::fs::write(root.join("src/main.rs"), format!("mod accounts;\n{main}")).unwrap();
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    let migrations = std::fs::read_dir(root.join("migrations")).unwrap();
    let sql: String = migrations
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| std::fs::read_to_string(entry.path().join("up.sql")).ok())
        .collect();
    assert!(sql.contains("CREATE TABLE balise_sessions"), "{sql}");
    let (out, code) = balise(&root, &["test"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(" pass") && out.starts_with("✓ "), "{out}");
}

/// Whether the project at `root` builds `package`, with the features it enables.
/// What `balise check` misses, since it checks the dev build: the build of the editor and of
/// production, without `dev`, warns of nothing either.
#[test]
fn a_new_project_builds_without_warnings_outside_dev() {
    let root = new_project("outside_dev", &["--auth", "email"]);
    let output = std::process::Command::new("cargo")
        .args(["check", "--message-format", "short"])
        .current_dir(&root)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(!stderr.contains("warning"), "{stderr}");
}

fn builds(root: &Path, package: &str) -> bool {
    let output = std::process::Command::new("cargo")
        .args(["tree", "-e", "normal", "--prefix", "none", "--quiet"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|line| line.split(' ').next() == Some(package))
}

/// Adds the module `welcome`, a route that sends a mail, and its test, with `features` on
/// `balise`.
fn welcome(root: &Path, features: &str) {
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let manifest = match manifest.contains("features = [\"") {
        true => manifest.replace("features = [\"", &format!("features = [{features}, \"")),
        false => manifest.replace(
            "balise = { path",
            &format!("balise = {{ features = [{features}], path"),
        ),
    };
    std::fs::write(root.join("Cargo.toml"), manifest).unwrap();
    std::fs::create_dir_all(root.join("src/welcome")).unwrap();
    std::fs::write(
        root.join("src/welcome/mod.rs"),
        include_str!("fixtures/welcome_mod.rs"),
    )
    .unwrap();
    std::fs::write(
        root.join("src/welcome/tests.rs"),
        include_str!("fixtures/welcome_tests.rs"),
    )
    .unwrap();
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    std::fs::write(root.join("src/main.rs"), format!("mod welcome;\n{main}")).unwrap();
}

/// Without the `mail` module, nothing of it is built; with it, a test reads the mails its
/// requests sent, from the outbox the migrations create.
#[test]
fn a_test_reads_the_mails_of_the_outbox() {
    let root = new_project("mails", &["--no-example", "--db", "sqlite"]);
    assert!(!builds(&root, "balise-mail") && !builds(&root, "lettre"));
    welcome(&root, "\"mail\"");
    assert!(builds(&root, "balise-mail") && builds(&root, "lettre"));
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    let migrations = std::fs::read_dir(root.join("migrations")).unwrap();
    let sql: String = migrations
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| std::fs::read_to_string(entry.path().join("up.sql")).ok())
        .collect();
    assert!(sql.contains("CREATE TABLE balise_outbox"), "{sql}");
    let (out, code) = balise(&root, &["test"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(" pass") && out.starts_with("✓ "), "{out}");
}

/// Without a database, a test reads the mails sent from memory.
#[test]
fn a_test_reads_the_mails_sent_without_a_database() {
    let root = new_project("mails_memory", &["--no-orm"]);
    welcome(&root, "\"mail\"");
    let (out, code) = balise(&root, &["test"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(" pass") && out.starts_with("✓ "), "{out}");
}

/// A route that calls another service, and its tests, which fake it: nothing reaches the
/// network, and the generated project has the `http` feature without asking.
#[test]
fn a_test_fakes_the_service_a_route_calls() {
    let root = new_project("http", &["--no-example", "--minimal"]);
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    assert!(manifest.contains("\"http\""), "{manifest}");
    std::fs::create_dir_all(root.join("src/rates")).unwrap();
    std::fs::write(
        root.join("src/rates/mod.rs"),
        include_str!("fixtures/rates_mod.rs"),
    )
    .unwrap();
    std::fs::write(
        root.join("src/rates/tests.rs"),
        include_str!("fixtures/rates_tests.rs"),
    )
    .unwrap();
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    std::fs::write(root.join("src/main.rs"), format!("mod rates;\n{main}")).unwrap();
    let (out, code) = balise(&root, &["test"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(" pass") && out.starts_with("✓ "), "{out}");
}

/// A guard that checks the bearer token of a request, and a test that sends it.
#[test]
fn a_guard_checks_the_token_of_a_cron() {
    let root = new_project("cron", &["--no-example", "--minimal", "--no-orm"]);
    std::fs::create_dir_all(root.join("src/cron")).unwrap();
    std::fs::write(
        root.join("src/cron/mod.rs"),
        include_str!("fixtures/cron_mod.rs"),
    )
    .unwrap();
    std::fs::write(
        root.join("src/cron/tests.rs"),
        include_str!("fixtures/cron_tests.rs"),
    )
    .unwrap();
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    std::fs::write(root.join("src/main.rs"), format!("mod cron;\n{main}")).unwrap();
    let (out, code) = balise(&root, &["test"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(" pass") && out.starts_with("✓ "), "{out}");
    // The app's own setting is listed by `config check`, with where it is declared; its
    // secret is given by the deploy: listed, not an error.
    let (out, code) = balise(&root, &["config", "check", "--env", "prod"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("cron.token") && out.contains("declared at src/cron/mod.rs:"),
        "{out}"
    );
    assert!(
        out.contains("Secrets not set here") && out.contains("BALISE_CRON_TOKEN"),
        "{out}"
    );
    // `describe` / `introspect --json` lists required production secrets (and not `Option<Secret>`),
    // even when the variable is set in the caller's environment.
    let (out, code) = balise(&root, &["introspect", "--json"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(r#""secrets":["BALISE_CRON_TOKEN"]"#), "{out}");
    // `variables` lists every variable of the app's own settings, for the dev container.
    assert!(
        out.contains(r#""variables":["BALISE_CRON_BACKUP_TOKEN","BALISE_CRON_BACKUP_TOKEN_FILE","BALISE_CRON_TOKEN","BALISE_CRON_TOKEN_FILE"]"#),
        "{out}"
    );
    let target = PathBuf::from(std::env::var_os("CARGO_TARGET_DIR").unwrap());
    let described = std::process::Command::new(target.join("debug/app_cron"))
        .arg("describe")
        .current_dir(&root)
        .env("BALISE_CRON_TOKEN", "from-env")
        .output()
        .unwrap();
    assert!(described.status.success(), "{described:?}");
    let stdout = String::from_utf8_lossy(&described.stdout);
    assert!(
        stdout.contains(r#""secrets":["BALISE_CRON_TOKEN"]"#),
        "{stdout}"
    );
    assert!(
        !stdout.contains(r#""secrets":["BALISE_CRON_TOKEN","BALISE_CRON_BACKUP_TOKEN"#),
        "{stdout}"
    );
    // A secret is never written in `balise.toml`, and a typo is suggested.
    let toml = std::fs::read_to_string(root.join("balise.toml")).unwrap();
    std::fs::write(
        root.join("balise.toml"),
        format!("{toml}\n[cron]\ntoken = \"x\"\ntokn = \"y\"\n"),
    )
    .unwrap();
    let (out, code) = balise(&root, &["config", "check", "--env", "prod"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("CFG0005") && out.contains("CFG0001") && out.contains("cron.token"),
        "{out}"
    );
    assert!(!out.contains("\"x\""), "{out}");
}

/// A photo downloaded with `Http` and kept as a `StoredFile`, in a request and in a task: a
/// test serves the bytes, and what a request spawned is done when it returns.
#[test]
fn a_test_serves_the_photos_a_task_downloads() {
    let root = new_project("photos", &["--no-example", "--minimal", "--no-orm"]);
    std::fs::create_dir_all(root.join("src/photos")).unwrap();
    std::fs::write(
        root.join("src/photos/mod.rs"),
        include_str!("fixtures/photos_mod.rs"),
    )
    .unwrap();
    std::fs::write(
        root.join("src/photos/tests.rs"),
        include_str!("fixtures/photos_tests.rs"),
    )
    .unwrap();
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    std::fs::write(root.join("src/main.rs"), format!("mod photos;\n{main}")).unwrap();
    let (out, code) = balise(&root, &["test"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(" pass") && out.starts_with("✓ "), "{out}");
    // Clippy accepts the call a test makes with `&app.http()`.
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 0, "{out}");
}

/// A task spawned by a request that writes starts once the request has committed, and only
/// if it succeeded.
#[test]
fn a_task_starts_once_its_request_has_committed() {
    let root = new_project("jobs", &["--db", "sqlite"]);
    std::fs::create_dir_all(root.join("src/jobs")).unwrap();
    std::fs::write(
        root.join("src/jobs/mod.rs"),
        include_str!("fixtures/jobs_mod.rs"),
    )
    .unwrap();
    std::fs::write(
        root.join("src/jobs/tests.rs"),
        include_str!("fixtures/jobs_tests.rs"),
    )
    .unwrap();
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    std::fs::write(root.join("src/main.rs"), format!("mod jobs;\n{main}")).unwrap();
    let (out, code) = balise(&root, &["test"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(" pass") && out.starts_with("✓ "), "{out}");
}

/// Bodies the rules of `Check` judge, written as the API reads them.
const CASES: &[&str] = &[
    r#"{ "quantity": 3, "name": "ab", "address": { "city": "Lyon" } }"#,
    r#"{ "quantity": 0, "name": "ab", "address": { "city": "Lyon" } }"#,
    r#"{ "quantity": 101, "name": "ab", "address": { "city": "Lyon" } }"#,
    r#"{ "quantity": 1, "name": "é", "address": { "city": "Lyon" } }"#,
    r#"{ "quantity": 1, "name": "ééééé", "address": { "city": "Lyon" } }"#,
    r#"{ "quantity": 1, "name": "😀😀😀😀😀😀", "address": { "city": "Lyon" } }"#,
    r#"{ "quantity": 1, "name": "ab", "email": "a@b", "address": { "city": "Lyon" } }"#,
    r#"{ "quantity": 1, "name": "ab", "email": "a b@c.fr", "address": { "city": "Lyon" } }"#,
    r#"{ "quantity": 1, "name": "ab", "email": "ann@example.com", "address": { "city": "Lyon" } }"#,
    r#"{ "quantity": 1, "name": "ab", "website": "ftp://x.fr", "address": { "city": "Lyon" } }"#,
    r#"{ "quantity": 1, "name": "ab", "website": "http://", "address": { "city": "Lyon" } }"#,
    r#"{ "quantity": 1, "name": "ab", "website": "https://x.fr/a?b", "address": { "city": "Lyon" } }"#,
    r#"{ "quantity": 1, "name": "ab", "size": "medium", "address": { "city": "Lyon" } }"#,
    r#"{ "quantity": 1, "name": "ab", "work": "ann@GMAIL.com", "address": { "city": "Lyon" } }"#,
    r#"{ "quantity": 1, "name": "ab", "work": "ann@acme.fr", "address": { "city": "Lyon" } }"#,
    r#"{ "quantity": 1, "name": "ab", "note": null, "address": { "city": "Lyon" } }"#,
    r#"{ "quantity": 1, "name": "ab", "note": "abcd", "address": { "city": "Lyon" } }"#,
    r#"{ "quantity": 1, "address": { "city": "Lyon" } }"#,
    r#"{ "quantity": 1, "name": "ab" }"#,
    r#"{ "quantity": 1, "name": "ab", "address": { "zip": "12345" } }"#,
    r#"{ "quantity": 1, "name": "ab", "count": -6, "address": { "city": "Lyon" } }"#,
    r#"{ "name": "", "count": -5, "address": { "city": "" } }"#,
];

/// The rules of an input give the same codes, rules, params and messages in the generated
/// client, before sending, and in the API: each case is judged by both. Needs Node, as the
/// client's tests.
#[test]
fn the_rules_are_the_same_in_the_client_and_the_api() {
    if std::process::Command::new("node")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("node is not installed: the client's rules are not compared with the API's");
        return;
    }
    let root = new_project("parity", &["--no-orm"]);
    std::fs::create_dir_all(root.join("src/checks")).unwrap();
    std::fs::write(
        root.join("src/checks/mod.rs"),
        include_str!("fixtures/checks_mod.rs"),
    )
    .unwrap();
    std::fs::write(root.join("src/checks/tests.rs"), "").unwrap();
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    std::fs::write(root.join("src/main.rs"), format!("mod checks;\n{main}")).unwrap();
    // The client, with the rules of `Check`.
    std::fs::create_dir_all(root.join("frontend")).unwrap();
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 0, "{out}");

    // What the API answers each case, written by the project's tests.
    let mut tests = String::from("use balise::test::*;\n");
    for (i, case) in CASES.iter().enumerate() {
        tests.push_str(&format!(
            "\n#[balise::test]\nasync fn case_{i}(app: TestApp) {{\n    let res = app.post(\"/checks\").body(json!({case})).send().await;\n    println!(\"PARITY {i} {{}}\", res.text());\n}}\n"
        ));
    }
    std::fs::write(root.join("src/checks/tests.rs"), tests).unwrap();
    let output = std::process::Command::new("cargo")
        .args([
            "test",
            "--quiet",
            "--",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .current_dir(&root)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // The same value whatever the order of an object's keys.
    fn sorted(value: Value) -> Value {
        match value {
            Value::Object(mut entries) => {
                entries = entries.into_iter().map(|(k, v)| (k, sorted(v))).collect();
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                Value::Object(entries)
            }
            Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
            other => other,
        }
    }
    type Judged = (String, String, String, String, String);
    let fields = |text: &str| -> Vec<Judged> {
        let Ok(value) = json::parse(text.as_bytes()) else {
            return Vec::new();
        };
        let field = |v: &Value, key: &str| match v {
            Value::Object(f) => f.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()),
            _ => None,
        };
        let Some(Value::Object(by_field)) =
            field(&value, "error").and_then(|e| field(&e, "fields"))
        else {
            return Vec::new();
        };
        let mut found: Vec<Judged> = by_field
            .iter()
            .map(|(path, error)| {
                let text = |key| match field(error, key) {
                    Some(Value::Text(s)) => s,
                    _ => String::new(),
                };
                let mut params = String::new();
                let value = field(error, "params")
                    .map(sorted)
                    .expect("a field says its params");
                json::write_value(&mut params, &value);
                (
                    path.clone(),
                    text("code"),
                    text("rule"),
                    params,
                    text("message"),
                )
            })
            .collect();
        found.sort();
        found
    };
    let api: Vec<Vec<Judged>> = (0..CASES.len())
        .map(|i| {
            let prefix = format!("PARITY {i} ");
            let line = stdout
                .lines()
                .find(|l| l.starts_with(&prefix))
                .unwrap_or_else(|| panic!("case {i}: {stdout}"));
            fields(&line[prefix.len()..])
        })
        .collect();

    // What the client's `validate` says of the same cases.
    let script = "import { validate } from \"./frontend/src/balise/index.ts\";\nconst cases = JSON.parse(process.argv[2]);\nconsole.log(JSON.stringify(cases.map((c) => ({ error: { fields: validate(\"Check\", c) } }))));\n";
    std::fs::write(root.join("parity.mjs"), script).unwrap();
    let cases = format!("[{}]", CASES.join(","));
    let output = std::process::Command::new("node")
        .args(["parity.mjs", &cases])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let Ok(Value::Array(judged)) = json::parse(&output.stdout) else {
        panic!("{}", String::from_utf8_lossy(&output.stdout));
    };
    for (i, (api, client)) in api.iter().zip(&judged).enumerate() {
        let mut text = String::new();
        json::write_value(&mut text, client);
        let client = fields(&text);
        assert_eq!(&client, api, "case {i}: {}", CASES[i]);
    }
    // The cases break rules: not every one passes.
    assert!(api.iter().filter(|fields| !fields.is_empty()).count() > 10);
    // Each kind of rule the input declares was judged, by name.
    let rules: std::collections::BTreeSet<&str> = api
        .iter()
        .flatten()
        .map(|(_, _, rule, _, _)| rule.as_str())
        .collect();
    for rule in [
        "required", "min", "max", "length", "email", "url", "one_of", "refuse",
    ] {
        assert!(rules.contains(rule), "no case breaks `{rule}`: {rules:?}");
    }
}

/// The home page's link is optional, signed-in routes go under the guarded layout's anchor
/// whatever component guards it, removal restores `App.tsx`, and missing anchors refuse
/// with `CLI0019` and write nothing.
#[test]
fn a_resource_adapts_to_a_front_end_that_changed() {
    let root = new_project(
        "generate_changed_front",
        &["--db", "sqlite", "--auth", "username", "--front", "react"],
    );
    let home = root.join("frontend/src/pages/Home.tsx");
    std::fs::remove_file(&home).unwrap();
    let (out, code) = balise(&root, &["generate", "resource", "notes", "--owned"], false);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("Home.tsx"), "{out}");
    assert!(!home.exists());
    let app_path = root.join("frontend/src/App.tsx");
    let app = std::fs::read_to_string(&app_path).unwrap();
    assert!(
        app.contains("<Route path=\"/notes\" element={<NoteList />} />")
            && !app.contains("<RequireUser><NoteList />"),
        "{app}"
    );

    // Whatever layout component guards the anchor, generated routes land under it and
    // removal brings `App.tsx` back byte-for-byte (both `--owned` and `--public`).
    let custom = app.replace(
        "<Route element={<RequireUser><Outlet /></RequireUser>}>",
        "<Route element={<PrivateLayout />}>",
    );
    std::fs::write(&app_path, &custom).unwrap();

    let (out, code) = balise(&root, &["generate", "resource", "tasks", "--owned"], false);
    assert_eq!(code, 0, "{out}");
    let app = std::fs::read_to_string(&app_path).unwrap();
    assert!(
        app.contains("<Route path=\"/tasks\" element={<TaskList />} />")
            && !app.contains("<RequireUser><TaskList />"),
        "{app}"
    );
    let (out, code) = balise(&root, &["remove", "resource", "tasks"], false);
    assert_eq!(code, 0, "{out}");
    assert_eq!(std::fs::read_to_string(&app_path).unwrap(), custom);

    let (out, code) = balise(&root, &["generate", "resource", "items", "--public"], false);
    assert_eq!(code, 0, "{out}");
    let app = std::fs::read_to_string(&app_path).unwrap();
    let open_anchor = app.find("{/* balise:generate routes */}").unwrap();
    let guarded_anchor = app.find("{/* balise:generate guarded routes */}").unwrap();
    let list_pos = app
        .find("<Route path=\"/items\" element={<ItemList />} />")
        .unwrap();
    let detail_pos = app
        .find("<Route path=\"/items/:id\" element={<ItemDetail />} />")
        .unwrap();
    let form_pos = app
        .find("<Route path=\"/items/new\" element={<ItemForm />} />")
        .unwrap();
    assert!(
        list_pos < open_anchor
            && detail_pos < open_anchor
            && open_anchor < form_pos
            && form_pos < guarded_anchor
            && !app.contains("<RequireUser><ItemForm />"),
        "{app}"
    );
    let (out, code) = balise(&root, &["remove", "resource", "items"], false);
    assert_eq!(code, 0, "{out}");
    assert_eq!(std::fs::read_to_string(&app_path).unwrap(), custom);

    // Without the guarded anchor, `--owned` and `--public` refuse with `CLI0019` and write nothing.
    let main_before = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    let no_guarded = custom.replace("          {/* balise:generate guarded routes */}\n", "");
    std::fs::write(&app_path, &no_guarded).unwrap();
    for (name, flag) in [("tasks", "--owned"), ("items", "--public")] {
        let (out, code) = balise(&root, &["generate", "resource", name, flag], false);
        assert_eq!(code, 1, "{out}");
        assert!(
            out.contains("CLI0019")
                && out.contains("{/* balise:generate guarded routes */}")
                && out.contains("inside a layout route that guards its children"),
            "{out}"
        );
        assert!(!root.join("src").join(name).exists());
        assert_eq!(std::fs::read_to_string(&app_path).unwrap(), no_guarded);
        assert_eq!(
            std::fs::read_to_string(root.join("src/main.rs")).unwrap(),
            main_before
        );
    }

    // Without the open anchor (alone or alongside the guarded one), `--public` writes nothing.
    let no_open = custom.replace("        {/* balise:generate routes */}\n", "");
    std::fs::write(&app_path, &no_open).unwrap();
    let (out, code) = balise(&root, &["generate", "resource", "items", "--public"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("CLI0019") && out.contains("{/* balise:generate routes */}"),
        "{out}"
    );
    assert!(!root.join("src/items").exists());
    assert_eq!(std::fs::read_to_string(&app_path).unwrap(), no_open);

    let no_routes = no_guarded.replace("        {/* balise:generate routes */}\n", "");
    std::fs::write(&app_path, &no_routes).unwrap();
    let (out, code) = balise(&root, &["generate", "resource", "items", "--public"], false);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("CLI0019"), "{out}");
    assert!(!root.join("src/items").exists());
    assert_eq!(std::fs::read_to_string(&app_path).unwrap(), no_routes);

    // A project that added `auth` later (`balise add module auth`) has no `RequireUser` or
    // guarded anchor yet: `generate resource` refuses with `CLI0019` and writes nothing.
    let added = new_project(
        "generate_added_auth",
        &[
            "--no-auth",
            "--no-example",
            "--db",
            "sqlite",
            "--front",
            "react",
        ],
    );
    let (out, code) = balise(&added, &["add", "module", "auth"], false);
    assert_eq!(code, 0, "{out}");
    let added_app = std::fs::read_to_string(added.join("frontend/src/App.tsx")).unwrap();
    assert!(!added_app.contains("RequireUser"), "{added_app}");
    let added_main = std::fs::read_to_string(added.join("src/main.rs")).unwrap();
    let (out, code) = balise(&added, &["generate", "resource", "notes", "--owned"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("CLI0019")
            && out.contains("{/* balise:generate guarded routes */}")
            && out.contains("inside a layout route that guards its children"),
        "{out}"
    );
    assert!(!added.join("src/notes").exists());
    assert_eq!(
        std::fs::read_to_string(added.join("frontend/src/App.tsx")).unwrap(),
        added_app
    );
    assert_eq!(
        std::fs::read_to_string(added.join("src/main.rs")).unwrap(),
        added_main
    );
}

/// In an app with users, a resource says whose rows it holds: each user's, or everyone's,
/// written by a signed-in user. Each compiles, passes its tests, and leaves its index.
#[test]
fn a_resource_of_an_app_with_users_says_whose_rows_it_holds() {
    let root = new_project(
        "generate_users",
        &["--db", "sqlite", "--auth", "username", "--front", "react"],
    );
    let (out, code) = balise(&root, &["generate", "resource", "notes"], false);
    assert_eq!(code, 2, "{out}");
    assert!(
        out.contains("`--owned`, the rows of each user, or `--public`"),
        "{out}"
    );
    assert!(!root.join("src/notes").exists());

    let (out, code) = balise(&root, &["generate", "resource", "notes", "--owned"], false);
    assert_eq!(code, 0, "{out}");
    let model = std::fs::read_to_string(root.join("src/notes/model.rs")).unwrap();
    assert!(model.contains("#[model(owned_by = User)]"), "{model}");
    let seeds = std::fs::read_to_string(root.join("src/seeds/dev.rs")).unwrap();
    assert!(
        seeds.contains("Note::fake()\n        .owned_by(Owner::trusted(ann.id,"),
        "{seeds}"
    );
    let (out, code) = balise(
        &root,
        &["generate", "resource", "products", "--public"],
        false,
    );
    assert_eq!(code, 0, "{out}");
    let model = std::fs::read_to_string(root.join("src/products/model.rs")).unwrap();
    assert!(
        model.contains("#[model(public)]\n#[index(created_at, id)]"),
        "{model}"
    );
    let routes = std::fs::read_to_string(root.join("src/products/mod.rs")).unwrap();
    assert_eq!(
        routes.matches("_signed_in: CurrentUser").count(),
        3,
        "{routes}"
    );
    // Rows everyone reads and their writer alone changes: no check by hand in a route.
    let (out, code) = balise(
        &root,
        &["generate", "resource", "posts", "--public", "--owner"],
        false,
    );
    assert_eq!(code, 0, "{out}");
    let model = std::fs::read_to_string(root.join("src/posts/model.rs")).unwrap();
    assert!(
        model.contains("#[model(public, owned_by = User)]") && model.contains("BelongsTo<User>"),
        "{model}"
    );
    let routes = std::fs::read_to_string(root.join("src/posts/mod.rs")).unwrap();
    assert!(routes.contains("Post::get(db, id).await"), "{routes}");
    assert_eq!(
        routes.matches("Post::owned_by(&user)").count(),
        2,
        "{routes}"
    );
    let (out, code) = balise(&root, &["generate", "resource", "tags", "--owner"], false);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("`--public` with `--owner`"), "{out}");
    // The pages whose routes need a user sit under the guarded layout route, without
    // wrapping each route in `<RequireUser>`: every page of the notes, the form of the
    // products and posts; open pages sit above `{/* balise:generate routes */}`.
    let app = std::fs::read_to_string(root.join("frontend/src/App.tsx")).unwrap();
    let open_anchor = app.find("{/* balise:generate routes */}").unwrap();
    let guard = app
        .find("<Route element={<RequireUser><Outlet /></RequireUser>}>")
        .unwrap();
    let guarded_anchor = app.find("{/* balise:generate guarded routes */}").unwrap();
    assert!(open_anchor < guard && guard < guarded_anchor, "{app}");
    for route in [
        "<Route path=\"/products\" element={<ProductList />} />",
        "<Route path=\"/products/:id\" element={<ProductDetail />} />",
        "<Route path=\"/posts\" element={<PostList />} />",
        "<Route path=\"/posts/:id\" element={<PostDetail />} />",
    ] {
        let pos = app.find(route).unwrap_or_else(|| panic!("{route}: {app}"));
        assert!(pos < open_anchor, "{route} not above open anchor: {app}");
    }
    for route in [
        "<Route path=\"/notes\" element={<NoteList />} />",
        "<Route path=\"/notes/new\" element={<NoteForm />} />",
        "<Route path=\"/notes/:id\" element={<NoteDetail />} />",
        "<Route path=\"/products/new\" element={<ProductForm />} />",
        "<Route path=\"/posts/new\" element={<PostForm />} />",
    ] {
        let pos = app.find(route).unwrap_or_else(|| panic!("{route}: {app}"));
        assert!(
            guard < pos && pos < guarded_anchor,
            "{route} not inside guarded layout: {app}"
        );
    }
    assert_eq!(app.matches("<RequireUser>").count(), 1, "{app}");
    assert_eq!(app.matches("import { RequireUser }").count(), 1, "{app}");
    assert!(
        !app.contains("// balise:notes\nimport { RequireUser }"),
        "{app}"
    );

    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 0, "{out}");
    // TypeScript runs once the packages of the front end are installed.
    assert!(
        out.ends_with("✓ 0 errors · 0 warnings")
            || out.ends_with("✓ 0 errors · 1 warning · front end not checked"),
        "{out}"
    );
    formatted(&root);
    // No front-end test: the front end is not run, without its packages too.
    let (out, code) = balise(&root, &["test"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(" pass") && out.starts_with("✓ "), "{out}");

    // The rows of every owner, in a route without a guard: whoever calls it reads them.
    std::fs::create_dir_all(root.join("src/support")).unwrap();
    let support = |guard: &str| {
        format!(
            "use balise::prelude::*;\n\nuse crate::orders::model::Order;\nuse crate::users::model::CurrentUser;\n{guard}\n#[get(\"/support/orders\")]\nasync fn every_order(db: Db, _user: CurrentUser) -> Result<NoContent> {{\n    Order::all_owners(\"support staff read every order\")\n        .query()\n        .count(db)\n        .await?;\n    Ok(NoContent)\n}}\n"
        )
    };
    std::fs::write(root.join("src/support/mod.rs"), support("")).unwrap();
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    std::fs::write(root.join("src/main.rs"), format!("mod support;\n{main}")).unwrap();
    let (out, code) = balise(&root, &["check", "--json"], false);
    assert_eq!(code, 0, "{out}");
    let checked = json_of(&out);
    let unguarded: Vec<&Value> = items(&checked, "diagnostics")
        .iter()
        .filter(|d| field(d, "code") == Some(&Value::Text("DEV0022".into())))
        .collect();
    let [unguarded] = unguarded.as_slice() else {
        panic!("{out}")
    };
    assert_eq!(
        field(unguarded, "message"),
        Some(&Value::Text("`all_owners(\"support staff read every order\")` reads the rows of every owner, in `GET /api/support/orders`, behind no guard: whoever calls it reads them".into())),
        "{out}"
    );
    // The user's to decide, said to the agent by the check: the hook does not block on it.
    assert_eq!(
        items(&checked, "waiting"),
        [Value::Text("support::every_order.all_owners".into())]
    );
    let (said, _) = hook(&root);
    assert!(!said.contains("DEV0022"), "{said}");
    // Behind a guard, it waits for the user, as `all_owners` does.
    let guard = "\n#[balise::guard]\nasync fn staff_only(_user: CurrentUser) -> Result<()> {\n    Ok(())\n}\n";
    std::fs::write(root.join("src/support/mod.rs"), support(guard)).unwrap();
    let (out, code) = balise(&root, &["check", "--json"], false);
    assert_eq!(code, 0, "{out}");
    let checked = json_of(&out);
    assert!(!out.contains("DEV0022"), "{out}");
    assert_eq!(
        items(&checked, "waiting"),
        [Value::Text("support::every_order.all_owners".into())]
    );
    let (out, code) = balise(&root, &["approve"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("in `GET /api/support/orders` behind `support::staff_only`"),
        "{out}"
    );
}

/// Without the ORM, a resource has no model: a route that lists, and its test.
#[test]
fn a_resource_without_the_orm_has_no_model() {
    let root = new_project("generate_plain", &["--no-orm"]);
    let (out, code) = balise(&root, &["generate", "resource", "shops"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.starts_with("Generated the resource `shops`, its model `Shop`:\n  src/shops/mod.rs, src/shops/api.rs, src/shops/tests.rs\n  its lines in src/main.rs\nNext: balise check"),
        "{out}"
    );
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 0, "{out}");
    formatted(&root);
    let (out, code) = balise(&root, &["test"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(" pass") && out.starts_with("✓ "), "{out}");
}

#[test]
fn the_sql_written_in_the_draft_is_run() {
    let root = new_project("data_steps", &["--no-example", "--db", "sqlite"]);
    with_models(&root, "sqlite", "    pub name: String,\n");
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 0, "{out}");
    with_models(
        &root,
        "sqlite",
        "    pub name: String,\n    pub city: String,\n",
    );
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    let draft = root.join("migrations/draft/up.sql");
    let sql = std::fs::read_to_string(&draft).unwrap();
    let write =
        "-- write: an UPDATE that fills `shops.city` on the existing rows, then delete this line";
    // The line of the `UPDATE`, below its step's header.
    let line = sql
        .lines()
        .position(|l| l.starts_with("-- data: "))
        .unwrap()
        + 2;
    std::fs::write(&draft, sql.replace(write, "UPDATE shops SET city = nam;")).unwrap();

    // A column that does not exist, at the line of its step.
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("error DB0014  Applying `draft` failed: no such column: nam\n"),
        "{out}"
    );
    assert!(
        out.contains(&format!("at migrations/draft/up.sql:{line}")),
        "{out}"
    );
    std::fs::write(&draft, sql.replace(write, "UPDATE shops SET city = name;")).unwrap();
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!((out.as_str(), code), ("✓ 0 errors · 0 warnings", 0));
}

#[test]
fn a_project_that_does_not_build_cannot_answer() {
    let root = project("broken");
    std::fs::write(
        root.join("src/main.rs"),
        "mod orders;\n\nfn main() {\n    balise::run!(\n}\n",
    )
    .unwrap();
    let (out, code) = balise(&root, &["routes"], false);
    assert_eq!(code, 1);
    assert!(
        out.starts_with("DEV0009: `balise routes` asks the app's dev build, and the app does not build\n  fix: Run `balise check`"),
        "{out}"
    );
}

/// What `balise mcp` answers to one call, in `root`.
fn mcp_call(root: &Path, tool: &str, arguments: &str) -> Value {
    let input = format!(
        r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"{tool}","arguments":{arguments}}}}}"#
    );
    let mut output = Vec::new();
    balise_cli::mcp::serve(&mut input.as_bytes(), &mut output, root, &Rust);
    let answer = json_of(String::from_utf8(output).unwrap().trim());
    field(&answer, "result").unwrap().clone()
}

fn mcp_text(result: &Value) -> String {
    let Some(Value::Array(content)) = field(result, "content") else {
        panic!("{result:?}")
    };
    match field(&content[0], "text") {
        Some(Value::Text(text)) => text.clone(),
        _ => panic!("{result:?}"),
    }
}

/// The tools answer from the project's dev build, as the commands; `introspect` keeps the
/// map of the last build that succeeded for when the code does not compile.
#[test]
fn mcp_tools_answer_from_the_project() {
    let root = project("mcp");
    let result = mcp_call(&root, "introspect", "{}");
    let text = mcp_text(&result);
    assert!(
        text.starts_with("app_mcp · Balise ")
            && text.contains(" · 5 routes under /api · orm (postgres)\n"),
        "{text}"
    );
    assert!(
        text.contains("\n  orders  GET     /api/orders       ?OrderFilters  → 200 Page<OrderView>  orders.list    src/orders/mod.rs:"),
        "{text}"
    );
    assert!(
        text.contains("\n          model Order (orders): id, quantity, unit_price_cents, note, contact, status, created_at, updated_at  src/orders/model.rs:"),
        "{text}"
    );

    let result = mcp_call(&root, "why", r#"{"method":"GET","path":"/api/orders/5"}"#);
    assert!(
        mcp_text(&result).starts_with("GET /api/orders/5 → orders::get"),
        "{result:?}"
    );

    std::fs::write(
        root.join("src/main.rs"),
        "mod orders;\n\nfn main() {\n    balise::run!(\n}\n",
    )
    .unwrap();
    let result = mcp_call(&root, "introspect", "{}");
    let text = mcp_text(&result);
    assert!(text.contains("GET     /api/orders"), "{text}");
    assert!(
        text.contains("The code does not compile: this map is from the last build that did, "),
        "{text}"
    );
    let result = mcp_call(&root, "routes", "{}");
    assert_eq!(field(&result, "isError"), Some(&Value::Bool(true)));
    assert!(mcp_text(&result).starts_with("DEV0009"), "{result:?}");
}

/// One resource in detail, from the types the compiler resolved: its routes' parameters,
/// responses and errors, its types with their rules, its model, its tests.
#[test]
fn introspect_details_a_resource() {
    let root = project("introspect");
    let (out, code) = balise(&root, &["introspect", "--resource", "orders"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.starts_with("orders · 5 routes · model Order\n"),
        "{out}"
    );
    for expected in [
        "\nPATCH /api/orders/{id}  orders.update  orders::update  src/orders/mod.rs:",
        "\n  path     id: Id<Order>\n  body     UpdateOrder\n  uses     Db\n  answers  200 OrderView\n",
        "\n           409 ORD0001 This order is cancelled: src/orders/mod.rs:",
        "\n  page     20 per page, at most 100 (config)\n",
        "\nWith `Db`, each route can also answer: 404 DB0042 Row not found, ",
        "\n    quantity          u32             default 1 · min = 1, max = 100 (Order)\n",
        "\n    quantity    u32             optional: unchanged when left out · min = 1, max = 100 (Order)\n",
        "\n  OrderStatus · enum: pending, cancelled · src/orders/model.rs:",
        "\n  status            pending | cancelled  default pending\n",
        "\nTests\n  a_new_order_is_pending ",
    ] {
        assert!(out.contains(expected), "{expected}\n---\n{out}");
    }
    // Errors of `Db` are said once, not on each route.
    assert!(!out.contains("DB0042 Row not found: Db"), "{out}");

    let (out, _) = balise(
        &root,
        &["introspect", "--resource", "orders", "--json"],
        false,
    );
    let value = json_of(&out);
    let Some(Value::Array(tests)) = field(&value, "tests") else {
        panic!("{out}")
    };
    assert_eq!(tests.len(), 3, "{out}");
    // Each route has its name in the client, as the generator computes it.
    let Some(Value::Array(routes)) = field(&value, "routes") else {
        panic!("{out}")
    };
    assert!(
        routes
            .iter()
            .all(|route| matches!(field(route, "client"), Some(Value::Text(c)) if c.starts_with("orders."))),
        "{out}"
    );

    let (out, code) = balise(&root, &["introspect", "--resource", "shops"], false);
    assert_eq!(code, 1);
    assert!(
        out.starts_with("CLI0014: The project has no resource `shops`: it has `orders`"),
        "{out}"
    );
}

/// The descriptions are in the dev build only: a release build does not even compile them.
#[test]
fn a_release_build_has_no_descriptions() {
    let root = project("release");
    let (out, code) = balise(&root, &["introspect"], false);
    assert_eq!(code, 0, "{out}");
    let target = PathBuf::from(std::env::var_os("CARGO_TARGET_DIR").unwrap());
    // The names of what describes the routes, which the line tables of a build keep: the
    // functions the route attributes write, and Balise's module.
    let markers: [&[u8]; 2] = [b"__balise_describe_", b"balise_core::describe"];
    let holds = |binary: PathBuf| {
        let bytes = std::fs::read(&binary).unwrap();
        markers
            .iter()
            .all(|marker| bytes.windows(marker.len()).any(|window| window == *marker))
    };
    let holds_none = |binary: PathBuf| {
        let bytes = std::fs::read(&binary).unwrap();
        markers
            .iter()
            .all(|marker| !bytes.windows(marker.len()).any(|window| window == *marker))
    };
    assert!(holds(target.join("debug/app_release")));
    // A release build embeds frozen migrations only.
    let (out, code) = balise(&root, &["migrate", "freeze"], false);
    assert_eq!(code, 0, "{out}");
    let built = std::process::Command::new("cargo")
        .args(["build", "--release", "--quiet"])
        .current_dir(&root)
        .status()
        .unwrap();
    assert!(built.success());
    assert!(holds_none(target.join("release/app_release")));
}

/// The React front end of a new project, with the client `balise check` writes for it,
/// type-checks and builds. It needs Node and pnpm: run with `TEST_BALISE_FRONTEND=1`, or
/// `just test-frontend`.
#[test]
fn a_react_front_end_builds() {
    if !front_end_suite() {
        eprintln!(
            "the front end is not built: set TEST_BALISE_FRONTEND, or run `just test-frontend`"
        );
        return;
    }
    let root = new_project("react", &["--front", "react"]);
    // The pages a generator writes too.
    let (out, code) = balise(&root, &["generate", "resource", "shops"], false);
    assert_eq!(code, 0, "{out}");
    let (out, code) = balise(&root, &["migrate"], false);
    assert_eq!(code, 0, "{out}");
    // Routes no model is behind, or several: numbers, a search read as it is typed and
    // aborted when typed further, a list under another resource; their pages, with the hooks.
    complex_api(&root);
    // Without the packages, and without the image of the dev container that would install
    // them, TypeScript does not run.
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 0, "{out}");
    // The client the project starts with: only what the API changed is written again.
    assert!(
        out.contains("was generated again: types.ts, shapes.ts, rules.ts, routes.ts\n")
            && !out.contains("react.ts"),
        "{out}"
    );
    assert!(
        out.contains(
            "TypeScript was not run on the front end: its packages are not installed yet (not linked in `node_modules`:"
        ) && out.contains("DEV0034")
            && out.ends_with(" · front end not checked"),
        "{out}"
    );

    // The packages of the template install under its protections: none too recent, none
    // with a script.
    let frontend = root.join("frontend");
    pnpm(&frontend, &["install", "--frozen-lockfile"]);
    let (out, code) = balise(&root, &["introspect"], false);
    assert_eq!(code, 0, "{out}");
    for page in [
        "page /dashboard  → stats.summary, search.find  frontend/src/pages/dashboard/Dashboard.tsx",
        "page /shops/:id/orders  → shops.orders, shops.liveOrders  frontend/src/pages/shops/ShopOrders.tsx",
    ] {
        assert!(out.contains(page), "{page}\n{out}");
    }
    // TypeScript runs on the pages: a field the client does not have points to its Rust
    // type.
    let list = root.join("frontend/src/pages/orders/OrderList.tsx");
    let page = std::fs::read_to_string(&list).unwrap();
    std::fs::write(&list, page.replace("order.contact", "order.email")).unwrap();
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("error TS2339  Property 'email' does not exist on type 'OrderView'."),
        "{out}"
    );
    assert!(
        out.contains("frontend/src/pages/orders/OrderList.tsx:"),
        "{out}"
    );
    assert!(
        out.contains("fix: `OrderView` has `id`, ")
            && out.contains("the client follows the Rust type at src/orders/"),
        "{out}"
    );
    assert!(out.contains("more: balise explain TS2339"), "{out}");
    // A route under the wrong resource names the route of that name and its file.
    std::fs::write(
        &list,
        format!("{page}\nexport const wrong = orders.liveOrders;\n"),
    )
    .unwrap();
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("`shops.liveOrders` (`shops::live_orders`, from src/shops/mod.rs)"),
        "{out}"
    );
    std::fs::write(&list, page).unwrap();
    // The path of a field in a list is written as a template literal: one put together with
    // `+` is a `string`, which no field is.
    let restock = root.join("frontend/src/pages/shops/Restock.tsx");
    let page = std::fs::read_to_string(&restock).unwrap();
    std::fs::write(
        &restock,
        page.replace(
            "form.field(`lines.${index}.product`)",
            "form.field(\"lines.\" + index + \".product\")",
        ),
    )
    .unwrap();
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains(
            "error TS2345  Argument of type 'string' is not assignable to parameter of type"
        ) && out.contains("frontend/src/pages/shops/Restock.tsx:")
            && out.contains("fix: `field` and `setValue` take a path of the body")
            && out.contains("`lines.${index}.product`"),
        "{out}"
    );
    std::fs::write(&restock, page).unwrap();

    // A protection lowered is said until its line says why.
    let workspace = frontend.join("pnpm-workspace.yaml");
    let settings = std::fs::read_to_string(&workspace).unwrap();
    let lowered = settings.replace("allowBuilds: {}", "allowBuilds:\n  esbuild: true");
    std::fs::write(&workspace, &lowered).unwrap();
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("warning DEP0004  `frontend/pnpm-workspace.yaml` lets `esbuild` run a script when installed (`allowBuilds`)"),
        "{out}"
    );
    std::fs::write(
        &workspace,
        lowered.replace(
            "  esbuild: true",
            "  # balise:allow DEP0004 the user wants esbuild's native binary\n  esbuild: true",
        ),
    )
    .unwrap();
    let (out, _) = balise(&root, &["check"], false);
    assert!(!out.contains("DEP0004"), "{out}");
    std::fs::write(&workspace, settings).unwrap();

    // Dependencies added through their checks, from the real registries.
    let (out, code) = balise(&root, &["add", "npm", "zod", "--native"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with("Added `zod@"), "{out}");
    let package = std::fs::read_to_string(frontend.join("package.json")).unwrap();
    assert!(package.contains("\"zod\": \""), "{package}");
    let (out, code) = balise(&root, &["add", "npm", "reactt", "--native"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with("DEP0007: `reactt` is close to `react`"),
        "{out}"
    );
    let (out, code) = balise(&root, &["add", "crate", "itoa", "--native"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with("Added `itoa@"), "{out}");
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    assert!(manifest.contains("itoa = \""), "{manifest}");

    pnpm(&frontend, &["run", "build"]);
    assert!(frontend.join("dist/index.html").exists());
}

/// The front-end tests of a new project run with `balise test` and `balise audit`, after
/// cargo's, and stay out of the production build. On SQLite, so that both sides run here.
#[test]
fn a_react_front_end_is_tested() {
    if !front_end_suite() {
        eprintln!(
            "the front end is not tested: set TEST_BALISE_FRONTEND, or run `just test-frontend`"
        );
        return;
    }
    let root = new_project("react-tests", &["--front", "react", "--db", "sqlite"]);
    let frontend = root.join("frontend");
    pnpm(&frontend, &["install", "--frozen-lockfile"]);
    let root = &root;
    let lib = root.join("frontend/src/lib");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(
        lib.join("credit.ts"),
        "export const monthly = (total: number) => total / 12;\n",
    )
    .unwrap();
    let test = lib.join("credit.test.ts");
    let with = |expected: u32| {
        std::fs::write(
            &test,
            format!(
                "import {{ expect, test }} from \"vitest\";\nimport {{ monthly }} from \"@/lib/credit\";\n\ntest(\"credit rounds\", () => expect(monthly(120)).toBe({expected}));\n"
            ),
        )
        .unwrap();
    };
    with(10);
    let (out, code) = balise(root, &["test", "--only", "front"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.ends_with("✓ 1 front-end test passes"), "{out}");
    let (out, code) = balise(root, &["test", "credit", "--json"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("\"passed\":true"), "{out}");
    let (out, code) = balise(root, &["check"], false);
    assert_eq!(code, 0, "{out}");

    with(11);
    let (out, code) = balise(root, &["test"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("✗ 1 of 1 front-end tests fail:")
            && out.contains("frontend/src/lib/credit.test.ts > credit rounds")
            && out.contains("at frontend/src/lib/credit.test.ts:4:"),
        "{out}"
    );
    let (out, code) = balise(root, &["audit"], false);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("1 of 1 front-end tests fail"), "{out}");
    with(10);
    let (out, code) = balise(root, &["audit"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("1 front-end test passes"), "{out}");
    // What is only tested does not reach the production build.
    pnpm(&frontend, &["run", "build"]);
    for entry in std::fs::read_dir(frontend.join("dist/assets")).unwrap() {
        let built = std::fs::read(entry.unwrap().path()).unwrap();
        assert!(!String::from_utf8_lossy(&built).contains("credit rounds"));
    }
}

fn pnpm(dir: &Path, args: &[&str]) {
    let output = std::process::Command::new("pnpm")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap_or_else(|error| panic!("cannot run pnpm: {error}"));
    assert!(
        output.status.success(),
        "pnpm {}: {}{}",
        args.join(" "),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The front end in the agent's loop, without its packages: `balise check` reports the
/// calls to the API written by hand, with the route of the client to call instead, and
/// `balise introspect` maps the pages with the routes they call.
#[test]
fn the_front_end_is_read_by_check_and_introspect() {
    let root = project("pages");
    let pages = root.join("frontend/src/pages/orders");
    std::fs::create_dir_all(&pages).unwrap();
    std::fs::write(
        root.join("frontend/src/App.tsx"),
        "import { OrderList } from \"./pages/orders/OrderList\";\n\nexport const routes = (\n  <Routes>\n    <Route path=\"/orders\" element={<OrderList />} />\n  </Routes>\n);\n",
    )
    .unwrap();
    std::fs::write(
        pages.join("OrderList.tsx"),
        "import { orders } from \"@/balise\";\nimport { useQuery } from \"@/balise/react\";\n\nexport function OrderList() {\n  const { data } = useQuery(orders.list);\n  // fetch(\"/api/orders\") is how it was done before.\n  return data;\n}\n",
    )
    .unwrap();
    std::fs::write(
        pages.join("OrderDetail.tsx"),
        "export async function load(id: string) {\n  const order = await fetch(`/api/orders/${id}`);\n  await fetch(\"/api/orders\", { method: \"POST\", body: \"{}\" });\n  await fetch(\"/api/nothing\");\n  // balise:allow WEB0001 the export streams a CSV\n  await fetch(`/api/orders/${id}/export`);\n  // balise:allow WEB0001\n  await fetch(\"/api/orders/count\");\n  return order;\n}\n",
    )
    .unwrap();
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("error WEB0001  `fetch` calls the API at `/api/orders/${…}` without the generated client\n      at frontend/src/pages/orders/OrderDetail.tsx:2\n"),
        "{out}"
    );
    assert!(
        out.contains("fix: Call the route through the generated client, which `frontend/src/balise/` exports: `await orders.get({ params: { id } })`."),
        "{out}"
    );
    assert!(
        out.contains("fix: Call the route through the generated client, which `frontend/src/balise/` exports: `await orders.create({ body })`."),
        "{out}"
    );
    assert!(out.contains("`balise introspect` lists them."), "{out}");
    assert_eq!(out.matches("error WEB0001").count(), 3, "{out}");
    // Allowed with its reason only.
    assert!(
        out.contains("error WEB0003  `balise:allow WEB0001` allows this call without saying why\n      at frontend/src/pages/orders/OrderDetail.tsx:8\n"),
        "{out}"
    );
    assert!(!out.contains("/export"), "{out}");

    let (out, code) = balise(&root, &["introspect"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("page /orders  → orders.list  frontend/src/pages/orders/OrderList.tsx"),
        "{out}"
    );
    assert!(
        out.contains("page (no route)  frontend/src/pages/orders/OrderDetail.tsx"),
        "{out}"
    );
    assert!(
        out.contains("Calls to the API by hand, allowed (`balise:allow WEB0001`)\n  frontend/src/pages/orders/OrderDetail.tsx:6  fetch /api/orders/${…}/export  the export streams a CSV\n"),
        "{out}"
    );
    let (out, code) = balise(&root, &["introspect", "--resource", "orders"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("\nPages\n"), "{out}");
    assert!(
        out.contains("OrderDetail.tsx:6  fetch /api/orders/${…}/export"),
        "{out}"
    );
    assert!(
        out.contains(
            "  /orders     frontend/src/pages/orders/OrderList.tsx    orders.list (useQuery)\n"
        ),
        "{out}"
    );
    let (out, _) = balise(&root, &["introspect", "--json"], false);
    let map = json_of(&out);
    let Some(Value::Array(pages)) = field(&map, "pages") else {
        panic!("{out}")
    };
    assert_eq!(pages.len(), 2, "{out}");
}

/// Adds to a project with a front end the routes of `fixtures/complex/` and their pages.
fn complex_api(root: &Path) {
    let write = |path: &str, text: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "src/stats/mod.rs",
        include_str!("fixtures/complex/stats_mod.rs"),
    );
    write(
        "src/search/mod.rs",
        include_str!("fixtures/complex/search_mod.rs"),
    );
    let shops = std::fs::read_to_string(root.join("src/shops/mod.rs")).unwrap();
    write(
        "src/shops/mod.rs",
        &(shops + include_str!("fixtures/complex/shop_orders.rs")),
    );
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    write("src/main.rs", &format!("mod search;\nmod stats;\n{main}"));
    write(
        "frontend/src/pages/dashboard/Dashboard.tsx",
        include_str!("fixtures/complex/Dashboard.tsx"),
    );
    write(
        "frontend/src/pages/shops/ShopOrders.tsx",
        include_str!("fixtures/complex/ShopOrders.tsx"),
    );
    write(
        "frontend/src/pages/shops/Restock.tsx",
        include_str!("fixtures/complex/Restock.tsx"),
    );
    let app = std::fs::read_to_string(root.join("frontend/src/App.tsx")).unwrap();
    let app = app
        .replace(
            "// balise:generate imports",
            "import { Dashboard } from \"./pages/dashboard/Dashboard\";\nimport { ShopOrders } from \"./pages/shops/ShopOrders\";\n// balise:generate imports",
        )
        .replace(
            "{/* balise:generate routes */}",
            "<Route path=\"/dashboard\" element={<Dashboard />} />\n        <Route path=\"/shops/:id/orders\" element={<ShopOrders />} />\n        {/* balise:generate routes */}",
        );
    write("frontend/src/App.tsx", &app);
}

/// With a front end, `balise check` writes the client the API needs, says so, and with
/// `--ci` only compares; two types of one name are refused.
#[test]
fn check_writes_the_client_of_the_front_end() {
    let root = project("client");
    std::fs::create_dir_all(root.join("frontend")).unwrap();
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("note: the client in `frontend/src/balise/` was generated again: client.ts, types.ts, shapes.ts, rules.ts, routes.ts, index.ts\n"),
        "{out}"
    );
    let routes = root.join("frontend/src/balise/routes.ts");
    let text = std::fs::read_to_string(&routes).unwrap();
    assert!(text.contains("export const orders = {"), "{text}");
    assert!(
        text.contains(
            "  update: route<{ params: { id: OrderId }; body: UpdateOrder }, OrderView, "
        ),
        "{text}"
    );

    // Nothing to write a second time.
    let (out, _) = balise(&root, &["check"], false);
    assert!(!out.contains("generated again"), "{out}");

    std::fs::write(&routes, "// edited by hand\n").unwrap();
    std::fs::write(root.join("frontend/src/balise/old.ts"), "").unwrap();
    let (out, code) = balise(&root, &["check", "--ci"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("error DEV0015  The generated client in `frontend/src/balise/` does not follow the API: routes.ts, old.ts\n"),
        "{out}"
    );
    let (out, _) = balise(&root, &["check"], false);
    assert!(
        out.contains("was generated again: routes.ts, old.ts"),
        "{out}"
    );
    assert!(!root.join("frontend/src/balise/old.ts").exists());

    // A second `OrderView`, in a resource of its own.
    std::fs::create_dir_all(root.join("src/shops")).unwrap();
    std::fs::write(
        root.join("src/shops/mod.rs"),
        "use balise::prelude::*;\n\n#[derive(Output)]\npub struct OrderView {\n    pub name: String,\n}\n\n#[get(\"/shops\")]\nasync fn list() -> Vec<OrderView> {\n    Vec::new()\n}\n",
    )
    .unwrap();
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    std::fs::write(
        root.join("src/main.rs"),
        main.replace("mod orders;", "mod orders;\nmod shops;"),
    )
    .unwrap();
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains(
            "error CMP0047  `OrderView` names two types of the API, at src/orders/api.rs:"
        ),
        "{out}"
    );
    assert!(out.contains("at src/shops/mod.rs:3"), "{out}");
}

#[test]
fn every_setting_is_explained_with_its_default_and_variable() {
    let (out, code) = balise(Path::new("."), &["explain", "config"], false);
    assert_eq!(code, 0);
    assert!(
        out.contains(
            "\nport = 3000\n  a port number from 1 to 65535; variable BALISE_PORT or PORT\n"
        ),
        "{out}"
    );
    assert!(
        out.contains("\nlog.format = \"text\" in dev; \"json\" in test, prod\n"),
        "{out}"
    );
    assert!(
        out.contains("app.url") && out.contains("`https://`") && out.contains("`Secure`"),
        "{out}"
    );

    let (out, code) = balise(Path::new("."), &["explain", "AUTH0007"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("HTTPS") && out.contains("`Secure`"), "{out}");
}

/// The rule names a field error carries are a contract an app translates by: what an agent
/// reads in `balise explain VAL0006` names every one the API can give.
#[test]
fn explaining_val0006_names_every_rule() {
    let (out, code) = balise(Path::new("."), &["explain", "VAL0006"], false);
    assert_eq!(code, 0, "{out}");
    for (rule, _) in balise_core::extract::RULES {
        assert!(
            out.contains(rule),
            "`balise explain VAL0006` does not name `{rule}`:\n{out}"
        );
    }
}

#[test]
fn part_of_a_section_of_the_api_is_read_with_grep() {
    let (whole, _) = balise(Path::new("."), &["explain", "api", "data"], false);
    let (part, code) = balise(
        Path::new("."),
        &["explain", "api", "data", "--grep", "OWNED"],
        false,
    );
    assert_eq!(code, 0, "{part}");
    assert!(part.starts_with("# Balise "), "{part}");
    assert!(part.to_lowercase().contains("owned"), "{part}");
    assert!(part.len() < whole.len(), "{} < {}", part.len(), whole.len());
    for block in part.split("\n## ").skip(1) {
        assert!(block.to_lowercase().contains("owned"), "{block}");
    }
    assert!(!part.contains("Names from other frameworks"), "{part}");
    let (all, code) = balise(
        Path::new("."),
        &["explain", "api", "all", "--grep", "owned"],
        false,
    );
    assert_eq!(code, 0, "{all}");
    assert!(all.len() >= part.len(), "{all}");
    let (none, code) = balise(
        Path::new("."),
        &["explain", "api", "data", "--grep", "zzzqqq"],
        false,
    );
    assert_eq!(code, 0, "{none}");
    assert!(
        none.starts_with("No entry of data matches \"zzzqqq\""),
        "{none}"
    );
    let (out, code) = balise(
        Path::new("."),
        &["explain", "api", "--grep", "owned"],
        false,
    );
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("CLI0004"), "{out}");
    for args in [
        &["explain", "config", "--grep", "owned"][..],
        &["explain", "budgets", "--grep", "owned"],
        &["explain", "HTTP0003", "--grep", "owned"],
    ] {
        let (out, code) = balise(Path::new("."), args, false);
        assert_eq!(code, 2, "{args:?}: {out}");
        assert!(out.contains("CLI0004"), "{out}");
        assert!(out.contains("`api <section>`"), "{out}");
    }
    let (out, code) = balise(
        Path::new("."),
        &["explain", "api", "nope", "--grep", "owned"],
        false,
    );
    assert_eq!(code, 2, "{out}");
}

#[test]
fn the_whole_api_is_explained_with_signatures() {
    // The names of each section, then each section, every one short enough for a tool's
    // answer: past it, an agent pages through it or cuts it. A section that grows past it is
    // split, in crates/balise/src/lib.rs.
    const MOST: usize = 20_000;
    let (out, code) = balise(Path::new("."), &["explain", "api"], false);
    assert_eq!(code, 0);
    assert!(out.starts_with("# Balise "), "{out}");
    assert!(out.contains("\n## query: "), "{out}");
    assert!(out.contains("\n- query::Column: eq, ne, "), "{out}");
    // The names from other frameworks are read apart, `explain api frameworks`: the list
    // only says so.
    assert!(out.contains("\n## frameworks: "), "{out}");
    assert!(!out.contains("Names from other frameworks"), "{out}");
    assert!(
        out.len() < MOST,
        "the list of `explain api` is {} bytes",
        out.len()
    );
    let (mappings, code) = balise(Path::new("."), &["explain", "api", "frameworks"], false);
    assert_eq!(code, 0, "{mappings}");
    assert!(mappings.starts_with("# Balise "), "{mappings}");
    assert!(
        mappings.contains("\n## Names from other frameworks\n"),
        "{mappings}"
    );
    assert!(
        mappings.contains("\n- `Json` (Axum and Actix Web): "),
        "{mappings}"
    );
    assert!(!mappings.contains("\n## query: "), "{mappings}");
    for (section, _) in balise_cli::API_SECTIONS {
        let (out, code) = balise(Path::new("."), &["explain", "api", section], false);
        assert_eq!(code, 0, "{out}");
        assert!(
            out.len() < MOST,
            "`explain api {section}` is {} bytes: split it",
            out.len()
        );
    }
    // The docs of a test request say which bodies it takes, and how to look up a field.
    let (test, code) = balise(Path::new("."), &["explain", "api", "test"], false);
    assert_eq!(code, 0, "{test}");
    assert!(test.contains("`CreateOrder::fake()`"), "{test}");
    assert!(test.contains("`json!({ … })`"), "{test}");
    assert!(test.contains("`serde_json::Value` is not taken"), "{test}");
    assert!(test.contains("field(\"quantity\")"), "{test}");
    assert!(test.contains("fields().iter().any("), "{test}");
    let (out, code) = balise(Path::new("."), &["explain", "api", "nope"], false);
    assert_eq!(code, 2, "{out}");
    let (query, code) = balise(Path::new("."), &["explain", "api", "query"], false);
    assert_eq!(code, 0);
    assert!(
        !query.contains("\n## Names from other frameworks\n"),
        "{query}"
    );
    let (out, code) = balise(Path::new("."), &["explain", "api", "all"], false);
    assert_eq!(code, 0);
    assert!(
        out.contains("\n## File::store\n\n`pub async fn store(mut self, folder: &str) -> Result<StoredFile, Error>` · method of `File`\n"),
        "{out}"
    );
    assert!(
        out.contains("\n## #[derive(Input)]\n\nderive, in the prelude\n"),
        "{out}"
    );
    assert!(out.contains("\n## Names from other frameworks\n"), "{out}");
    assert!(out.contains("\n- `Json` (Axum and Actix Web): "), "{out}");
}

#[test]
fn policy_set_changes_one_type_in_a_terminal_only() {
    let cwd = support::temp("balise-project-tests").join("policy");
    let _ = std::fs::remove_dir_all(&cwd);
    std::fs::create_dir_all(cwd.join(".balise")).unwrap();
    std::fs::write(cwd.join("Cargo.toml"), "[package]\nname = \"p\"\n").unwrap();
    std::fs::write(cwd.join("balise.toml"), "").unwrap();
    let (out, code) = balise(&cwd, &["policy", "set", "budget", "agent"], false);
    assert_eq!(code, 1);
    assert!(out.starts_with("CLI0009"), "{out}");
    let (out, code) = balise(&cwd, &["policy", "set", "budgets", "agent"], true);
    assert_eq!(code, 2);
    assert!(
        out.starts_with("CLI0004: `budgets` is not a valid value"),
        "{out}"
    );
    let (out, code) = balise(&cwd, &["policy", "set", "budget", "agent"], true);
    assert_eq!(
        (out.as_str(), code),
        (
            "budget: the agent decides from now on (.balise/policy.toml).",
            0
        )
    );
    let policy = std::fs::read_to_string(cwd.join(".balise/policy.toml")).unwrap();
    assert!(
        policy.contains("budget = \"agent\"\naccept = \"human\""),
        "{policy}"
    );
    assert!(
        policy.contains("# Preset: none, set type by type."),
        "{policy}"
    );
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

/// A test whose request goes past its route's budget fails; a budget raised in
/// `budgets.toml` is a decision, said once to the agent while it waits for the user, and
/// recorded once approved, by whom the policy says.
#[test]
fn a_budget_raised_waits_for_its_decision() {
    let root = new_project("budgets", &["--db", "sqlite"]);
    std::fs::create_dir_all(root.join("src/heavy")).unwrap();
    // Twelve queries, each of its own: no loop for the instrumentation to report.
    let counts: String = (1..=12)
        .map(|n| format!("    Order::query().filter(|o| o.quantity.eq({n})).count(db).await?;\n"))
        .collect();
    std::fs::write(
        root.join("src/heavy/mod.rs"),
        r#"use balise::prelude::*;

use crate::orders::model::Order;

#[get("/heavy")]
async fn heavy(db: Db) -> Result<NoContent> {
{counts}    Ok(NoContent)
}

#[cfg(test)]
mod tests {
    use balise::test::*;

    #[balise::test]
    async fn heavy_reads(app: TestApp) {
        app.get("/heavy").send().await.assert_status(204);
    }
}
"#
        .replace("{counts}", &counts),
    )
    .unwrap();
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    std::fs::write(root.join("src/main.rs"), format!("mod heavy;\n{main}")).unwrap();

    // `balise test` leaves cargo's output on the terminal: read here from cargo itself.
    let output = std::process::Command::new("cargo")
        .args(["test", "heavy"])
        .current_dir(&root)
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(!output.status.success(), "{out}");
    assert!(
        out.contains(
            "PERF0010  `heavy::heavy` ran 12 queries, its budget is 10 (default for a route without a body)"
        ),
        "{out}"
    );

    std::fs::write(
        root.join("budgets.toml"),
        "[\"heavy::heavy\"]\nqueries = 12\n",
    )
    .unwrap();
    let (out, code) = balise(&root, &["test"], false);
    assert_eq!(code, 0, "{out}");

    // The project was made without a terminal: its policy gives every decision to the user.
    // The hook says it to the agent on standard error, once.
    let (out, code) = hook(&root);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("`heavy::heavy.queries`"), "{out}");
    let said = std::fs::read_to_string(root.join(".balise/dev/decisions-said")).unwrap();
    assert_eq!(said, "heavy::heavy.queries\n");
    let (out, code) = hook(&root);
    assert_eq!(code, 0, "said once: {out}");
    // So does `balise check`: once it showed the decision, the hook does not say it again.
    std::fs::remove_file(root.join(".balise/dev/decisions-said")).unwrap();
    let (out, code) = balise(&root, &["check", "--json"], false);
    assert_eq!(code, 0, "{out}");
    let checked = json_of(&out);
    assert_eq!(
        items(&checked, "waiting"),
        [Value::Text("heavy::heavy.queries".into())]
    );
    let (out, code) = hook(&root);
    assert_eq!(code, 0, "shown by check: {out}");
    let (out, code) = balise(
        &root,
        &["approve", "heavy::heavy.queries", "--reason", "x"],
        false,
    );
    assert_ne!(code, 0);
    assert!(out.contains("CLI0021"), "{out}");

    // Given to the agent, the decision blocks until it is taken, with a reason.
    let policy = std::fs::read_to_string(root.join(".balise/policy.toml")).unwrap();
    let policy = policy.replace("budget = \"human\"", "budget = \"agent\"");
    std::fs::write(root.join(".balise/policy.toml"), policy).unwrap();
    let (out, _) = balise(&root, &["check", "--json"], false);
    let checked = json_of(&out);
    let codes: Vec<&str> = items(&checked, "diagnostics")
        .iter()
        .filter_map(|d| match field(d, "code") {
            Some(Value::Text(code)) => Some(code.as_str()),
            _ => None,
        })
        .collect();
    assert!(codes.contains(&"DEV0019"), "{out}");
    let (out, code) = balise(&root, &["approve"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("heavy::heavy.queries") && out.contains("the agent decides"),
        "{out}"
    );
    let (out, code) = balise(&root, &["approve", "heavy::heavy.queries"], false);
    assert_ne!(code, 0);
    assert!(out.contains("CLI0003"), "{out}");
    let (out, code) = balise(
        &root,
        &[
            "approve",
            "heavy::heavy.queries",
            "--reason",
            "it counts each status",
        ],
        false,
    );
    assert_eq!(code, 0, "{out}");
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        !out.contains("DEV0019") && !out.contains("balise approve"),
        "{out}"
    );
    let (out, code) = balise(&root, &["approvals", "--by", "agent"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("heavy::heavy.queries  budget · agent")
            && out.contains("it counts each status"),
        "{out}"
    );
}

/// A production report, imported: the findings nobody handled, the tables larger than their
/// models say, the indexes and the queries; then what was fixed and accepted, which the next
/// import shows only when it comes back once the fix is deployed.
#[test]
fn a_production_report_is_imported_and_its_findings_handled() {
    let root = new_project("prod", &["--db", "sqlite"]);
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(&root)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    };
    git(&["init", "--quiet"]);
    git(&["add", "."]);
    git(&["commit", "--quiet", "-m", "first"]);
    let head = git(&["rev-parse", "--short", "HEAD"]);
    let report = |name: &str, commit: &str, last_seen: &str| {
        format!(
            r#"{{"generated_at":"2026-11-25T10:00:00.000Z","environment":"prod","app":{{"name":"{name}","version":"0.1.0","commit":"{commit}"}},"balise":{{"version":"0.1.0"}},"config":[],
"findings":[
{{"code":"PERF0010","place":"orders::list","count":40,"first_seen":"2026-11-24T10:00:00.000Z","last_seen":"2026-11-25T08:00:00.000Z","example":{{"level":"warn","handler":"orders::list","queries":31,"query_budget":10}}}},
{{"code":"RUN0006","place":"src/orders/mod.rs:31","count":3,"first_seen":"2026-11-24T10:00:00.000Z","last_seen":"{last_seen}","example":{{"level":"error","code":"RUN0006","message":"`orders::get` panicked: boom","handler":"orders::get","location":"src/orders/mod.rs:31","fix":"Fix the code at the location shown."}}}}],
"database":{{"engine":"postgres","version":"18.0","tables":[{{"name":"orders","rows":25000,"expected_rows":null,"size_bytes":4096000,"full_scans":900,"index_scans":3}}],
"indexes":{{"statistics_since":"2026-10-01 10:00:00+00","unused":[{{"table":"orders","index":"orders_status_idx","size_bytes":81920}}],"likely_missing":[]}},
"queries":{{"most_expensive":[{{"calls":1203,"total_ms":4100.0,"mean_ms":3.4,"rows":1203,"query":"SELECT * FROM \"orders\" WHERE \"status\" = $1"}}]}}}}}}"#
        )
    };
    let write = |file: &str, text: &str| std::fs::write(root.join(file), text).unwrap();

    let (out, code) = balise(&root, &["audit", "--fixed", "RUN0006.orders::get"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with(
            "CLI0027: No production finding `RUN0006.orders::get`: no report was imported"
        ),
        "{out}"
    );
    write("garbage.json", "not json");
    let (out, code) = balise(&root, &["audit", "--from-prod", "garbage.json"], false);
    assert_eq!(code, 1, "{out}");
    assert!(out.starts_with("CLI0025: "), "{out}");
    write(
        "other.json",
        &report("shop", &head, "2026-11-25T09:00:00.000Z"),
    );
    let (out, code) = balise(&root, &["audit", "--from-prod", "other.json"], false);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with("CLI0026: `other.json` is a report of `shop`, not of `app_prod`"),
        "{out}"
    );

    write(
        "report.json",
        &report("app_prod", &head, "2026-11-25T09:00:00.000Z"),
    );
    let (out, code) = balise(&root, &["audit", "--from-prod", "report.json"], false);
    assert_eq!(code, 0, "{out}");
    let panic = "RUN0006.orders::get@src/orders/mod.rs";
    for part in [
        "error RUN0006 at src/orders/mod.rs:31 in orders::get: `orders::get` panicked: boom",
        &format!("3 times · first 2026-11-24 10:00 · last 2026-11-25 09:00 · id {panic}"),
        "warning PERF0010 at orders::list: `orders::list` made 31 queries, its budget is 10",
        "`orders` holds 25k rows and declares no size: give `Order` `expected_rows = \"30k\"` (src/orders/model.rs:",
        "`orders_status_idx` on `orders` (80 KB) was never used since 2026-10-01",
        "4.1 s in 1203 calls, 3.4 ms each: SELECT * FROM \"orders\" WHERE \"status\" = $1",
        "balise audit --fixed <id>",
    ] {
        assert!(out.contains(part), "{part} in {out}");
    }
    // The report stays on this machine.
    assert!(root.join(".balise/dev/prod/report.json").exists());

    let (out, code) = balise(&root, &["audit", "--fixed", panic], false);
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        out,
        format!(
            "{panic} marked fixed in {head}, recorded in .balise/prod-findings.toml. A report shows it again only if it comes back once the fix is deployed."
        )
    );
    let budget = "PERF0010.orders::list";
    let (out, code) = balise(&root, &["audit", "--accept", budget], false);
    assert_eq!(code, 2, "{out}");
    assert!(out.starts_with("CLI0003: "), "{out}");
    let (out, code) = balise(
        &root,
        &[
            "audit",
            "--accept",
            budget,
            "--reason",
            "the export reads every order",
        ],
        false,
    );
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("`prod.PERF0010.orders::list`: the user decides"),
        "{out}"
    );
    // A decision, the user's as the policy says.
    let (out, code) = balise(&root, &["check", "--json"], false);
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        items(&json_of(&out), "waiting"),
        [Value::Text(format!("prod.{budget}"))]
    );

    // Imported again, nothing new: what was handled is counted.
    let (out, code) = balise(&root, &["audit", "--from-prod", "report.json"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("No finding in production that nobody handled."),
        "{out}"
    );
    assert!(
        out.contains("Handled, in `.balise/prod-findings.toml`: 1 fixed, 1 accepted, 1 accepted waiting for approval"),
        "{out}"
    );

    // Seen again by the version that has the fix: it is back.
    write(
        "report.json",
        &report("app_prod", &head, "2026-11-25T09:50:00.000Z"),
    );
    let (out, _) = balise(&root, &["audit", "--from-prod", "report.json"], false);
    assert!(out.contains("Back since they were fixed"), "{out}");
    assert!(out.contains(panic), "{out}");

    // Fixed in a change not committed yet, it is not in the version at the same commit.
    write("src/fix.txt", "the fix");
    let (out, code) = balise(&root, &["audit", "--fixed", panic], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains(&format!("in the commit after {head}")),
        "{out}"
    );
    write(
        "report.json",
        &report("app_prod", &head, "2026-11-25T09:55:00.000Z"),
    );
    let (out, _) = balise(&root, &["audit", "--from-prod", "report.json"], false);
    assert!(!out.contains("Back since"), "{out}");
    assert!(out.contains("1 fixed, not deployed yet"), "{out}");
}

fn items<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    match field(value, key) {
        Some(Value::Array(items)) => items,
        _ => &[],
    }
}

/// `balise audit` runs the tests with the instrumentation of dev: what their requests did,
/// the escape hatches of the code, and at scale, an N+1 the few rows of a test hide; then,
/// once fixed, what changed. The end-of-task hook blocks on a warning of the audit.
///
/// The audit's tests draw the same fake values each run (`BALISE_SEED=1`), and the test sets
/// what its findings depend on: three quantities that differ, or the loop would be a duplicate.
#[test]
fn the_audit_reports_what_the_tests_did() {
    let root = new_project("audit", &["--db", "sqlite"]);
    std::fs::create_dir_all(root.join("src/recent")).unwrap();
    let route = |body: &str| {
        format!(
            r#"use balise::prelude::*;

use crate::orders::model::Order;

#[get("/recent")]
async fn recent(db: Db) -> Result<NoContent> {{
    let orders = Order::query()
        .order_by(|o| o.created_at.desc())
        .limit(20)
        .all(db)
        .await?;
{body}    Ok(NoContent)
}}

pub async fn export(db: Db) -> Result<usize> {{
    let orders = Order::query().unbounded("the nightly export").all(db).await?;
    Ok(orders.len())
}}

#[cfg(test)]
mod tests {{
    use balise::prelude::*;
    use balise::test::*;

    use crate::orders::model::Order;

    #[balise::test]
    async fn lists_recent_orders(app: TestApp, db: Db) -> Result<()> {{
        Order::fake().create(db).await?;
        app.get("/recent").send().await.assert_status(204);
        Ok(())
    }}
}}
"#
        )
    };
    let n_plus_one = "    for order in &orders {\n        Order::query()\n            .filter(|o| o.quantity.eq(order.quantity))\n            .count(db)\n            .await?;\n    }\n";
    std::fs::write(root.join("src/recent/mod.rs"), route(n_plus_one)).unwrap();
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    std::fs::write(root.join("src/main.rs"), format!("mod recent;\n{main}")).unwrap();

    // With one order, the loop runs once: nothing to report but what the route did.
    let (out, code) = balise(&root, &["audit", "--json"], false);
    assert_eq!(code, 0, "{out}");
    let audit = json_of(&out);
    let route_of = |audit: &Value, handler: &str| {
        items(audit, "routes")
            .iter()
            .find(|r| field(r, "handler") == Some(&Value::Text(handler.into())))
            .cloned()
    };
    let recent = route_of(&audit, "recent::recent").expect("called by the test");
    assert_eq!(whole(field(&recent, "queries")), Some(2));
    let codes = |audit: &Value| -> Vec<String> {
        items(audit, "findings")
            .iter()
            .filter_map(|f| match field(f, "code") {
                Some(Value::Text(code)) => Some(code.clone()),
                _ => None,
            })
            .collect()
    };
    assert!(!codes(&audit).iter().any(|c| c == "PERF0001"), "{out}");
    let escapes = items(&audit, "escapes");
    assert!(
        escapes.iter().any(|e| {
            field(e, "kind") == Some(&Value::Text("unbounded".into()))
                && field(e, "location") == Some(&Value::Text("src/recent/mod.rs:22".into()))
                && field(e, "reason") == Some(&Value::Text("the nightly export".into()))
        }),
        "{out}"
    );

    // On filled tables, the loop runs for each of the twenty orders it reads.
    let (out, code) = balise(
        &root,
        &["audit", "--scale", "--rows", "60", "--json"],
        false,
    );
    assert_eq!(code, 1, "{out}");
    let audit = json_of(&out);
    let grown = items(&audit, "findings")
        .iter()
        .find(|f| field(f, "code") == Some(&Value::Text("PERF0011".into())))
        .cloned()
        .unwrap_or_else(|| panic!("{out}"));
    assert_eq!(
        field(&grown, "message"),
        Some(&Value::Text(
            "`recent::recent` ran 2 queries with the rows of the tests, 21 with the tables filled: a query runs per row".into()
        ))
    );
    let scale = field(&audit, "scale").unwrap();
    assert!(
        items(scale, "tables").iter().any(|t| {
            field(t, "table") == Some(&Value::Text("orders".into()))
                && whole(field(t, "rows")) == Some(60)
        }),
        "{out}"
    );
    let changes = field(&audit, "changes").unwrap();
    assert!(items(changes, "fixed").is_empty(), "{out}");

    // Fixed: the next audit says so, and how the route changed.
    std::fs::write(
        root.join("src/recent/mod.rs"),
        route("    let _ = orders;\n"),
    )
    .unwrap();
    let (out, code) = balise(
        &root,
        &["audit", "--scale", "--rows", "60", "--json"],
        false,
    );
    assert_eq!(code, 0, "{out}");
    let audit = json_of(&out);
    assert!(!codes(&audit).iter().any(|c| c == "PERF0011"), "{out}");
    let changes = field(&audit, "changes").unwrap();
    let fixed: Vec<&Value> = items(changes, "fixed").iter().collect();
    assert!(
        fixed.contains(&&Value::Text(
            "PERF0011 at src/recent/mod.rs:5 (recent::recent, at scale)".into()
        )),
        "{out}"
    );
    assert!(
        items(changes, "routes").contains(&Value::Text("recent::recent: 2 → 1 queries".into()))
            || items(changes, "routes").iter().any(|r| match r {
                Value::Text(r) => r.starts_with("recent::recent: 2 → 1 queries, "),
                _ => false,
            }),
        "{out}"
    );
    // The template filled before is used again: what it holds is said all the same.
    let scale = field(&audit, "scale").unwrap();
    assert!(!items(scale, "tables").is_empty(), "{out}");

    // A loop the tests reach: the hook blocks on it, after a clean `balise check`.
    let three = "        for quantity in 1..=3 {\n            Order::fake().set(|o| o.quantity = quantity).create(db).await?;\n        }\n";
    let text = route(n_plus_one).replace("        Order::fake().create(db).await?;\n", three);
    std::fs::write(root.join("src/recent/mod.rs"), text).unwrap();
    let (out, code) = balise(&root, &["audit", "--hook"], false);
    assert_eq!(code, 2, "{out}");
    let (out, code) = balise(&root, &["audit"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("warning PERF0001 at src/recent/mod.rs:15 in recent::recent: N+1 queries"),
        "{out}"
    );
}

/// A route no test calls that takes an input whose rules just changed says so once: not on
/// the first audit, and not again when nothing changed since.
#[test]
fn the_audit_says_when_the_rules_of_an_untested_route_changed() {
    let root = new_project("audit_rules", &["--db", "sqlite"]);
    let said = "rules of `UpdateOrder` changed (`quantity`); no test calls `";
    let (out, code) = balise(&root, &["audit"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Called by no test:"), "{out}");
    assert!(out.contains("update"), "{out}");
    assert!(
        !out.contains("rules of `"),
        "a first audit says nothing: {out}"
    );

    // `UpdateOrder` tightens `quantity` (a model's rule would need a migration, and the tests
    // would stop); no test calls the route.
    let api = root.join("src/orders/api.rs");
    let text = std::fs::read_to_string(&api).unwrap();
    let tightened = text.replace(
        "    pub quantity: Patch<u32>,",
        "    #[input(max = 20)]\n    pub quantity: Patch<u32>,",
    );
    assert_ne!(text, tightened);
    std::fs::write(&api, tightened).unwrap();
    let (out, code) = balise(&root, &["audit"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(said), "{out}");
    assert!(out.contains("(1 with changed rules)"), "{out}");
    let (out, _) = balise(&root, &["audit", "--json"], false);
    assert!(!out.contains("untested_changed"), "said once: {out}");

    // Nothing changed since: only the old line.
    let (out, _) = balise(&root, &["audit"], false);
    assert!(out.contains("Called by no test:"), "{out}");
    assert!(!out.contains("rules of `"), "{out}");
    assert!(!out.contains("with changed rules"), "{out}");
}

/// A whole number of JSON.
fn whole(value: Option<&Value>) -> Option<u64> {
    match value? {
        Value::Number(json::Number::Unsigned(n)) => Some(*n),
        Value::Number(json::Number::Integer(n)) => u64::try_from(*n).ok(),
        _ => None,
    }
}

/// A finding on a large table: `balise fix` adds the index it needs, with the migration;
/// one accepted waits for its decision; the user's baseline knows the others, until fixed.
#[test]
fn findings_are_fixed_accepted_or_known() {
    let root = new_project("findings", &["--db", "sqlite"]);
    let model = root.join("src/orders/model.rs");
    let text = std::fs::read_to_string(&model).unwrap();
    let text = text.replace(
        "#[model(public)]",
        "#[model(public, expected_rows = \"1M\")]",
    );
    std::fs::write(&model, text).unwrap();
    std::fs::create_dir_all(root.join("src/lookups")).unwrap();
    let route = |extra: &str| {
        format!(
            r#"use balise::prelude::*;

use crate::orders::model::Order;

#[get("/lookups")]
async fn lookups(db: Db) -> Result<NoContent> {{
    Order::query().filter(|o| o.quantity.eq(3)).limit(5).all(db).await?;
    Order::query()
        .filter(|o| o.note.is_null())
        .accept(PERF0007, "orders without a note, read once a day")
        .limit(5)
        .all(db)
        .await?;
{extra}    Ok(NoContent)
}}
"#
        )
    };
    std::fs::write(root.join("src/lookups/mod.rs"), route("")).unwrap();
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    std::fs::write(root.join("src/main.rs"), format!("mod lookups;\n{main}")).unwrap();

    let found = |out: &str| -> Vec<(String, u64)> {
        items(&json_of(out), "diagnostics")
            .iter()
            .filter(|d| field(d, "file") == Some(&Value::Text("src/lookups/mod.rs".into())))
            .filter_map(|d| match field(d, "code") {
                Some(Value::Text(code)) => Some((code.clone(), whole(field(d, "line"))?)),
                _ => None,
            })
            .collect()
    };
    // The query without an index is a warning; the one accepted is not, and waits.
    let (out, code) = balise(&root, &["check", "--json"], false);
    assert_eq!(code, 0, "{out}");
    assert_eq!(found(&out), [("PERF0007".to_string(), 7)], "{out}");
    assert!(
        items(&json_of(&out), "waiting").contains(&Value::Text("lookups::lookups.PERF0007".into())),
        "{out}"
    );

    // Fixed: the index on the model, and in the draft migration.
    let (out, code) = balise(&root, &["fix", "PERF0007"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("`#[index(quantity)]` added to `Order`"),
        "{out}"
    );
    // The list of the template, kept in a variable, sorts every order: its index too.
    assert!(
        out.contains("`#[index(created_at, id)]` added to `Order`"),
        "{out}"
    );
    assert!(
        std::fs::read_to_string(&model)
            .unwrap()
            .contains("#[index(quantity)]\n#[index(created_at, id)]\npub struct Order")
    );
    let draft = std::fs::read_to_string(root.join("migrations/draft/up.sql")).unwrap();
    assert!(draft.contains("quantity"), "{draft}");
    let (out, code) = balise(&root, &["check", "--json"], false);
    assert_eq!(code, 0, "{out}");
    assert!(found(&out).is_empty(), "{out}");

    // Known: recorded by the user, in a terminal only.
    let contact = "    Order::query().filter(|o| o.contact.eq(\"a@b.c\".to_string())).limit(5).all(db).await?;\n";
    std::fs::write(root.join("src/lookups/mod.rs"), route(contact)).unwrap();
    let (out, code) = balise(&root, &["check", "--baseline"], false);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("CLI0009"), "{out}");
    let (out, code) = balise(&root, &["check", "--baseline"], true);
    assert_eq!(code, 0, "{out}");
    let baseline = std::fs::read_to_string(root.join("perf-baseline.toml")).unwrap();
    assert!(
        baseline.contains("key = \"PERF0007 lookups::lookups src/lookups/mod.rs\""),
        "{baseline}"
    );
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("0 warnings · 1 known finding"), "{out}");
    // Fixed, it leaves the baseline.
    std::fs::write(root.join("src/lookups/mod.rs"), route("")).unwrap();
    let (out, code) = balise(&root, &["check"], false);
    assert_eq!(code, 0, "{out}");
    let baseline = std::fs::read_to_string(root.join("perf-baseline.toml")).unwrap();
    assert!(!baseline.contains("lookups::lookups"), "{baseline}");
}

/// Every crate that registers settings is one the CLI links, so that it reads a project's
/// `balise.toml` as the app does. A module that declares its settings elsewhere than in
/// `balise-settings`, which the CLI links, would make `balise build` refuse them.
#[test]
fn the_cli_links_every_crate_that_registers_settings() {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let manifest = std::fs::read_to_string(crates.join("balise-cli/Cargo.toml")).unwrap();
    let linked = |name: &str| {
        manifest.lines().any(|line| {
            line.starts_with(name) && line[name.len()..].trim_start().starts_with(['=', '.'])
        })
    };
    let mut registering = Vec::new();
    for entry in std::fs::read_dir(&crates).unwrap() {
        let dir = entry.unwrap().path();
        let mut sources = vec![dir.join("src")];
        while let Some(path) = sources.pop() {
            let Ok(entries) = std::fs::read_dir(&path) else {
                continue;
            };
            for entry in entries {
                let path = entry.unwrap().path();
                match path.extension().and_then(|e| e.to_str()) {
                    _ if path.is_dir() => sources.push(path),
                    // The derive writes the registration into the app, which the CLI does not read.
                    Some("rs")
                        if dir.file_name().is_some_and(|name| name != "balise-macros")
                            && std::fs::read_to_string(&path)
                                .unwrap()
                                .contains("__register_setting!(") =>
                    {
                        registering.push(dir.file_name().unwrap().to_string_lossy().to_string());
                    }
                    _ => {}
                }
            }
        }
    }
    registering.sort();
    registering.dedup();
    // The macro's own definition is in the core, which the CLI links.
    assert!(
        registering.contains(&"balise-settings".to_string()),
        "{registering:?}"
    );
    let unlinked: Vec<_> = registering.iter().filter(|name| !linked(name)).collect();
    assert!(
        unlinked.is_empty(),
        "balise-cli does not link {unlinked:?}, which register settings: `balise build` would \
         refuse them in a balise.toml (CFG0001). Declare the settings in `balise-settings`, or link \
         the crate in crates/balise-cli/Cargo.toml"
    );
    // The facade's optional modules: each one's settings are known to the CLI.
    let facade = std::fs::read_to_string(crates.join("balise/Cargo.toml")).unwrap();
    for module in ["auth", "mail", "http"] {
        assert!(facade.contains(&format!("dep:balise-{module}")), "{module}");
    }
}

/// A command of the app declared in `src/orders/`: what it prints is its arguments, and
/// with `--fail` it fails.
fn with_a_command(root: &Path) {
    let path = root.join("src/orders/mod.rs");
    let code = std::fs::read_to_string(&path).unwrap();
    let command = r#"
#[derive(CommandArgs)]
pub struct Echo {
    /// What to say.
    word: String,
    /// Say it on stderr too, then fail.
    fail: bool,
    /// Said after the word.
    also: Vec<String>,
}

/// Says a word back.
#[balise::command]
async fn echo(args: Echo, db: Db, console: balise::Console) -> Result<()> {
    let orders = Order::query().count(db).await?;
    console.line(format!("{} {:?}, {orders} orders", args.word, args.also));
    match args.fail {
        true => Err(OrderError::Cancelled.into()),
        false => Ok(()),
    }
}
"#;
    std::fs::write(path, code + command).unwrap();
}

/// `balise run`: what follows the name is the command's, as are its output and its exit
/// code, at the command line and as a tool; `introspect` shows it.
#[test]
fn a_command_of_the_app_is_run_and_shown() {
    let root = new_project("run", &["--db", "sqlite"]);
    with_a_command(&root);
    // A command applies no migration: the dataset gives the dev database its tables.
    let (out, code) = balise(&root, &["seed", "dev"], false);
    assert_eq!(code, 0, "{out}");

    let (out, code) = balise(&root, &["run"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("Commands of the app") && out.contains("echo"),
        "{out}"
    );

    let given = ["run", "echo", "--also=--json", "--", "--help"];
    let (out, code) = balise(&root, &given, false);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out, "exit_code: 0\nstdout:\n--help [\"--json\"], 20 orders");

    // `--json` before the name is `balise`'s.
    let (out, code) = balise(&root, &["run", "--json", "echo", "hi", "--fail"], false);
    assert_eq!(code, 1, "{out}");
    let value = json_of(&out);
    assert_eq!(
        field(&value, "exit_code"),
        Some(&Value::Number(json::Number::Integer(1))),
        "{out}"
    );
    assert_eq!(
        field(&value, "stdout"),
        Some(&Value::Text("hi [], 20 orders\n".into())),
        "{out}"
    );
    assert!(out.contains("ORD0001"), "{out}");

    let result = mcp_call(&root, "run", r#"{"name":"echo","arguments":["hi"]}"#);
    assert_eq!(
        mcp_text(&result),
        "exit_code: 0\nstdout:\nhi [], 20 orders",
        "{result:?}"
    );

    // At the command line, the command writes to the terminal itself, from the project's
    // root even when asked from a folder of it.
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_balise-cli"))
        .args(["run", "echo", "--json", "--fail"])
        .current_dir(root.join("src"))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(output.stdout.is_empty(), "{:?}", output.stdout);
    assert!(stderr.contains("CFG0019"), "{stderr}");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_balise-cli"))
        .args(["run", "echo", "hi"])
        .current_dir(root.join("src"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "hi [], 20 orders\n"
    );

    let (out, code) = balise(&root, &["introspect"], false);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("command ./app echo <word> [--fail] [--also <text>]…  Says a word back.  src/orders/mod.rs:"),
        "{out}"
    );
    let (out, _) = balise(&root, &["introspect", "--resource", "orders"], false);
    assert!(out.contains("\nCommands\n  ./app echo <word>"), "{out}");
    assert!(out.contains("\n    Says a word back.\n"), "{out}");
    let result = mcp_call(&root, "introspect", "{}");
    assert!(
        mcp_text(&result).contains("./app echo <word>"),
        "{result:?}"
    );
}
