//! In dev, one line for each step of each job, and the next run of each schedule, as the
//! worker of `balise dev` goes. Nothing is polled: a line is said where the step happens.
//! Name and id are in the message, so that `balise logs --job` finds them.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use balise_core::error::Error;
use balise_core::event::{Event, Level};
use balise_core::registry::JobRate;
use balise_core::time::DateTime;
use balise_orm::Db;

use crate::queue;

/// Set by the worker's start: a test and `balise jobs`, which start none, stay silent.
static LIVE: AtomicBool = AtomicBool::new(false);

/// The jobs said held and still waiting, by job: each wait is said once.
static HELD: Mutex<Option<HashMap<&'static str, HashSet<u128>>>> = Mutex::new(None);

/// The schedules whose next run was said since the process started.
static ANNOUNCED: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);

pub(crate) fn start() {
    LIVE.store(true, Ordering::SeqCst);
}

fn live() -> bool {
    LIVE.load(Ordering::SeqCst)
}

fn say(message: String) {
    Event::new(Level::Info, message).emit();
}

fn job(name: &str, id: &str) -> String {
    format!("Job `{name}` (`{id}`)")
}

fn held_jobs() -> MutexGuard<'static, Option<HashMap<&'static str, HashSet<u128>>>> {
    HELD.lock().unwrap_or_else(|e| e.into_inner())
}

/// The job waits no longer: a later hold of it is said again.
pub(crate) fn left(name: &str, id: u128) {
    if let Some(held) = held_jobs().as_mut()
        && let Some(ids) = held.get_mut(name)
    {
        ids.remove(&id);
    }
}

/// Queued, once `db` commits; `when` is a later time it waits for.
pub(crate) fn queued(db: Db, name: &str, id: &str, when: Option<DateTime>) {
    if !live() {
        return;
    }
    let message = match when {
        Some(when) if when > DateTime::now() => {
            format!("{} queued, to run at {when}", job(name, id))
        }
        _ => format!("{} queued", job(name, id)),
    };
    db.__on_commit(move || say(message));
}

pub(crate) fn started(name: &str, id: u128, text: &str, attempt: u32, max: u32) {
    if !live() {
        return;
    }
    left(name, id);
    say(format!(
        "{} started, attempt {attempt} of {max}",
        job(name, text)
    ));
}

/// Done, once the job's transaction commits: after the lines of what it queued.
pub(crate) fn done(db: Db, name: &str, id: &str, took: Duration) {
    if !live() {
        return;
    }
    let took = match took.as_millis() {
        millis @ 0..1000 => format!("{millis} ms"),
        _ => format!("{:.1} s", took.as_secs_f64()),
    };
    let message = format!("{} done in {took}", job(name, id));
    db.__on_commit(move || say(message));
}

/// Removed from the queue, once `db` commits.
pub(crate) fn cancelled(db: Db, name: String, id: u128, text: &str) {
    if !live() {
        return;
    }
    let message = format!("{} cancelled", job(&name, text));
    db.__on_commit(move || {
        left(&name, id);
        say(message);
    });
}

/// Why due jobs are not claimed.
pub(crate) enum Hold {
    Concurrency(u32),
    Rate(JobRate, Option<DateTime>),
}

/// The due jobs of `name` that its limit leaves in the queue, those not said yet. The ids
/// are read only when their count differs from what was said: a long queue that only
/// shrinks is counted, not read.
pub(crate) async fn held(
    tx: Db,
    name: &'static str,
    now: DateTime,
    until: DateTime,
    hold: Hold,
) -> Result<(), Error> {
    if !live() {
        return Ok(());
    }
    let said = held_jobs()
        .as_ref()
        .and_then(|held| held.get(name))
        .map_or(0, HashSet::len);
    if queue::waiting_count(tx, name, now, until).await? == said as i64 {
        return Ok(());
    }
    let waiting = queue::waiting(tx, name, now, until).await?;
    let why = match hold {
        Hold::Concurrency(max) => format!("held by `concurrency = {max}`"),
        Hold::Rate(rate, next) => {
            let next = next.map_or(String::new(), |at| format!(", next run at {at}"));
            format!("held by `rate = \"{}\"`{next}", rate_text(rate))
        }
    };
    tx.__on_commit(move || {
        let mut held = held_jobs();
        let said = held
            .get_or_insert_with(HashMap::new)
            .entry(name)
            .or_default();
        for id in &waiting {
            if !said.contains(&id.0) {
                say(format!("{} {why}", job(name, &id.text())));
            }
        }
        *said = waiting.iter().map(|id| id.0).collect();
    });
    Ok(())
}

/// The rate as the attribute writes it: `10/m`.
fn rate_text(rate: JobRate) -> String {
    let millis = rate.period.as_millis();
    let period = match millis {
        1000 => "s".to_string(),
        60_000 => "m".to_string(),
        3_600_000 => "h".to_string(),
        86_400_000 => "d".to_string(),
        _ if millis.is_multiple_of(1000) => format!("{}s", millis / 1000),
        _ => format!("{millis}ms"),
    };
    format!("{}/{period}", rate.count)
}

/// Whether the next run of this schedule is still to say.
fn announce(name: &'static str) -> bool {
    ANNOUNCED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashSet::new)
        .insert(name)
}

fn schedule_line(name: &str, schedule: &str, next: DateTime) -> String {
    format!("Schedule `{name}` ({schedule}): next run {next}")
}

/// The next run of a schedule, the first time this process sees it.
pub(crate) fn scheduled(name: &'static str, schedule: &str, next: DateTime) {
    if live() && announce(name) {
        say(schedule_line(name, schedule, next));
    }
}

/// This instance queued a run: the next one, once `db` commits.
pub(crate) fn fired(db: Db, name: &'static str, schedule: String, next: DateTime) {
    if !live() {
        return;
    }
    announce(name);
    let message = schedule_line(name, &schedule, next);
    db.__on_commit(move || say(message));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rate_is_shown_as_the_attribute_writes_it() {
        for text in ["10/m", "5/s", "100/h", "1/d", "10/30s", "1/500ms"] {
            let (count, period) = balise_core::text::parse_rate(text).unwrap();
            assert_eq!(rate_text(JobRate { count, period }), text);
        }
    }
}
