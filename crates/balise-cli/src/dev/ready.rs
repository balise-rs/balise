//! Whether the app started by `balise dev --detach` answers, and why not: read from the dev
//! journal, where the supervisor in the container writes each build, how it ended, and the
//! app's errors. `--detach` and `status` wait with it, so that nobody polls.

use std::path::Path;
use std::time::{Duration, Instant};

use balise_core::error_codes::{DEV0001, DEV0002, DEV0011, DEV0012};

use super::front::{FAILURES, FRONT_READY, INSTALLING, STARTING};
use super::{BUILDING, BUILT, READY, REBUILDING, RESTARTING};
use crate::Failure;
use crate::journal::{self, Record};
use crate::value::text;

/// How long a command waits for the app: under the two minutes after which agents stop
/// waiting for a command.
pub const WAIT: Duration = Duration::from_secs(90);
const POLL: Duration = Duration::from_millis(100);

/// Where the app is.
pub enum State {
    /// It answers; `failed` holds the errors of a later build that failed, while the last
    /// version that built keeps answering.
    Answers { failed: Option<String> },
    /// It builds, or starts; what it waits for, when it is not the build.
    Building { waiting: Option<&'static str> },
    /// It does not build, or it stopped: nothing will answer until a change.
    Failed(Failure),
}

/// The app's state now: `answers` asks it, the journal says why it does not. Only what was
/// written from `since` (milliseconds since the Unix epoch) counts.
pub fn state(root: &Path, since: u64, answers: &dyn Fn() -> bool) -> State {
    let records = journal::read(root).unwrap_or_default();
    let records: Vec<&Record> = records
        .iter()
        .filter(|record| record.kind() == "event" && record.ms() >= since)
        .collect();
    let (mut last, at) = last_outcome(&records);
    // A file saved after the last build: the supervisor has not seen it yet, and builds soon.
    if at > 0 && super::watch::newest(root) > at {
        last = Outcome::Building;
    }
    // While a build runs, what answers is the version before it.
    if !matches!(last, Outcome::Building) && answers() {
        // The pages answer once the front end's server does, not before.
        if super::has_front(root) {
            match front(&records) {
                Front::Ready => {}
                Front::Failed(failure) => return State::Failed(failure),
                Front::Starting(waiting) => {
                    return State::Building {
                        waiting: Some(waiting),
                    };
                }
            }
        }
        let failed = match last {
            Outcome::BuildFailed(errors) => Some(errors),
            _ => None,
        };
        return State::Answers { failed };
    }
    match last {
        Outcome::BuildFailed(errors) => {
            State::Failed(Failure::problem(DEV0011, &[("errors", &errors)], &[]))
        }
        Outcome::Stopped(cause) => {
            State::Failed(Failure::problem(DEV0012, &[("cause", &cause)], &[]))
        }
        Outcome::Building | Outcome::Ready => State::Building { waiting: None },
    }
}

/// Waits until the app answers or fails, [`WAIT`] at most.
pub fn wait(root: &Path, since: u64, answers: &dyn Fn() -> bool) -> State {
    let started = Instant::now();
    loop {
        let state = state(root, since, answers);
        if !matches!(state, State::Building { .. }) || started.elapsed() >= WAIT {
            return state;
        }
        std::thread::sleep(POLL);
    }
}

/// Where the front end's dev server is, from the journal.
pub enum Front {
    Ready,
    /// It installs its packages, or starts: what it waits for.
    Starting(&'static str),
    /// It does not run: nothing will answer a page until a change.
    Failed(Failure),
}

/// Where the front end is now, from the journal.
pub fn front_now(root: &Path) -> Front {
    let records = journal::read(root).unwrap_or_default();
    let records: Vec<&Record> = records.iter().filter(|r| r.kind() == "event").collect();
    front(&records)
}

/// Where the front end is: what its last line in the journal says; ready when none is left.
fn front(records: &[&Record]) -> Front {
    for record in records.iter().rev() {
        let Some(event) = record.event() else {
            continue;
        };
        let message = text(event, "message").unwrap_or_default();
        if let Some(code) = text(event, "code").and_then(balise_core::error_codes::find)
            && FAILURES.contains(&code.code())
        {
            return Front::Failed(Failure {
                code,
                message: message.to_string(),
                fix: text(event, "fix").unwrap_or_default().to_string(),
                exit: 1,
            });
        }
        if message.starts_with(FRONT_READY) {
            return Front::Ready;
        }
        if message.starts_with(INSTALLING) {
            return Front::Starting("the front end is installing its packages");
        }
        if message.starts_with(STARTING) {
            return Front::Starting("the front end's dev server is starting");
        }
    }
    // No line left of it: the journal rotated, and the front end ran long enough to be
    // ready. Waiting for a line that is gone would wait for ever.
    Front::Ready
}

/// How the last build ended, from the journal.
enum Outcome {
    /// The app said it is ready, or nothing is written: a journal from before `since`.
    Ready,
    /// A build runs, or it built and the app starts.
    Building,
    /// `1 error`: what the build failed with.
    BuildFailed(String),
    /// Why the app stopped after it built: its last error.
    Stopped(String),
}

/// The outcome, and when the journal said it; `0` when it says nothing.
fn last_outcome(records: &[&Record]) -> (Outcome, u64) {
    for (i, record) in records.iter().enumerate().rev() {
        let Some(event) = record.event() else {
            continue;
        };
        let message = text(event, "message").unwrap_or_default();
        match text(event, "code") {
            Some(code) if code == DEV0002.code() => {
                let errors = DEV0002.message().split('{').next().unwrap_or_default();
                let mut errors = message.trim_start_matches(errors).to_string();
                // The compiler's lines, which the event carries as its cause.
                if let Some(lines) = text(event, "cause") {
                    errors = format!("{errors}:\n  {}", lines.replace('\n', "\n  "));
                }
                return (Outcome::BuildFailed(errors), record.ms());
            }
            Some(code) if code == DEV0001.code() => {
                // The app's own error, written before it stopped, says why better.
                let cause = records[..i]
                    .iter()
                    .rev()
                    .take_while(|record| !starts_built(record))
                    .filter_map(|record| record.event())
                    .find(|event| text(event, "level") == Some("error"))
                    .map(|event| {
                        let message = text(event, "message").unwrap_or_default();
                        match text(event, "code") {
                            Some(code) => format!("{code} {message}"),
                            None => message.to_string(),
                        }
                    });
                let cause = cause.unwrap_or_else(|| message.to_string());
                return (Outcome::Stopped(cause), record.ms());
            }
            _ => {}
        }
        if message.starts_with(READY) {
            return (Outcome::Ready, record.ms());
        }
        if [BUILDING, REBUILDING, BUILT, RESTARTING]
            .iter()
            .any(|start| message.starts_with(start))
        {
            return (Outcome::Building, record.ms());
        }
    }
    (Outcome::Ready, 0)
}

fn starts_built(record: &Record) -> bool {
    record
        .event()
        .and_then(|event| text(event, "message"))
        .is_some_and(|message| message.starts_with(BUILT))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project whose journal holds these events, as `(level, code, message)`.
    fn journal(test: &str, events: &[(&str, &str, &str)]) -> std::path::PathBuf {
        let root = std::env::temp_dir().join("balise-ready-tests").join(test);
        let dir = root.join(balise_core::journal::DIR);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&dir).unwrap();
        let lines: Vec<String> = events
            .iter()
            .enumerate()
            .map(|(i, (level, code, message))| {
                let code = match code.is_empty() {
                    true => String::new(),
                    false => format!(r#","code":"{code}""#),
                };
                format!(
                    r#"{{"kind":"event","ms":{},"text":"{message}","event":{{"level":"{level}","message":"{message}"{code}}}}}"#,
                    1000 + i
                )
            })
            .collect();
        std::fs::write(dir.join(balise_core::journal::FILE), lines.join("\n")).unwrap();
        root
    }

    fn failure(state: State) -> String {
        match state {
            State::Failed(failure) => failure.report(),
            State::Answers { .. } => "answers".into(),
            State::Building { .. } => "building".into(),
        }
    }

    /// The compiler's errors, which the supervisor writes as the event's cause, are said
    /// with it: an agent reads them in `dev status`, never in the container's output.
    #[test]
    fn a_failed_build_says_its_errors() {
        let root = journal("errors", &[("info", "", "Building shop")]);
        let file = root
            .join(balise_core::journal::DIR)
            .join(balise_core::journal::FILE);
        let mut text = std::fs::read_to_string(&file).unwrap();
        text.push_str(
            r#"
{"kind":"event","ms":1001,"text":"","event":{"level":"warn","code":"DEV0002","message":"The build failed with 1 error","cause":"src/rates.rs:4:5: error[E0425]: cannot find value `rate`"}}"#,
        );
        std::fs::write(&file, text).unwrap();
        assert_eq!(
            failure(state(&root, 0, &|| false))
                .lines()
                .take(2)
                .collect::<Vec<_>>(),
            [
                "DEV0011: The app does not build: 1 error:",
                "  src/rates.rs:4:5: error[E0425]: cannot find value `rate`"
            ]
        );
    }

    #[test]
    fn a_failed_build_is_said_until_the_next_one() {
        let root = journal(
            "failed",
            &[
                ("info", "", "Building shop"),
                ("warn", "DEV0002", "The build failed with 2 errors"),
            ],
        );
        assert!(
            failure(state(&root, 0, &|| false))
                .starts_with("DEV0011: The app does not build: 2 errors")
        );
        // The last version that built answers; the failure is said with it.
        let State::Answers { failed } = state(&root, 0, &|| true) else {
            panic!()
        };
        assert_eq!(failed.as_deref(), Some("2 errors"));
        // Events from before the start do not count.
        assert_eq!(failure(state(&root, 2000, &|| false)), "building");
        assert_eq!(failure(state(&root, 2000, &|| true)), "answers");

        let root = journal(
            "rebuilding",
            &[
                ("warn", "DEV0002", "The build failed with 1 error"),
                ("info", "", "Rebuilding: src/main.rs changed"),
            ],
        );
        assert_eq!(failure(state(&root, 0, &|| false)), "building");
        // The version before the change answers: not the one asked for yet.
        assert_eq!(failure(state(&root, 0, &|| true)), "building");

        let root = journal(
            "ready",
            &[
                ("info", "", "Rebuilding: src/main.rs changed"),
                ("info", "", "Built in 0.4 s; restarting the app"),
                ("info", "", "Ready: http://localhost:3000/api"),
            ],
        );
        assert_eq!(failure(state(&root, 0, &|| true)), "answers");
    }

    #[test]
    fn a_stopped_app_says_its_own_error() {
        let root = journal(
            "stopped",
            &[
                ("info", "", "Built in 1.2 s"),
                ("error", "CFG0002", "`port` must be a number"),
                (
                    "error",
                    "DEV0001",
                    "The app stopped on its own (exit status 1)",
                ),
            ],
        );
        assert!(
            failure(state(&root, 0, &|| false)).starts_with(
                "DEV0012: The app built, then stopped: CFG0002 `port` must be a number"
            ),
        );
    }

    /// A project with a front end: `frontend/package.json` has a `dev` script.
    fn with_front(root: &Path) {
        std::fs::create_dir_all(root.join("frontend")).unwrap();
        std::fs::write(
            root.join("frontend/package.json"),
            r#"{"scripts":{"dev":"vite"}}"#,
        )
        .unwrap();
    }

    #[test]
    fn the_app_answers_once_the_front_end_listens() {
        let ready = (
            "info",
            "",
            "Ready: http://localhost:3000, the API under /api",
        );
        let root = journal(
            "front-starting",
            &[
                ("info", "", "Front end: installing its packages"),
                ("info", "", "Building shop"),
                ready,
            ],
        );
        with_front(&root);
        let State::Building { waiting } = state(&root, 0, &|| true) else {
            panic!("the front end is not ready")
        };
        assert_eq!(waiting, Some("the front end is installing its packages"));

        let root = journal(
            "front-ready",
            &[
                ("info", "", "Front end: installing its packages"),
                ("info", "", "Front end: ready on port 5173"),
                ("info", "", "Building shop"),
                ready,
            ],
        );
        with_front(&root);
        assert_eq!(failure(state(&root, 0, &|| true)), "answers");

        // Without a front end, nothing changes.
        let root = journal("no-front", &[("info", "", "Building shop"), ready]);
        assert_eq!(failure(state(&root, 0, &|| true)), "answers");
    }

    #[test]
    fn a_front_end_that_failed_is_said_with_its_code() {
        let root = journal(
            "front-failed",
            &[
                ("info", "", "Front end: installing its packages"),
                (
                    "error",
                    "DEV0017",
                    "`pnpm install` failed in `frontend/` (exit status 1)",
                ),
                ("info", "", "Building shop"),
                (
                    "info",
                    "",
                    "Ready: http://localhost:3000, the API under /api",
                ),
            ],
        );
        with_front(&root);
        assert!(failure(state(&root, 0, &|| true)).starts_with("DEV0017: "));
    }

    #[test]
    fn a_journal_without_a_front_end_line_does_not_block() {
        let ready = (
            "info",
            "",
            "Ready: http://localhost:3000, the API under /api",
        );
        let root = journal(
            "front-rotated",
            &[("info", "", "Rebuilding: a.rs changed"), ready],
        );
        with_front(&root);
        assert_eq!(failure(state(&root, 0, &|| true)), "answers");
        // What `balise page` reads.
        assert!(matches!(front_now(&root), Front::Ready));
        let root = journal(
            "front-starting-line",
            &[("info", "", "Front end: starting its dev server"), ready],
        );
        assert!(matches!(front_now(&root), Front::Starting(_)));
    }
}
