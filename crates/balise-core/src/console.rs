//! What a command of the app talks to, `console: Console`: its result on stdout, and its
//! questions to whoever runs it.

use std::fmt::Display;
use std::future::Future;
use std::io::Write;
use std::panic::Location;
use std::sync::{Arc, Mutex};

use crate::error::Error;
use crate::error_codes::{CFG0020, CFG0021, CFG0022};
use crate::task::FromTask;
use crate::terminal::Terminal;

/// The output and the questions of a command of the app, `console: Console`:
/// `console.line(…)` writes a line of its result on stdout, `console.ask(…)` and
/// `console.confirm(…)` ask whoever runs it. Questions, logs and errors go to stderr, so that
/// `./app export > prices.csv` holds the result only. A line that cannot be written fails the
/// command.
///
/// ```ignore
/// /// Writes the prices as CSV.
/// #[balise::command]
/// async fn export_prices(_: ExportPrices, db: Db, console: Console) -> Result<()> {
///     for price in Price::query().unbounded("the export").all(db).await? {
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

    /// Asks `question` on stderr and returns the line typed, without its end, empty when
    /// only Enter was. It is never asked again.
    ///
    /// Ask before writing: once the command has written or locked a row, asking is `CFG0021`,
    /// since the others who write would wait for someone typing; `db.commit()` ends that.
    /// Without a terminal it is `CFG0020`, and `CFG0022` when the input ends. What is typed
    /// shows: never ask for a password.
    ///
    /// ```ignore
    /// let name = console.ask("Name of the new shop:").await?;
    /// ```
    #[doc(alias("prompt", "input", "read_line", "stdin"))]
    #[track_caller]
    pub fn ask(
        &self,
        question: impl Display,
    ) -> impl Future<Output = Result<String, Error>> + Send {
        let at = Location::caller();
        let prompt = format!("{question} ");
        async move { self.read(prompt, "console.ask", at).await }
    }

    /// Asks `question` followed by ` [y/N] `: `true` for `y` or `yes`, `false` for `n`, `no`
    /// or Enter alone, and asks again for anything else. Refused as [`ask`](Console::ask) is.
    /// For a script, give the command a flag that skips the question.
    ///
    /// ```ignore
    /// if !args.yes && !console.confirm(format!("Delete {count} old orders?")).await? {
    ///     return Ok(());
    /// }
    /// ```
    #[doc(alias("prompt", "yes_no", "are_you_sure"))]
    #[track_caller]
    pub fn confirm(
        &self,
        question: impl Display,
    ) -> impl Future<Output = Result<bool, Error>> + Send {
        let at = Location::caller();
        let prompt = format!("{question} [y/N] ");
        async move {
            loop {
                let answer = self.read(prompt.clone(), "console.confirm", at).await?;
                match answer.trim().to_ascii_lowercase().as_str() {
                    "y" | "yes" => return Ok(true),
                    "" | "n" | "no" => return Ok(false),
                    _ => {}
                }
            }
        }
    }

    async fn read(
        &self,
        prompt: String,
        call: &str,
        at: &'static Location<'static>,
    ) -> Result<String, Error> {
        let refused = |code| Error::coded(500, code, &[("call", call)]).at(at.file(), at.line());
        if crate::registry::holds_writes().await {
            return Err(refused(CFG0021));
        }
        let mut terminal = self.0.terminal.lock().await;
        if !terminal.interactive() {
            return Err(refused(CFG0020));
        }
        match terminal.ask(prompt).await {
            Ok(Some(answer)) => Ok(answer),
            Ok(None) | Err(_) => Err(refused(CFG0022)),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::Tty;

    struct Closed;

    impl Write for Closed {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_line_that_cannot_be_written_is_kept() {
        let console = Console::new(Closed, Tty);
        assert_eq!(console.failure(), None);
        console.line("a");
        console.line("b");
        assert!(console.failure().is_some());
    }
}
