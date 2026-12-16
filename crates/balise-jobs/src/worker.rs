//! The worker: claims the jobs due, runs each as a task of the app, and decides what a
//! failure means: tried again later, or given up. Modelled on the outbox of `mail`.

use std::sync::Arc;
use std::time::Duration;

use balise_core::error::Error;
use balise_core::error_codes::{ErrorCode, JOB0001, JOB0002, JOB0003, JOB0004, JOB0005, JOB0006};
use balise_core::event::{Event, Level};
use balise_core::registry::{self, Job};
use balise_core::task::FromTask;
use balise_core::text::format_duration;
use balise_core::time::DateTime;
use balise_orm::Db;
use tokio::sync::{Notify, Semaphore};

use crate::queue::{self, Claimed};
use crate::schedule;
use crate::settings::settings;

/// The longest wait between two attempts of a job.
const LONGEST_WAIT: Duration = Duration::from_secs(3600);

static WAKE: Notify = Notify::const_new();

/// Tells the worker that jobs were committed: it takes them now, not at its next look.
pub(crate) fn wake() {
    WAKE.notify_one();
}

/// Starts the worker: it runs what is due when woken, and every `jobs.poll`. It begins once
/// the app has started, with its migrations, states and startup functions done, and stops
/// taking jobs when the shutdown begins: those running are waited for.
pub(crate) fn start() {
    tokio::spawn(async {
        balise_engine::started().await;
        let slots = Arc::new(Semaphore::new(settings(|s| s.concurrency) as usize));
        loop {
            if balise_engine::stopping() {
                return;
            }
            // The app's database, outside any request.
            if let Ok(db) = <Db as FromTask>::from_task().await {
                // The runs that have come due are queued first, then taken like any job.
                tick(db).await;
                take(db, &slots).await;
            }
            let poll = settings(|s| s.poll);
            tokio::select! {
                _ = tokio::time::timeout(poll, WAKE.notified()) => {}
                _ = balise_engine::stopped() => return,
            }
        }
    });
}

/// Queues the runs of the schedules that have come due.
async fn tick(db: Db) {
    match schedule::tick(db, DateTime::now()).await {
        Ok(ticked) if ticked.queued > 0 => wake(),
        Ok(_) => {}
        Err(error) => {
            let mut event = error.event();
            event.level = Level::Warn;
            event.emit();
        }
    }
}

/// Claims the jobs due as long as a slot is free, and runs each on a task of its own.
async fn take(db: Db, slots: &Arc<Semaphore>) {
    loop {
        let free = slots.available_permits() as u32;
        if free == 0 || balise_engine::stopping() {
            return;
        }
        let claimed = match queue::claim(db, free, DateTime::now()).await {
            Ok(claimed) => claimed,
            Err(error) => {
                let mut event = error.event();
                event.level = Level::Warn;
                event.emit();
                return;
            }
        };
        if claimed.is_empty() {
            return;
        }
        for job in claimed {
            let Ok(slot) = slots.clone().acquire_owned().await else {
                return;
            };
            tokio::spawn(async move {
                run(db, job).await;
                drop(slot);
                // A slot is free: more may be waiting.
                wake();
            });
        }
    }
}

/// Runs the jobs due until none is left, as the worker would, one after the other: what a
/// test uses. The jobs are due before `until`, or before now, read again each time. Returns
/// how many ran.
pub(crate) async fn run_until(db: Db, until: Option<DateTime>) -> Result<usize, Error> {
    let mut ran = 0;
    loop {
        let claimed = queue::claim(db, 20, until.unwrap_or_else(DateTime::now)).await?;
        if claimed.is_empty() {
            return Ok(ran);
        }
        for job in claimed {
            run(db, job).await;
            ran += 1;
        }
    }
}

/// One attempt of a claimed job.
pub(crate) async fn run(db: Db, claimed: Claimed) {
    let Some(job) = registry::jobs().iter().find(|job| job.name == claimed.job) else {
        let cause = event_of(JOB0004, Level::Error, &claimed, None, &[]);
        given_up(db, &claimed, cause).await;
        return;
    };
    let max = job.attempts.unwrap_or_else(|| settings(|s| s.attempts));
    if claimed.attempts > max {
        // The last attempt held the job when its worker died.
        let cause = format!("the worker stopped during the last attempt, {max} of {max}");
        gave_up(db, &claimed, job, max, &cause).await;
        return;
    }
    let future = match (job.run)(&claimed.payload) {
        Ok(future) => future,
        Err(cause) => {
            let event = event_of(
                JOB0005,
                Level::Error,
                &claimed,
                Some(job),
                &[("cause", &cause)],
            );
            given_up(db, &claimed, event).await;
            return;
        }
    };
    let timeout = job.timeout.unwrap_or_else(|| settings(|s| s.timeout));
    let (row, claim, name) = (claimed.id.0, claimed.claim.clone(), claimed.job.clone());
    // The job and its removal from the queue are one transaction, with what the job wrote.
    let work = async move {
        future.await?;
        let db = <Db as FromTask>::from_task().await?;
        match queue::finish(db, queue::RowId(row), &claim).await? {
            true => Ok(()),
            false => Err(Error::coded(500, JOB0006, &[("job", &name)])),
        }
    };
    let outcome = tokio::time::timeout(timeout, balise_engine::run_job(Box::pin(work), job.name));
    match outcome.await {
        Ok(Ok(())) => {}
        Ok(Err(error)) if error.code() == JOB0006.code() => {
            // Another worker holds it now: nothing of this attempt is kept.
            let mut event = error.event();
            event.location = Some(location(job));
            event.emit();
        }
        Ok(Err(error)) => {
            // A code says more than the message of an error that has one.
            let cause = match error.code() {
                "EXT0001" => error.message().to_string(),
                code => format!("{code}: {}", error.message()),
            };
            failed(db, &claimed, job, max, &cause, None).await;
        }
        Err(_) => failed(db, &claimed, job, max, "", Some(timeout)).await,
    }
}

/// Records a failed attempt: the job waits for the next one, or is given up.
async fn failed(
    db: Db,
    claimed: &Claimed,
    job: &Job,
    max: u32,
    cause: &str,
    timeout: Option<Duration>,
) {
    if claimed.attempts >= max {
        let cause = match timeout {
            Some(timeout) => format!("it ran past its time limit, {}", format_duration(timeout)),
            None => cause.to_string(),
        };
        gave_up(db, claimed, job, max, &cause).await;
        return;
    }
    let base = job.backoff.unwrap_or_else(|| settings(|s| s.backoff));
    let wait = jittered(wait_after(claimed.attempts, base), random());
    let (code, args): (&'static ErrorCode, Vec<(&str, String)>) = match timeout {
        Some(timeout) => (JOB0002, vec![("timeout", format_duration(timeout))]),
        None => (JOB0001, vec![("cause", cause.to_string())]),
    };
    let shown = format_duration(wait);
    let attempts = claimed.attempts.to_string();
    let max_shown = max.to_string();
    let mut all: Vec<(&str, &str)> = vec![
        ("job", job.name),
        ("attempts", &attempts),
        ("max", &max_shown),
        ("wait", &shown),
    ];
    all.extend(args.iter().map(|(name, value)| (*name, value.as_str())));
    let mut event = Event::coded(Level::Warn, code, &all);
    event.location = Some(location(job));
    let stored = match timeout {
        Some(_) => event.message.clone(),
        None => cause.to_string(),
    };
    event.emit();
    if let Err(error) = queue::later(db, claimed, DateTime::now() + wait, &stored).await {
        error.event().emit();
    }
}

/// Gives a job up after its last attempt: `JOB0003`.
async fn gave_up(db: Db, claimed: &Claimed, job: &Job, max: u32, cause: &str) {
    let attempts = max.min(claimed.attempts).to_string();
    let mut event = Event::coded(
        Level::Error,
        JOB0003,
        &[
            ("job", job.name),
            ("attempts", &attempts),
            ("cause", cause),
            ("id", &claimed.id.text()),
        ],
    );
    event.location = Some(location(job));
    let stored = event.message.clone();
    event.emit();
    if let Err(error) = queue::give_up(db, claimed, &stored).await {
        error.event().emit();
    }
}

/// Gives up a job that cannot run at all, `JOB0004` or `JOB0005`, with no attempt.
async fn given_up(db: Db, claimed: &Claimed, event: Event) {
    let stored = event.message.clone();
    event.emit();
    if let Err(error) = queue::give_up(db, claimed, &stored).await {
        error.event().emit();
    }
}

fn event_of(
    code: &'static ErrorCode,
    level: Level,
    claimed: &Claimed,
    job: Option<&Job>,
    extra: &[(&str, &str)],
) -> Event {
    let id = claimed.id.text();
    let mut args = vec![("job", claimed.job.as_str()), ("id", id.as_str())];
    args.extend_from_slice(extra);
    let mut event = Event::coded(level, code, &args);
    event.location = job.map(location);
    event
}

fn location(job: &Job) -> String {
    format!("{}:{}", job.file, job.line)
}

/// The wait after `attempts` attempts, before jitter: `base` after the first, twice as long
/// after each one, an hour at most.
pub(crate) fn wait_after(attempts: u32, base: Duration) -> Duration {
    let doubled = base.saturating_mul(1 << attempts.saturating_sub(1).min(16));
    doubled.min(LONGEST_WAIT)
}

/// `wait` moved by up to 10 % either way, by `random` (any number), so that jobs that failed
/// together do not all come back together.
pub(crate) fn jittered(wait: Duration, random: u64) -> Duration {
    // From -10 % to +10 %, in thousandths.
    let thousandths = 900 + (random % 201);
    // Whole seconds, as the logs and the listings show them.
    let moved = wait.mul_f64(thousandths as f64 / 1000.0);
    Duration::from_secs(moved.as_secs_f64().round().max(1.0) as u64)
}

fn random() -> u64 {
    // The low bits of a v7 UUID are random.
    uuid::Uuid::now_v7().as_u128() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_doubles_up_to_an_hour() {
        let base = Duration::from_secs(30);
        assert_eq!(wait_after(1, base), Duration::from_secs(30));
        assert_eq!(wait_after(2, base), Duration::from_secs(60));
        assert_eq!(wait_after(4, base), Duration::from_secs(240));
        assert_eq!(wait_after(8, base), LONGEST_WAIT);
        assert_eq!(wait_after(60, base), LONGEST_WAIT);
    }

    #[test]
    fn the_jitter_stays_within_ten_percent() {
        let wait = Duration::from_secs(100);
        for random in [0, 1, 100, 200, 201, u64::MAX, u64::MAX / 3] {
            let moved = jittered(wait, random);
            assert!(moved >= Duration::from_secs(90), "{moved:?}");
            assert!(moved <= Duration::from_secs(110), "{moved:?}");
        }
        assert_eq!(jittered(wait, 0), Duration::from_secs(90));
        assert_eq!(jittered(wait, 200), Duration::from_secs(110));
    }
}
