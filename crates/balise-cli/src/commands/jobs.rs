//! `balise jobs`: the queue of the dev database, the jobs given up, `retry` and `cancel`. The app
//! answers itself, built with `dev`, since only it reads its database.

use balise_core::error_codes::{CLI0003, CLI0004, JOB0008};
use balise_core::json::{Number, Value};

use crate::args::{Arg, Opt, Parsed};
use crate::style::Painter;
use crate::value::{array, get, text};
use crate::{Command, Context, Failure, Report, app, project};

pub const COMMAND: Command = Command {
    name: "jobs",
    summary: "Show the job queue of the dev database, put a job given up back in it, or remove one: `balise jobs`, `balise jobs --failed`, `balise jobs retry <id>`, `balise jobs cancel <id>`.",
    arguments: "[retry <id> | cancel <id>]",
    options: &[
        Opt::flag("--failed", "only the jobs given up, with their error"),
        Opt::value(
            "--job",
            "name",
            &[],
            "only the jobs of this function, by the end of its module path: `read_listing`",
        ),
        Opt::flag("--all-failed", "with `retry`: every job given up, not one"),
    ],
    for_agents: true,
    tool: Some(&[
        Arg::one_of(
            "action",
            &["retry", "cancel"],
            false,
            "`retry` puts a job given up back in the queue, `cancel` removes a job that waits or was given up; leave it out to list the queue",
        ),
        Arg::optional(
            "id",
            "with `retry` or `cancel`: the job's id, `job_…` (or `--all-failed` with `retry`)",
        ),
    ]),
    exclusive: &[],
    writes: true,
    run,
};

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let root = project::require(&context.cwd, "jobs")?;
    if !project::has_feature(&root, "jobs") {
        return Err(Failure::problem(JOB0008, &[("command", "jobs")], &[]));
    }
    let mut args: Vec<String> = vec!["jobs".into()];
    match parsed.positionals.as_slice() {
        [] => {
            if parsed.has("--failed") {
                args.push("--failed".into());
            }
            if let Some(name) = parsed.value("--job") {
                args.push("--job".into());
                args.push(name.to_string());
            }
        }
        [action, rest @ ..] if action == "retry" => match (rest, parsed.has("--all-failed")) {
            ([id], false) => args.extend(["retry".into(), id.clone()]),
            ([], true) => args.extend(["retry".into(), "--all-failed".into()]),
            ([], false) => {
                return Err(Failure::usage(
                    CLI0003,
                    &[
                        ("command", "jobs retry"),
                        ("missing", "the id of a job given up, or `--all-failed`"),
                    ],
                    &[(
                        "example",
                        "balise jobs retry job_01jb8xk3m2f7q9t0v5n6c4d2ha",
                    )],
                ));
            }
            _ => {
                return Err(Failure::usage(
                    CLI0004,
                    &[
                        ("value", &rest.join(" ")),
                        ("option", "balise jobs retry"),
                        ("expected", "one id, or `--all-failed`"),
                    ],
                    &[],
                ));
            }
        },
        [action, rest @ ..] if action == "cancel" => match (rest, parsed.has("--all-failed")) {
            ([id], false) => args.extend(["cancel".into(), id.clone()]),
            ([], false) => {
                return Err(Failure::usage(
                    CLI0003,
                    &[
                        ("command", "jobs cancel"),
                        ("missing", "the id of the job to cancel"),
                    ],
                    &[(
                        "example",
                        "balise jobs cancel job_01jb8xk3m2f7q9t0v5n6c4d2ha",
                    )],
                ));
            }
            _ => {
                let value = match parsed.has("--all-failed") {
                    true => "--all-failed".to_string(),
                    false => rest.join(" "),
                };
                return Err(Failure::usage(
                    CLI0004,
                    &[
                        ("value", &value),
                        ("option", "balise jobs cancel"),
                        ("expected", "one id"),
                    ],
                    &[],
                ));
            }
        },
        [other, ..] => {
            return Err(Failure::usage(
                CLI0004,
                &[
                    ("value", other),
                    ("option", "balise jobs"),
                    (
                        "expected",
                        "`retry <id>`, `cancel <id>`, or no argument to list the queue",
                    ),
                ],
                &[],
            ));
        }
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let here = app::runs_here(&root, context.machine);
    let answer = app::ask_with_database(context, &root, "jobs", &args, here)?;
    let value = answer.json("jobs")?;
    let p = Painter(context.color);
    let mut out = match get(&value, "retried") {
        Some(Value::Number(Number::Unsigned(n))) => vec![p.success(&match n {
            1 => "1 job is back in the queue, with all its attempts".to_string(),
            n => format!("{n} jobs are back in the queue, with all their attempts"),
        })],
        _ => match get(&value, "cancelled") {
            Some(Value::Number(Number::Unsigned(_))) => vec![p.success(&format!(
                "{} is cancelled",
                text(&value, "id").unwrap_or_default()
            ))],
            _ => render(&value, p),
        },
    };
    if let Some(note) = answer.note {
        out.push(format!("note: {note}"));
    }
    Ok(Report::new(out.join("\n"), value))
}

/// One block per job, then the counts.
fn render(value: &Value, p: Painter) -> Vec<String> {
    let jobs = array(value, "jobs");
    let schedules = array(value, "schedules");
    let mut lines = Vec::new();
    if jobs.is_empty() {
        lines.push("No job in the queue.".to_string());
    }
    let count = |state: &str| {
        jobs.iter()
            .filter(|job| text(job, "state") == Some(state))
            .count()
    };
    for job in jobs {
        let field = |key| text(job, key).unwrap_or_default().to_string();
        let state = field("state");
        let shown = match state.as_str() {
            "failed" => p.bold(&state),
            _ => state.clone(),
        };
        lines.push(format!(
            "{}  {}  {shown} · {} attempt(s) · due {}",
            field("id"),
            field("job"),
            match get(job, "attempts") {
                Some(Value::Number(Number::Unsigned(n))) => n.to_string(),
                _ => "0".to_string(),
            },
            field("run_at"),
        ));
        if let Some(error) = text(job, "error") {
            lines.push(format!("    error: {error}"));
        }
        match state.as_str() {
            "failed" => {
                lines.push(format!("    retry: balise jobs retry {}", field("id")));
                lines.push(format!("    cancel: balise jobs cancel {}", field("id")));
            }
            "queued" | "retrying" => {
                lines.push(format!("    cancel: balise jobs cancel {}", field("id")))
            }
            _ => {}
        }
    }
    if !jobs.is_empty() {
        lines.push(format!(
            "{} queued · {} running · {} retrying · {} given up",
            count("queued"),
            count("running"),
            count("retrying"),
            count("failed")
        ));
    }
    if !schedules.is_empty() {
        lines.push("Schedules:".to_string());
    }
    for schedule in schedules {
        let field = |key| text(schedule, key).unwrap_or_default().to_string();
        let last = match text(schedule, "last_run_at") {
            Some(last) => format!("last run {last}"),
            None => "never run".to_string(),
        };
        lines.push(format!(
            "  {}  {} · next {} · {last}",
            field("job"),
            field("schedule"),
            field("next_run_at"),
        ));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use balise_core::json;

    #[test]
    fn the_queue_is_listed_with_its_errors_and_how_to_retry() {
        let value = json::parse(
            br#"{"jobs":[
            {"id":"job_a","job":"app::read_listing","state":"queued","attempts":0,"run_at":"2026-12-15T10:00:00Z"},
            {"id":"job_b","job":"app::enrich","state":"failed","attempts":5,"run_at":"2026-12-15T10:00:00Z","error":"EXT0001: down"},
            {"id":"job_c","job":"app::notify","state":"retrying","attempts":1,"run_at":"2026-12-15T10:01:00Z","error":"EXT0001: busy"}
            ]}"#,
        )
        .unwrap();
        let lines = render(&value, Painter(false)).join("\n");
        assert!(
            lines.contains("job_a  app::read_listing  queued · 0 attempt(s)"),
            "{lines}"
        );
        assert!(lines.contains("error: EXT0001: down"), "{lines}");
        assert!(lines.contains("retry: balise jobs retry job_b"), "{lines}");
        assert!(
            lines.contains("cancel: balise jobs cancel job_a"),
            "{lines}"
        );
        assert!(
            lines.contains("cancel: balise jobs cancel job_b"),
            "{lines}"
        );
        assert!(lines.contains("app::notify  retrying"), "{lines}");
        assert!(
            lines.contains("cancel: balise jobs cancel job_c"),
            "{lines}"
        );
        assert!(
            lines.ends_with("1 queued · 0 running · 1 retrying · 1 given up"),
            "{lines}"
        );
    }

    #[test]
    fn the_schedules_are_listed_with_their_next_run() {
        let value = json::parse(
            br#"{"jobs":[],"schedules":[
            {"job":"app::refresh_all","schedule":"0 3 * * * UTC","next_run_at":"2026-12-16T03:00:00Z","last_run_at":"2026-12-15T03:00:01Z"},
            {"job":"app::weekly","schedule":"0 9 * * mon UTC","next_run_at":"2026-12-21T09:00:00Z"}
            ]}"#,
        )
        .unwrap();
        let lines = render(&value, Painter(false));
        assert_eq!(lines[0], "No job in the queue.");
        assert_eq!(lines[1], "Schedules:");
        assert_eq!(
            lines[2],
            "  app::refresh_all  0 3 * * * UTC · next 2026-12-16T03:00:00Z · last run 2026-12-15T03:00:01Z"
        );
        assert!(lines[3].ends_with("never run"), "{lines:?}");
    }

    #[test]
    fn an_empty_queue_says_so() {
        let value = json::parse(br#"{"jobs":[]}"#).unwrap();
        assert_eq!(render(&value, Painter(false)), ["No job in the queue."]);
    }
}
