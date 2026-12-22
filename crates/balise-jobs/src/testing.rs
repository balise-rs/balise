//! Jobs in tests: the worker's work done at once, without waiting for it. Used by the test
//! tooling, never written by hand.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use balise_core::error::Error;
use balise_core::time::DateTime;
use balise_orm::Db;

use crate::{queue, worker};

/// A job in the queue, as a test reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct QueuedJob {
    /// The module path of its function.
    pub job: String,
    /// The payload, as JSON.
    pub payload: String,
    /// The attempts made.
    pub attempts: u32,
    /// What the last attempt failed with, or why it was given up.
    pub error: Option<String>,
    pub run_at: DateTime,
}

/// Runs the jobs that are due now, and those they queue that are due now, as the worker
/// would: what a request queued is done when it returns. Returns how many ran.
pub fn run_due(db: Db) -> Pin<Box<dyn Future<Output = Result<usize, Error>> + Send>> {
    Box::pin(worker::run_until(db, None))
}

/// Runs everything in the queue, waiting and backoff aside: delayed jobs now, a job that
/// fails again at once until its attempts are used. Returns how many attempts ran.
pub fn run_all(db: Db) -> Pin<Box<dyn Future<Output = Result<usize, Error>> + Send>> {
    // Past any wait a job can have.
    let far = DateTime::now() + Duration::from_secs(100 * 365 * 24 * 3600);
    Box::pin(worker::run_until(db, Some(far)))
}

/// The jobs still to run, or being retried, in the order they were queued.
pub async fn pending(db: Db) -> Result<Vec<QueuedJob>, Error> {
    listed(db, false).await
}

/// The jobs given up, the latest first.
pub async fn failed(db: Db) -> Result<Vec<QueuedJob>, Error> {
    listed(db, true).await
}

async fn listed(db: Db, failed: bool) -> Result<Vec<QueuedJob>, Error> {
    Ok(queue::list(db, failed)
        .await?
        .into_iter()
        .filter(|job| job.failed_at.is_some() == failed)
        .map(|job| QueuedJob {
            job: job.job,
            payload: job.payload,
            attempts: job.attempts,
            error: job.error,
            run_at: job.run_at,
        })
        .collect())
}

/// Ends the claims now, as if the workers that held them had died.
pub async fn expire_leases(db: Db) -> Result<(), Error> {
    queue::expire_leases(db).await
}

/// Queues a job as an older version of the app, or another one, might have: any name, any
/// payload, due now.
pub async fn insert_raw(db: Db, job: &str, payload: &str) -> Result<(), Error> {
    queue::write(db, job, payload.to_string(), false, DateTime::now())
        .await
        .map(|_| ())
}

/// Puts every job given up back in the queue, as `balise jobs retry --all-failed` does.
pub async fn retry_all(db: Db) -> Result<u64, Error> {
    queue::retry_all(db).await
}

/// Starts the worker, as the app's startup does.
pub fn start_worker() {
    worker::start();
}

/// Claims the jobs due now without running them, as a worker that died right after taking
/// them would have: their ids. They are held until their lease ends.
pub async fn take_without_running(db: Db) -> Result<Vec<String>, Error> {
    let batch = queue::claim(db, 1000, DateTime::now()).await?;
    Ok(batch.claimed.iter().map(|job| job.id.text()).collect())
}

/// Claims up to `limit` jobs due at `now` without running them, returning their ids and the
/// earliest time a rate-limited job's window opens again: for deterministic rate tests.
pub async fn claim_at(
    db: Db,
    limit: u32,
    now: DateTime,
) -> Result<(Vec<String>, Option<DateTime>), Error> {
    let batch = queue::claim_at(db, limit, now, now, true).await?;
    Ok((
        batch.claimed.iter().map(|job| job.id.text()).collect(),
        batch.next_at,
    ))
}

/// [`claim_at`] with a job queued between the listing of the jobs due and their claim, as
/// a request that commits at that moment would: for a test of that race.
pub async fn claim_at_queuing(
    db: Db,
    limit: u32,
    now: DateTime,
    job: &str,
    payload: &str,
) -> Result<Vec<String>, Error> {
    let due = queue::due_jobs(db, now, now).await?;
    insert_raw(db, job, payload).await?;
    let batch = queue::claim_due(db, due, limit, now, now, true).await?;
    Ok(batch.claimed.iter().map(|job| job.id.text()).collect())
}

/// Inserts a row into `balise_job_rates` at `started_at`: for tests of stale-rate pruning.
pub async fn insert_rate(db: Db, job: &str, started_at: DateTime) -> Result<(), Error> {
    queue::insert_rate(db, job, started_at).await
}

/// Counts rows in `balise_job_rates`, for one job or across all jobs: for tests.
pub async fn rate_count(db: Db, job: Option<&str>) -> Result<i64, Error> {
    queue::rate_count(db, job).await
}

/// Prunes old rows from `balise_job_rates` across every job as of `now`: for tests.
pub async fn prune_stale_rates(db: Db, now: DateTime) -> Result<u64, Error> {
    queue::prune_stale_rates(db, now).await
}

/// A row of the table of schedules, as a test reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduledJob {
    pub job: String,
    /// The cron text and the zone it was worked out in.
    pub schedule: String,
    pub next_run_at: DateTime,
    pub last_run_at: Option<DateTime>,
}

/// What a tick of the scheduler does at `now`, as a worker's loop would: how many runs it
/// queued.
pub async fn tick(db: Db, now: DateTime) -> Result<usize, Error> {
    Ok(crate::schedule::tick(db, now).await?.queued)
}

/// The schedules the table holds.
pub async fn schedules(db: Db) -> Result<Vec<ScheduledJob>, Error> {
    Ok(crate::schedule::list(db)
        .await?
        .into_iter()
        .map(|row| ScheduledJob {
            job: row.job,
            schedule: row.schedule,
            next_run_at: row.next_run_at,
            last_run_at: row.last_run_at,
        })
        .collect())
}

/// Sets when a schedule runs next: a run missed is a time in the past.
pub async fn set_next_run(db: Db, job: &str, at: DateTime) -> Result<(), Error> {
    db.execute(
        "UPDATE balise_job_schedules SET next_run_at = $1 WHERE job = $2",
        (at, job.to_string()),
    )
    .await?;
    Ok(())
}

/// Changes the schedule text a row holds, as if the app had declared another one.
pub async fn set_schedule(db: Db, job: &str, schedule: &str) -> Result<(), Error> {
    db.execute(
        "UPDATE balise_job_schedules SET schedule = $1 WHERE job = $2",
        (schedule.to_string(), job.to_string()),
    )
    .await?;
    Ok(())
}
