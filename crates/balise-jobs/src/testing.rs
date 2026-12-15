//! Jobs in tests: the worker's work done at once, without waiting for it. Used by the test
//! tooling, never written by hand.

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
pub async fn run_due(db: Db) -> Result<usize, Error> {
    worker::run_until(db, None).await
}

/// Runs everything in the queue, waiting and backoff aside: delayed jobs now, a job that
/// fails again at once until its attempts are used. Returns how many attempts ran.
pub async fn run_all(db: Db) -> Result<usize, Error> {
    // Past any wait a job can have.
    let far = DateTime::now() + Duration::from_secs(100 * 365 * 24 * 3600);
    worker::run_until(db, Some(far)).await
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
    queue::write(db, job, payload.to_string(), DateTime::now()).await
}

/// Starts the worker, as the app's startup does.
pub fn start_worker() {
    worker::start();
}

/// Claims the jobs due now without running them, as a worker that died right after taking
/// them would have: their ids. They are held until their lease ends.
pub async fn take_without_running(db: Db) -> Result<Vec<String>, Error> {
    let claimed = queue::claim(db, 1000, DateTime::now()).await?;
    Ok(claimed.iter().map(|job| job.id.text()).collect())
}
