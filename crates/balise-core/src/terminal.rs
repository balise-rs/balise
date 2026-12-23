//! The person or the script a command of the app's binary talks to: questions on stderr,
//! answers read from stdin, a password without being shown.

use std::future::Future;
use std::io::{BufRead, IsTerminal, Read, Write};
use std::pin::Pin;

#[cfg(not(unix))]
use crate::error_codes::AUTH0009;
use crate::event::{Event, Level};

/// What a read of the terminal gives: `None` once the input has ended.
pub type Answer<'a> = Pin<Box<dyn Future<Output = Result<Option<String>, Event>> + Send + 'a>>;

/// What a command talks to: [`Tty`], or a `Script` in a test.
pub trait Terminal: Send {
    /// Whether someone is there to read the questions and answer them.
    fn interactive(&self) -> bool;
    /// Whether stdin is a terminal, where a password read as a line would be shown.
    fn stdin_is_terminal(&self) -> bool;
    /// Asks `prompt` and reads the line typed.
    fn ask(&mut self, prompt: String) -> Answer<'_>;
    /// Asks `prompt` and reads what is typed without showing it.
    fn ask_hidden(&mut self, prompt: String) -> Answer<'_>;
    /// The first line of stdin, which no one is asked for.
    fn stdin_line(&mut self) -> Answer<'_>;
    /// A remark on an answer.
    fn say(&mut self, line: &str);
    /// What the command did.
    fn done(&mut self, line: &str);
}

/// No line a person or a script gives is longer: what is read stops there.
const MAX_LINE: u64 = 64 * 1024;

/// The process's own stdin, stdout and stderr.
pub struct Tty;

impl Tty {
    /// Also from here on, Ctrl-C and the signals that stop a process give the terminal its
    /// echo back before the process exits. Called in the runtime.
    #[allow(clippy::result_large_err)] // once per run: the size costs nothing
    pub fn new() -> Result<Tty, Event> {
        #[cfg(unix)]
        hidden::restore_on_signals()?;
        Ok(Tty)
    }
}

/// A line of stdin without its end, read on a thread of its own: the signals are still
/// heard while it waits.
fn read_line() -> Answer<'static> {
    Box::pin(async {
        let read = tokio::task::spawn_blocking(|| {
            let mut line = String::new();
            let read = std::io::stdin().lock().take(MAX_LINE).read_line(&mut line);
            read.map(|read| {
                let end = line.trim_end_matches(['\n', '\r']).len();
                line.truncate(end);
                (read > 0).then_some(line)
            })
        })
        .await;
        match read {
            Ok(Ok(line)) => Ok(line),
            Ok(Err(cause)) => Err(unreadable(cause)),
            Err(cause) => Err(unreadable(cause)),
        }
    })
}

fn unreadable(cause: impl ToString) -> Event {
    Event::new(Level::Error, "The input cannot be read").with_cause(cause)
}

fn prompt(prompt: &str) {
    eprint!("{prompt}");
    let _ = std::io::stderr().flush();
}

impl Terminal for Tty {
    fn interactive(&self) -> bool {
        // With stderr sent elsewhere, the questions would not be seen: a wait with no end.
        std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
    }

    fn stdin_is_terminal(&self) -> bool {
        std::io::stdin().is_terminal()
    }

    fn ask(&mut self, text: String) -> Answer<'_> {
        prompt(&text);
        read_line()
    }

    #[cfg(unix)]
    fn ask_hidden(&mut self, text: String) -> Answer<'_> {
        Box::pin(async move {
            // The echo is off before the question shows: nothing typed after it appears.
            let hidden = hidden::Hidden::start()?;
            prompt(&text);
            let line = read_line().await;
            drop(hidden);
            eprintln!();
            line
        })
    }

    #[cfg(not(unix))]
    fn ask_hidden(&mut self, _: String) -> Answer<'_> {
        Box::pin(async {
            Err(Event::coded(
                Level::Error,
                AUTH0009,
                &[
                    ("values", "the password"),
                    (
                        "reason",
                        "it cannot be typed without being shown on this system",
                    ),
                ],
            ))
        })
    }

    fn stdin_line(&mut self) -> Answer<'_> {
        read_line()
    }

    fn say(&mut self, line: &str) {
        eprintln!("{line}");
    }

    fn done(&mut self, line: &str) {
        println!("{line}");
    }
}

/// The echo of the terminal, turned off while a password is typed.
#[cfg(unix)]
mod hidden {
    use std::sync::Mutex;

    use crate::event::Event;
    use tokio::signal::unix::{SignalKind, signal};

    /// The settings of the terminal before its echo was turned off, while it is off.
    static SHOWN: Mutex<Option<libc::termios>> = Mutex::new(None);

    fn restore() {
        let shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(shown) = shown {
            // SAFETY: `shown` is what `tcgetattr` gave for this descriptor.
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &shown) };
        }
    }

    #[allow(clippy::result_large_err)]
    pub(super) fn restore_on_signals() -> Result<(), Event> {
        for (kind, status) in [
            (SignalKind::interrupt(), 130),
            (SignalKind::terminate(), 143),
            (SignalKind::quit(), 131),
            (SignalKind::hangup(), 129),
        ] {
            let mut received = signal(kind).map_err(super::unreadable)?;
            tokio::spawn(async move {
                received.recv().await;
                restore();
                eprintln!();
                std::process::exit(status);
            });
        }
        Ok(())
    }

    /// The echo is off until this is dropped.
    pub(super) struct Hidden;

    impl Hidden {
        #[allow(clippy::result_large_err)]
        pub(super) fn start() -> Result<Hidden, Event> {
            // SAFETY: `termios` is a struct of integers, which `tcgetattr` fills.
            let mut settings: libc::termios = unsafe { std::mem::zeroed() };
            // SAFETY: a valid pointer to a `termios`.
            if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut settings) } != 0 {
                return Err(super::unreadable(std::io::Error::last_os_error()));
            }
            *SHOWN.lock().unwrap_or_else(|e| e.into_inner()) = Some(settings);
            let hidden = Hidden;
            settings.c_lflag &= !(libc::ECHO | libc::ECHONL);
            // SAFETY: the settings `tcgetattr` gave, without the echo.
            if unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &settings) } != 0 {
                return Err(super::unreadable(std::io::Error::last_os_error()));
            }
            Ok(hidden)
        }
    }

    impl Drop for Hidden {
        fn drop(&mut self) {
            restore();
        }
    }
}

/// A terminal, or the pipe of a script, whose answers are written in advance: for tests.
#[cfg(feature = "fake")]
#[derive(Default)]
pub struct Script {
    /// Someone types at a terminal; else stdin is a pipe.
    interactive: bool,
    answers: std::collections::VecDeque<String>,
    piped: Option<String>,
    /// The questions, the remarks and the result, in order.
    pub said: Vec<String>,
}

#[cfg(feature = "fake")]
impl Script {
    /// A terminal where `answers` are typed, one per question; then the input ends.
    pub fn typing(answers: &[&str]) -> Script {
        Script {
            interactive: true,
            answers: answers.iter().map(|a| a.to_string()).collect(),
            ..Script::default()
        }
    }

    /// Without a terminal, `line` on stdin.
    pub fn piping(line: &str) -> Script {
        Script {
            piped: Some(line.to_string()),
            ..Script::default()
        }
    }

    pub fn transcript(&self) -> String {
        self.said.join("\n")
    }

    fn answer(&mut self, prompt: String) -> Answer<'_> {
        self.said.push(prompt);
        let answer = self.answers.pop_front();
        Box::pin(async move { Ok(answer) })
    }
}

#[cfg(feature = "fake")]
impl Terminal for Script {
    fn interactive(&self) -> bool {
        self.interactive
    }
    fn stdin_is_terminal(&self) -> bool {
        self.interactive
    }
    fn ask(&mut self, prompt: String) -> Answer<'_> {
        self.answer(prompt)
    }
    fn ask_hidden(&mut self, prompt: String) -> Answer<'_> {
        self.answer(prompt)
    }
    fn stdin_line(&mut self) -> Answer<'_> {
        let line = self.piped.take();
        Box::pin(async move { Ok(line) })
    }
    fn say(&mut self, line: &str) {
        self.said.push(line.to_string());
    }
    fn done(&mut self, line: &str) {
        self.said.push(line.to_string());
    }
}
