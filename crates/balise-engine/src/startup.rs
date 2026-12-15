//! The functions of `#[balise::startup]`, run before the server accepts its first request.

// At startup only: the size of an `Event` costs nothing there.
#![allow(clippy::result_large_err)]

use balise_core::error::Error;
use balise_core::error_codes::RUN0013;
use balise_core::event::{Event, Level};
use balise_core::panic::Catch;
use balise_core::registry::{self, Startup};

use crate::tasks::watch;

/// Set once the startup functions have run: the app is about to serve.
static STARTED: std::sync::LazyLock<tokio::sync::watch::Sender<bool>> =
    std::sync::LazyLock::new(|| tokio::sync::watch::Sender::new(false));

/// Returns once the app has started: its migrations, states and startup functions are done.
/// A worker of an optional module waits for it before it runs the app's code.
pub async fn started() {
    let mut watching = STARTED.subscribe();
    let _ = watching.wait_for(|started| *started).await;
}

/// Runs the startup functions of the app, one after the other, in the order of
/// [`registry::startups`]. The first that fails or panics stops the rest: `RUN0013`.
pub async fn run_all() -> Result<(), Event> {
    run(&registry::startups()).await?;
    STARTED.send_replace(true);
    Ok(())
}

/// Runs `hooks` in order. Each runs as a task does: its transaction commits when it returns
/// `Ok`, and what it spawns starts then; an error rolls both back.
pub async fn run(hooks: &[&Startup]) -> Result<(), Event> {
    for hook in hooks {
        let work = registry::task_scoped((hook.run)());
        let work = balise_realtime::deferred(work, Result::is_ok);
        let work = balise_core::after::scoped(work, Result::is_ok);
        let outcome = match Catch(watch(work, "a startup function")).await {
            Ok(result) => result,
            Err(report) => Err(Error::panicked(
                &format!("The startup function `{}`", hook.name),
                report,
            )),
        };
        if let Err(error) = outcome {
            let location = format!("{}:{}", hook.file, hook.line);
            let cause = error.event().render_text(false);
            return Err(Event::coded(
                Level::Error,
                RUN0013,
                &[
                    ("name", hook.name),
                    ("cause", &cause),
                    ("location", &location),
                ],
            ));
        }
    }
    Ok(())
}
