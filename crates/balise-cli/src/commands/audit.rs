//! `balise audit`: runs the project's tests with the instrumentation of dev, and reports
//! what their requests did, ranked by impact; with `--scale`, on filled tables too. At the
//! end of an agent's task, `--hook` runs `balise check`, then the audit, and blocks on what
//! is left. `--from-prod` imports a production report instead, and `--fixed` and `--accept`
//! record what was done of its findings.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use balise_core::error_codes::CLI0004;
use balise_core::json;

use crate::args::{Opt, Parsed};
use crate::audit::report::{self, Audit, Front, Inputs, Item, Severity};
use crate::audit::{self, escapes};
use crate::baseline::{self, Source};
use crate::commands::check;
use crate::prod::{self, Moment};
use crate::style::Painter;
use crate::{Command, Context, Failure, Report, front_tests, journal, missing, project};

pub const COMMAND: Command = Command {
    name: "audit",
    summary: "Run the tests with the instrumentation of dev, and the front-end tests, and report what the requests did: the tests that fail, the findings ranked by impact with their fix, each route's queries and time, the problems seen in dev since the last audit, the escape hatches, and what changed since the last audit. With `--from-prod report.json`, import a production report instead.",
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
        Opt::value(
            "--from-prod",
            "file",
            &[],
            "import a production report, what `./app report` wrote: its findings nobody handled, the tables larger than their models say, the indexes and the expensive queries; the tests do not run",
        ),
        Opt::value(
            "--fixed",
            "id",
            &[],
            "mark a finding of the last production report fixed, once its fix is in the code",
        ),
        Opt::value(
            "--accept",
            "id",
            &[],
            "mark a finding of the last production report right as it is, with `--reason`: a decision, approved as the policy says",
        ),
        Opt::value(
            "--reason",
            "text",
            &[],
            "with `--accept`, why the finding is right as it is",
        ),
        Opt::flag(
            "--hook",
            "run by an agent's hook at the end of a task: `balise check`, then the audit; blocks on what is left",
        )
        .cli_only(),
    ],
    for_agents: true,
    tool: Some(&[]),
    exclusive: &[
        &["--hook", "--scale"],
        &["--hook", "--rows"],
        &["--from-prod", "--scale"],
        &["--from-prod", "--rows"],
        &["--from-prod", "--hook"],
        &["--from-prod", "--fixed"],
        &["--from-prod", "--accept"],
        &["--fixed", "--accept"],
        &["--fixed", "--scale"],
        &["--fixed", "--rows"],
        &["--fixed", "--hook"],
        &["--accept", "--scale"],
        &["--accept", "--rows"],
        &["--accept", "--hook"],
    ],
    // It records what changed since the last audit and prunes `perf-baseline.toml`;
    // `--fixed` and `--accept` record what was done of a production finding.
    writes: true,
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
    if let Some(path) = parsed.value("--from-prod") {
        return prod::import(&root, path, context);
    }
    if let Some(id) = parsed.value("--fixed") {
        return prod::mark_fixed(&root, id, context);
    }
    if let Some(id) = parsed.value("--accept") {
        let Some(reason) = parsed.value("--reason").filter(|r| !r.trim().is_empty()) else {
            return Err(missing(
                "audit",
                "`--reason`, why the finding is right as it is",
                &format!("balise audit --accept {id} --reason \"a retry of the client, harmless\""),
            ));
        };
        return prod::accept(&root, id, reason, context);
    }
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
    let mut text = audit.render(p);
    let performance = audit.items.iter().any(|item| item.code.starts_with("PERF"));
    let reminder = prod::remind(&root, Moment::Audit, &[]).or_else(|| {
        performance
            .then(|| prod::remind(&root, Moment::Performance, &[]))
            .flatten()
    });
    if let Some(reminder) = reminder {
        text.push_str(&format!("\n\n{reminder}"));
    }
    Ok(Report {
        text,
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
    let front =
        front_tests::wanted(root).map(|_| match front_tests::run(root, context, &[], false) {
            Ok(run) => Front::Ran(run),
            Err(failure) => Front::NotRun(format!("{} ({})", failure.message, failure.code.code())),
        });
    let routes = match routes {
        true => audit::routes(root, context),
        false => None,
    };
    let handlers = routes.as_ref().map(audit::handlers);
    let rules = routes.as_ref().and_then(audit::RouteRules::of);
    let previous_rules = audit::read_rules(root);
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
    let mut audit = report::build(
        &run,
        Inputs {
            scaled: scaled.as_ref().map(|(rows, run)| (*rows, run)),
            handlers: handlers.as_deref(),
            rules: rules.as_ref(),
            previous_rules: previous_rules.as_ref(),
            seen: report::seen(&records, since),
            escapes: escapes::find_reached(root, routes.as_ref()),
            last: last.as_ref(),
            baseline,
            sources: audit::sources_digest(root),
        },
    );
    audit.front = front;
    // A known finding fixed leaves the baseline; one not reproduced stays: nothing changed.
    let warnings: Vec<String> = audit
        .items
        .iter()
        .chain(&audit.known)
        .filter(|item| item.severity == Severity::Warning)
        .map(Item::baseline_key)
        .chain(
            audit
                .changes
                .iter()
                .flat_map(|changes| changes.vanished_keys.iter().cloned()),
        )
        .collect();
    baseline::known(root, Source::Audit, &warnings, true);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let mut text = String::new();
    json::write_value(&mut text, &report::last(&audit, now));
    let _ = std::fs::write(root.join(audit::LAST), text);
    // Said once: the next audit compares with these rules. Not kept when the app did not
    // say them, so that the hook and a failed description leave the last ones to compare.
    if let Some(rules) = &rules {
        audit::write_rules(root, &rules.inputs);
    }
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
    let said = check::said(&root);
    let decisions = check::hook_decisions(&checked, &root);
    // Said once, as a decision is: the pages of the front end were never type-checked.
    let typescript = check::hook_typescript(&checked, &root);
    let decisions = match (decisions, typescript) {
        (Some(decisions), Some(typescript)) => Some(format!("{decisions}\n{typescript}")),
        (decisions, typescript) => decisions.or(typescript),
    };
    let mut balise = None;
    let said = match check::hook_problems(&checked, &said) {
        Some(problems) => Some(problems),
        None => {
            let mut audit = audited(&root, context, None, false)?;
            balise = balise_note(&root, &mut audit);
            let timing = settle_timing(&root, context, &mut audit);
            let said = audit.hook(HOOK_SHOWN);
            let timing = match (timing, front_note(&root, &audit)) {
                (Some(timing), Some(front)) => Some(format!("{timing}\n{front}")),
                (timing, front) => timing.or(front),
            };
            match (said, timing) {
                (said, None) => said,
                (None, Some(note)) => Some(format!("balise audit: {note}\n")),
                (Some(said), Some(note)) => Some(format!("{said}\n{note}\n")),
            }
        }
    };
    let Some((text, exit)) = hook_outcome(said, decisions, balise) else {
        return Ok(check::silent(0));
    };
    let _ = write!(context.output, "{text}");
    let _ = context.output.flush();
    Ok(check::silent(exit))
}

/// What the hook says once of front-end tests that could not run: said again only after
/// they ran once.
fn front_note(root: &Path, audit: &Audit) -> Option<String> {
    let path = root.join(".balise/dev/front-tests-said");
    let Some(Front::NotRun(why)) = &audit.front else {
        let _ = std::fs::remove_file(&path);
        return None;
    };
    if path.exists() {
        return None;
    }
    let _ = std::fs::create_dir_all(root.join(".balise/dev"));
    let _ = std::fs::write(&path, "");
    Some(format!("the front end was not tested: {why}"))
}

/// What the hook writes and its exit code, `2` to block; `None` when it has nothing to say.
/// The note about Balise's own slowness goes with the rest, and never blocks by itself.
fn hook_outcome(
    said: Option<String>,
    decisions: Option<String>,
    balise: Option<String>,
) -> Option<(String, u8)> {
    let text = match (said, decisions) {
        (None, None) => return balise.map(|note| (format!("balise audit: {note}\n"), 0)),
        (Some(said), None) => said,
        (Some(said), Some(note)) => format!("{said}\n{note}\n"),
        (None, Some(note)) => format!("balise check: {note}\n"),
    };
    Some(match balise {
        Some(note) => (format!("{text}\n{note}\n"), 2),
        None => (text, 2),
    })
}

/// Takes `PERF0012` out of what blocks and says it once. No test runs again for it: confirmed
/// or not, the app cannot be held for a slowness that is Balise's.
fn balise_note(root: &Path, audit: &mut Audit) -> Option<String> {
    let taken = audit.take_balise_slowness();
    let keys: Vec<String> = taken.iter().map(|(key, _)| key.clone()).collect();
    let unseen = check::unseen(root, &keys);
    let notes: Vec<String> = taken
        .into_iter()
        .filter(|(key, _)| unseen.contains(key))
        .map(|(_, note)| note)
        .collect();
    (!notes.is_empty()).then(|| {
        format!(
            "note, not blocking (said once): the event loop was held inside Balise, not by your code. {}",
            notes.join("; ")
        )
    })
}

/// A timing finding (`PERF0002`) depends on the load of the machine, so it blocks only when
/// it is not an accident: the last audit had it too, or, on a first sighting, the tests that
/// raised it, run again alone and one at a time, show it again. A finding that did not come
/// from a test cannot be run again: only the last audit decides. The others leave the report
/// and become a note, said once.
fn settle_timing(root: &Path, context: &mut Context, audit: &mut Audit) -> Option<String> {
    let first: Vec<&Item> = audit
        .items
        .iter()
        .filter(|item| item.code == "PERF0002" && !audit.recurring.contains(&item.key()))
        .collect();
    let mut tests: Vec<String> = first
        .iter()
        .filter(|item| !item.test.is_empty())
        .map(|item| item.test.clone())
        .collect();
    tests.sort();
    tests.dedup();
    let again = match tests.is_empty() {
        true => Again::NotRun,
        false => match audit::run_tests(root, context, None, &tests) {
            Ok(run) => Again::Shown(
                first
                    .iter()
                    .map(|item| item.key())
                    .filter(|key| report::shows(&run, key))
                    .collect(),
            ),
            Err(_) => Again::Failed,
        },
    };
    let gone = not_blocking(&first, &again);
    let mut notes = Vec::new();
    audit.items.retain(|item| {
        if !gone.contains(&item.key()) {
            return true;
        }
        notes.push((
            item.key(),
            format!(
                "{} at {} in {}: {}",
                item.code, item.location, item.handler, item.message
            ),
        ));
        false
    });
    let unseen = check::unseen(root, &gone);
    let notes: Vec<String> = notes
        .into_iter()
        .filter(|(key, _)| unseen.contains(key))
        .map(|(_, note)| note)
        .collect();
    if notes.is_empty() {
        return None;
    }
    let why = match again {
        Again::Failed => "the tests could not be run again to confirm it",
        _ => {
            "it did not show again when its tests ran alone, so the machine's load is the likelier cause"
        }
    };
    Some(format!(
        "note, not blocking (said once): a step of the event loop was slow once and {why}. {}",
        notes.join("; ")
    ))
}

/// What running again the tests behind first-sighting timing findings gave.
#[derive(Debug, PartialEq, Eq)]
enum Again {
    /// No finding came from a test: nothing to run.
    NotRun,
    /// The tests could not be run.
    Failed,
    /// The keys of the findings the run showed again.
    Shown(Vec<String>),
}

/// The keys of the first-sighting findings that do not block: those the run did not show
/// again, those that came from no test, and all of them when the run itself failed.
fn not_blocking(first: &[&Item], again: &Again) -> Vec<String> {
    first
        .iter()
        .filter(|item| match again {
            Again::Shown(shown) => item.test.is_empty() || !shown.contains(&item.key()),
            Again::NotRun | Again::Failed => true,
        })
        .map(|item| item.key())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::report::Severity;

    fn timing(location: &str, test: &str) -> Item {
        Item {
            code: "PERF0002".into(),
            severity: Severity::Warning,
            handler: "tasks::import".into(),
            location: location.into(),
            message: "slow".into(),
            fix: String::new(),
            requests: 1,
            time_ms: 12,
            test: test.into(),
            scale: false,
            edit: None,
        }
    }

    #[test]
    fn a_timing_finding_blocks_only_when_it_is_confirmed() {
        let recurring = timing("src/a.rs:1", "t::a");
        let reproduced = timing("src/b.rs:2", "t::b");
        let accident = timing("src/c.rs:3", "t::c");
        let from_a_request = timing("src/d.rs:4", "");
        // The last audit had `recurring`: it is not a first sighting, so it is not offered
        // for a re-run and is never in the list of those that do not block.
        let first = [&reproduced, &accident, &from_a_request];
        let again = Again::Shown(vec![reproduced.key()]);
        assert_eq!(
            not_blocking(&first, &again),
            [accident.key(), from_a_request.key()]
        );
        assert!(!not_blocking(&first, &again).contains(&recurring.key()));
        // Nothing to run again: only the last audit decides.
        assert_eq!(
            not_blocking(&[&from_a_request], &Again::NotRun),
            [from_a_request.key()]
        );
        // The tests could not run: said so, not blocking.
        assert_eq!(
            not_blocking(&[&reproduced], &Again::Failed),
            [reproduced.key()]
        );
    }

    /// The audit of a run whose tests logged these findings, the last audit having had them.
    fn audit_of(codes: &[&str]) -> Audit {
        let journal: String = codes
            .iter()
            .map(|code| {
                format!(
                    r#"{{"kind":"event","ms":1,"text":"…","event":{{"level":"warn","code":"{code}","message":"slow","handler":"orders::list","location":"src/orders/mod.rs:9","fix":"Fix it.","request_id":"r1"}},"test":"orders::tests::lists"}}
"#
                )
            })
            .collect();
        let inputs = |last| Inputs {
            scaled: None,
            handlers: None,
            rules: None,
            previous_rules: None,
            seen: Vec::new(),
            escapes: Vec::new(),
            last,
            baseline: Vec::new(),
            sources: String::new(),
        };
        let run = audit::Run::read(&journal);
        let first = report::build(&run, inputs(None));
        let last = report::last(&first, 1);
        report::build(&run, inputs(Some(&last)))
    }

    #[test]
    fn front_end_tests_that_cannot_run_are_said_once() {
        let root = std::env::temp_dir().join(format!("balise-hook-front-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut audit = audit_of(&[]);
        audit.front = Some(Front::NotRun("no pnpm (DEV0045)".into()));
        let note = front_note(&root, &audit).expect("said");
        assert!(note.contains("not tested: no pnpm (DEV0045)"), "{note}");
        assert_eq!(front_note(&root, &audit), None);
        // Once they ran, a next time they cannot is said again.
        assert_eq!(front_note(&root, &audit_of(&[])), None);
        assert!(front_note(&root, &audit).is_some());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_slowness_of_balise_never_blocks_the_hook() {
        let root = std::env::temp_dir().join(format!("balise-hook-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut alone = audit_of(&["PERF0012"]);
        assert!(alone.recurring.iter().any(|key| key.contains("PERF0012")));
        let note = balise_note(&root, &mut alone).expect("said");
        assert!(note.contains("PERF0012 at src/orders/mod.rs:9"), "{note}");
        assert_eq!(alone.hook(10), None);
        let (_, exit) = hook_outcome(None, None, Some(note)).unwrap();
        assert_eq!(exit, 0);
        // Said once.
        assert_eq!(balise_note(&root, &mut audit_of(&["PERF0012"])), None);
        std::fs::remove_dir_all(&root).unwrap();

        std::fs::create_dir_all(&root).unwrap();
        let mut both = audit_of(&["PERF0012", "PERF0001"]);
        let note = balise_note(&root, &mut both);
        let said = both.hook(10).expect("blocks");
        assert!(said.contains("1 problem left"), "{said}");
        assert!(
            said.contains("PERF0001") && !said.contains("PERF0012"),
            "{said}"
        );
        let (text, exit) = hook_outcome(Some(said), None, note).unwrap();
        assert_eq!(exit, 2);
        assert!(text.contains("note, not blocking"), "{text}");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
