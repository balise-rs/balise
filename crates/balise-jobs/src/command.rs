//! `jobs`, a command of a dev build for `balise jobs`: the queue of the dev database, and
//! `retry` for the jobs given up and
//! `cancel`.

#![allow(clippy::result_large_err)]

use balise_core::config::{Config, Files};
use balise_core::error_codes::{JOB0007, JOB0010, JOB0011, JOB0012};
use balise_core::event::{Event, Level};
use balise_core::json::{Number, Value};

use crate::queue::{self, Cancelled, Listed, Retried, RowId};

balise_core::__register_app_command!(
    JOBS_COMMAND,
    balise_core::registry::AppCommand {
        name: "jobs",
        run: command,
    }
);

fn text(text: &str) -> Value {
    Value::Text(text.to_string())
}

/// `jobs [--failed] [--job NAME]`, `jobs retry <id>`, `jobs retry --all-failed` and
/// `jobs cancel <id>`, on a
/// runtime of its own.
fn command(config: &Config, files: &Files, args: &[String]) -> Result<Value, Event> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| Event::new(Level::Error, "The runtime cannot start").with_cause(error))?;
    runtime.block_on(async {
        balise_orm::open_database(config, files).await?;
        let db = <balise_orm::Db as balise_core::task::FromTask>::from_task()
            .await
            .map_err(|error| error.event())?;
        let wrong = |value: &str| {
            Event::coded(
                Level::Error,
                balise_core::error_codes::CLI0004,
                &[
                    ("value", value),
                    ("option", "balise jobs"),
                    (
                        "expected",
                        "`--failed`, `--job <name>`, `retry <id>`, `retry --all-failed` or `cancel <id>`",
                    ),
                ],
            )
        };
        match args.as_slice() {
            ["retry", "--all-failed"] => {
                let retried = queue::retry_all(db).await.map_err(|e| e.event())?;
                Ok(Value::Object(vec![(
                    "retried".into(),
                    Value::Number(Number::Unsigned(retried)),
                )]))
            }
            ["retry", id] => {
                let retried = match RowId::parse(id) {
                    Some(row) => queue::retry(db, row).await.map_err(|e| e.event())?,
                    None => Retried::NotFailed,
                };
                match retried {
                    Retried::Queued { .. } => Ok(Value::Object(vec![
                        ("retried".into(), Value::Number(Number::Unsigned(1))),
                        ("id".into(), text(id)),
                    ])),
                    Retried::AlreadyPending { job } => Err(Event::coded(
                        Level::Error,
                        JOB0012,
                        &[("id", id), ("job", &job)],
                    )),
                    Retried::NotFailed => Err(Event::coded(Level::Error, JOB0007, &[("id", id)])),
                }
            }
            ["cancel", id] => {
                let cancelled = match RowId::parse(id) {
                    Some(row) => queue::cancel(db, row).await.map_err(|e| e.event())?,
                    None => Cancelled::Gone,
                };
                match cancelled {
                    Cancelled::Removed => Ok(Value::Object(vec![
                        ("cancelled".into(), Value::Number(Number::Unsigned(1))),
                        ("id".into(), text(id)),
                    ])),
                    Cancelled::Held => Err(Event::coded(Level::Error, JOB0011, &[("id", id)])),
                    Cancelled::Gone => Err(Event::coded(Level::Error, JOB0010, &[("id", id)])),
                }
            }
            other => {
                let (mut failed, mut name) = (false, None);
                let mut rest = other.iter();
                while let Some(arg) = rest.next() {
                    match *arg {
                        "--failed" => failed = true,
                        "--job" => name = rest.next().map(|n| n.to_string()),
                        unknown => return Err(wrong(unknown)),
                    }
                }
                let listed = queue::list(db, failed).await.map_err(|e| e.event())?;
                let shown: Vec<Value> = listed
                    .iter()
                    .filter(|job| name.as_deref().is_none_or(|name| job.job.ends_with(name)))
                    .map(describe)
                    .collect();
                // The jobs that run by themselves, and when: with the queue, not with the
                // jobs given up.
                let mut schedules = Vec::new();
                if !failed {
                    for row in crate::schedule::list(db).await.map_err(|e| e.event())? {
                        if name.as_deref().is_some_and(|name| !row.job.ends_with(name)) {
                            continue;
                        }
                        let mut fields = vec![
                            ("job".to_string(), text(&row.job)),
                            ("schedule".to_string(), text(&row.schedule)),
                            (
                                "next_run_at".to_string(),
                                text(&row.next_run_at.to_string()),
                            ),
                        ];
                        if let Some(last) = &row.last_run_at {
                            fields.push(("last_run_at".to_string(), text(&last.to_string())));
                        }
                        schedules.push(Value::Object(fields));
                    }
                }
                Ok(Value::Object(vec![
                    ("jobs".into(), Value::Array(shown)),
                    ("schedules".into(), Value::Array(schedules)),
                ]))
            }
        }
    })
}

/// A job as the command answers: with its state, `failed`, `running`, `retrying` (it failed
/// and waits for its next attempt) or `queued`.
fn describe(job: &Listed) -> Value {
    let now = balise_core::time::DateTime::now();
    let state = match (&job.failed_at, &job.claimed_until) {
        (Some(_), _) => "failed",
        (None, Some(until)) if *until > now => "running",
        _ if job.error.is_some() => "retrying",
        _ => "queued",
    };
    let mut fields = vec![
        ("id".to_string(), text(&job.id)),
        ("job".to_string(), text(&job.job)),
        ("state".to_string(), text(state)),
        (
            "attempts".to_string(),
            Value::Number(Number::Unsigned(u64::from(job.attempts))),
        ),
        ("run_at".to_string(), text(&job.run_at.to_string())),
        ("created_at".to_string(), text(&job.created_at.to_string())),
        ("payload".to_string(), text(&job.payload)),
    ];
    if let Some(failed_at) = &job.failed_at {
        fields.push(("failed_at".to_string(), text(&failed_at.to_string())));
    }
    if let Some(error) = &job.error {
        fields.push(("error".to_string(), text(error)));
    }
    Value::Object(fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    use balise_core::time::DateTime;

    #[test]
    fn a_job_that_failed_and_waits_is_retrying() {
        let now = DateTime::now();
        let state = |error: Option<&str>, claimed_until, failed_at| {
            let job = Listed {
                id: "job_a".into(),
                job: "app::a".into(),
                payload: "{}".into(),
                attempts: 1,
                run_at: now,
                claimed_until,
                failed_at,
                error: error.map(str::to_string),
                created_at: now,
            };
            match describe(&job) {
                Value::Object(fields) => fields.into_iter().find(|(name, _)| name == "state"),
                _ => None,
            }
            .map(|(_, value)| value)
        };
        let later = Some(now + std::time::Duration::from_secs(60));
        assert_eq!(state(None, None, None), Some(text("queued")));
        assert_eq!(state(Some("down"), None, None), Some(text("retrying")));
        assert_eq!(state(Some("down"), later, None), Some(text("running")));
        assert_eq!(state(Some("down"), None, Some(now)), Some(text("failed")));
    }
}
