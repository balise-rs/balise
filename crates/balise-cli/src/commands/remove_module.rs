//! `balise remove module mail`: turns an optional module off. Its feature leaves the manifest,
//! its settings leave `balise.toml`, the commands it allows leave `.claude/settings.json`, its
//! tables leave the draft migration, and its blocks leave the generated `AGENTS.md`.
//!
//! It never rewrites the code of the app: code that uses the module's API refuses the removal,
//! with each use.

use std::path::Path;

use balise_core::error_codes::{CLI0003, CLI0004, CLI0030, CLI0031, CLI0032, CLI0033, CLI0034};
use balise_core::json::Value;
use balise_orm::diff::Decision;

use super::remove::{cannot_write, quoted, relative, sources};
use crate::args::Parsed;
use crate::commands::routes::as_text;
use crate::modules::{self, Module};
use crate::style::Painter;
use crate::value::{array, get};
use crate::{Context, Failure, Report, app, migrations, project};

const EXAMPLE: &str = "balise remove module mail";

pub fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let name = match parsed.positionals.as_slice() {
        [_, name] => name.as_str(),
        [_] => {
            return Err(Failure::usage(
                CLI0003,
                &[
                    ("command", "remove module"),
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
                    ("option", "balise remove module"),
                    ("expected", "one module"),
                ],
                &[],
            ));
        }
        [] => unreachable!("`module` was the first word"),
    };
    let root = project::require(&context.cwd, "remove module")?;
    let module = check_name(&root, name)?;

    // The code that uses it refuses the removal, before anything is written.
    let files = sources(&root);
    let uses: Vec<String> = files
        .iter()
        .filter_map(|path| Some((path, std::fs::read_to_string(path).ok()?)))
        .flat_map(|(path, text)| {
            let file = relative(&root, path);
            modules::uses_in(&text, module)
                .into_iter()
                .map(move |line| format!("{file}:{line}"))
        })
        .collect();
    if !uses.is_empty() {
        return Err(Failure::problem(
            CLI0032,
            &[("module", name), ("uses", &uses.join(", "))],
            &[("module", name)],
        ));
    }

    // Everything is read and edited in memory first: a file that cannot be edited stops the
    // command before the first write.
    let manifest_path = root.join("Cargo.toml");
    let manifest = std::fs::read_to_string(&manifest_path).unwrap_or_default();
    let manifest = modules::without_feature(&manifest, name).map_err(|cause| {
        Failure::problem(
            CLI0034,
            &[("module", name), ("cause", &cause)],
            &[("module", name)],
        )
    })?;
    let mut writes = vec![(manifest_path, manifest)];
    let mut removed = vec![format!("\"{name}\" from the features of `balise`")];

    let toml = root.join("balise.toml");
    if let Ok(text) = std::fs::read_to_string(&toml) {
        let (edited, tables) = modules::without_settings(&text, module.settings);
        if !tables.is_empty() {
            let tables: Vec<String> = tables.into_iter().map(|(_, line)| line).collect();
            removed.push(format!("{} in balise.toml", quoted(&tables)));
            writes.push((toml, edited));
        }
    }
    let allowed = root.join(".claude/settings.json");
    if let Ok(text) = std::fs::read_to_string(&allowed) {
        let (edited, count) = modules::without_allowed(&text, module.allowed);
        if count > 0 {
            removed.push(format!(
                "{count} allowed command(s) in .claude/settings.json"
            ));
            writes.push((allowed, edited));
        }
    }
    // The generated guide: its marked blocks go; what is left of the module in it is listed.
    let guide = root.join("AGENTS.md");
    let mut left = Vec::new();
    let mut unmarked = false;
    if let Ok(text) = std::fs::read_to_string(&guide) {
        let mut text = text;
        match modules::balanced(&text, name) {
            true => {
                let (edited, blocks) = modules::without_blocks(&text, name);
                if blocks > 0 {
                    removed.push(match blocks {
                        1 => "its block in AGENTS.md".to_string(),
                        n => format!("its {n} blocks in AGENTS.md"),
                    });
                    text = edited.clone();
                    writes.push((guide, edited));
                }
            }
            false => unmarked = true,
        }
        left = modules::named_in(&text, module);
    }

    // Its tables, read from the app while the module still builds.
    let mut tables = Vec::new();
    let mut recorded = Vec::new();
    if project::has_orm(&root) && !module.tables.is_empty() {
        let answer = app::ask(context, &root, "remove", &["schema"])?;
        let schema = answer.json("remove")?;
        let text = |value: &Value, key| get(value, key).and_then(as_text).map(str::to_string);
        tables = array(&schema, "tables")
            .iter()
            .filter_map(|t| text(t, "name"))
            .filter(|table| module.tables.contains(&table.as_str()))
            .collect();
        if !tables.is_empty() {
            let found = migrations::read(&root)?;
            let mut models = migrations::models(&schema)?;
            models.tables.retain(|t| !tables.contains(&t.name));
            // A table a frozen migration created is dropped. Its own are internal: freezing
            // that is not a breaking change.
            let base = found.base(models.engine);
            let given: Vec<Decision> = tables
                .iter()
                .filter(|t| base.table(t).is_some())
                .map(|t| Decision::Drop(t.clone()))
                .collect();
            let rewrite = migrations::rewrite(&found, models, &given, false)?;
            migrations::write_draft(&root, &found, &rewrite)?;
            recorded = given;
        }
    }
    for (path, text) in &writes {
        std::fs::write(path, text).map_err(|error| cannot_write(path, &error))?;
    }

    let p = Painter(context.color);
    let mut lines = vec![format!(
        "Removed the module `{name}`: {}",
        removed.join(", ")
    )];
    if !tables.is_empty() {
        let how = match recorded.is_empty() {
            true => "leave the draft migration",
            false => "are dropped by the draft migration",
        };
        lines.push(format!(
            "Its tables {how}: {}; their rows go with them",
            quoted(&tables)
        ));
    }
    if unmarked {
        lines.push("AGENTS.md has marks of this module that do not pair up: none was cut".into());
    }
    if !left.is_empty() {
        lines.push("AGENTS.md still names the module, edit these lines by hand:".into());
        lines.extend(
            left.iter()
                .map(|(n, line)| format!("  AGENTS.md:{n} {line}")),
        );
    }
    lines.push(format!("Next: {}", p.command("balise check")));
    let list = |items: Vec<String>| Value::Array(items.into_iter().map(Value::String).collect());
    Ok(Report::new(
        lines.join("\n"),
        Value::Object(vec![
            ("module".into(), Value::String(name.to_string())),
            ("removed".into(), list(removed)),
            ("tables".into(), list(tables)),
            (
                "recorded".into(),
                list(recorded.iter().map(Decision::option).collect()),
            ),
            (
                "left".into(),
                list(left.iter().map(|(n, _)| format!("AGENTS.md:{n}")).collect()),
            ),
        ]),
    ))
}

/// The module `name`, when the project has it and nothing keeps it.
fn check_name(root: &Path, name: &str) -> Result<&'static Module, Failure> {
    if let Some(why) = modules::base(name) {
        // What stands on the database is named first: it goes before anything.
        let needing = modules::needing_orm(root);
        if matches!(name, "orm" | "postgres" | "sqlite") && !needing.is_empty() {
            let needing = quoted(&needing.iter().map(|n| n.to_string()).collect::<Vec<_>>());
            return Err(Failure::problem(
                CLI0031,
                &[("module", name), ("needing", &needing)],
                &[("needing", &needing)],
            ));
        }
        return Err(Failure::problem(
            CLI0033,
            &[("module", name), ("why", why)],
            &[],
        ));
    }
    let Some(module) = modules::find(name) else {
        return Err(Failure::usage(
            CLI0004,
            &[
                ("value", name),
                ("option", "balise remove module"),
                ("expected", "`mail`, `http`, `jobs` or `auth`"),
            ],
            &[],
        ));
    };
    if !project::has_feature(root, name) {
        let enabled = modules::enabled(root);
        let has = match enabled.is_empty() {
            true => "none of the modules that can be removed".to_string(),
            false => quoted(&enabled.iter().map(|n| n.to_string()).collect::<Vec<_>>()),
        };
        return Err(Failure::problem(
            CLI0030,
            &[("module", name), ("enabled", &has)],
            &[],
        ));
    }
    Ok(module)
}
