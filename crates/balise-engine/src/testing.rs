//! The runtime of a test of `#[balise::test]`: its own, on its thread, so that its fake values
//! are drawn in order from its seed; and the server its `TestApp` calls, in the process.
//! Test builds only.

use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, OnceLock};

use balise_core::config::Config;
use balise_core::config::load::Files;
use balise_core::event::{Event, Level};
use balise_core::fake;
use balise_core::limits::RouteLimits;
use balise_core::log::{self, Format, Logger, Sink};
use balise_core::registry;
use balise_core::router::Router;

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
    log::set_context(crate::current_request);
    fake::reseed(fake::seed_of(name));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime for the test");
    let result = catch_unwind(AssertUnwindSafe(|| runtime.block_on(test)));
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
    crate::subscriptions::subscribe(&server, &session, channel, headers).await;
    (session, frames)
}
