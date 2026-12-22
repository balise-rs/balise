//! `Jobs`: what a handler or a job queues jobs with, and reads the jobs given up with.

use std::time::Duration;

use balise_core::error::Error;
use balise_core::error_codes::{JOB0007, JOB0010, JOB0011, JOB0012};
use balise_core::handler::{FromRequest, Request};
use balise_core::job::{JobArgs, JobOf};
use balise_core::output::Output;
use balise_core::task::FromTask;
use balise_core::time::DateTime;
use balise_orm::Db;

use crate::queue::{self, Cancelled, Retried, RowId};
use crate::worker;

/// Queues jobs, and reads those given up: a handler or job parameter, `jobs: Jobs`.
///
/// ```ignore
/// jobs.enqueue(ReadListing { listing: listing.id }).await?;                 // due now
/// jobs.enqueue_in(ReadListing { listing: id }, Duration::from_secs(300)).await?; // later
/// jobs.enqueue_at(ReadListing { listing: id }, when).await?;                // at a time
/// ```
///
/// The job is written in the request's transaction, so a request that fails queues nothing,
/// and a worker of the app, any instance, runs it once the request has committed: after a
/// restart too, and again if it fails, `#[balise::job]`. Use a job when losing the work on a
/// restart matters (it must happen, be retried, or wait); `balise::spawn` is for best-effort
/// work that is fine to lose.
#[doc(alias(
    "queue",
    "enqueue",
    "background",
    "retry",
    "cancel",
    "worker",
    "delay",
    "schedule",
    "sidekiq",
    "celery",
    "dead letter"
))]
pub struct Jobs {
    db: Db,
}

impl Jobs {
    /// Queues the job that takes `payload`, to run as soon as the request or job commits.
    /// Returns the job's id, to store if the job may have to be [cancelled](Self::cancel).
    /// For a `#[balise::job(unique)]`, skips inserting when an equal payload of the same job
    /// is already pending (queued, waiting or running) and returns the pending job's id.
    pub async fn enqueue<P: JobArgs + JobOf>(&self, payload: P) -> Result<String, Error> {
        self.enqueue_at(payload, DateTime::now()).await
    }

    /// Queues the job to run once `wait` has passed. Returns its id, as `enqueue` does.
    pub async fn enqueue_in<P: JobArgs + JobOf>(
        &self,
        payload: P,
        wait: Duration,
    ) -> Result<String, Error> {
        self.enqueue_at(payload, DateTime::now() + wait).await
    }

    /// Queues the job to run at `when`, or at once when it is past. Returns its id, as
    /// `enqueue` does.
    pub async fn enqueue_at<P: JobArgs + JobOf>(
        &self,
        payload: P,
        when: DateTime,
    ) -> Result<String, Error> {
        let written = queue::write(self.db, P::NAME, payload.to_json(), P::UNIQUE, when).await?;
        if written.queued {
            #[cfg(feature = "dev")]
            crate::steps::queued(self.db, P::NAME, &written.id, Some(when));
            balise_core::after::on_success(worker::wake);
        }
        Ok(written.id)
    }

    /// Removes a job from the queue, in the transaction of the request or job: one that
    /// waits (queued, for its time, for a retry) or that was given up. Refused, `JOB0010`
    /// (404), for an id that is unknown, malformed or already done, and `JOB0011` (409) for
    /// a job a worker is running now: a cancel does not stop an attempt.
    pub async fn cancel(&self, id: &str) -> Result<(), Error> {
        let cancelled = match RowId::parse(id) {
            Some(row) => {
                #[cfg(feature = "dev")]
                let (bits, name) = (row.0, queue::name_of(self.db, RowId(row.0)).await?);
                let cancelled = queue::cancel(self.db, row).await?;
                #[cfg(feature = "dev")]
                if let (Cancelled::Removed, Some(name)) = (&cancelled, name) {
                    crate::steps::cancelled(self.db, name, bits, id);
                }
                cancelled
            }
            None => Cancelled::Gone,
        };
        match cancelled {
            Cancelled::Removed => Ok(()),
            Cancelled::Held => Err(Error::coded(409, JOB0011, &[("id", id)])),
            Cancelled::Gone => Err(Error::coded(404, JOB0010, &[("id", id)])),
        }
    }

    /// The jobs given up after their last attempt, the latest first, with the error of
    /// that attempt: what a page of the app lists, with a "Retry" button calling
    /// [`retry`](Self::retry). At most 500.
    pub async fn failed(&self) -> Result<Vec<FailedJob>, Error> {
        let listed = queue::list(self.db, true).await?;
        Ok(listed
            .into_iter()
            .filter_map(|job| {
                Some(FailedJob {
                    id: job.id,
                    job: job.job,
                    error: job.error.unwrap_or_default(),
                    attempts: job.attempts,
                    failed_at: job.failed_at?,
                    created_at: job.created_at,
                })
            })
            .collect())
    }

    /// Puts a job given up back in the queue, with all its attempts. Refused, `JOB0007`
    /// (404), for an id that is not a job given up, and `JOB0012` (409) for a unique job
    /// whose payload is already pending.
    pub async fn retry(&self, id: &str) -> Result<(), Error> {
        let retried = match RowId::parse(id) {
            Some(row) => queue::retry(self.db, row).await?,
            None => Retried::NotFailed,
        };
        match retried {
            Retried::Queued { job: _job } => {
                #[cfg(feature = "dev")]
                crate::steps::queued(self.db, &_job, id, None);
                balise_core::after::on_success(worker::wake);
                Ok(())
            }
            Retried::AlreadyPending { job } => {
                Err(Error::coded(409, JOB0012, &[("id", id), ("job", &job)]))
            }
            Retried::NotFailed => Err(Error::coded(404, JOB0007, &[("id", id)])),
        }
    }

    async fn here() -> Result<Jobs, Error> {
        Ok(Jobs {
            db: <Db as FromTask>::from_task().await?,
        })
    }
}

impl FromRequest for Jobs {
    async fn from_request(_request: &mut Request) -> Result<Jobs, Error> {
        Jobs::here().await
    }
}

impl FromTask for Jobs {
    async fn from_task() -> Result<Jobs, Error> {
        Jobs::here().await
    }
}

/// A job given up, as `jobs.failed()` gives it: send it from a route, `Json<Vec<FailedJob>>`.
#[derive(Debug, Clone, PartialEq)]
pub struct FailedJob {
    /// The id to give `jobs.retry(&id)`: `job_01jb8xk3m2f7q9t0v5n6c4d2ha`.
    pub id: String,
    /// The module path of the job's function.
    pub job: String,
    /// What the last attempt failed with.
    pub error: String,
    pub attempts: u32,
    pub failed_at: DateTime,
    pub created_at: DateTime,
}

impl Output for FailedJob {
    fn write_json(&self, out: &mut String) {
        use balise_core::json::write_string;
        use balise_core::output::OutputValue;
        out.push('{');
        for (i, (name, value)) in [("id", &self.id), ("job", &self.job), ("error", &self.error)]
            .into_iter()
            .enumerate()
        {
            if i > 0 {
                out.push(',');
            }
            write_string(out, name);
            out.push(':');
            write_string(out, value);
        }
        out.push_str(",\"attempts\":");
        OutputValue::write_json(&self.attempts, out);
        out.push_str(",\"failed_at\":");
        OutputValue::write_json(&self.failed_at, out);
        out.push_str(",\"created_at\":");
        OutputValue::write_json(&self.created_at, out);
        out.push('}');
    }
}

#[cfg(feature = "dev")]
impl balise_core::describe::DescribeOutput for FailedJob {
    fn describe(types: &mut balise_core::describe::Types) -> balise_core::describe::Type {
        use balise_core::describe::{Declared, DescribeOutput, OutputField};
        let declared = Declared {
            path: "balise_jobs::FailedJob",
            file: file!(),
            line: line!(),
        };
        types.output(declared, None, |types| {
            vec![
                OutputField {
                    name: "id",
                    ty: <String as DescribeOutput>::describe(types),
                },
                OutputField {
                    name: "job",
                    ty: <String as DescribeOutput>::describe(types),
                },
                OutputField {
                    name: "error",
                    ty: <String as DescribeOutput>::describe(types),
                },
                OutputField {
                    name: "attempts",
                    ty: <u32 as DescribeOutput>::describe(types),
                },
                OutputField {
                    name: "failed_at",
                    ty: <DateTime as DescribeOutput>::describe(types),
                },
                OutputField {
                    name: "created_at",
                    ty: <DateTime as DescribeOutput>::describe(types),
                },
            ]
        })
    }
}

#[cfg(feature = "dev")]
impl balise_core::describe::DescribeParam for Jobs {
    fn describe(route: &mut balise_core::describe::RouteBuilder) {
        route.param(balise_core::describe::Place::Service, "Jobs", None);
    }
}
