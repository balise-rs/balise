//! `balise check`: compiles the project with clippy, which also applies the project's lints,
//! and shows each diagnostic as Balise shows its errors, rewritten when Balise recognizes
//! it. Errors come first, then warnings, then one summary line.
//!
//! It compiles in its own `target/check` folder, so that it never waits for the build of
//! `balise dev`: first the project with `dev` and its tests, then the production build, with
//! neither (code under `cfg(not(any(test, feature = "dev")))` compiles only there). Cargo
//! keeps each set of features apart in the folder, so one pass never rebuilds the other's.

mod diagnostic;
pub mod draft;
mod enrich;
mod front;
pub mod queries;
mod raw_sql;
pub mod render;
mod settings;
pub(crate) mod source;

use std::path::Path;
use std::process::Command;

use balise_core::error_codes::{
    CMP0027, CMP0042, CMP0054, DB0004, DB0011, DEV0015, DEV0019, DEV0022,
};
use balise_core::json::{self, Number, Value};

use crate::baseline::Source;
use crate::{Failure, client, project};

pub use crate::node::Runner;
pub use diagnostic::{Diagnostic, Severity, is_rustc_code};
pub use front::is_typescript_code;

/// What a check found, and what it did: the client it wrote.
pub struct Checked {
    pub diagnostics: Vec<Diagnostic>,
    /// Queries that read a whole table without a declared size: neither errors nor
    /// warnings, counted in a note, listed in the JSON.
    pub candidates: Vec<Diagnostic>,
    /// The decisions pending that the user takes, by id: told to the agent, never a failure
    /// but with `--ci`.
    pub waiting: Vec<String>,
    pub notes: Vec<String>,
    /// The `PERF` warnings `perf-baseline.toml` knows: counted on the last line.
    pub known: usize,
    /// The models that declare no `expected_rows`, by name.
    pub unsized_models: Vec<String>,
}

impl Checked {
    pub fn errors(&self) -> usize {
        self.count(Severity::Error)
    }

    pub fn warnings(&self) -> usize {
        self.count(Severity::Warning)
    }

    /// The diagnostic that says TypeScript did not run on the front end, if it did not.
    pub fn front_unchecked(&self) -> Option<&Diagnostic> {
        const CODES: [&str; 6] = [
            "DEV0034", "DEV0035", "DEV0036", "DEP0001", "DEP0002", "DEP0003",
        ];
        self.diagnostics
            .iter()
            .find(|d| CODES.contains(&d.code.as_str()))
    }

    fn count(&self, severity: Severity) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == severity)
            .count()
    }

    /// Whether the check fails: an error, or a warning with `--ci`.
    pub fn failed(&self, ci: bool) -> bool {
        self.errors() > 0 || (ci && self.warnings() > 0)
    }

    pub fn to_value(&self) -> Value {
        let count = |n: usize| Value::Number(Number::Unsigned(n as u64));
        Value::Object(vec![
            (
                "diagnostics".into(),
                Value::Array(self.diagnostics.iter().map(Diagnostic::to_value).collect()),
            ),
            (
                "candidates".into(),
                Value::Array(self.candidates.iter().map(Diagnostic::to_value).collect()),
            ),
            (
                "waiting".into(),
                Value::Array(self.waiting.iter().cloned().map(Value::Text).collect()),
            ),
            ("errors".into(), count(self.errors())),
            ("warnings".into(), count(self.warnings())),
            ("known".into(), count(self.known)),
            (
                "notes".into(),
                Value::Array(self.notes.iter().cloned().map(Value::Text).collect()),
            ),
            (
                "unsized_models".into(),
                Value::Array(
                    self.unsized_models
                        .iter()
                        .cloned()
                        .map(Value::Text)
                        .collect(),
                ),
            ),
        ])
    }

    /// Reads [`to_value`](Self::to_value)'s data back.
    pub fn from_value(value: &Value) -> Option<Checked> {
        let diagnostics = diagnostic::array(value, "diagnostics")
            .iter()
            .map(Diagnostic::from_value)
            .collect::<Option<_>>()?;
        let candidates = diagnostic::array(value, "candidates")
            .iter()
            .map(Diagnostic::from_value)
            .collect::<Option<_>>()?;
        let waiting = diagnostic::array(value, "waiting")
            .iter()
            .filter_map(crate::commands::routes::as_text)
            .map(str::to_string)
            .collect();
        let notes = diagnostic::array(value, "notes")
            .iter()
            .filter_map(crate::commands::routes::as_text)
            .map(str::to_string)
            .collect();
        let unsized_models = diagnostic::array(value, "unsized_models")
            .iter()
            .filter_map(crate::commands::routes::as_text)
            .map(str::to_string)
            .collect();
        Some(Checked {
            diagnostics,
            candidates,
            waiting,
            notes,
            known: crate::value::number(value, "known"),
            unsized_models,
        })
    }
}

/// Checks the project at `root` with the cargo of this machine, and its front end's
/// TypeScript where `typescript` runs it. With `ci`, also its formatting and the release
/// build.
pub fn run(root: &Path, ci: bool, typescript: &Runner) -> Result<Checked, Failure> {
    let target = project::target_dir(root).join("check");
    // The app is built with `dev` while clippy runs, in its own `target/`: the models, the
    // routes and the description are read from it.
    let building = crate::app::Building::start(root);
    let mut diagnostics = cargo(
        root,
        &target,
        &["clippy", "--all-targets", "--features", "dev"],
    )?;
    // The production build, as `balise build` compiles it: its errors were never seen by the
    // first pass. Only without errors: the first pass reports what both share.
    if diagnostics.iter().all(|d| d.severity != Severity::Error) {
        diagnostics.extend(cargo(root, &target, &["clippy"])?);
    }
    diagnostics.extend(source::undeclared_modules(root));
    diagnostics.extend(source::static_muts(root));
    diagnostics.extend(source::seeds_in_production(root));
    // The app builds only without errors.
    let builds = diagnostics.iter().all(|d| d.severity != Severity::Error);
    let app = match builds {
        true => match building.built("check") {
            Ok(app) => Some(app),
            Err(failure) => {
                diagnostics.push(from_failure(failure));
                None
            }
        },
        false => None,
    };
    diagnostics.extend(settings::unknown(root, app.as_ref()));
    let ask = |args: &[&str]| {
        app.as_ref().map(|app| {
            app.ask("check", args)
                .and_then(|answer| answer.json("check"))
        })
    };
    let schema = match project::has_orm(root) {
        true => match ask(&["schema"]) {
            Some(Ok(schema)) => Some(schema),
            Some(Err(failure)) => {
                diagnostics.push(from_failure(failure));
                None
            }
            None => None,
        },
        false => None,
    };
    if let Some(schema) = &schema {
        diagnostics.extend(migrations(root, ci, schema));
    }
    // The queries of the code, against the schema the app gives once it builds.
    let mut candidates = Vec::new();
    let mut accepted = Vec::new();
    let mut notes = Vec::new();
    let mut unsized_models = Vec::new();
    if project::has_orm(root) {
        let schema = schema.as_ref().map(queries::Schema::read);
        if let Some(schema) = &schema {
            unsized_models = schema
                .tables
                .iter()
                .filter(|table| table.expected_rows.is_none())
                .map(|table| table.model.clone())
                .collect();
        }
        let found = queries::check(root, schema.as_ref());
        diagnostics.extend(found.diagnostics);
        candidates = found.candidates;
        accepted = found.accepted;
        if !candidates.is_empty() {
            notes.push(candidates_note(&candidates));
        }
    }
    // The sensitive decisions pending: the budgets need the routes the app gives.
    let routes = ask(&["routes"]).and_then(Result::ok);
    let mut waiting = Vec::new();
    for pending in crate::decisions::pending(root, routes.as_ref(), &accepted) {
        let who = crate::decisions::who(root, pending.kind);
        // The user's to decide, said to them; a route without a guard is also said to the
        // agent, whoever approves.
        if who == "human" && !ci {
            waiting.push(pending.id.clone());
            if pending.unguarded.is_none() {
                continue;
            }
        }
        let fix = match (who, &pending.unguarded) {
            ("agent", None) => format!(
                "Decide it: `balise approve {} --reason \"…\"` with why it is right, or change the code so that there is nothing to decide.",
                pending.id
            ),
            (_, None) => "Ask the user to run `balise approve` in their terminal, or change the code so that there is nothing to decide.".to_string(),
            ("agent", Some(route)) => format!(
                "Put a guard on `{route}`, in the `mod.rs` of its module (`#[balise::guard]`), that checks who may read these rows. If everyone may (a public ranking), or if who may depends on the path (the owner of the shop it names), read through the parent, `Order::through(|o| o.shop).owned_by(&user)`, which needs no `all_owners`; if it cannot be, which a guard cannot read and the handler checks, approve it: `balise approve {} --reason \"…\"` with why.",
                pending.id
            ),
            (_, Some(route)) => format!(
                "Put a guard on `{route}`, in the `mod.rs` of its module (`#[balise::guard]`), that checks who may read these rows. If everyone may (a public ranking), or if who may depends on the path (the owner of the shop it names), read through the parent, `Order::through(|o| o.shop).owned_by(&user)`, which needs no `all_owners`; if it cannot be, which a guard cannot read and the handler checks, ask the user to run `balise approve` in their terminal (`{}`).",
                pending.id
            ),
        };
        let severity = match ci {
            true => Severity::Error,
            false => Severity::Warning,
        };
        let code = match pending.unguarded {
            Some(_) => DEV0022,
            None => DEV0019,
        };
        let mut diagnostic =
            Diagnostic::coded(severity, code, &[("what", &pending.what)], &[("fix", &fix)]);
        let (file, line) = pending
            .location
            .rsplit_once(':')
            .and_then(|(file, line)| Some((file.to_string(), line.parse().ok()?)))
            .unwrap_or((pending.location.clone(), 1));
        diagnostic.file = Some(file);
        diagnostic.line = line;
        diagnostic.column = 1;
        diagnostics.push(diagnostic);
    }
    if !waiting.is_empty() {
        notes.push(waiting_note(&waiting));
    }
    // The front end, against the app's description: its client, then what calls the API
    // by hand, against the description of the last build when this one fails, and
    // TypeScript's errors, once the client follows the API.
    if client::wanted(root) {
        let description = match (builds, &app) {
            (true, Some(app)) => match describe(root, app) {
                Ok(description) => Some(description),
                Err(failure) => {
                    diagnostics.push(from_failure(failure));
                    None
                }
            },
            // It builds, but the app could not be built: said above.
            (true, None) => None,
            (false, _) => {
                crate::commands::introspect::kept(root).map(|(description, _)| description)
            }
        };
        let description = description.unwrap_or(Value::Null);
        if builds && description != Value::Null {
            let (found, written) = generated_client(root, ci, &description);
            diagnostics.extend(found);
            notes.extend(written);
        }
        let base = match crate::value::text(&description, "base") {
            Some(base) => base.to_string(),
            None => project::config(root, &[]).api_base(),
        };
        let calls = balise_ts::calls(&description);
        let hooks = client::framework(root).is_some();
        diagnostics.extend(front::raw_calls(root, &base, &calls, hooks));
        diagnostics.extend(front::protections(root));
        if builds {
            let declarations = balise_ts::declarations(&description);
            diagnostics.extend(front::typescript(root, &declarations, &calls, typescript));
        }
    }
    if ci {
        diagnostics.extend(formatting(root)?);
        // Only what the release profile adds: the rest was just reported.
        if diagnostics.iter().all(|d| d.severity != Severity::Error) {
            diagnostics.extend(cargo(root, &target, &["build", "--release"])?);
        }
    }
    // Each target (the binary, its tests) reports the same diagnostic; one of Balise's is
    // said once per line (`Mutex<u32> = Mutex::new(0)` holds two `Mutex`).
    let mut unique: Vec<Diagnostic> = Vec::new();
    for d in diagnostics {
        let same = |other: &Diagnostic| {
            other.code == d.code
                && other.message == d.message
                && other.file == d.file
                && other.line == d.line
                && (other.column == d.column || d.code.starts_with("CMP"))
        };
        if !unique.iter().any(same) {
            unique.push(d);
        }
    }
    // Errors first, each group in the order of the files.
    unique.sort_by(|a, b| {
        (a.severity != Severity::Error, &a.file, a.line).cmp(&(
            b.severity != Severity::Error,
            &b.file,
            b.line,
        ))
    });
    // The `PERF` warnings of the baseline are known: counted, not shown. Once the app
    // builds, every query is read, and those not found any more leave it.
    let keys: Vec<String> = unique.iter().filter_map(baseline_key).collect();
    let mut known_flags = crate::baseline::known(root, Source::Check, &keys, builds).into_iter();
    let mut known = 0;
    unique.retain(|d| {
        let is_known = baseline_key(d).is_some() && known_flags.next() == Some(true);
        known += usize::from(is_known);
        !is_known
    });
    Ok(Checked {
        diagnostics: unique,
        candidates,
        waiting,
        notes,
        known,
        unsized_models,
    })
}

/// What the baseline knows a `PERF` warning by.
pub fn baseline_key(d: &Diagnostic) -> Option<String> {
    (d.severity == Severity::Warning && d.code.starts_with("PERF")).then(|| {
        crate::baseline::key(
            &d.code,
            d.function.as_deref().unwrap_or_default(),
            d.file.as_deref().unwrap_or_default(),
        )
    })
}

/// The note of the decisions the user takes.
fn waiting_note(ids: &[String]) -> String {
    let decisions = match ids.len() {
        1 => "1 sensitive decision waits".to_string(),
        n => format!("{n} sensitive decisions wait"),
    };
    format!(
        "{decisions} for the user ({}): tell them what you changed and why, and ask them to run `balise approve`. Leave each pending and finish the task: do not change the code to avoid a decision.",
        ids.iter()
            .map(|id| format!("`{id}`"))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// The last note: queries that read a whole table of no declared size, the first ones with
/// their index.
fn candidates_note(candidates: &[Diagnostic]) -> String {
    let queries = match candidates.len() {
        1 => "1 query reads".to_string(),
        n => format!("{n} queries read"),
    };
    let mut note = format!(
        "{queries} a whole table without an index, on tables of no declared size (`PERF0007`):"
    );
    for candidate in candidates.iter().take(3) {
        let place = match &candidate.file {
            Some(file) => format!("{file}:{}", candidate.line),
            None => String::new(),
        };
        // The index first: what serves the query whatever the table's size.
        let index = candidate
            .fix
            .as_deref()
            .and_then(|fix| fix.split(" If the table stays small").next())
            .unwrap_or_default();
        note.push_str(&format!("\n  {place} {}: {index}", candidate.message));
    }
    if candidates.len() > 3 {
        note.push_str("\n  the others: `balise check --json`");
    }
    note.push_str("\nAdd the index of a table that will grow. `#[model(expected_rows = \"…\")]` says how many rows a table will hold in production, a fact of the data, never a way to silence the note: a large size makes each one a warning, a small one a table read whole on purpose.");
    note
}

/// The description of the app its build gives, kept for `balise introspect` while the
/// code does not compile.
fn describe(root: &Path, app: &crate::app::Built) -> Result<Value, Failure> {
    let answer = app.ask("check", &["describe"])?;
    let description = answer.json("check")?;
    crate::commands::introspect::keep(root, &description);
    Ok(description)
}

/// The client generated again: what differs is written, or with `ci`, an error (`DEV0015`).
fn generated_client(
    root: &Path,
    ci: bool,
    description: &Value,
) -> (Vec<Diagnostic>, Option<String>) {
    let generated = (|| {
        let files = match client::generate(root, description) {
            Ok(files) => files,
            Err((failure, at)) => {
                let mut diagnostic = from_failure(failure);
                if let Some((file, line)) = at.rsplit_once(':') {
                    diagnostic.file = Some(file.to_string());
                    diagnostic.line = line.parse().unwrap_or(1);
                    diagnostic.column = 1;
                }
                return Ok((vec![diagnostic], None));
            }
        };
        if ci {
            let differ = client::differs(root, &files);
            if differ.is_empty() {
                return Ok((Vec::new(), None));
            }
            let mut diagnostic = Diagnostic::coded(
                Severity::Error,
                DEV0015,
                &[("files", &differ.join(", "))],
                &[],
            );
            diagnostic.file = Some(format!("{}/{}", balise_ts::DIR, differ[0]));
            diagnostic.line = 1;
            diagnostic.column = 1;
            return Ok((vec![diagnostic], None));
        }
        let written = client::write(root, &files)?;
        let note = (!written.is_empty()).then(|| {
            format!(
                "the client in `{}/` was generated again: {}",
                balise_ts::DIR,
                written.join(", ")
            )
        });
        Ok::<_, Failure>((Vec::new(), note))
    })();
    generated.unwrap_or_else(|failure| (vec![from_failure(failure)], None))
}

/// What the models changed that the draft does not have yet: since the draft was written when
/// there is one, the agent's own change rather than every table a first draft creates.
fn drift(found: &crate::migrations::Migrations, rewrite: &crate::migrations::Rewrite) -> String {
    let since_draft = found.draft.as_ref().and_then(|draft| {
        let diff = balise_orm::diff::diff(&draft.snapshot, &rewrite.snapshot, &[]).ok()?;
        let changes: Vec<String> = diff.changes.iter().map(|c| c.summary()).collect();
        (!changes.is_empty())
            .then(|| format!("{} (since the draft was written)", changes.join("; ")))
    });
    let changes = since_draft.unwrap_or_else(|| {
        let changes: Vec<String> = rewrite.changes.iter().map(|c| c.summary()).collect();
        match changes.is_empty() {
            true => "the draft migration has changes the models no longer have".to_string(),
            false => changes.join("; "),
        }
    });
    match found.frozen.is_empty() {
        true => format!(
            "{changes}. Nothing is frozen yet: the draft creates every table, and `balise migrate` writes it again"
        ),
        false => changes,
    }
}

/// Whether the migrations follow the models of `schema`: a draft up to date, and with `ci`,
/// none left.
fn migrations(root: &Path, ci: bool, schema: &Value) -> Vec<Diagnostic> {
    let checked = (|| {
        let mut found_here = money(root, schema);
        let models = crate::migrations::models(schema)?;
        let found = crate::migrations::read(root)?;
        let rewrite = crate::migrations::rewrite(&found, models, &[], false)?;
        let current = found.draft.as_ref().map(|draft| draft.text.as_str());
        let draft = format!(
            "{}/{}/up.sql",
            crate::migrations::DIR,
            crate::migrations::DRAFT
        );
        if rewrite.text.as_deref() != current {
            let mut changes = drift(&found, &rewrite);
            if let Some(last) = found.stale_draft() {
                changes.push_str(&format!(". The draft looks left over from a build on older models: it was written before `{last}`"));
            }
            found_here.push(Diagnostic::coded(
                Severity::Error,
                DB0004,
                &[("changes", &changes)],
                &[],
            ));
        } else if ci && current.is_some() {
            let left = crate::migrations::unwritten(&rewrite);
            let mut diagnostic = match left.is_empty() {
                true => {
                    let changes: Vec<String> =
                        rewrite.changes.iter().map(|c| c.summary()).collect();
                    let changes = match changes.is_empty() {
                        true => "SQL written by hand".to_string(),
                        false => changes.join("; "),
                    };
                    Diagnostic::coded(Severity::Error, DB0011, &[("changes", &changes)], &[])
                }
                false => from_failure(crate::commands::migrate::unwritten(
                    "The draft migration",
                    &left,
                )),
            };
            diagnostic.file = Some(draft);
            diagnostic.line = 1;
            diagnostic.column = 1;
            found_here.push(diagnostic);
        }
        Ok::<_, Failure>(found_here)
    })();
    checked.unwrap_or_else(|failure| vec![from_failure(failure)])
}

/// Names of fields that hold an amount of money: exactly, or as the end of the name.
const MONEY: &[&str] = &[
    "price", "amount", "cost", "fee", "balance", "subtotal", "salary",
];
const MONEY_ENDS: &[&str] = &["_price", "_amount", "_cost", "_fee"];

/// `CMP0042`: a field of a model named like an amount, stored as a floating-point number,
/// where cents are lost to rounding.
fn money(root: &Path, schema: &json::Value) -> Vec<Diagnostic> {
    let text = |value: &json::Value, key| {
        crate::value::get(value, key)
            .and_then(crate::commands::routes::as_text)
            .map(str::to_string)
    };
    let mut found = Vec::new();
    for table in crate::value::array(schema, "tables") {
        let model = text(table, "model").unwrap_or_default();
        let location = text(table, "location").unwrap_or_default();
        for column in crate::value::array(table, "columns") {
            let floating = matches!(
                text(column, "type").as_deref(),
                Some("double precision" | "REAL")
            );
            let Some(field) = text(column, "field").or_else(|| text(column, "name")) else {
                continue;
            };
            let named = MONEY.contains(&field.as_str())
                || MONEY_ENDS.iter().any(|end| field.ends_with(end));
            if !floating || !named {
                continue;
            }
            let mut diagnostic = Diagnostic::coded(
                Severity::Warning,
                CMP0042,
                &[("model", &model), ("field", &field)],
                &[("field", &field)],
            );
            if let Some((file, line)) = location.rsplit_once(':') {
                let line = line.parse::<usize>().unwrap_or(1);
                diagnostic.line = field_line(&root.join(file), line, &field).unwrap_or(line);
                diagnostic.file = Some(file.to_string());
                diagnostic.column = 1;
            }
            found.push(diagnostic);
        }
    }
    found
}

/// The line that declares `field`, from the model's line on.
fn field_line(path: &Path, from: usize, field: &str) -> Option<usize> {
    let source = std::fs::read_to_string(path).ok()?;
    source
        .lines()
        .enumerate()
        .skip(from.saturating_sub(1))
        .find(|(_, line)| {
            let line = line.trim_start();
            let line = line.strip_prefix("pub ").unwrap_or(line).trim_start();
            line.strip_prefix(field)
                .is_some_and(|rest| rest.trim_start().starts_with(':'))
        })
        .map(|(i, _)| i + 1)
}

/// A failure met while checking, shown as an error of the check.
fn from_failure(failure: Failure) -> Diagnostic {
    let mut diagnostic = Diagnostic::coded(Severity::Error, failure.code, &[], &[]);
    diagnostic.message = failure.message;
    diagnostic.fix = Some(failure.fix);
    diagnostic
}

/// Runs a cargo command with diagnostics as JSON, and reads them.
fn cargo(root: &Path, target: &Path, args: &[&str]) -> Result<Vec<Diagnostic>, Failure> {
    let output = Command::new("cargo")
        .args(args)
        .args(["--quiet", "--message-format", "json"])
        .env("CARGO_TARGET_DIR", target)
        .current_dir(root)
        .output()
        .map_err(|error| cargo_failed(&error.to_string()))?;
    let diagnostics: Vec<Diagnostic> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| json::parse(line.as_bytes()).ok())
        .filter(|message| diagnostic::text(message, "reason") == Some("compiler-message"))
        .filter_map(|message| {
            let mut message = diagnostic::get(&message, "message")?.clone();
            localize(root, &project::prefix(root), &mut message);
            Diagnostic::from_rustc(root, &message)
        })
        .collect();
    let compiled = diagnostics.iter().any(|d| d.severity == Severity::Error);
    if !output.status.success() && !compiled {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let cause: Vec<&str> = stderr
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .take(6)
            .collect();
        let cause = cause.join(" ");
        if cause.contains("Permission denied") {
            return Err(not_writable(target, &cause));
        }
        return Err(cargo_failed(&cause));
    }
    Ok(diagnostics)
}

/// Makes the paths of a compiler's diagnostic relative to the project: the files of its
/// spans, and those its messages name. The source lines and the replacements are the code's.
fn localize(root: &Path, prefix: &str, value: &mut Value) {
    if prefix.is_empty() {
        return;
    }
    match value {
        Value::Array(values) => {
            for value in values {
                localize(root, prefix, value);
            }
        }
        Value::Object(entries) => {
            for (key, value) in entries {
                match value {
                    Value::Text(file) if key == "file_name" => {
                        *file = project::compiler_path(root, file);
                    }
                    Value::Text(text) if key == "message" => {
                        *text = project::local(root, std::mem::take(text));
                    }
                    _ => localize(root, prefix, value),
                }
            }
        }
        _ => {}
    }
}

/// `CMP0054`: the folder of the builds, `target/`, belongs to another user.
fn not_writable(target: &Path, cause: &str) -> Failure {
    let folder = target
        .ancestors()
        .find(|folder| folder.file_name().is_some_and(|name| name == "target"))
        .unwrap_or(target);
    let owner = owner(folder);
    let path = folder.display().to_string();
    Failure::problem(
        CMP0054,
        &[("path", &path), ("owner", &owner), ("cause", cause)],
        &[],
    )
}

/// Who owns `path`: `root`, `the user 1001`, or `another user` where it cannot be read.
fn owner(path: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(metadata) = std::fs::metadata(path) {
            return match metadata.uid() {
                0 => "root".to_string(),
                uid => format!("the user {uid}"),
            };
        }
    }
    let _ = path;
    "another user".to_string()
}

fn cargo_failed(cause: &str) -> Failure {
    Failure::problem(CMP0027, &[("cause", cause)], &[])
}

/// Files `cargo fmt` would change.
fn formatting(root: &Path) -> Result<Vec<Diagnostic>, Failure> {
    let output = Command::new("cargo")
        .args(["fmt", "--check", "--", "-l"])
        .current_dir(root)
        .output()
        .map_err(|error| cargo_failed(&error.to_string()))?;
    let prefix = format!("{}/", root.display());
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let file = line
                .strip_prefix(&prefix)
                .unwrap_or(line)
                .replace('\\', "/");
            Diagnostic {
                severity: Severity::Error,
                code: "rustfmt".into(),
                message: format!("`{file}` is not formatted"),
                file: Some(file),
                line: 1,
                column: 1,
                function: None,
                snippet: Vec::new(),
                label: None,
                fix: Some("Run `cargo fmt`.".into()),
                more: None,
                edit: None,
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `target/` cargo cannot write in names the folder and its owner, not `Cargo.toml`.
    #[test]
    fn a_target_folder_not_writable_has_its_own_code() {
        let root = std::env::temp_dir().join("balise-check-not-writable");
        let target = root.join("target");
        std::fs::create_dir_all(&target).unwrap();
        let failure = not_writable(
            &target.join("check8JpPiY"),
            "error: Permission denied (os error 13)",
        );
        assert_eq!(failure.code.code(), "CMP0054");
        let path = target.display().to_string();
        // The folder is the test's: root's when the tests run as root, as in CI.
        assert!(
            failure.message.starts_with(&format!(
                "`cargo` cannot write in `{path}`, which belongs to {}: ",
                owner(&target)
            )),
            "{}",
            failure.message
        );
        assert_ne!(owner(&target), "another user");
        assert!(failure.fix.contains("chown"), "{}", failure.fix);
    }

    #[test]
    fn the_note_of_a_decision_for_the_user_says_to_leave_it_pending() {
        let note = waiting_note(&["orders::list.unbounded".to_string()]);
        assert!(note.contains("`orders::list.unbounded`"), "{note}");
        assert!(note.contains("ask them to run `balise approve`"), "{note}");
        assert!(
            note.contains("Leave each pending and finish the task: do not change the code to avoid a decision."),
            "{note}"
        );
    }
}
