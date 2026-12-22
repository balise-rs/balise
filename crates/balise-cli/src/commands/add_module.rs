//! `balise add module mail`: turns an optional module on. Its feature enters the manifest,
//! its settings enter `balise.toml`, the commands it allows enter `.claude/settings.json`,
//! its tables enter the draft migration, and its blocks enter the generated `AGENTS.md`.
//!
//! It never scaffolds application code (such as `src/users/` or `src/auth/`).

use std::path::Path;

use balise_core::error_codes::{CLI0002, CLI0003, CLI0004, CLI0033, CLI0034, CLI0035, CLI0036};
use balise_core::json::Value;
use balise_orm::Engine;
use balise_orm::diff::Change;

use super::remove::{cannot_write, quoted};
use crate::args::Parsed;
use crate::modules::{self, Module};
use crate::style::Painter;
use crate::{Context, Failure, Report, ask, migrations, project, template};

const EXAMPLE: &str = "balise add module mail";

pub fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let name = match parsed.positionals.as_slice() {
        [_, name] => name.as_str(),
        [_] => {
            return Err(Failure::usage(
                CLI0003,
                &[
                    ("command", "add module"),
                    ("missing", "the name of the module"),
                ],
                &[("example", EXAMPLE)],
            ));
        }
        [_, _, extra, ..] => {
            return Err(Failure::usage(
                CLI0004,
                &[
                    ("value", extra),
                    ("option", "balise add module"),
                    ("expected", "one module"),
                ],
                &[],
            ));
        }
        [] => unreachable!("`module` was the first word"),
    };
    for option in ["--dev", "--exact-name", "--native"] {
        if parsed.has(option) {
            return Err(Failure::usage(
                CLI0002,
                &[
                    ("option", option),
                    ("command", "add module"),
                    ("suggestion", ""),
                ],
                &[("command", "add")],
            ));
        }
    }
    if parsed.given("--from") && name != "mail" {
        return Err(Failure::usage(
            CLI0002,
            &[
                ("option", "--from"),
                ("command", "add module"),
                ("suggestion", "; it goes with `balise add module mail`"),
            ],
            &[("command", "add")],
        ));
    }
    let root = project::require(&context.cwd, "add module")?;
    let module = check_name(&root, name)?;

    if let Some(sender) = parsed.value("--from")
        && !balise_settings::mail::is_valid_sender(sender.trim())
    {
        return Err(Failure::usage(
            CLI0004,
            &[
                ("value", sender),
                ("option", "--from"),
                (
                    "expected",
                    "an address, or a name and an address: `Shop <no-reply@example.com>`",
                ),
            ],
            &[],
        ));
    }

    // Everything is read and edited in memory first: a failure at any step stops the command
    // before the first write.
    let manifest_path = root.join("Cargo.toml");
    let manifest = std::fs::read_to_string(&manifest_path).unwrap_or_default();
    let manifest = modules::with_feature(&manifest, name).map_err(|cause| {
        Failure::problem(
            CLI0035,
            &[("module", name), ("cause", &cause)],
            &[("module", name)],
        )
    })?;
    let mut writes = vec![(manifest_path, manifest)];
    let mut added = vec![format!("\"{name}\" to the features of `balise`")];

    let mut note_mail_from = false;
    if name == "mail" {
        let toml = root.join("balise.toml");
        let text = std::fs::read_to_string(&toml).unwrap_or_default();
        let existing = modules::without_settings(&text, module.settings).1;
        if let Some((line, what)) = existing.first() {
            if parsed.given("--from") {
                let line = line.to_string();
                return Err(Failure::problem(
                    CLI0036,
                    &[("line", &line), ("what", what)],
                    &[("line", &line), ("module", name)],
                ));
            }
            note_mail_from = !modules::has_mail_from(&text);
        } else {
            let from = match parsed.value("--from") {
                Some(sender) => Some(sender.trim().to_string()),
                None if context.interactive => ask_from(context),
                None => None,
            };
            let project_name = project::package_name(&root).unwrap_or_else(|| "App".to_string());
            let edited = modules::with_mail_settings(&text, &project_name, from.as_deref());
            added.push("[mail] in balise.toml".to_string());
            writes.push((toml, edited));
            note_mail_from = from.is_none();
        }
    }

    let allowed = root.join(".claude/settings.json");
    let mut unplaced_allowed: Vec<String> = Vec::new();
    if !module.allowed.is_empty() {
        match std::fs::read_to_string(&allowed) {
            Ok(text) => match modules::with_allowed(&text, module.allowed) {
                Ok((edited, count)) if count > 0 => {
                    added.push(format!(
                        "{count} allowed command(s) in .claude/settings.json"
                    ));
                    writes.push((allowed, edited));
                }
                Ok(_) => {}
                Err(missing) => {
                    unplaced_allowed = missing.into_iter().map(str::to_string).collect();
                }
            },
            Err(_) => {
                unplaced_allowed = module.allowed.iter().map(|s| s.to_string()).collect();
            }
        }
    }

    let guide = root.join("AGENTS.md");
    if let Ok(text) = std::fs::read_to_string(&guide) {
        let orm = project::has_orm(&root);
        let front = root.join("frontend/package.json").is_file();
        let blocks = template::module_guide_blocks(name, orm, front);
        let (edited, count) = modules::with_blocks(&text, name, &blocks);
        if count > 0 {
            added.push(match count {
                1 => "its block in AGENTS.md".to_string(),
                n => format!("its {n} blocks in AGENTS.md"),
            });
            writes.push((guide, edited));
        }
    }

    // Its tables, merged from the template snapshots into the current migration schema.
    let mut tables = Vec::new();
    let mut pending_migration = None;
    if project::has_orm(&root) && !module.tables.is_empty() {
        let found = migrations::read(&root)?;
        let engine = if project::uses_postgres(&root) {
            Engine::Postgres
        } else {
            Engine::Sqlite
        };
        let mut models = found
            .draft
            .as_ref()
            .map(|draft| draft.snapshot.clone())
            .unwrap_or_else(|| found.base(engine));
        let module_schema = template::module_tables(engine, name);
        for table in module_schema.tables {
            if models.table(&table.name).is_none() {
                tables.push(table.name.clone());
                models.tables.push(table);
            }
        }
        if !tables.is_empty() {
            models.tables.sort_by(|a, b| a.name.cmp(&b.name));
            let rewrite = migrations::rewrite(&found, models, &[], false)?;
            pending_migration = Some((found, rewrite));
        }
    }

    if let Some((found, rewrite)) = &pending_migration {
        migrations::write_draft(&root, found, rewrite)?;
    }
    for (path, text) in &writes {
        std::fs::write(path, text).map_err(|error| cannot_write(path, &error))?;
    }

    let p = Painter(context.color);
    let mut lines = vec![format!("Added the module `{name}`: {}", added.join(", "))];
    if !tables.is_empty() {
        let created = pending_migration.as_ref().is_some_and(|(_, rewrite)| {
            rewrite
                .changes
                .iter()
                .any(|c| matches!(c, Change::CreateTable(t) if tables.contains(&t.name)))
        });
        let how = match created {
            true => "enter the draft migration",
            false => "are already in the frozen migration (their drop leaves the draft)",
        };
        lines.push(format!("Its tables {how}: {}", quoted(&tables)));
    }
    if !unplaced_allowed.is_empty() {
        lines.push(format!(
            "Could not update `.claude/settings.json`; add to `allow` by hand: {}",
            quoted(&unplaced_allowed)
        ));
    }
    if note_mail_from {
        lines.push(
            "note: `mail.from` is not set in `balise.toml` and is required in production (set `from` in `[mail]` or pass `--from \"App <no-reply@example.com>\"`)"
                .into(),
        );
    }
    lines.push(format!("Next: {}", p.command("balise check")));
    let list = |items: Vec<String>| Value::Array(items.into_iter().map(Value::Text).collect());
    Ok(Report::new(
        lines.join("\n"),
        Value::Object(vec![
            ("module".into(), Value::Text(name.to_string())),
            ("added".into(), list(added)),
            ("tables".into(), list(tables)),
        ]),
    ))
}

fn ask_from(context: &mut Context) -> Option<String> {
    let p = Painter(context.color);
    loop {
        let answer = ask::line(
            context,
            "Mail sender (mail.from, e.g. \"Shop <no-reply@example.com>\", Enter to set later)",
        )?;
        if balise_settings::mail::is_valid_sender(&answer) {
            return Some(answer);
        }
        let _ = writeln!(
            context.output,
            "{}",
            p.warn("Expected an address, or a name and an address: `Shop <no-reply@example.com>`.")
        );
    }
}

/// The module `name`, when the project does not have it yet and can enable it.
fn check_name(root: &Path, name: &str) -> Result<&'static Module, Failure> {
    if modules::base(name).is_some() {
        let already = match name {
            "orm" => project::has_orm(root),
            "postgres" | "sqlite" => project::has_feature(root, name),
            _ => false,
        };
        if already {
            return Err(Failure::problem(CLI0033, &[("module", name)], &[]));
        }
        let (why, fix) = match name {
            "realtime" => (
                "the realtime channels are part of Balise, with no feature to turn on",
                "Nothing to add: realtime channels are already part of Balise.",
            ),
            "orm" => (
                "the database layer is chosen when the project is created, and this project has no database",
                "Create a new project with a database using `balise new`.",
            ),
            "postgres" if project::has_orm(root) => (
                "the database engine is chosen when the project is created, and this project uses another engine",
                "Create a new project with `--db postgres` using `balise new`.",
            ),
            "postgres" => (
                "the database engine is chosen when the project is created, and this project has no database",
                "Create a new project with `--db postgres` using `balise new`.",
            ),
            "sqlite" if project::has_orm(root) => (
                "the database engine is chosen when the project is created, and this project uses another engine",
                "Create a new project with `--db sqlite` using `balise new`.",
            ),
            "sqlite" => (
                "the database engine is chosen when the project is created, and this project has no database",
                "Create a new project with `--db sqlite` using `balise new`.",
            ),
            _ => unreachable!("covered all base features"),
        };
        return Err(Failure::problem(
            CLI0034,
            &[("module", name), ("why", why)],
            &[("fix", fix)],
        ));
    }
    let Some(module) = modules::find(name) else {
        return Err(Failure::usage(
            CLI0004,
            &[
                ("value", name),
                ("option", "balise add module"),
                ("expected", "`mail`, `http`, `jobs` or `auth`"),
            ],
            &[],
        ));
    };
    if project::has_feature(root, name) {
        return Err(Failure::problem(CLI0033, &[("module", name)], &[]));
    }
    if module.requires_orm && !project::has_orm(root) {
        return Err(Failure::problem(
            CLI0034,
            &[
                ("module", name),
                (
                    "why",
                    "it depends on the `orm` module, which this project does not have",
                ),
            ],
            &[(
                "fix",
                "Create a new project with a database using `balise new`.",
            )],
        ));
    }
    Ok(module)
}
