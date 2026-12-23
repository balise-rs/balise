//! What a command of the app talks to, `console: Console`: its result on stdout.

use std::fmt::Display;
use std::future::Future;
use std::io::Write;
use std::sync::{Arc, Mutex};

use crate::error::Error;
use crate::task::FromTask;
use crate::terminal::Terminal;

/// The output of a command of the app, `console: Console`: `console.line(…)` writes a line of
/// its result on stdout. Logs and errors go to stderr, so that `./app export > prices.csv`
/// holds the result only. A line that cannot be written fails the command.
///
/// ```ignore
/// /// Writes the prices as CSV.
/// #[balise::command]
/// async fn export_prices(_: ExportPrices, db: Db, console: Console) -> Result<()> {
///     for price in Price::all().all(db).await? {
///         console.line(format!("{},{}", price.sku, price.cents));
///     }
///     Ok(())
/// }
/// ```
#[doc(alias("println", "print", "stdout", "output"))]
#[derive(Clone)]
pub struct Console(Arc<Streams>);

struct Streams {
    /// Where its questions go, and are answered.
    #[allow(dead_code)]
    terminal: tokio::sync::Mutex<Box<dyn Terminal>>,
    stdout: Mutex<Box<dyn Write + Send>>,
    /// Why a line could not be written, the first time one could not.
    failed: Mutex<Option<String>>,
}

tokio::task_local! {
    static CONSOLE: Console;
}

impl Console {
    /// Writing its result to `stdout`, and asking its questions at `terminal`.
    #[doc(hidden)]
    pub fn new(stdout: impl Write + Send + 'static, terminal: impl Terminal + 'static) -> Console {
        Console(Arc::new(Streams {
            terminal: tokio::sync::Mutex::new(Box::new(terminal)),
            stdout: Mutex::new(Box::new(stdout)),
            failed: Mutex::new(None),
        }))
    }

    /// Writes `line` on stdout, and ends the line.
    pub fn line(&self, line: impl Display) {
        let mut stdout = self.0.stdout.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(error) = writeln!(stdout, "{line}").and_then(|()| stdout.flush()) {
            let mut failed = self.0.failed.lock().unwrap_or_else(|e| e.into_inner());
            failed.get_or_insert_with(|| error.to_string());
        }
    }

    /// Why a line could not be written.
    #[doc(hidden)]
    pub fn failure(&self) -> Option<String> {
        let failed = self.0.failed.lock().unwrap_or_else(|e| e.into_inner());
        failed.clone()
    }

    /// Runs `work` as a command whose console this is.
    #[doc(hidden)]
    pub fn scoped<F: Future>(self, work: F) -> impl Future<Output = F::Output> {
        CONSOLE.scope(self, work)
    }
}

/// A parameter of a command after its arguments: a service, as a task takes, or its
/// [`Console`].
#[diagnostic::on_unimplemented(
    message = "CMP0068: `{Self}` is not a service a command can take",
    label = "not a service of a command",
    note = "fix: A command takes its arguments, then services: `State<T>`, `Console`, settings, and `Db`, `Mailer`, `Jobs` or `Http` with their modules, never `CurrentUser`.",
    note = "more: balise explain CMP0068"
)]
#[doc(hidden)]
pub trait FromCommand: Sized {
    fn from_command() -> impl Future<Output = Result<Self, Error>> + Send;
}

#[diagnostic::do_not_recommend]
impl<T: FromTask> FromCommand for T {
    fn from_command() -> impl Future<Output = Result<Self, Error>> + Send {
        T::from_task()
    }
}

/// The service `T` of the command running. Called by what `#[balise::command]` writes: a
/// parameter that is no service is reported against this bound (`CMP0068`).
#[doc(hidden)]
pub fn from_command<T: FromCommand>() -> impl Future<Output = Result<T, Error>> + Send {
    T::from_command()
}

impl FromCommand for Console {
    async fn from_command() -> Result<Console, Error> {
        // Only a command asks for one, and it runs in its console.
        Ok(CONSOLE.with(Clone::clone))
    }
}
