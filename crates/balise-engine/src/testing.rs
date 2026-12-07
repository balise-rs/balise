//! The runtime of a test of `#[balise::test]`: its own, on its thread, so that its fake values
//! are drawn in order from its seed; and the server its `TestApp` calls, in the process.
//! Test builds only.

use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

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
            registry::check_linked_inputs()?;
            for check in registry::startup_checks() {
                check()?;
            }
            Ok(())
        })
        .clone()?;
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
            ("kind".to_string(), Value::String("test".into())),
            ("name".to_string(), Value::String(name.into())),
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
            record.push(("failure".to_string(), Value::String(first.to_string())));
        }
        journal::record(&Value::Object(record));
    }
}

/// The tasks a test's request started, and the ones they started, counted so that the
/// request returns once they are done.
pub(crate) struct Tracker {
    running: AtomicUsize,
    idle: Notify,
}

tokio::task_local! {
    static TRACKER: Arc<Tracker>;
}

/// Runs `work`, then waits for the tasks it spawned with `balise::spawn`, and the tasks
/// those spawned: in a test, what a request starts is done when it returns, as a mail is
/// sent at once. A task that fails is logged, as everywhere.
pub async fn settled<T>(work: impl Future<Output = T>) -> T {
    let tracker = Arc::new(Tracker {
        running: AtomicUsize::new(0),
        idle: Notify::new(),
    });
    let output = TRACKER.scope(tracker.clone(), work).await;
    loop {
        let notified = tracker.idle.notified();
        if tracker.running.load(Ordering::SeqCst) == 0 {
            return output;
        }
        notified.await;
    }
}

/// A task of a test being counted until the guard is dropped.
pub(crate) struct Counted(Arc<Tracker>);

impl Drop for Counted {
    fn drop(&mut self) {
        if self.0.running.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.idle.notify_waiters();
        }
    }
}

/// The tracker of the test running and a count for the task being spawned, if any.
pub(crate) fn track() -> Option<(Arc<Tracker>, Counted)> {
    let tracker = TRACKER.try_with(Clone::clone).ok()?;
    tracker.running.fetch_add(1, Ordering::SeqCst);
    Some((tracker.clone(), Counted(tracker)))
}

/// Runs `work` as part of what `tracker` waits for.
pub(crate) async fn tracked<T>(tracker: Arc<Tracker>, work: impl Future<Output = T>) -> T {
    TRACKER.scope(tracker, work).await
}
