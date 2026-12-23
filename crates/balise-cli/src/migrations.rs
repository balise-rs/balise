//! The project's `migrations/`: one directory per frozen migration, numbered from `0001`,
//! each with its `up.sql` and the `schema.json` after it, and `draft/`, rewritten from the
//! models until `balise migrate freeze` makes it the next migration.
//!
//! The diff and the SQL come from `balise-orm`; this module reads and writes the files.

use std::path::{Path, PathBuf};

use balise_core::error_codes::{DB0006, DB0009, DB0058, DEV0010};
use balise_core::json::{self, Value};
use balise_orm::diff::{Change, Decision, diff, is_internal};
use balise_orm::migration;
use balise_orm::snapshot::Snapshot;
use balise_orm::sql::{self, Step};

use crate::Failure;

pub const DIR: &str = "migrations";
pub const DRAFT: &str = "draft";
const SQL_FILE: &str = "up.sql";
const SCHEMA_FILE: &str = "schema.json";

/// A frozen migration.
pub struct Frozen {
    /// Its directory's name: `0003_add_note`.
    pub name: String,
    /// The schema after it.
    pub snapshot: Snapshot,
}

/// The draft, as written.
pub struct Draft {
    pub text: String,
    /// The models' schema when it was written.
    pub snapshot: Snapshot,
    /// The last frozen migration when it was written: the migration it starts from. Drafts
    /// written before it was recorded have none.
    pub base: Option<String>,
    /// The SQL Balise wrote in `text`, outside the parts written by hand. Drafts written
    /// before it was recorded have none.
    pub generated: Option<Vec<String>>,
}

/// What `migrations/` holds.
pub struct Migrations {
    pub frozen: Vec<Frozen>,
    pub draft: Option<Draft>,
}

impl Migrations {
    /// The schema the draft starts from: the last frozen migration's, or none yet.
    pub fn base(&self, engine: balise_orm::Engine) -> Snapshot {
        self.frozen
            .last()
            .map(|frozen| frozen.snapshot.clone())
            .unwrap_or_else(|| Snapshot::empty(engine))
    }

    /// The last frozen migration's name, when the draft was written for an earlier state of
    /// `migrations/`: a build on older models, then a pull of a migration. The draft then
    /// undoes it, or starts from a migration that is no longer the last.
    pub fn stale_draft(&self) -> Option<&str> {
        let draft = self.draft.as_ref()?;
        let (last, before) = match self.frozen.as_slice() {
            [.., before, last] => (last, Some(&before.snapshot)),
            [last] => (last, None),
            [] => return None,
        };
        let stale = match &draft.base {
            Some(base) => *base != last.name,
            None => {
                draft.snapshot != last.snapshot
                    && match before {
                        Some(before) => draft.snapshot == *before,
                        None => draft.snapshot.tables.is_empty(),
                    }
            }
        };
        stale.then_some(last.name.as_str())
    }
}

/// The text of a draft's `schema.json`: the models' schema, the migration it starts from,
/// and the SQL Balise wrote in its `up.sql`.
pub(crate) fn draft_schema(snapshot: &Snapshot, base: Option<&str>, up: &str) -> String {
    let mut fields = String::new();
    if let Some(base) = base {
        fields.push_str("  \"base\": ");
        json::write_string(&mut fields, base);
        fields.push_str(",\n");
    }
    fields.push_str("  \"generated\": [");
    for (index, line) in migration::generated_lines(up).iter().enumerate() {
        fields.push_str(if index == 0 { "\n    " } else { ",\n    " });
        json::write_string(&mut fields, line);
    }
    fields.push_str("\n  ],\n");
    let text = snapshot.to_json();
    match text.strip_prefix("{\n") {
        Some(rest) => format!("{{\n{fields}{rest}"),
        None => text,
    }
}

/// The migration a draft's `schema.json` says it starts from, and the SQL Balise wrote in
/// its `up.sql`, if it says.
fn draft_record(text: &str) -> (Option<String>, Option<Vec<String>>) {
    let Ok(value) = json::parse(text.as_bytes()) else {
        return (None, None);
    };
    let text = |value| crate::commands::routes::as_text(value).map(str::to_string);
    let base = crate::value::get(&value, "base").and_then(text);
    let generated = crate::value::get(&value, "generated").map(|_| {
        crate::value::array(&value, "generated")
            .iter()
            .filter_map(text)
            .collect()
    });
    (base, generated)
}

/// Reads `migrations/` of the project at `root`; none yet is no migration.
pub fn read(root: &Path) -> Result<Migrations, Failure> {
    let dir = root.join(DIR);
    let mut migrations = Migrations {
        frozen: Vec::new(),
        draft: None,
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok(migrations);
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.'))
        .collect();
    names.sort();
    for name in names {
        let path = format!("{DIR}/{name}");
        if !dir.join(&name).is_dir() {
            return Err(unreadable(
                &path,
                "only migrations, one directory each, go in `migrations/`",
                "Move it out of `migrations/`.",
            ));
        }
        if name == DRAFT {
            let (base, generated) = draft_record(&read_text(root, &name, SCHEMA_FILE)?);
            migrations.draft = Some(Draft {
                snapshot: read_snapshot(root, &name)?,
                text: read_text(root, &name, SQL_FILE)?,
                base,
                generated,
            });
            continue;
        }
        let expected = migrations.frozen.len() + 1;
        let number = name
            .split_once('_')
            .filter(|(number, rest)| number.len() == 4 && !rest.is_empty())
            .and_then(|(number, _)| number.parse::<usize>().ok());
        match number {
            Some(number) if number == expected => {}
            Some(_) => {
                return Err(unreadable(
                    &path,
                    &format!(
                        "migrations are numbered in order, and this one should be {expected:04}"
                    ),
                    "Restore the migrations as `balise migrate freeze` wrote them: a frozen migration is never renamed or removed.",
                ));
            }
            None => {
                return Err(unreadable(
                    &path,
                    "a migration's directory is its number and its name: `0001_create_orders`",
                    "Move it out of `migrations/`: only `balise migrate freeze` adds migrations.",
                ));
            }
        }
        read_text(root, &name, SQL_FILE)?;
        migrations.frozen.push(Frozen {
            snapshot: read_snapshot(root, &name)?,
            name,
        });
    }
    Ok(migrations)
}

fn read_text(root: &Path, dir: &str, file: &str) -> Result<String, Failure> {
    let path = root.join(DIR).join(dir).join(file);
    std::fs::read_to_string(&path).map_err(|error| {
        unreadable(
            &format!("{DIR}/{dir}/{file}"),
            &error.to_string(),
            "Restore it from version control: Balise writes it, with the migration.",
        )
    })
}

fn read_snapshot(root: &Path, dir: &str) -> Result<Snapshot, Failure> {
    let text = read_text(root, dir, SCHEMA_FILE)?;
    json::parse(text.as_bytes())
        .and_then(|value| Snapshot::from_value(&value))
        .map_err(|reason| {
            unreadable(
                &format!("{DIR}/{dir}/{SCHEMA_FILE}"),
                &reason,
                "Restore it from version control: Balise writes it, with the migration.",
            )
        })
}

fn unreadable(path: &str, reason: &str, fix: &str) -> Failure {
    Failure::problem(
        DB0009,
        &[("path", path), ("reason", reason)],
        &[("fix", fix)],
    )
}

/// The schema the models declare, from what `./app schema` answered.
pub fn models(answer: &Value) -> Result<Snapshot, Failure> {
    Snapshot::from_value(answer).map_err(|cause| {
        Failure::problem(DEV0010, &[("command", "schema"), ("cause", &cause)], &[])
    })
}

/// The draft for the models, as it would be written.
pub struct Rewrite {
    /// From the last frozen migration to the models.
    pub changes: Vec<Change>,
    pub steps: Vec<Step>,
    /// The text of `up.sql`; `None` when the models are those of the last migration, and
    /// nothing is written by hand.
    pub text: Option<String>,
    /// Steps of columns and tables gone from the models, whose SQL written by hand is not
    /// kept.
    pub lost: Vec<String>,
    /// Decisions recorded in the draft that match no change anymore, and are left out.
    pub stale: Vec<Decision>,
    /// The models' schema, for its `schema.json`.
    pub snapshot: Snapshot,
}

/// The draft from the last frozen migration to `models`, with the decisions recorded in the
/// current draft and those `given` now; with `sql`, a part for SQL written by hand. It fails
/// (`DB0058`) when writing it would erase SQL written by hand.
pub fn rewrite(
    migrations: &Migrations,
    models: Snapshot,
    given: &[Decision],
    sql: bool,
) -> Result<Rewrite, Failure> {
    let mut kept = migrations
        .draft
        .as_ref()
        .map(|draft| migration::parse(&draft.text))
        .unwrap_or_default();
    // A decision given now replaces the one recorded about the same name.
    let about = |decision: &Decision| match decision {
        Decision::Rename { from, .. } => from.clone(),
        Decision::Drop(name) => name.clone(),
    };
    let mut decisions: Vec<Decision> = kept
        .decisions
        .iter()
        .filter(|recorded| !given.iter().any(|d| about(d) == about(recorded)))
        .cloned()
        .collect();
    decisions.extend(given.iter().cloned());

    let base = migrations.base(models.engine);
    // A decision given about nothing is said first: it may be the answer to the question.
    let result = diff(&base, &models, &decisions);
    let unused = match &result {
        Ok(diff) => &diff.unused,
        Err(refused) => &refused.unused,
    };
    if let Some(unused) = unused.iter().find(|d| given.contains(d)) {
        let fix = match unused {
            Decision::Rename { .. } => {
                "`--rename` names a table or a column of the last migration that the models no longer have, then its new name in the models: `--rename orders.contact=email`."
            }
            Decision::Drop(_) => {
                "`--drop` names a table or a column of the last migration that the models no longer have: `--drop orders.contact`."
            }
        };
        return Err(Failure::usage(
            DB0006,
            &[("decision", &unused.option())],
            &[("fix", fix)],
        ));
    }
    let diff = result.map_err(|refused| Failure::from_event(refused.event))?;
    let used: Vec<Decision> = decisions
        .iter()
        .filter(|d| !diff.unused.contains(d))
        .cloned()
        .collect();
    let steps = sql::steps(&diff.changes, &base, &models);
    let lost = match &migrations.draft {
        Some(draft) => not_kept(draft, &steps, &base, &models)?,
        None => Vec::new(),
    };
    if sql && kept.sql.is_none() {
        kept.sql = Some(migration::sql_part());
    }
    let text = (!diff.changes.is_empty() || kept.sql.is_some())
        .then(|| migration::render(migration::DRAFT_HEADER, &used, false, &steps, &kept));
    Ok(Rewrite {
        lost,
        stale: diff.unused,
        changes: diff.changes,
        steps,
        text,
        snapshot: models,
    })
}

/// The steps written in `draft` for a column or a table that the models no longer have,
/// which `steps` leave out. Any other SQL written by hand that they would leave out is
/// refused (`DB0058`): in a generated part, or in a step for what still exists, or for a
/// name that nothing knows.
fn not_kept(
    draft: &Draft,
    steps: &[Step],
    base: &Snapshot,
    models: &Snapshot,
) -> Result<Vec<String>, Failure> {
    let has = |snapshot: &Snapshot, name: &str| match name.split_once('.') {
        Some((table, column)) => snapshot
            .table(table)
            .is_some_and(|t| t.columns.iter().any(|c| c.name == column)),
        None => snapshot.table(name).is_some(),
    };
    let mut lines = draft
        .generated
        .as_ref()
        .map(|recorded| migration::unrecorded(&draft.text, recorded))
        .unwrap_or_default();
    let mut lost = Vec::new();
    for orphan in migration::orphaned(&draft.text, steps) {
        let name = &orphan.name;
        // Gone from the models since the draft was written, or dropped since the last
        // migration: its step means nothing anymore.
        let gone = !has(models, name)
            && match orphan.before_drop {
                true => !has(base, name) && has(&draft.snapshot, name),
                false => has(base, name) || has(&draft.snapshot, name),
            };
        match gone {
            true => lost.push(orphan.name),
            false => lines.extend(orphan.lines),
        }
    }
    if lines.is_empty() {
        return Ok(lost);
    }
    lines.sort_unstable();
    let numbers: Vec<String> = lines.iter().map(usize::to_string).collect();
    let lines = match numbers.len() {
        1 => format!("line {}", numbers[0]),
        _ => format!("lines {}", numbers.join(", ")),
    };
    let file = format!("{DIR}/{DRAFT}/{SQL_FILE}");
    Err(Failure::problem(
        DB0058,
        &[("file", &file), ("lines", &lines)],
        &[("file", &file)],
    ))
}

/// Writes the draft of `rewrite`, or removes it when there is none. Whether `up.sql` changed.
pub fn write_draft(
    root: &Path,
    migrations: &Migrations,
    rewrite: &Rewrite,
) -> Result<bool, Failure> {
    let dir = root.join(DIR).join(DRAFT);
    let current = migrations.draft.as_ref().map(|draft| draft.text.as_str());
    match &rewrite.text {
        None => {
            if current.is_some() {
                std::fs::remove_dir_all(&dir).map_err(|error| cannot_write(&dir, &error))?;
            }
            Ok(current.is_some())
        }
        Some(text) => {
            // Written only when it changes: `balise dev` rebuilds the app when it does.
            let base = migrations.frozen.last().map(|frozen| frozen.name.as_str());
            let schema = draft_schema(&rewrite.snapshot, base, text);
            let schema_path = dir.join(SCHEMA_FILE);
            let same_schema = std::fs::read_to_string(&schema_path).is_ok_and(|s| s == schema);
            if current == Some(text.as_str()) && same_schema {
                return Ok(false);
            }
            std::fs::create_dir_all(&dir).map_err(|error| cannot_write(&dir, &error))?;
            write(&schema_path, &schema)?;
            write(&dir.join(SQL_FILE), text)?;
            Ok(true)
        }
    }
}

/// Makes the draft of `rewrite` the next migration, `--breaking` or not. Its directory's name.
pub fn freeze(
    root: &Path,
    migrations: &Migrations,
    rewrite: &Rewrite,
    breaking: bool,
) -> Result<String, Failure> {
    let draft = rewrite.text.as_deref().expect("a draft to freeze");
    let kept = migration::parse(draft);
    // Named after the app's own changes: the tables of Balise's modules, such as the ORM's
    // `balise_file_trash`, come and go with modules and say nothing of this one.
    let own: Vec<&Change> = rewrite
        .changes
        .iter()
        .filter(|change| match change {
            Change::CreateTable(table) => !is_internal(&table.name),
            Change::DropTable(table) => !is_internal(table),
            _ => true,
        })
        .collect();
    let named = if own.is_empty() {
        rewrite.changes.iter().collect()
    } else {
        own
    };
    let slug = match named.as_slice() {
        [] => "sql".to_string(),
        [one] => one.slug(),
        [first, ..] => format!("{}_and_more", first.slug()),
    };
    let slug: String = slug
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .take(60)
        .collect();
    let name = format!("{:04}_{slug}", migrations.frozen.len() + 1);
    let header = format!(
        "Migration {name}, frozen by `balise migrate freeze`: never edit it, databases have applied it."
    );
    let text = migration::render(&[&header], &kept.decisions, breaking, &rewrite.steps, &kept);

    let dir = root.join(DIR).join(&name);
    std::fs::create_dir_all(&dir).map_err(|error| cannot_write(&dir, &error))?;
    write(&dir.join(SQL_FILE), &text)?;
    write(&dir.join(SCHEMA_FILE), &rewrite.snapshot.to_json())?;
    if migrations.draft.is_some() {
        let draft = root.join(DIR).join(DRAFT);
        std::fs::remove_dir_all(&draft).map_err(|error| cannot_write(&draft, &error))?;
    }
    Ok(name)
}

fn write(path: &PathBuf, text: &str) -> Result<(), Failure> {
    std::fs::write(path, text).map_err(|error| cannot_write(path, &error))
}

fn cannot_write(path: &Path, error: &std::io::Error) -> Failure {
    unreadable(
        &path.display().to_string(),
        &format!("cannot write it: {error}"),
        "Check the permissions of `migrations/`.",
    )
}

/// What is left to write in the draft.
pub fn unwritten(rewrite: &Rewrite) -> Vec<String> {
    rewrite
        .text
        .as_deref()
        .map(migration::unwritten)
        .unwrap_or_default()
}
