//! A command of the app, `#[balise::command]`: read and run the same way by the app's binary
//! and by `TestApp`.

use balise_core::command::{self, Parsed};
use balise_core::console::Console;
use balise_core::error::Error;
use balise_core::error_codes::{CFG0008, CFG0023};
use balise_core::event::{Event, Level};
use balise_core::panic::Catch;
use balise_core::registry::{self, Command};
use balise_core::task::TaskFuture;

use crate::tasks::as_task;

/// What the words given to the binary ask of the app's commands.
#[doc(hidden)]
pub enum Invocation {
    /// The command, ready to run with its arguments.
    Run(&'static Command, TaskFuture),
    /// `--help`.
    Help(String),
    /// An unknown command (`CFG0008`), or arguments it refuses (`CFG0019`), with its usage.
    Refused {
        event: Box<Event>,
        usage: Option<String>,
    },
}

/// Reads `words`, a command of the app and its arguments, loading nothing: `Err` when the app
/// declares two commands of one name.
#[doc(hidden)]
#[allow(clippy::result_large_err)] // once per run: the size costs nothing
pub fn read_command(words: &[String]) -> Result<Invocation, Event> {
    registry::check_commands()?;
    let first = words.first().map(String::as_str).unwrap_or_default();
    let found = registry::commands().into_iter().find(|c| c.name == first);
    let Some(command) = found else {
        // The first word only: what follows may be a password typed in the wrong place.
        let name = first.split('=').next().unwrap_or_default();
        return Ok(Invocation::Refused {
            event: Box::new(Event::coded(Level::Error, CFG0008, &[("command", name)])),
            usage: None,
        });
    };
    let args = (command.args)();
    let usage = || command::usage(command.name, command.about, &args);
    let refused = |event| Invocation::Refused {
        event: Box::new(event),
        usage: Some(usage()),
    };
    Ok(match command::parse(command.name, &args, &words[1..]) {
        Ok(Parsed::Help) => Invocation::Help(usage()),
        Err(event) => refused(event),
        Ok(Parsed::Run(given)) => match (command.run)(&given) {
            Ok(work) => Invocation::Run(command, work),
            Err(problem) => refused(command::refused(command.name, &problem)),
        },
    })
}

/// Runs a command as a task is run: its writes commit when it returns `Ok`, and an error or
/// a panic rolls them back.
#[doc(hidden)]
pub async fn run_command(
    command: &Command,
    work: TaskFuture,
    console: Console,
) -> Result<(), Error> {
    let written = console.clone();
    let work: TaskFuture = Box::pin(async move {
        work.await?;
        // A result cut short is not the result: nothing is committed for it.
        match written.failure() {
            Some(cause) => Err(Error::coded(500, CFG0023, &[("cause", &cause)])),
            None => Ok(()),
        }
    });
    match Catch(Box::pin(console.scoped(as_task(work)))).await {
        Ok(result) => result,
        Err(report) => Err(Error::panicked(
            &format!("The command `{}`", command.name),
            report,
        )),
    }
}

/// Ctrl-C and the signals that stop a process end the command with their status, from a
/// thread of their own, so that they are heard while the command holds its thread; the first
/// process of a container, which ignores them otherwise, as well. Called in a runtime.
#[cfg(unix)]
#[allow(clippy::result_large_err)]
pub(crate) fn exit_on_signals() -> Result<(), Event> {
    use tokio::signal::unix::{SignalKind, signal};
    let failed = |error: std::io::Error| {
        Event::new(Level::Error, "The signals cannot be heard").with_cause(error)
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(failed)?;
    let entered = runtime.enter();
    let mut signals = Vec::new();
    for (kind, status) in [
        (SignalKind::interrupt(), 130),
        (SignalKind::terminate(), 143),
        (SignalKind::quit(), 131),
        (SignalKind::hangup(), 129),
    ] {
        signals.push((signal(kind).map_err(failed)?, status));
    }
    for (mut received, status) in signals {
        runtime.spawn(async move {
            received.recv().await;
            // The database rolls back what was not committed as the connection closes.
            std::process::exit(status);
        });
    }
    drop(entered);
    std::thread::Builder::new()
        .name("balise-signals".into())
        .spawn(move || runtime.block_on(std::future::pending::<()>()))
        .map_err(failed)?;
    Ok(())
}

#[cfg(not(unix))]
#[allow(clippy::result_large_err)]
pub(crate) fn exit_on_signals() -> Result<(), Event> {
    Ok(())
}
