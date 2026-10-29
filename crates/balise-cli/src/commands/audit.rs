//! `balise audit`: runs the project's tests with the instrumentation of dev, and reports
//! what their requests did, ranked by impact; with `--scale`, on filled tables too. At the
//! end of an agent's task, `--hook` runs `balise check`, then the audit, and blocks on what
//! is left.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use balise_core::error_codes::CLI0004;
use balise_core::json;

use crate::args::{Opt, Parsed};
use crate::audit::report::{self, Audit, Inputs, Item, Severity};
use crate::audit::{self, escapes};
use crate::baseline::{self, Source};
use crate::commands::check;
use crate::style::Painter;
use crate::{Command, Context, Failure, Report, journal, project};

pub const COMMAND: Command = Command {
    name: "audit",
    summary: "Run the tests with the instrumentation of dev and report what their requests did: the tests that fail, the findings ranked by impact with their fix, each route's queries and time, the problems seen in dev since the last audit, the escape hatches, and what changed since the last audit.",
    arguments: "",
    options: &[
        Opt::flag(
            "--scale",
            "run the tests again on tables filled to their declared size, and compare",
        ),
        Opt::value(
            "--rows",
            "count",
            &[],
            "with `--scale`, the rows of a table that declares no size: 10000 by default",
        ),
        Opt::flag(
            "--hook",
            "run by an agent's hook at the end of a task: `balise check`, then the audit; blocks on what is left",
        )
        .cli_only(),
    ],
    for_agents: true,
    tool: Some(&[]),
    exclusive: &[&["--hook", "--scale"], &["--hook", "--rows"]],
    writes: false,
    run,
};

/// The rows of a table that declares no size, at scale.
const ROWS: u64 = 10_000;

/// At most this many problems in what a hook says: the agent runs `balise audit` for all.
const HOOK_SHOWN: usize = 10;

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    if parsed.has("--hook") {
        return hook(context);
    }
    let root = project::require(&context.cwd, "audit")?;
    let rows = match parsed.value("--rows") {
        Some(text) => Some(text.parse::<u64>().ok().filter(|n| *n > 0).ok_or_else(|| {
            Failure::usage(
                CLI0004,
                &[
                    ("value", text),
                    ("option", "--rows"),
                    ("expected", "a whole number from 1: `100000`"),
                ],
                &[],
            )
        })?),
        None => None,
    };
    let scale = (parsed.has("--scale") || rows.is_some()).then(|| rows.unwrap_or(ROWS));
    let p = Painter(context.color);
    if context.interactive {
        let _ = writeln!(context.output, "{}", p.dim("Running the tests…"));
    }
    let audit = audited(&root, context, scale, true)?;
    Ok(Report {
        text: audit.render(p),
        data: audit.to_value(),
        exit: u8::from(audit.failed()),
    })
}

/// Runs the tests, at scale too with `scale`, and builds the report, with the routes no
/// test calls when `routes`; it becomes the last one.
pub(crate) fn audited(
    root: &Path,
    context: &mut Context,
    scale: Option<u64>,
    routes: bool,
) -> Result<Audit, Failure> {
    let run = audit::run(root, context, None)?;
    let scaled = match scale {
        Some(rows) => {
            if context.interactive {
                let note = "Filling the tables, then running the tests again…";
                let _ = writeln!(context.output, "{}", Painter(context.color).dim(note));
            }
            Some((rows, audit::run(root, context, Some(rows))?))
        }
        None => None,
    };
    let handlers = match routes {
        true => audit::handlers(root, context),
        false => None,
    };
    let last = std::fs::read(root.join(audit::LAST))
        .ok()
        .and_then(|bytes| json::parse(&bytes).ok());
    let since = last
        .as_ref()
        .map_or(0, |last| crate::value::number(last, "ms") as u64);
    let records = journal::read(root).unwrap_or_default();
    let baseline: Vec<String> = baseline::read(root)
        .unwrap_or_default()
        .into_iter()
        .filter(|known| known.source == Source::Audit)
        .map(|known| known.key)
        .collect();
    let audit = report::build(
        &run,
        Inputs {
            scaled: scaled.as_ref().map(|(rows, run)| (*rows, run)),
            handlers: handlers.as_deref(),
            seen: report::seen(&records, since),
            escapes: escapes::find(root),
            last: last.as_ref(),
            baseline,
        },
    );
    // A known finding fixed leaves the baseline.
    let warnings: Vec<String> = audit
        .items
        .iter()
        .chain(&audit.known)
        .filter(|item| item.severity == Severity::Warning)
        .map(Item::baseline_key)
        .collect();
    baseline::known(root, Source::Audit, &warnings, true);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let mut text = String::new();
    json::write_value(&mut text, &report::last(&audit, now));
    let _ = std::fs::write(root.join(audit::LAST), text);
    Ok(audit)
}

/// At the end of a task: `balise check`, then, when it finds nothing, the audit. What is
/// left goes to the agent on standard error, with exit code `2`, so that its hook blocks.
fn hook(context: &mut Context) -> Result<Report, Failure> {
    if !check::hook_should_run(context) {
        return Ok(check::silent(0));
    }
    let root = project::require(&context.cwd, "audit")?;
    let (checked, _) = check::checked(&root, false, context)?;
    let decisions = check::hook_decisions(&checked, &root);
    let said = match check::hook_problems(&checked) {
        Some(problems) => Some(problems),
        None => audited(&root, context, None, false)?.hook(HOOK_SHOWN),
    };
    let text = match (said, decisions) {
        (None, None) => return Ok(check::silent(0)),
        (Some(said), None) => said,
        (Some(said), Some(note)) => format!("{said}\n{note}\n"),
        (None, Some(note)) => format!("balise check: {note}\n"),
    };
    let _ = write!(context.output, "{text}");
    let _ = context.output.flush();
    Ok(check::silent(2))
}
