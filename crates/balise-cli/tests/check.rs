//! `balise check` on generated projects: a clean one passes, and the mistakes Balise knows
//! come out with their codes, where the fix goes.

mod support;

use std::path::{Path, PathBuf};
use std::sync::Once;

use balise_cli::{Context, Machine, run};

/// A machine with Rust, or with nothing.
struct Fake {
    rust: bool,
}

impl Machine for Fake {
    fn installed(&self, program: &str) -> bool {
        self.rust && program == "cargo"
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
        _: &str,
        _: &[&str],
        _: &Path,
        _: &[(String, String)],
    ) -> Result<String, String> {
        Ok(String::new())
    }
}

const RUST: Fake = Fake { rust: true };

fn balise(cwd: &Path, args: &[&str], machine: &Fake) -> (String, u8) {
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

/// A new project without the example, in a folder named after the test. Projects share
/// one target folder, so that Balise compiles once.
fn project(test: &str) -> PathBuf {
    project_with(test, &["--no-example"])
}

fn project_with(test: &str, options: &[&str]) -> PathBuf {
    static TARGET: Once = Once::new();
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    TARGET.call_once(|| {
        // SAFETY: set once, before any test of this file runs cargo.
        unsafe { std::env::set_var("CARGO_TARGET_DIR", workspace.join("target/new-projects")) };
    });
    let cwd = support::temp("balise-check-tests").join(test);
    let _ = std::fs::remove_dir_all(&cwd);
    std::fs::create_dir_all(&cwd).unwrap();
    // One name per project: in a shared target folder, cargo tells packages by their name.
    let name = format!("app_{test}");
    let mut args = vec![
        "new",
        &name,
        "--no-front",
        "--balise-path",
        workspace.to_str().unwrap(),
    ];
    args.extend(options);
    let (out, code) = balise(&cwd, &args, &RUST);
    assert_eq!(code, 0, "{out}");
    cwd.join(name)
}

/// Adds `src/bad.rs` to the project, declared first in `main.rs`.
fn add(root: &Path, code: &str) {
    std::fs::write(root.join("src/bad.rs"), code).unwrap();
    let main = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
    if !main.starts_with("mod bad;") {
        std::fs::write(root.join("src/main.rs"), format!("mod bad;\n{main}")).unwrap();
    }
}

/// The codes and lines `balise check --json` reports.
fn found(root: &Path) -> Vec<(String, usize)> {
    let (out, code) = balise(root, &["check", "--json"], &RUST);
    assert_eq!(code, 1, "{out}");
    let value = balise_core::json::parse(out.as_bytes()).unwrap();
    let checked = balise_cli::check::Checked::from_value(&value).unwrap();
    checked
        .diagnostics
        .into_iter()
        .filter(|d| d.code != "dead_code")
        .map(|d| (d.code, d.line))
        .collect()
}

#[test]
fn a_new_project_passes() {
    let root = project_with("clean", &[]);
    let (out, code) = balise(&root, &["check"], &RUST);
    assert_eq!((out.as_str(), code), ("✓ 0 errors · 0 warnings", 0));
}

#[test]
fn the_production_build_is_compiled() {
    let root = project("production");
    // E0515, in code that neither `dev` nor the tests compile.
    add(
        &root,
        r#"#[cfg(not(any(test, feature = "dev")))]
pub fn leak() -> &'static str {
    let owned = String::new();
    &owned
}

#[cfg(any(test, feature = "dev"))]
pub fn leak() -> &'static str {
    ""
}

#[allow(dead_code)]
fn used() -> &'static str {
    leak()
}
"#,
    );
    let (out, code) = balise(&root, &["check", "--json"], &RUST);
    assert_eq!(code, 1, "{out}");
    let value = balise_core::json::parse(out.as_bytes()).unwrap();
    let checked = balise_cli::check::Checked::from_value(&value).unwrap();
    let errors: Vec<_> = checked
        .diagnostics
        .iter()
        .filter(|d| d.code == "E0515")
        .collect();
    assert_eq!(errors.len(), 1, "{out}");
    assert_eq!(errors[0].line, 4);
}

#[test]
fn code_only_dev_compiles_does_not_fail_the_production_build() {
    let root = project("dev_only");
    add(
        &root,
        r#"#[cfg(feature = "dev")]
#[allow(dead_code)]
pub fn only_in_dev() -> u32 {
    1
}
"#,
    );
    let (out, code) = balise(&root, &["check"], &RUST);
    assert_eq!((out.as_str(), code), ("✓ 0 errors · 0 warnings", 0));
}

#[test]
fn names_and_parameters_balise_knows() {
    let root = project("names");
    add(
        &root,
        r#"use balise::prelude::*;

#[derive(Output)]
struct Hello {
    text: String,
}

#[get("/json")]
async fn json(body: Json<u32>) -> Hello {
    Hello { text: String::new() }
}

#[get("/file")]
async fn file(_file: std::fs::File) -> Hello {
    Hello { text: private::secret() }
}

mod private {
    fn secret() -> String {
        String::new()
    }
}
"#,
    );
    std::fs::create_dir_all(root.join("src/lost")).unwrap();
    std::fs::write(root.join("src/lost/mod.rs"), "").unwrap();
    let found = found(&root);
    for expected in [
        ("CMP0006", 9),
        ("CMP0006", 14),
        ("CMP0023", 15),
        ("CMP0020", 1),
    ] {
        let expected = (expected.0.to_string(), expected.1);
        assert!(found.contains(&expected), "{expected:?} in {found:?}");
    }
    // Balise's `Json` is a document of a model: as a parameter, Axum's habit, with its fix.
    let (out, _) = balise(&root, &["check"], &RUST);
    assert!(
        out.contains("error CMP0006  `balise::Json<u32>` cannot be a handler parameter\n"),
        "{out}"
    );
    assert!(
        out.contains("fix: Take a request's body as `Body<T>`, where `T` derives `Input`"),
        "{out}"
    );
    // The type resolves now: the parameter it names is unused, rustc says.
    assert!(out.ends_with("✗ 4 errors · 1 warning"), "{out}");
}

/// The queries of the code, read against the models without a database: indexes as the
/// declared sizes rank them, raw SQL against the schema, and a task that captures the
/// request's `db`.
#[test]
fn queries_are_read_against_the_models() {
    let root = project("queries");
    add(
        &root,
        r#"use balise::prelude::*;

use crate::users::model::User;

#[derive(Model)]
#[model(public, expected_rows = "1M")]
pub struct Visit {
    pub id: VisitId,
    pub path: String,
    pub created_at: DateTime,
}

#[derive(Model)]
#[model(public)]
pub struct Note {
    pub id: NoteId,
    pub title: String,
}

#[derive(Model)]
#[model(public, expected_rows = "300")]
pub struct Country {
    pub id: CountryId,
    pub name: String,
}

#[derive(Model)]
#[model(owned_by = User)]
pub struct Bookmark {
    pub id: BookmarkId,
    pub user: BelongsTo<User>,
    pub url: String,
}

#[derive(Row)]
pub struct Count {
    pub n: i64,
}

#[get("/visits")]
async fn visits(db: Db, page: PageParams) -> Result<NoContent> {
    let _ = Visit::query().filter(|v| v.path.eq("/".to_string())).limit(5).all(db).await?;
    let _ = Visit::query().page_numbered(db, page).await?;
    let _ = Note::query().filter(|n| n.title.eq("a".to_string())).limit(5).all(db).await?;
    let _ = Country::query().filter(|c| c.name.eq("France".to_string())).limit(5).all(db).await?;
    let _: Vec<Count> = db.sql("SELECT count(*) AS n FROM visitz", ()).await?;
    let _ = db.execute("UPDATE visits SET path = $1 WHERE id = $2", ("/".to_string(),)).await?;
    let _: Vec<Count> = db.sql("SELECT count(*) AS n FROM bookmarks", ()).await?;
    let _: Vec<Count> = db
        .raw_unscoped("a count of every bookmark")
        .sql("SELECT count(*) AS n FROM bookmarks", ())
        .await?;
    balise::spawn(async move || {
        let _ = Visit::query().count(db).await?;
        Ok(())
    });
    Ok(NoContent)
}
"#,
    );
    // The draft migration the new models need is not the point.
    let found: Vec<(String, usize)> = found(&root)
        .into_iter()
        .filter(|(code, _)| code != "DB0004")
        .collect();
    for expected in [
        ("PERF0007", 42),
        ("PERF0009", 43),
        ("DB0035", 46),
        ("DB0036", 47),
        ("DB0037", 48),
        ("CMP0051", 54),
    ] {
        let expected = (expected.0.to_string(), expected.1);
        assert!(found.contains(&expected), "{expected:?} in {found:?}");
    }
    // A small table says nothing; one of no declared size is a candidate.
    assert!(
        !found
            .iter()
            .any(|(code, line)| code == "PERF0007" && *line != 42),
        "{found:?}"
    );
    let (out, _) = balise(&root, &["check"], &RUST);
    assert!(
        out.contains("warning PERF0007  This query on `visits` reads every row for a filter on `path`: no index serves it"),
        "{out}"
    );
    assert!(
        out.contains("fix: Add `#[index(path)]` to `Visit` (src/bad.rs:"),
        "{out}"
    );
    assert!(
        out.contains("note: 1 query reads a whole table without an index, on tables of no declared size (`PERF0007`):\n  src/bad.rs:44 "),
        "{out}"
    );
    // Its index, and the size of a table as a fact, never a way to silence it.
    assert!(out.contains(": Add `#[index("), "{out}");
    assert!(out.contains("never a way to silence the note"), "{out}");
    let (json, _) = balise(&root, &["check", "--json"], &RUST);
    let value = balise_core::json::parse(json.as_bytes()).unwrap();
    let checked = balise_cli::check::Checked::from_value(&value).unwrap();
    let candidates: Vec<(String, usize)> = checked
        .candidates
        .into_iter()
        .map(|d| (d.code, d.line))
        .collect();
    assert_eq!(candidates, [("PERF0007".to_string(), 44)]);
}

/// Names from other frameworks, by kind: each one says what to write instead, and nothing
/// else in the file is mistaken for one.
#[test]
fn names_from_other_frameworks_say_what_to_write() {
    let root = project("traps");
    add(
        &root,
        r#"use balise::prelude::*;

#[derive(Output)]
struct Hello {
    n: u32,
}

#[derive(Input, Validate)]
struct New {
    #[validate(length(min = 1))]
    name: String,
}

#[get("/a/{id}")]
async fn a(Path(id): Path<u32>) -> Hello {
    tracing::info!("x");
    info!("y");
    Hello { n: id }
}

#[get("/b/{id}")]
async fn b(id: Path<u32>, ext: Extension<u32>) -> Hello {
    let n = id.into_inner();
    let m = id.0;
    Hello { n: n + m }
}

#[handler]
#[post("/c")]
async fn c(_body: Body<New>) -> Hello {
    let error = 1;
    Hello { n: error }
}

// As if Axum were a dependency: its types exist, and Balise does not take them.
mod axum {
    pub struct Json<T>(pub T);
}

#[post("/d")]
async fn d(_body: axum::Json<u32>) -> Hello {
    Hello { n: 1 }
}
"#,
    );
    let found = found(&root);
    for line in [8, 10, 15, 16, 17, 22, 23, 24, 28] {
        let expected = ("CMP0021".to_string(), line);
        assert!(found.contains(&expected), "{expected:?} in {found:?}");
    }
    let (out, _) = balise(&root, &["check"], &RUST);
    for expected in [
        "error CMP0021  Balise has no `#[derive(Validate)]`: it comes from validator\n",
        "error CMP0021  Balise has no `#[validate]`: it comes from validator\n",
        "error CMP0021  Balise has no `Path(…)`: it comes from Axum and Actix Web\n",
        "error CMP0021  Balise has no `tracing`: it comes from tracing\n",
        "error CMP0021  Balise has no `info!`: it comes from tracing and the `log` crate\n",
        "error CMP0021  Balise has no `Extension`: it comes from Axum\n",
        "error CMP0021  Balise has no `into_inner()`: it comes from Axum and Actix Web\n",
        "error CMP0021  Balise has no `.0`: it comes from Axum and Actix Web\n",
        "error CMP0021  Balise has no `#[handler]`: it comes from Poem and Salvo\n",
    ] {
        assert!(out.contains(expected), "{expected} in {out}");
    }
    // A type Balise does not take keeps its code, with the trap's fix.
    assert!(
        out.contains("error CMP0006  `bad::axum::Json<u32>` cannot be a handler parameter\n"),
        "{out}"
    );
    assert!(
        out.contains("fix: Take a request's body as `Body<T>`, where `T` derives `Input`"),
        "{out}"
    );
    // Nothing else: `error` is a variable of the handler, never the trap `error!`.
    assert!(out.ends_with("✗ 10 errors · 0 warnings"), "{out}");
}

/// A field of a new row that has a default, or that Balise fills in: set after the struct,
/// or left out.
#[test]
fn a_new_row_says_how_to_set_its_defaults() {
    let root = project("new_row");
    add(
        &root,
        r#"use balise::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
pub enum Status {
    Pending,
    Paid,
}

#[derive(Input, Output, Debug, Clone)]
pub struct Place {
    pub city: String,
}

#[derive(Model)]
#[model(public)]
pub struct Ticket {
    pub id: TicketId,
    pub title: String,
    #[field(default = Status::Pending)]
    pub status: Status,
    pub price: f64,
    pub place: Json<Place>,
    pub created_at: DateTime,
}

pub fn new_ticket() -> (NewTicket, NewTicket) {
    let paid = NewTicket {
        title: String::new(),
        price: 0.0,
        place: Json(Place { city: String::new() }),
        status: Status::Paid,
    };
    let dated = NewTicket {
        title: String::new(),
        price: 0.0,
        place: Json(Place { city: String::new() }),
        created_at: DateTime::now(),
    };
    (paid, dated)
}
"#,
    );
    let found = found(&root);
    // A document of the framework is never taken for Axum's `Json`.
    assert!(
        !found.iter().any(|(code, _)| code == "CMP0021"),
        "{found:?}"
    );
    for expected in [("CMP0037", 31), ("CMP0037", 37)] {
        let expected = (expected.0.to_string(), expected.1);
        assert!(found.contains(&expected), "{expected:?} in {found:?}");
    }
    let (out, _) = balise(&root, &["check"], &RUST);
    assert!(
        out.contains(
            "error CMP0037  `NewTicket` has no field `status`: it has a default
"
        ),
        "{out}"
    );
    assert!(
        out.contains("fix: Set it after the struct: `NewTicket { … }.with_status(value)`."),
        "{out}"
    );
    assert!(
        out.contains(
            "error CMP0037  `NewTicket` has no field `created_at`: Balise fills it in
"
        ),
        "{out}"
    );

    // Once it builds, an amount stored as a floating-point number is a warning, at its field.
    let fixed = std::fs::read_to_string(root.join("src/bad.rs"))
        .unwrap()
        .replace("        status: Status::Paid,\n", "")
        .replace("        created_at: DateTime::now(),\n", "");
    std::fs::write(root.join("src/bad.rs"), fixed).unwrap();
    // The project has no migration for it yet (`DB0004`), which this test leaves.
    let (out, _) = balise(&root, &["check"], &RUST);
    assert!(
        out.contains("warning CMP0042  `Ticket.price` holds an amount as a floating-point number"),
        "{out}"
    );
    assert!(out.contains("at src/bad.rs:21"), "{out}");
    assert!(
        out.contains("fix: Store it as an integer in minor units: `price_cents: i64`"),
        "{out}"
    );
}

#[test]
fn state_logs_and_threads_go_through_balise() {
    let root = project("lints");
    add(
        &root,
        r#"use balise::prelude::*;

static COUNT: std::sync::Mutex<u32> = std::sync::Mutex::new(0);
static mut OTHER: u32 = 0;

#[derive(Output)]
struct Hello {
    text: String,
}

#[get("/print")]
async fn print() -> Hello {
    println!("{:?}", COUNT.lock());
    let _ = std::thread::spawn(|| ());
    Hello { text: String::new() }
}
"#,
    );
    let found = found(&root);
    for expected in [
        ("CMP0024", 3),
        ("CMP0024", 4),
        ("CMP0025", 13),
        ("CMP0026", 14),
    ] {
        let expected = (expected.0.to_string(), expected.1);
        assert!(found.contains(&expected), "{expected:?} in {found:?}");
    }
}

#[test]
fn a_borrowed_owner_is_passed_by_value() {
    let root = project("borrowed_owner");
    add(
        &root,
        r#"use balise::prelude::*;

use crate::users::model::{User, UserId};

#[derive(Model)]
#[model(owned_by = User)]
pub struct Bookmark {
    pub id: BookmarkId,
    pub user: BelongsTo<User>,
}

pub fn borrowed(owner: Owner<User>) {
    let _ = Bookmark::owned_by(&owner);
}

pub fn a_parameter(owner: &Owner<User>) {
    let _ = Bookmark::owned_by(owner);
}

pub fn a_factory(owner: Owner<User>) {
    #[cfg(any(test, feature = "dev"))]
    let _ = Bookmark::fake().owned_by(&owner);
}

pub fn an_id(id: UserId) {
    let _ = Bookmark::owned_by(id);
}

pub fn a_text(text: String) {
    let _ = Bookmark::owned_by(text);
}
"#,
    );
    let found = found(&root);
    for expected in [
        ("CMP0067", 13),
        ("CMP0067", 17),
        ("CMP0067", 22),
        ("E0277", 26),
        ("E0277", 30),
    ] {
        let expected = (expected.0.to_string(), expected.1);
        assert!(found.contains(&expected), "{expected:?} in {found:?}");
    }
    let (out, _) = balise(&root, &["check"], &RUST);
    assert!(
        out.contains(
            "error CMP0067  `owned_by` takes an `Owner` by value, not a reference to it\n"
        ),
        "{out}"
    );
    assert!(out.contains("fix: Pass the owner without the `&`"), "{out}");
}

#[test]
fn a_value_kept_across_an_await_is_shown_where_it_is_declared() {
    let root = project("send");
    add(
        &root,
        r#"use balise::prelude::*;

#[derive(Output)]
struct Hello {
    text: String,
}

#[get("/rc")]
async fn rc() -> Hello {
    let shared = std::rc::Rc::new(1);
    let _ = balise::blocking(|| Ok::<(), balise::Error>(())).await;
    Hello { text: format!("{shared}") }
}
"#,
    );
    assert_eq!(found(&root), [("CMP0022".to_string(), 10)]);
    let (out, _) = balise(&root, &["check"], &RUST);
    assert!(
        out.contains("error CMP0022  `shared` is kept across an `.await`, and its type `std::rc::Rc<i32>` cannot move between threads\n      at src/bad.rs:10 in bad::rc\n"),
        "{out}"
    );
}

#[test]
fn without_rust_or_docker_nothing_compiles() {
    let root = project("nothing");
    let (out, code) = balise(&root, &["check"], &Fake { rust: false });
    assert_eq!(code, 1);
    assert!(
        out.starts_with("CLI0013: `balise check` needs Rust or Docker"),
        "{out}"
    );
}

#[test]
fn rust_codes_are_explained_by_rustc() {
    let (out, code) = balise(Path::new("."), &["explain", "e0308"], &RUST);
    assert_eq!(code, 0);
    assert!(
        out.starts_with("E0308  (explained by rustc)\n\nExpected type did not match"),
        "{out}"
    );
}

/// Runs `balise audit --hook` with the hook's JSON on standard input; returns the exit code
/// and what it wrote for the agent.
fn hook(root: &Path, input: &str) -> (u8, String) {
    let args: Vec<String> = ["audit", "--hook"].iter().map(|a| a.to_string()).collect();
    let mut input = input.as_bytes();
    let mut said = Vec::new();
    let mut context = Context {
        cwd: root.to_path_buf(),
        interactive: false,
        input: &mut input,
        output: &mut said,
        color: false,
        machine: &RUST,
        passthrough: false,
    };
    let (out, code) = run(&args, &mut context);
    assert_eq!(out, "");
    (code, String::from_utf8(said).unwrap())
}

#[test]
fn the_end_of_task_hook_blocks_once_on_what_is_left() {
    // On SQLite, the tests the audit runs need no container.
    let root = project_with("hook", &["--no-example", "--db", "sqlite"]);
    add(
        &root,
        "use balise::prelude::*;\n\n#[get(\"/n\")]\nasync fn n() -> NoContent {\n    let n: u32 = \"a\";\n    NoContent\n}\n",
    );
    let (code, said) = hook(
        &root,
        r#"{"hook_event_name":"Stop","stop_hook_active":false}"#,
    );
    assert_eq!(code, 2);
    assert!(
        said.starts_with("balise check: 1 error · 0 warnings left. Fix them before finishing:\n\nerror E0308 at src/bad.rs:5 in bad::n: mismatched types\n"),
        "{said}"
    );
    // Blocked once already: the agent may finish.
    let (code, said) = hook(
        &root,
        r#"{"hook_event_name":"Stop","stop_hook_active":true}"#,
    );
    assert_eq!((code, said.as_str()), (0, ""));
    let (code, said) = hook(&root, r#"{"hook_event_name":"PostToolUse"}"#);
    assert_eq!((code, said.as_str()), (0, ""));
    std::fs::write(
        root.join("src/bad.rs"),
        "use balise::prelude::*;\n\n#[get(\"/n\")]\nasync fn n() -> NoContent {\n    NoContent\n}\n",
    )
    .unwrap();
    let (code, said) = hook(
        &root,
        r#"{"hook_event_name":"Stop","stop_hook_active":false}"#,
    );
    assert_eq!((code, said.as_str()), (0, ""));
}

#[test]
fn an_invalid_upsert_key_names_its_fields_and_fix() {
    let root = project("upsert_key");
    add(
        &root,
        r#"use balise::prelude::*;

#[derive(Model)]
#[model(public)]
pub struct User {
    pub id: UserId,
    #[field(unique)]
    pub email: String,
}

#[derive(Model)]
#[model(public)]
pub struct Property {
    pub id: PropertyId,
    pub name: String,
}

#[derive(Model)]
#[model(owned_by = User)]
#[unique(property)]
pub struct PropertyBudget {
    pub id: PropertyBudgetId,
    pub user: BelongsTo<User>,
    pub property: BelongsTo<Property>,
    pub amount: i64,
}

#[derive(Model)]
#[model(public)]
#[unique(property, when(is_cover = true))]
pub struct Photo {
    pub id: PhotoId,
    pub property: BelongsTo<Property>,
    pub is_cover: bool,
}

pub async fn set_budget(db: Db, new: NewPropertyBudget) -> Result<PropertyBudget> {
    PropertyBudget::upsert(db, new, |b| b.property).await
}

pub async fn set_cover(db: Db, new: NewPhoto) -> Result<Photo> {
    Photo::upsert(db, new, |p| p.property).await
}
"#,
    );
    let (out, code) = balise(&root, &["check"], &RUST);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains(
            "error CMP0065  `PropertyBudget::upsert` is on `user` and `property`, which no unique key of `PropertyBudget` has"
        ),
        "{out}"
    );
    assert!(
        out.contains(
            "fix: Declare the key on the model, `#[unique(user, property)]`, or upsert on a key it has."
        ),
        "{out}"
    );
    assert!(
        out.contains(
            "error CMP0065  `Photo::upsert` is on `property`, which no unique key of `Photo` has"
        ),
        "{out}"
    );
    assert!(
        out.contains(
            "fix: A partial key (`when(…)`) cannot be an upsert key: insert, or read the row by its condition and update it, or declare a full `#[unique(property)]`."
        ),
        "{out}"
    );
}
