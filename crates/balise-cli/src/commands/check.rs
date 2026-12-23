//! `balise check`: compiles the project and reports its problems as Balise errors. Runs on
//! this machine with its Rust, or in the dev container without it.

use std::path::Path;

use balise_core::error_codes::{CLI0009, CLI0012, CLI0013};
use balise_core::json::Value;

use crate::args::{Opt, Parsed};
use crate::audit::report::Severity;
use crate::baseline::{Known, Source};
use crate::check::{self, Checked, Diagnostic, render};
use crate::dev::docker::Compose;
use crate::prod::Moment;
use crate::style::Painter;
use crate::{Command, Context, Failure, Report, project};

pub const COMMAND: Command = Command {
    name: "check",
    summary: "Compile and lint the project: each problem with its code, where to fix it and how.",
    arguments: "",
    options: &[
        Opt::flag(
            "--ci",
            "also check formatting and the release build, and fail on warnings",
        ),
        Opt::flag(
            "--baseline",
            "in a terminal: record the `PERF` warnings of the check and the audit as known, in `perf-baseline.toml`",
        )
        .cli_only(),
    ],
    for_agents: true,
    tool: Some(&[]),
    exclusive: &[&["--ci", "--baseline"]],
    writes: false,
    run,
};

/// At most this many problems in what a hook says: the agent runs `balise check` for all.
const HOOK_SHOWN: usize = 10;

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let root = project::require(&context.cwd, "check")?;
    if parsed.has("--baseline") {
        return baseline(&root, context);
    }
    let ci = parsed.has("--ci");
    let (checked, note) = checked(&root, ci, context)?;
    let mut report = report(&checked, note, ci, Painter(context.color));
    if !ci {
        // Shown in its note: the hook does not say them again.
        unseen(&root, &checked.waiting);
        let performance = checked
            .diagnostics
            .iter()
            .any(|d| d.code.starts_with("PERF"));
        let reminder = match performance {
            true => crate::prod::remind(&root, Moment::Performance, &[]),
            false => None,
        }
        .or_else(|| crate::prod::remind(&root, Moment::Sizes, &checked.unsized_models));
        if let Some(reminder) = reminder {
            report.text.push_str(&format!("\n{reminder}"));
        }
    }
    Ok(report)
}

/// `--baseline`: the `PERF` warnings of the check and of the audit, recorded as known. The
/// user's to run, in a terminal: an agent would silence what it was asked to fix.
fn baseline(root: &Path, context: &mut Context) -> Result<Report, Failure> {
    if !context.interactive {
        return Err(Failure::problem(
            CLI0009,
            &[("command", "check --baseline")],
            &[("example", "balise check --baseline")],
        ));
    }
    // What is known is said again, then recorded anew.
    let _ = std::fs::remove_file(root.join(crate::baseline::FILE));
    let (checked, note) = checked(root, false, context)?;
    let p = Painter(context.color);
    if checked.errors() > 0 {
        let mut report = report(&checked, note, false, p);
        report.text.push_str(
            "\n\nNo baseline recorded: fix the errors first, so that every query is read.",
        );
        return Ok(report);
    }
    let _ = writeln!(context.output, "{}", p.dim("Running the tests…"));
    let audit = crate::commands::audit::audited(root, context, None, false)?;
    let mut known: Vec<Known> = Vec::new();
    let mut add = |key: String, source: Source| {
        if !known.iter().any(|k| k.key == key && k.source == source) {
            known.push(Known { key, source });
        }
    };
    for key in checked.diagnostics.iter().filter_map(check::baseline_key) {
        add(key, Source::Check);
    }
    for item in audit
        .items
        .iter()
        .filter(|item| item.severity == Severity::Warning)
    {
        add(item.baseline_key(), Source::Audit);
    }
    crate::baseline::write(root, &known).map_err(|error| {
        Failure::problem(
            CLI0012,
            &[
                (
                    "path",
                    &root.join(crate::baseline::FILE).display().to_string(),
                ),
                ("cause", &error.to_string()),
            ],
            &[],
        )
    })?;
    let text = format!(
        "{} recorded in `{}`: `balise check` and `balise audit` count them on their last line, and each leaves the file once fixed.",
        match known.len() {
            1 => "1 known finding".to_string(),
            n => format!("{n} known findings"),
        },
        crate::baseline::FILE
    );
    let data = Value::Object(vec![(
        "known".into(),
        Value::Array(known.iter().map(|k| Value::Text(k.key.clone())).collect()),
    )]);
    Ok(Report::new(p.success(&text), data))
}

/// Checks the project at `root`: on this machine with its Rust, or in the dev container;
/// what was found, and a note on where it ran in the container.
pub(crate) fn checked(
    root: &Path,
    ci: bool,
    context: &mut Context,
) -> Result<(Checked, Option<&'static str>), Failure> {
    let p = Painter(context.color);
    if context.machine.installed("cargo") {
        if context.interactive {
            let name = project::package_name(root).unwrap_or_default();
            let _ = writeln!(context.output, "{}", p.dim(&format!("Checking {name}…")));
        }
        let typescript = check::Runner::of(root, context.machine);
        let mut checked = check::run(root, ci, &typescript)?;
        // The SQL written in the draft, once the app builds; errors come first.
        let mut note = None;
        if project::has_orm(root) && checked.errors() == 0 {
            let (found, not_run) = check::draft::check(root, context)?;
            checked.diagnostics.splice(0..0, found);
            note = not_run;
        }
        return Ok((checked, note));
    }
    if !context.machine.installed("docker") {
        return Err(Failure::problem(CLI0013, &[("command", "check")], &[]));
    }
    let compose = Compose::new(root, context.machine, false)?;
    let running = compose.running(context.machine)?;
    let note = crate::dev::docker::note(running, context.machine);
    if let (true, Some(note)) = (context.interactive, note) {
        let _ = writeln!(context.output, "{}", p.dim(note));
    }
    Ok((compose.check(running, ci)?, note))
}

/// Whether the hook's event asks for a check: the end of a task, once. Claude Code says
/// `stop_hook_active` when the agent continues because this hook blocked: it is let finish
/// then, so that it never loops on what it cannot fix.
pub(crate) fn hook_should_run(context: &mut Context) -> bool {
    let mut input = String::new();
    let _ = context.input.read_to_string(&mut input);
    let Ok(event) = balise_core::json::parse(input.as_bytes()) else {
        return true;
    };
    let name = crate::value::text(&event, "hook_event_name").unwrap_or("Stop");
    let again = matches!(
        crate::value::get(&event, "stop_hook_active"),
        Some(Value::Bool(true))
    );
    matches!(name, "Stop" | "SubagentStop") && !again
}

/// What a hook says of the problems `balise check` found, in short, without the code around
/// them; `None` without any. A route without a guard whose decision was said to the agent,
/// the user's, is theirs now: it no longer blocks.
pub(crate) fn hook_problems(checked: &Checked, said: &[String]) -> Option<String> {
    let handed = |d: &Diagnostic| {
        d.code == "DEV0022"
            && said.iter().any(|id| {
                checked.waiting.contains(id)
                    && d.fix
                        .as_ref()
                        .is_some_and(|fix| fix.contains(&format!("(`{id}`)")))
            })
    };
    let shown: Vec<&Diagnostic> = checked.diagnostics.iter().filter(|d| !handed(d)).collect();
    if shown.is_empty() {
        return None;
    }
    let count = |severity| shown.iter().filter(|d| d.severity == severity).count();
    let count = render::summary(
        count(check::Severity::Error),
        count(check::Severity::Warning),
        0,
        true,
        Painter(false),
    );
    let count = count
        .trim_start_matches("✗ ")
        .replace(" (`--ci` fails on warnings)", "");
    let mut out = format!("balise check: {count} left. Fix them before finishing:\n");
    for d in shown.iter().take(HOOK_SHOWN) {
        out.push_str(&format!("\n{} {}", d.severity.name(), d.code));
        if let Some(file) = &d.file {
            out.push_str(&format!(" at {file}:{}", d.line));
            if let Some(function) = &d.function {
                out.push_str(&format!(" in {function}"));
            }
        }
        out.push_str(&format!(": {}\n", d.message));
        if let Some(fix) = &d.fix {
            out.push_str(&format!("  fix: {fix}\n"));
        }
    }
    let more = shown.len().saturating_sub(HOOK_SHOWN);
    if more > 0 {
        out.push_str(&format!("\n…and {more} more: run `balise check`.\n"));
    }
    Some(out)
}

/// The note on the user's decisions, when one of them was never said to the agent: each is
/// said once, the agent tells the user, then finishes.
pub(crate) fn hook_decisions(checked: &Checked, root: &Path) -> Option<String> {
    if unseen(root, &checked.waiting).is_empty() {
        return None;
    }
    checked
        .notes
        .iter()
        .find(|note| note.contains("`balise approve`"))
        .cloned()
}

/// What the hook says once of a front end TypeScript could not check: start the app, whose
/// image lets `balise check` run it from then on, even once the app is stopped. Said again
/// only after TypeScript ran once.
pub(crate) fn hook_typescript(checked: &Checked, root: &Path) -> Option<String> {
    let path = root.join(".balise/dev/typescript-said");
    let Some(skipped) = checked.front_unchecked() else {
        let _ = std::fs::remove_file(&path);
        return None;
    };
    if path.exists() {
        return None;
    }
    let _ = std::fs::create_dir_all(root.join(".balise/dev"));
    let _ = std::fs::write(&path, "");
    Some(format!(
        "{} ({}).\nStart the app, `balise dev start` (the `dev` tool), then run `balise check` again: it type-checks the pages, and keeps doing so once the app is stopped.",
        skipped.message, skipped.code
    ))
}

/// The decisions already said to the agent, by the hook or by `balise check`.
pub(crate) fn said(root: &Path) -> Vec<String> {
    let path = root.join(".balise/dev/decisions-said");
    let said = std::fs::read_to_string(path).unwrap_or_default();
    said.lines().map(str::to_string).collect()
}

/// The ids of `waiting` not said yet, now recorded as said.
pub(crate) fn unseen(root: &Path, waiting: &[String]) -> Vec<String> {
    let path = root.join(".balise/dev/decisions-said");
    let said = std::fs::read_to_string(&path).unwrap_or_default();
    let unseen: Vec<String> = waiting
        .iter()
        .filter(|id| !said.lines().any(|line| line == id.as_str()))
        .cloned()
        .collect();
    if !unseen.is_empty() {
        let _ = std::fs::create_dir_all(root.join(".balise/dev"));
        let _ = std::fs::write(&path, format!("{said}{}\n", unseen.join("\n")));
    }
    unseen
}

/// A result with nothing to print: a hook speaks on standard error, or not at all.
pub(crate) fn silent(exit: u8) -> Report {
    Report {
        text: String::new(),
        data: Value::Null,
        exit,
    }
}

fn report(checked: &Checked, note: Option<&str>, ci: bool, p: Painter) -> Report {
    let mut parts: Vec<String> = checked
        .diagnostics
        .iter()
        .map(|d| render::diagnostic(d, p))
        .collect();
    for note in checked.notes.iter().map(String::as_str).chain(note) {
        parts.push(format!("note: {note}"));
    }
    let mut summary = render::summary(checked.errors(), checked.warnings(), checked.known, ci, p);
    // Its last line counts what was checked: a front end TypeScript did not run on is not.
    if checked.front_unchecked().is_some() {
        summary.push_str(" · front end not checked");
    }
    parts.push(summary);
    let mut data = checked.to_value();
    if let (Value::Object(fields), Some(note)) = (&mut data, note) {
        fields.push(("note".into(), Value::Text(note.into())));
    }
    Report {
        text: parts.join("\n\n"),
        data,
        exit: u8::from(checked.failed(ci)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checked(skipped: bool) -> Checked {
        let diagnostics = match skipped {
            true => vec![Diagnostic::coded(
                check::Severity::Warning,
                balise_core::error_codes::DEV0034,
                &[("cause", "its packages are not installed yet")],
                &[],
            )],
            false => Vec::new(),
        };
        Checked {
            diagnostics,
            candidates: Vec::new(),
            waiting: Vec::new(),
            notes: Vec::new(),
            known: 0,
            unsized_models: Vec::new(),
        }
    }

    #[test]
    fn the_hook_says_once_that_typescript_did_not_run() {
        let root = std::env::temp_dir().join("balise-hook-typescript");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let not_run = checked(true);
        let said = hook_typescript(&not_run, &root).unwrap();
        assert!(
            said.contains("`balise dev start` (the `dev` tool)") && said.contains("DEV0034"),
            "{said}"
        );
        assert_eq!(hook_typescript(&not_run, &root), None);
        // Once it ran, a next time it cannot is said again.
        assert_eq!(hook_typescript(&checked(false), &root), None);
        assert!(hook_typescript(&not_run, &root).is_some());
    }

    /// `✓ 0 errors` is not said of a front end TypeScript did not run on: it is a warning
    /// with its code, and the last line says so.
    #[test]
    fn the_last_line_says_the_front_end_was_not_checked() {
        let not_run = checked(true);
        assert!(!not_run.failed(false) && not_run.failed(true));
        let text = report(&not_run, None, false, Painter(false)).text;
        assert!(text.contains("DEV0034"), "{text}");
        assert!(
            text.ends_with("✓ 0 errors · 1 warning · front end not checked"),
            "{text}"
        );
        let text = report(&checked(false), None, false, Painter(false)).text;
        assert!(text.ends_with("✓ 0 errors · 0 warnings"), "{text}");
    }
}
