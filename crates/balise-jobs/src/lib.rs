//! Durable background jobs: `jobs.enqueue(ReadListing { … })` writes the job to the table
//! `balise_jobs` in the transaction of the request, and a worker of the app runs the
//! `#[balise::job]` function that takes it: after a restart too, and again, with waits
//! that double, when it fails. A job that fails every time is given up and kept with its
//! error. The writes of a job, its removal from the queue and the jobs it queues are one
//! transaction. Built on the pattern of the mail outbox.

mod jobs;
mod queue;
mod schedule;
mod settings;
#[doc(hidden)]
pub mod testing;
mod worker;

#[cfg(feature = "dev")]
mod command;
#[cfg(feature = "dev")]
mod steps;

pub use jobs::{FailedJob, Jobs};

// What the schedules need of the configuration: a time zone that exists.
balise_core::__register_config_check!(JOBS_CONFIG, schedule::requirements);

// At startup, the worker.
balise_core::__register_startup_task!(JOBS_TASK, |_, _| Box::pin(async move {
    worker::start();
    Ok(())
}));
