//! The Balise CLI of one version, run through the `balise` launcher.
//!
//! Each command is declared once in [`COMMANDS`]: its options, and a function that returns
//! data without printing anything. The terminal shows the data as compact text, `--json` as
//! JSON; `balise mcp` serves the same commands as MCP tools.

mod api;
/// The sections of `balise explain api`, by name, as the facade declares them.
pub use api::SECTIONS as API_SECTIONS;
mod app;
pub mod args;
mod ask;
mod audit;
mod baseline;
pub mod check;
mod client;
mod commands;
mod decisions;
pub mod dev;
mod fix;
mod front_tests;
mod frontend;
mod journal;
pub mod mcp;
mod migrations;
mod modules;
mod node;
mod pnpm;
mod postgis;
mod prod;
mod project;
mod registry;
pub mod style;
mod template;
mod tools;
mod traps;
mod value;

// The settings of the optional modules, so that a `balise.toml` that uses them is understood.
use balise_orm as _;
use balise_settings as _;
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;

use balise_core::error_codes::{CLI0001, CLI0003, ErrorCode};
use balise_core::event::Event;
use balise_core::json::{self, Value};
use balise_core::text::closest;

use args::{Arg, GLOBAL, Opt, Parsed};
pub use tools::{Machine, System};

/// One command of the CLI.
pub struct Command {
    pub name: &'static str,
    pub summary: &'static str,
    /// Positional arguments, as help shows them: `<name>`.
    pub arguments: &'static str,
    pub options: &'static [Opt],
    /// Groups of options of which at most one may be given.
    pub exclusive: &'static [&'static [&'static str]],
    /// Whether agents use it in a project: the generated `AGENTS.md` must say so, which a
    /// test checks.
    pub for_agents: bool,
    /// Its positional arguments, for a command that is also an MCP tool of the same name.
    /// Commands that need a person, or never end (`dev`), are not tools.
    pub tool: Option<&'static [Arg]>,
    /// Whether it changes the project: its tool is not read-only.
    pub writes: bool,
    pub run: fn(&Parsed, &mut Context) -> Result<Report, Failure>,
}

/// Every command, in the order help lists them.
pub const COMMANDS: &[&Command] = &[
    &commands::new::COMMAND,
    &commands::dev::COMMAND,
    &commands::check::COMMAND,
    &commands::introspect::COMMAND,
    &commands::search::COMMAND,
    &commands::routes::COMMAND,
    &commands::schema::COMMAND,
    &commands::migrate::COMMAND,
    &commands::rename::COMMAND,
    &commands::generate::COMMAND,
    &commands::add::COMMAND,
    &commands::remove::COMMAND,
    &commands::seed::COMMAND,
    &commands::test::COMMAND,
    &commands::run::COMMAND,
    &commands::audit::COMMAND,
    &commands::fix::COMMAND,
    &commands::build::COMMAND,
    &commands::why::COMMAND,
    &commands::logs::COMMAND,
    &commands::mails::COMMAND,
    &commands::jobs::COMMAND,
    &commands::page::COMMAND,
    &commands::call::COMMAND,
    &commands::trace::COMMAND,
    &commands::config::COMMAND,
    &commands::explain::COMMAND,
    &commands::approve::COMMAND,
    &commands::approvals::COMMAND,
    &commands::policy::COMMAND,
    &mcp::COMMAND,
];

/// What a command works with: where it runs, whether it may ask questions, and the machine.
pub struct Context<'a> {
    pub cwd: PathBuf,
    /// Whether a person can answer questions: a terminal, no agent, no `--no-input`.
    pub interactive: bool,
    pub input: &'a mut dyn BufRead,
    /// Where questions and progress go: the terminal, never the result.
    pub output: &'a mut dyn Write,
    /// Whether what a person reads is colored: questions, and results styled by the command.
    pub color: bool,
    pub machine: &'a dyn Machine,
    /// Whether a command of the app run by `balise run` reads this process's input and writes
    /// its output itself: at the command line, not for the MCP tool or a test.
    pub passthrough: bool,
}

/// What a command returns: the text a person or an agent reads, and the same as data.
pub struct Report {
    pub text: String,
    pub data: Value,
    /// `1` for a result that is a failure, such as `balise check` finding errors.
    pub exit: u8,
}

impl Report {
    pub fn new(text: String, data: Value) -> Report {
        Report {
            text,
            data,
            exit: 0,
        }
    }
}

/// What a run prints, and how it ends.
pub struct Outcome {
    pub text: String,
    pub exit: u8,
    /// Whether the command failed (a [`Failure`]), rather than reporting a result.
    pub failed: bool,
}

/// Why a command failed, with its code and the exit code: `2` for a wrong usage, `1`
/// otherwise.
#[derive(Debug)]
pub struct Failure {
    pub code: &'static ErrorCode,
    pub message: String,
    pub fix: String,
    pub exit: u8,
}

impl Failure {
    /// A wrong usage of the command.
    pub fn usage(code: &'static ErrorCode, args: &[(&str, &str)], fix: &[(&str, &str)]) -> Failure {
        Failure {
            code,
            message: code.format_message(args),
            fix: code.format_fix(fix),
            exit: 2,
        }
    }

    /// A problem met while running.
    pub fn problem(
        code: &'static ErrorCode,
        args: &[(&str, &str)],
        fix: &[(&str, &str)],
    ) -> Failure {
        Failure {
            exit: 1,
            ..Failure::usage(code, args, fix)
        }
    }

    /// An event with a code, raised by a module the CLI links (`balise-orm`).
    pub fn from_event(event: Event) -> Failure {
        Failure {
            code: event.code.expect("an event with a code"),
            message: event.message,
            fix: event.fix.unwrap_or_default(),
            exit: 1,
        }
    }

    /// As the terminal shows it.
    pub fn report(&self) -> String {
        format!(
            "{}: {}\n  fix: {}\n  more: balise explain {}",
            self.code.code(),
            self.message,
            self.fix,
            self.code.code()
        )
    }

    /// Reads the JSON of a failure back, from a CLI run elsewhere (the dev container).
    pub fn from_json(value: &Value) -> Option<Failure> {
        let Value::Object(fields) = value else {
            return None;
        };
        let (_, Value::Object(error)) = fields.iter().find(|(key, _)| key == "error")? else {
            return None;
        };
        let text = |key: &str| {
            error.iter().find_map(|(k, v)| match (k == key, v) {
                (true, Value::Text(text)) => Some(text.clone()),
                _ => None,
            })
        };
        Some(Failure {
            code: balise_core::error_codes::find(&text("code")?)?,
            message: text("message")?,
            fix: text("fix")?,
            exit: 1,
        })
    }

    fn json(&self) -> Value {
        Value::Object(vec![(
            "error".into(),
            Value::Object(vec![
                ("code".into(), Value::Text(self.code.code().into())),
                ("message".into(), Value::Text(self.message.clone())),
                ("fix".into(), Value::Text(self.fix.clone())),
            ]),
        )])
    }
}

/// Whether a person is at the keyboard: standard input and output are a terminal, and the
/// environment shows neither an agent nor CI.
pub fn person_at_terminal() -> bool {
    const AGENTS: &[&str] = &["CLAUDECODE", "GEMINI_CLI", "CI"];
    std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && AGENTS.iter().all(|name| std::env::var_os(name).is_none())
}

/// Runs the command `args` names. Returns what to print on standard output and the exit
/// code.
pub fn run(args: &[String], context: &mut Context) -> (String, u8) {
    let outcome = execute(args, context);
    (outcome.text, outcome.exit)
}

/// [`run`], saying whether the command failed or reported a result.
pub fn execute(args: &[String], context: &mut Context) -> Outcome {
    let json = args::own(args).iter().any(|arg| arg == "--json");
    let result = dispatch(args, context);
    let (text, exit, failed) = match (result, json) {
        (Ok(report), false) => (report.text, report.exit, false),
        (Ok(report), true) => (to_json(&report.data), report.exit, false),
        (Err(failure), false) => (failure.report(), failure.exit, true),
        (Err(failure), true) => (to_json(&failure.json()), failure.exit, true),
    };
    Outcome { text, exit, failed }
}

fn dispatch(args: &[String], context: &mut Context) -> Result<Report, Failure> {
    let (name, rest) = match args.split_first() {
        None => return Ok(help(None)),
        Some((name, rest)) => (name.as_str(), rest),
    };
    match name {
        "help" | "--help" | "-h" => return Ok(help(rest.first().map(String::as_str))),
        "--version" | "-V" => {
            return Ok(text(format!("balise {}", env!("CARGO_PKG_VERSION"))));
        }
        _ => {}
    }
    let Some(command) = COMMANDS.iter().find(|command| command.name == name) else {
        let names: Vec<&str> = COMMANDS.iter().map(|command| command.name).collect();
        let suggestion = closest(name, &names)
            .map(|name| format!("; did you mean `{name}`?"))
            .unwrap_or_default();
        return Err(Failure::usage(
            CLI0001,
            &[("command", name), ("suggestion", &suggestion)],
            &[],
        ));
    };
    let parsed = args::parse(command.name, rest, command.options, command.exclusive)?;
    if parsed.has("--help") {
        return Ok(help(Some(command.name)));
    }
    if parsed.has("--no-input") {
        context.interactive = false;
    }
    (command.run)(&parsed, context)
}

/// A report that is only text.
pub(crate) fn text(text: String) -> Report {
    Report::new(text.clone(), Value::Text(text))
}

/// `balise help`, or `balise help <command>`.
fn help(command: Option<&str>) -> Report {
    let mut out = String::new();
    match command.and_then(|name| COMMANDS.iter().find(|c| c.name == name)) {
        Some(command) => {
            out.push_str(&format!(
                "balise {} {}\n\n{}\n",
                command.name, command.arguments, command.summary
            ));
            out.push_str("\nOptions:\n");
            for opt in command
                .options
                .iter()
                .filter(|opt| !opt.tool_list)
                .chain(GLOBAL)
            {
                let mut line = format!("  {:<26} {}", args::usage(opt), opt.help);
                if !opt.values.is_empty() {
                    line.push_str(&format!(" ({})", opt.values.join(", ")));
                }
                out.push_str(&line);
                out.push('\n');
            }
        }
        None => {
            out.push_str(&format!(
                "balise {}: the Balise command-line tool\n\nCommands:\n",
                env!("CARGO_PKG_VERSION")
            ));
            for command in COMMANDS {
                out.push_str(&format!("  {:<10} {}\n", command.name, command.summary));
            }
            out.push_str("\nRun `balise help <command>` for its options.\n");
        }
    }
    text(out.trim_end().to_string())
}

/// `llms.txt` at the root of Balise's repository, for a model that reads about Balise outside
/// a project: the API of the index `index`, the names from other frameworks, the settings,
/// the error codes and the commands. Rendered by a test, never written by hand.
pub fn llms_txt(index: &str) -> String {
    let items = api::items(index);
    let mut out = String::from(
        "# Balise\n\n> A Rust web framework designed for AI coding agents: an `async fn` with a route attribute is a handler, its parameters and return type say what it reads and answers, and every error has a code, a location and a fix.\n\nIn a project, the `balise` command answers for the project's version: `balise explain api` prints this API, `balise search <name>` looks up one name, `balise explain <CODE>` explains an error code. `balise mcp` serves the same as MCP tools.\n\n## API\n\n",
    );
    out.push_str(&api::reference(&items, 3));
    out.push_str("\n## Configuration\n\n");
    out.push_str(&commands::explain::config().text);
    out.push_str("\n\n## Error codes\n\n`balise explain <CODE>` explains each one: cause, fix, and what to do.\n\n");
    for code in balise_core::error_codes::all() {
        out.push_str(&format!("- `{}` {}\n", code.code(), code.title()));
    }
    out.push_str("\n## Commands\n\n");
    for command in COMMANDS {
        let usage = format!("balise {} {}", command.name, command.arguments);
        out.push_str(&format!("- `{}`: {}\n", usage.trim_end(), command.summary));
    }
    out
}

/// A required argument is missing.
pub(crate) fn missing(command: &str, missing: &str, example: &str) -> Failure {
    Failure::usage(
        CLI0003,
        &[("command", command), ("missing", missing)],
        &[("example", example)],
    )
}

fn to_json(value: &Value) -> String {
    let mut out = String::new();
    json::write_value(&mut out, value);
    out
}
