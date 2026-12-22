//! Jobs that run by themselves: `#[balise::job(schedule = "0 3 * * *")]`. The table
//! `balise_job_schedules` holds, for each scheduled job, when it runs next. Every instance
//! looks at it on each tick of its worker, and the one whose compare-and-swap of `next_run_at`
//! changes the row, in the transaction that queues the run, is the one that runs it: with
//! several instances, a period has one run, on both engines. A schedule the app no longer
//! declares is ignored, its row is harmless.
//!
//! The times of a schedule are those of the clock of the zone `jobs.timezone` (`UTC` by
//! default), summer time included: a time the clock skips runs once, at the time the gap
//! moves it to (`30 2` the night the clock goes from 02:00 to 03:00 runs at 03:30), and a time
//! the clock repeats runs once, the first time it happens. A run missed while no instance was
//! up is not made up for: the job runs once when one comes back, then follows its schedule.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use balise_core::config::{Config, Requirement};
use balise_core::cron::Cron;
use balise_core::error::Error;
use balise_core::error_codes::JOB0009;
use balise_core::event::{Event, Level};
use balise_core::registry::{self, Job};
use balise_core::shape::{Shape, Shaped, Stored};
use balise_core::task::FromTask;
use balise_core::time::DateTime;
use balise_orm::{Db, FieldInfo, IndexInfo, ModelInfo, Ownership, Row, row_column};
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;

use crate::queue;
use crate::settings::{settings, timezone_of};

/// The prefix of the ids of the rows: `jobschedule_01jb8xk3m2f7q9t0v5n6c4d2ha`.
const PREFIX: &str = "jobschedule";

/// The furthest a schedule looks for its next time: a leap day comes every four years, and
/// a century year skips it.
const HORIZON_DAYS: u32 = 366 * 8;

balise_orm::__register_model!(
    JOB_SCHEDULES,
    ModelInfo {
        name: "BaliseJobSchedules",
        table: "balise_job_schedules",
        prefix: PREFIX,
        ownership: Ownership::Public,
        fields,
        indexes: &[IndexInfo {
            columns: &["job"],
            unique: true,
            when: &[],
        }],
        file: "balise-jobs",
        line: 0,
        expected_rows: None,
    }
);

fn fields() -> Vec<FieldInfo> {
    let field = |name: &'static str, shape: Shape| FieldInfo {
        name,
        column: name,
        shape,
        rules: &[],
        default: None,
        on_delete: None,
        check: None,
        constraint: None,
        sql_type: None,
    };
    vec![
        field("id", Shape::Id { prefix: PREFIX }),
        // The module path of the function.
        field("job", Shape::Text),
        // What the next time was worked out from: the cron text and the zone.
        field("schedule", Shape::Text),
        field("next_run_at", Shape::DateTime),
        field("last_run_at", Shape::Optional(Box::new(Shape::DateTime))),
    ]
}

/// The id of a row.
struct ScheduleId(u128);

impl Shaped for ScheduleId {
    fn shape() -> Shape {
        Shape::Id { prefix: PREFIX }
    }
    fn store(&self) -> Stored {
        Stored::Uuid(self.0)
    }
    fn load(value: Stored) -> Result<ScheduleId, String> {
        balise_orm::load_bits(value).map(ScheduleId)
    }
}

/// A row of the table.
pub(crate) struct Scheduled {
    pub(crate) job: String,
    pub(crate) schedule: String,
    pub(crate) next_run_at: DateTime,
    pub(crate) last_run_at: Option<DateTime>,
}

impl Row for Scheduled {
    fn from_row(names: &[String], mut values: Vec<Stored>) -> Result<Scheduled, String> {
        Ok(Scheduled {
            job: row_column(names, &mut values, "job")?,
            schedule: row_column(names, &mut values, "schedule")?,
            next_run_at: row_column(names, &mut values, "next_run_at")?,
            last_run_at: row_column(names, &mut values, "last_run_at")?,
        })
    }
}

/// The zone of the schedules, from the configuration the app runs with.
fn zone() -> Result<TimeZone, Error> {
    let name = settings(|s| s.timezone().to_string());
    TimeZone::get(&name).map_err(|cause| {
        Error::coded(
            500,
            JOB0009,
            &[("zone", &name), ("cause", &cause.to_string())],
        )
    })
}

/// In every environment, a time zone that does not exist stops the startup, and `config
/// check` reports it.
pub(crate) fn requirements(config: &Config) -> Vec<Requirement> {
    let name = timezone_of(config);
    match TimeZone::get(&name) {
        Ok(_) => Vec::new(),
        Err(cause) => vec![Requirement {
            name: "jobs.timezone",
            secret: false,
            event: Event::coded(
                Level::Error,
                JOB0009,
                &[("zone", &name), ("cause", &cause.to_string())],
            ),
        }],
    }
}

/// The next time after `after` at which the schedule runs, in the zone: in the clock of the
/// zone, the first time of the schedule that is later than `after`. A time the clock skips is
/// moved forward by the gap, and a time it repeats is the first one.
pub(crate) fn next_after(cron: &Cron, zone: &TimeZone, after: DateTime) -> Option<DateTime> {
    let after = Timestamp::from_microsecond(after.as_micros()).ok()?;
    let local = zone.to_datetime(after);
    // From the day before: a time moved by a gap can end up on the next day.
    let mut date: Date = local.date().yesterday().ok()?;
    for _ in 0..HORIZON_DAYS {
        let (month, day) = (date.month() as u8, date.day() as u8);
        let weekday = date.weekday().to_sunday_zero_offset() as u8;
        if cron.has_day(month, day, weekday) {
            for hour in (0..24u8).filter(|hour| cron.has_hour(*hour)) {
                for minute in (0..60u8).filter(|minute| cron.has_minute(*minute)) {
                    let civil = date.at(hour as i8, minute as i8, 0, 0);
                    let Ok(instant) = zone.to_ambiguous_timestamp(civil).compatible() else {
                        continue;
                    };
                    if instant > after {
                        return DateTime::from_micros(instant.as_microsecond());
                    }
                }
            }
        }
        date = date.tomorrow().ok()?;
    }
    None
}

/// What this tick did: the rows made and the runs queued.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Ticked {
    pub(crate) queued: usize,
}

/// Looks at every schedule of the app: makes its row when it has none, works its next time
/// out again when the schedule or the zone changed, and queues the run of those whose time
/// has come. A run missed is queued once, whatever the delay.
pub(crate) async fn tick(db: Db, now: DateTime) -> Result<Ticked, Error> {
    let scheduled: Vec<&Job> = registry::jobs()
        .iter()
        .filter(|job| job.schedule.is_some())
        .collect();
    let mut ticked = Ticked::default();
    if scheduled.is_empty() {
        return Ok(ticked);
    }
    let zone = zone()?;
    let name = settings(|s| s.timezone().to_string());
    let rows = list(db).await?;
    for job in scheduled {
        let Some(text) = job.schedule else { continue };
        let Ok(cron) = Cron::parse(text) else {
            continue;
        };
        let label = format!("{text} {name}");
        let Some(next) = next_after(&cron, &zone, now) else {
            continue;
        };
        match rows.iter().find(|row| row.job == job.name) {
            None => {
                #[cfg(feature = "dev")]
                let shown = label.clone();
                db.execute(
                    "INSERT INTO balise_job_schedules (id, job, schedule, next_run_at) VALUES ($1, $2, $3, $4) ON CONFLICT (job) DO NOTHING",
                    (ScheduleId(uuid::Uuid::now_v7().as_u128()), job.name.to_string(), label, next),
                )
                .await?;
                #[cfg(feature = "dev")]
                crate::steps::scheduled(job.name, &shown, next);
            }
            Some(row) if row.schedule != label => {
                // Another time: the next one of the new schedule, nothing made up for.
                #[cfg(feature = "dev")]
                let shown = label.clone();
                db.execute(
                    "UPDATE balise_job_schedules SET schedule = $1, next_run_at = $2 WHERE job = $3 AND schedule = $4",
                    (label, next, job.name.to_string(), row.schedule.clone()),
                )
                .await?;
                #[cfg(feature = "dev")]
                crate::steps::scheduled(job.name, &shown, next);
            }
            Some(row) if row.next_run_at <= now => {
                if fire(job.name, job.unique, label, row.next_run_at, next, now).await? {
                    ticked.queued += 1;
                }
            }
            Some(_row) => {
                #[cfg(feature = "dev")]
                crate::steps::scheduled(job.name, &_row.schedule, _row.next_run_at);
            }
        }
    }
    Ok(ticked)
}

/// Moves the row from the time it was read to the next one, and queues the run, in one
/// transaction: `true` when this instance won the swap and inserted a run.
async fn fire(
    job: &'static str,
    unique: bool,
    label: String,
    due: DateTime,
    next: DateTime,
    now: DateTime,
) -> Result<bool, Error> {
    let won = Arc::new(AtomicBool::new(false));
    let report = won.clone();
    #[cfg(not(feature = "dev"))]
    drop(label);
    let work = async move {
        let db = <Db as FromTask>::from_task().await?;
        let changed = db
            .execute(
                "UPDATE balise_job_schedules SET next_run_at = $1, last_run_at = $2 WHERE job = $3 AND next_run_at = $4",
                (next, now, job.to_string(), due),
            )
            .await?;
        if changed == 1 {
            let written = queue::write(db, job, "{}".to_string(), unique, now).await?;
            #[cfg(feature = "dev")]
            {
                if written.queued {
                    crate::steps::queued(db, job, &written.id, None);
                }
                crate::steps::fired(db, job, label, next);
            }
            report.store(written.queued, Ordering::SeqCst);
        }
        Ok(())
    };
    balise_engine::run_job(Box::pin(work), job).await?;
    Ok(won.load(Ordering::SeqCst))
}

/// The rows of the table, for tests and `balise jobs`.
pub(crate) async fn list(db: Db) -> Result<Vec<Scheduled>, Error> {
    db.sql(
        "SELECT job, schedule, next_run_at, last_run_at FROM balise_job_schedules ORDER BY job",
        (),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> DateTime {
        text.parse().unwrap()
    }

    /// The next time of a schedule after a time, in a zone, as text in UTC.
    fn next(schedule: &str, zone: &str, after: &str) -> String {
        let cron = Cron::parse(schedule).unwrap();
        let zone = TimeZone::get(zone).unwrap();
        next_after(&cron, &zone, at(after)).unwrap().to_string()
    }

    #[test]
    fn a_schedule_runs_at_its_time_in_the_zone() {
        assert_eq!(
            next("0 3 * * *", "UTC", "2026-06-01T03:00:00Z"),
            "2026-06-02T03:00:00Z",
            "strictly after"
        );
        assert_eq!(
            next("0 3 * * *", "UTC", "2026-06-01T02:59:59Z"),
            "2026-06-01T03:00:00Z"
        );
        // Three in the morning in Paris: 01:00 UTC in summer, 02:00 in winter.
        assert_eq!(
            next("0 3 * * *", "Europe/Paris", "2026-06-01T12:00:00Z"),
            "2026-06-02T01:00:00Z"
        );
        assert_eq!(
            next("0 3 * * *", "Europe/Paris", "2026-12-01T12:00:00Z"),
            "2026-12-02T02:00:00Z"
        );
        assert_eq!(
            next("*/15 * * * *", "UTC", "2026-06-01T10:07:30Z"),
            "2026-06-01T10:15:00Z"
        );
        // Weekdays only: 2026-06-05 is a Friday.
        assert_eq!(
            next("30 8 * * mon-fri", "UTC", "2026-06-05T09:00:00Z"),
            "2026-06-08T08:30:00Z"
        );
        // The first of the month, the year ends.
        assert_eq!(
            next("0 0 1 * *", "UTC", "2026-12-15T00:00:00Z"),
            "2027-01-01T00:00:00Z"
        );
        // A leap day: 2028 is the next.
        assert_eq!(
            next("0 0 29 2 *", "UTC", "2026-03-01T00:00:00Z"),
            "2028-02-29T00:00:00Z"
        );
    }

    #[test]
    fn a_time_the_clock_skips_runs_once_where_the_gap_moves_it() {
        // Paris, 2026-03-29: the clock goes from 02:00 to 03:00 (01:00 UTC).
        assert_eq!(
            next("30 2 * * *", "Europe/Paris", "2026-03-28T12:00:00Z"),
            "2026-03-29T01:30:00Z",
            "02:30 does not exist: 03:30"
        );
        assert_eq!(
            next("30 2 * * *", "Europe/Paris", "2026-03-29T01:30:00Z"),
            "2026-03-30T00:30:00Z",
            "the next day, at its own 02:30"
        );
        // New York, 2026-03-08: from 02:00 to 03:00 (07:00 UTC).
        assert_eq!(
            next("15 2 * * *", "America/New_York", "2026-03-07T12:00:00Z"),
            "2026-03-08T07:15:00Z"
        );
    }

    #[test]
    fn a_time_the_clock_repeats_runs_once_the_first_time() {
        // Paris, 2026-10-25: the clock goes from 03:00 back to 02:00, so 02:30 happens at
        // 00:30 UTC and at 01:30 UTC.
        assert_eq!(
            next("30 2 * * *", "Europe/Paris", "2026-10-24T12:00:00Z"),
            "2026-10-25T00:30:00Z",
            "the first 02:30"
        );
        assert_eq!(
            next("30 2 * * *", "Europe/Paris", "2026-10-25T00:30:00Z"),
            "2026-10-26T01:30:00Z",
            "not the second 02:30, the next day's"
        );
        // Between the two, the second 02:30 is still not a run.
        assert_eq!(
            next("30 2 * * *", "Europe/Paris", "2026-10-25T01:00:00Z"),
            "2026-10-26T01:30:00Z"
        );
    }

    #[test]
    fn an_hourly_schedule_runs_each_hour_across_the_changes_but_not_the_repeat() {
        let cron = Cron::parse("0 * * * *").unwrap();
        let zone = TimeZone::get("Europe/Paris").unwrap();
        // The night the clock goes forward: one run each hour of the day, none twice.
        let mut at_time = at("2026-03-29T00:00:00Z");
        let mut times = Vec::new();
        for _ in 0..4 {
            at_time = next_after(&cron, &zone, at_time).unwrap();
            times.push(at_time.to_string());
        }
        assert_eq!(
            times,
            [
                "2026-03-29T01:00:00Z",
                "2026-03-29T02:00:00Z",
                "2026-03-29T03:00:00Z",
                "2026-03-29T04:00:00Z"
            ]
        );
        // The night it goes back: the second 02:00 (01:00 UTC) is the repeat, not a run.
        let mut at_time = at("2026-10-24T23:30:00Z");
        let mut times = Vec::new();
        for _ in 0..3 {
            at_time = next_after(&cron, &zone, at_time).unwrap();
            times.push(at_time.to_string());
        }
        assert_eq!(
            times,
            [
                "2026-10-25T00:00:00Z",
                "2026-10-25T02:00:00Z",
                "2026-10-25T03:00:00Z"
            ]
        );
    }

    #[test]
    fn a_zone_that_does_not_exist_is_reported_by_the_configuration_check() {
        use balise_core::config::Environment;
        let mut config = Config::defaults(Environment::Prod);
        assert!(requirements(&config).is_empty(), "UTC");
        config.set_module("jobs.timezone", "Europe/Paris".to_string());
        assert!(requirements(&config).is_empty());
        config.set_module("jobs.timezone", "Mars/Olympus".to_string());
        let needs = requirements(&config);
        assert_eq!(needs.len(), 1);
        assert_eq!(needs[0].event.code.unwrap().code(), "JOB0009");
    }
}
