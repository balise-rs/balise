//! The runtime of a test of `#[balise::test]`: its own, on its thread, so that its fake values
//! are drawn in order from its seed; and the server its `TestApp` calls, in the process.
//! Test builds only.

use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use balise_core::config::Config;
use balise_core::config::load::Files;
use balise_core::event::{Event, Level};
use balise_core::fake;
use balise_core::limits::RouteLimits;
use balise_core::log::{self, Format, Logger, Sink};
use balise_core::registry;
use balise_core::router::Router;
use tokio::sync::Notify;

use crate::Server;

/// Runs `test` on a runtime of its own, its fake values drawn from its seed; a failure says
/// how to draw them again.
pub fn run_test(name: &'static str, test: impl Future<Output = ()>) {
    // What the app logs goes with the test's output, shown when it fails.
    log::install(Logger {
        format: Format::Text,
        min_level: Level::Info,
        color: false,
        sink: Sink::Captured,
    });
    fake::reseed(fake::seed_of(name));
    #[cfg(feature = "dev")]
    let started = audit::start(name);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime for the test");
    // Its channels are its own: two tests on one path do not share a source.
    balise_realtime::isolate(runtime.handle());
    let result = catch_unwind(AssertUnwindSafe(|| runtime.block_on(test)));
    #[cfg(feature = "dev")]
    audit::end(name, started, result.as_ref().err());
    if let Err(panic) = result {
        let short = name.split_once("::").map_or(name, |(_, rest)| rest);
        let seed = fake::run_seed();
        eprintln!(
            "Fake values of seed {seed}: `BALISE_SEED={seed} cargo test {short}` draws them again"
        );
        resume_unwind(panic);
    }
}

/// The server a test calls: the app's routes with their limits, after the checks the app
/// makes when it starts, once per run.
#[allow(clippy::result_large_err)] // once per test: the size costs nothing
pub fn test_server(config: &Config, files: &Files) -> Result<Arc<Server>, Event> {
    static CHECKED: OnceLock<Result<(), Event>> = OnceLock::new();
    CHECKED
        .get_or_init(|| {
            balise_core::error_codes::check_app_codes()?;
            registry::check_commands()?;
            registry::check_linked_inputs()?;
            balise_core::settings::check()?;
            for check in registry::startup_checks() {
                check()?;
            }
            Ok(())
        })
        .clone()?;
    // What the app needs of its settings, as its startup does.
    if let Some(need) = balise_core::settings::requirements(config)
        .into_iter()
        .next()
    {
        return Err(need.event);
    }
    let router = Router::build(registry::routes(), &config.api_base())?;
    let limits =
        RouteLimits::resolve(registry::routes(), config, files.budgets).map_err(|errors| {
            errors
                .into_iter()
                .next()
                .unwrap_or_else(|| Event::new(Level::Error, "The budgets cannot be read"))
        })?;
    let server = Server::with_limits(router, config, limits);
    server
        .ready
        .store(true, std::sync::atomic::Ordering::SeqCst);
    Ok(Arc::new(server))
}

/// Subscribes to `channel` as a page does, with `headers`: the session, and the frames it
/// receives, the first saying whether the channel's handler allowed it.
pub async fn subscribe_test(
    server: Arc<Server>,
    channel: &str,
    headers: &[(String, String)],
) -> (balise_realtime::Session, balise_realtime::Frames) {
    let (session, frames) = balise_realtime::Session::new(server.realtime.buffer);
    for tag in registry::connection_tags(headers) {
        session.tag(tag);
    }
    crate::subscriptions::subscribe(&server, &session, channel, headers, false).await;
    (session, frames)
}

/// What a test run of `balise audit` records of each test: its name, and how it ended.
#[cfg(feature = "dev")]
mod audit {
    use std::time::Instant;

    use balise_core::journal;
    use balise_core::json::{Number, Value};

    /// Starts the test's records, when the run is an audit's.
    pub fn start(name: &'static str) -> Option<Instant> {
        journal::audit().then(|| {
            journal::testing(Some(name));
            Instant::now()
        })
    }

    /// `{"kind":"test","name":…,"passed":…,"duration_ms":…,"failure":…}`, the failure's first
    /// line.
    pub fn end(
        name: &'static str,
        started: Option<Instant>,
        panic: Option<&Box<dyn std::any::Any + Send>>,
    ) {
        let Some(started) = started else {
            return;
        };
        journal::testing(None);
        let mut record = vec![
            ("kind".to_string(), Value::Text("test".into())),
            ("name".to_string(), Value::Text(name.into())),
            ("passed".to_string(), Value::Bool(panic.is_none())),
            (
                "duration_ms".to_string(),
                Value::Number(Number::Unsigned(started.elapsed().as_millis() as u64)),
            ),
        ];
        if let Some(panic) = panic {
            let message = panic
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| panic.downcast_ref::<&str>().copied())
                .unwrap_or("the test panicked");
            let first = message.lines().next().unwrap_or_default().trim();
            record.push(("failure".to_string(), Value::Text(first.to_string())));
        }
        journal::record(&Value::Object(record));
    }
}

/// The tasks a test's request started, and the ones they started, counted so that the
/// request returns once they are done.
pub(crate) struct Tracker {
    /// The tasks running, each with its number and the line of its `spawn`.
    running: Mutex<Vec<(usize, String)>>,
    next: AtomicUsize,
    idle: Notify,
}

/// How long a request of a test waits for its tasks: as long as a request may run
/// (`limits.timeout`, 30 s).
const TASKS_WAIT: Duration = Duration::from_secs(30);

tokio::task_local! {
    static TRACKER: Arc<Tracker>;
}

/// Runs `work`, then waits for the tasks it spawned with `balise::spawn`, and the tasks
/// those spawned: in a test, what a request starts is done when it returns, as a mail is
/// sent at once. A task that fails is logged, and one still running after 30 s fails the
/// test, naming the line that spawned it.
pub async fn settled<T>(work: impl Future<Output = T>) -> T {
    settled_within(TASKS_WAIT, work).await
}

async fn settled_within<T>(limit: Duration, work: impl Future<Output = T>) -> T {
    let tracker = Arc::new(Tracker {
        running: Mutex::new(Vec::new()),
        next: AtomicUsize::new(0),
        idle: Notify::new(),
    });
    let output = TRACKER.scope(tracker.clone(), work).await;
    let waiting = async {
        loop {
            let notified = tracker.idle.notified();
            if tracker.running().is_empty() {
                return;
            }
            notified.await;
        }
    };
    if tokio::time::timeout(limit, waiting).await.is_err() {
        let at = tracker.running().join(", ");
        panic!(
            "A task started by this request is still running after {}s: spawned at {at}. A task of a test must end: check for a loop or an await that never completes.",
            limit.as_secs_f64()
        );
    }
    output
}

impl Tracker {
    fn running(&self) -> Vec<String> {
        let running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        running.iter().map(|(_, at)| at.clone()).collect()
    }
}

/// A task of a test being counted until the guard is dropped.
pub(crate) struct Counted(Arc<Tracker>, usize);

impl Drop for Counted {
    fn drop(&mut self) {
        let mut running = self.0.running.lock().unwrap_or_else(|e| e.into_inner());
        running.retain(|(id, _)| *id != self.1);
        if running.is_empty() {
            self.0.idle.notify_waiters();
        }
    }
}

/// The tracker of the test running and a count for the task being spawned from `at`, if any.
pub(crate) fn track(at: &std::panic::Location<'_>) -> Option<(Arc<Tracker>, Counted)> {
    let tracker = TRACKER.try_with(Clone::clone).ok()?;
    let id = tracker.next.fetch_add(1, Ordering::SeqCst);
    let place = format!("{}:{}", at.file(), at.line());
    tracker
        .running
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((id, place));
    Some((tracker.clone(), Counted(tracker, id)))
}

/// Runs `work` as part of what `tracker` waits for.
pub(crate) async fn tracked<T>(tracker: Arc<Tracker>, work: impl Future<Output = T>) -> T {
    TRACKER.scope(tracker, work).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_tasks_of_a_task_are_waited_for() {
        let done = Arc::new(AtomicUsize::new(0));
        let (outer, inner) = (done.clone(), done.clone());
        settled(async move {
            crate::spawn(async move || {
                tokio::time::sleep(Duration::from_millis(30)).await;
                crate::spawn(async move || {
                    tokio::time::sleep(Duration::from_millis(60)).await;
                    inner.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                });
                outer.fetch_add(1, Ordering::SeqCst);
                Ok(())
            });
        })
        .await;
        assert_eq!(done.load(Ordering::SeqCst), 2);
        // Outside a test's request, nothing is counted.
        assert!(track(std::panic::Location::caller()).is_none());
    }

    #[tokio::test]
    async fn a_task_that_never_ends_fails_the_test_with_its_line() {
        let run = settled_within(Duration::from_millis(100), async {
            crate::spawn(async move || {
                std::future::pending::<()>().await;
                Ok(())
            });
        });
        let message = futures_catch(run).await.expect_err("the wait is bounded");
        assert!(
            message.contains("still running after 0.1s")
                && message.contains("spawned at crates/balise-engine/src/testing.rs:"),
            "{message}"
        );
    }

    /// Runs `work`, the message of its panic if it panics.
    async fn futures_catch(work: impl Future<Output = ()> + Send + 'static) -> Result<(), String> {
        let task = tokio::spawn(work);
        match task.await {
            Ok(()) => Ok(()),
            Err(error) => {
                let payload = error.into_panic();
                Err(payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default())
            }
        }
    }
}
