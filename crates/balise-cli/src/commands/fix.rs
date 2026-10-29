//! `balise fix`: applies the safe fixes of the findings, those with one right answer that
//! change no behavior: the index a query needs, added to its model, then the draft
//! migration written again (`PERF0005`, `PERF0007`); a total counted on a large table,
//! estimated instead (`PERF0008`). The findings are those of `balise check`, and of the last
//! `balise audit`. Without a code, the warnings; with one, its information too.

use balise_core::error_codes::CLI0004;
use balise_core::json::{self, Value};

use crate::args::{Arg, Parsed};
use crate::check::Severity;
use crate::commands::check;
use crate::fix::Edit;
use crate::style::Painter;
use crate::value::{array, text};
use crate::{Command, Context, Failure, Report, audit, project};

/// The codes whose findings have a safe fix.
const FIXED: &[&str] = &["PERF0005", "PERF0007", "PERF0008"];

pub const COMMAND: Command = Command {
    name: "fix",
    summary: "Apply the safe fixes of the findings of `balise check` and of the last `balise audit`: the index a query needs added to its model, the draft migration written again (`PERF0005`, `PERF0007`); an estimated total on a large table (`PERF0008`). `balise fix PERF0007` applies those of one code, its information too.",
    arguments: "[<code>]",
    options: &[],
    for_agents: true,
    tool: Some(&[Arg::one_of(
        "code",
        FIXED,
        false,
        "the code whose findings to fix, its information too; left out, every warning with a safe fix",
    )]),
    exclusive: &[],
    writes: true,
    run,
};

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let root = project::require(&context.cwd, "fix")?;
    let code = match parsed.positionals.as_slice() {
        [] => None,
        [code] if FIXED.contains(&code.to_ascii_uppercase().as_str()) => {
            Some(code.to_ascii_uppercase())
        }
        [other, ..] => {
            return Err(Failure::usage(
                CLI0004,
                &[
                    ("value", other),
                    ("option", "balise fix"),
                    (
                        "expected",
                        "`PERF0005`, `PERF0007` or `PERF0008`, or nothing",
                    ),
                ],
                &[],
            ));
        }
    };
    let p = Painter(context.color);
    let (checked, _) = check::checked(&root, false, context)?;
    if checked.errors() > 0 {
        return Ok(Report {
            text: p.error("✗ The project has errors: fix them first, with `balise check`, so that every query is read."),
            data: Value::Object(vec![("applied".into(), Value::Array(Vec::new()))]),
            exit: 1,
        });
    }
    // Each fix of a finding the code asks for: warnings, or with a code, its information too.
    let wanted = |found: &str, warning: bool| match &code {
        Some(code) => found == code,
        None => warning,
    };
    let mut edits: Vec<Edit> = Vec::new();
    let mut add = |edit: &Edit| {
        if !edits.contains(edit) {
            edits.push(edit.clone());
        }
    };
    for d in checked.diagnostics.iter().chain(&checked.candidates) {
        if let Some(edit) = &d.edit
            && wanted(&d.code, d.severity == Severity::Warning)
        {
            add(edit);
        }
    }
    let last = std::fs::read(root.join(audit::LAST))
        .ok()
        .and_then(|bytes| json::parse(&bytes).ok());
    for finding in last
        .as_ref()
        .map_or(&[][..], |last| array(last, "findings"))
    {
        let found = text(finding, "code").unwrap_or_default();
        let warning = text(finding, "severity") == Some("warning");
        if let Some(edit) = crate::value::get(finding, "edit").and_then(Edit::from_value)
            && wanted(found, warning)
        {
            add(&edit);
        }
    }
    let mut applied = Vec::new();
    let mut lines = Vec::new();
    for edit in &edits {
        match edit.apply(&root) {
            Ok(true) => {
                lines.push(format!("  {} {}", p.success("✓"), edit.describe()));
                applied.push(edit);
            }
            Ok(false) => {}
            Err(cause) => lines.push(format!("  {} {}: {cause}", p.error("✗"), edit.describe())),
        }
    }
    if applied.is_empty() && lines.is_empty() {
        let text = match &code {
            Some(code) => format!("No finding `{code}` with a safe fix."),
            None => "No warning with a safe fix: `balise check` and the last `balise audit` give the fix of each one.".to_string(),
        };
        return Ok(Report::new(
            text,
            Value::Object(vec![("applied".into(), Value::Array(Vec::new()))]),
        ));
    }
    // An index added changes the models: the draft migration follows them.
    if applied.iter().any(|edit| edit.is_index()) && project::has_orm(&root) {
        match (crate::commands::migrate::COMMAND.run)(&Parsed::default(), context) {
            Ok(_) => lines.push(format!(
                "  {} the draft migration written again: `migrations/draft/up.sql`",
                p.success("✓")
            )),
            Err(failure) => lines.push(format!(
                "  {} the draft migration was not written: {}; run `balise migrate`",
                p.error("✗"),
                failure.message
            )),
        }
    }
    let text = format!(
        "{}\n{}\n\nRun `balise check`, then the tests.",
        p.bold("Applied:"),
        lines.join("\n")
    );
    let data = Value::Object(vec![(
        "applied".into(),
        Value::Array(applied.iter().map(|edit| edit.to_value()).collect()),
    )]);
    Ok(Report::new(text, data))
}
