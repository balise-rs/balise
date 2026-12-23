//! The arguments of a command of the app's binary: what it declares, what was given, and its
//! help. Those of a command of the app are read into the struct that derives `CommandArgs`.
//!
//! An error names the command or the option only, never a value: what was typed where it does
//! not belong may be a password.

use crate::enums::Enum;
use crate::error_codes::CFG0019;
use crate::event::{Event, Level};
use crate::input::InputValue;
use crate::time::{Date, DateTime, Time};

/// The first words of the commands of Balise's own, in every build: a command of the app
/// takes none of them (`CMP0070`). A test keeps them equal to what the binary accepts.
pub const RESERVED: &[&str] = &[
    "config",
    "report",
    "migrate",
    "jobs",
    "user",
    "routes",
    "describe",
    "why",
    "seed",
    "schema",
    "check-draft",
    "rehearse-draft",
];

/// One argument a command takes.
pub struct Arg {
    /// `identifier`, or `display-name` for `--display-name`.
    pub name: String,
    pub kind: ArgKind,
    /// What stands for its value in the help: `email`.
    pub value_name: String,
    pub help: String,
    /// A positional that must be given.
    pub required: bool,
    /// An option that may be given several times.
    pub repeated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgKind {
    /// A value by itself, in the order declared.
    Positional,
    /// `--name value` or `--name=value`.
    Option,
    /// `--name`, without a value.
    Flag,
}

impl Arg {
    /// An optional value given by itself.
    pub fn positional(value_name: impl Into<String>, help: impl Into<String>) -> Arg {
        let value_name = value_name.into();
        Arg {
            name: value_name.clone(),
            kind: ArgKind::Positional,
            value_name,
            help: help.into(),
            required: false,
            repeated: false,
        }
    }

    /// A value given by itself, which must be.
    pub fn required(name: impl Into<String>, help: impl Into<String>) -> Arg {
        Arg {
            required: true,
            ..Arg::positional(name, help)
        }
    }

    pub fn option(
        name: impl Into<String>,
        value_name: impl Into<String>,
        help: impl Into<String>,
    ) -> Arg {
        Arg {
            name: name.into(),
            kind: ArgKind::Option,
            value_name: value_name.into(),
            help: help.into(),
            required: false,
            repeated: false,
        }
    }

    pub fn flag(name: impl Into<String>, help: impl Into<String>) -> Arg {
        Arg {
            name: name.into(),
            kind: ArgKind::Flag,
            value_name: String::new(),
            help: help.into(),
            required: false,
            repeated: false,
        }
    }

    /// An option that may be given several times.
    pub fn repeated(self) -> Arg {
        Arg {
            repeated: true,
            ..self
        }
    }

    /// As the help writes it: `<file>`, `[email]`, `[--name <value>]`, `[--tag <text>]…`,
    /// `[--flag]`.
    pub fn shown(&self) -> String {
        match self.kind {
            ArgKind::Positional if self.required => format!("<{}>", self.value_name),
            ArgKind::Positional => format!("[{}]", self.value_name),
            ArgKind::Option if self.repeated => {
                format!("[--{} <{}>]…", self.name, self.value_name)
            }
            ArgKind::Option => format!("[--{} <{}>]", self.name, self.value_name),
            ArgKind::Flag => format!("[--{}]", self.name),
        }
    }
}

/// The arguments given to a command, by the names it declares.
#[derive(Default)]
pub struct Args {
    values: Vec<(String, String)>,
}

impl Args {
    pub fn value(&self, name: &str) -> Option<&str> {
        self.values
            .iter()
            .find(|(known, _)| known == name)
            .map(|(_, value)| value.as_str())
    }

    /// Every value of a repeated option, in the order given.
    pub fn values<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.values
            .iter()
            .filter(move |(known, _)| known == name)
            .map(|(_, value)| value.as_str())
    }

    pub fn flag(&self, name: &str) -> bool {
        self.value(name).is_some()
    }

    /// The value of a required positional, read as `T`; else the problem, without the value.
    pub fn take<T: CommandValue>(&self, name: &str) -> Result<T, String> {
        match self.value(name) {
            Some(text) => read(&format!("<{name}>"), text),
            None => Err(format!("`<{name}>` is missing")),
        }
    }

    /// The value of an option, if given.
    pub fn take_optional<T: CommandValue>(&self, name: &str) -> Result<Option<T>, String> {
        let shown = format!("--{name}");
        self.value(name).map(|text| read(&shown, text)).transpose()
    }

    /// The values of a repeated option.
    pub fn take_all<T: CommandValue>(&self, name: &str) -> Result<Vec<T>, String> {
        let shown = format!("--{name}");
        self.values(name).map(|text| read(&shown, text)).collect()
    }
}

fn read<T: CommandValue>(shown: &str, text: &str) -> Result<T, String> {
    T::from_text(text).ok_or_else(|| format!("`{shown}` must be {}", T::expected()))
}

/// What the arguments of a command of the app are read into: `#[derive(CommandArgs)] struct
/// ImportPrices { file: String, dry_run: bool }`.
#[diagnostic::on_unimplemented(
    message = "CMP0069: `{Self}` is not the arguments of a command",
    label = "not the arguments of a command",
    note = "fix: Derive `CommandArgs` on a struct of its arguments, a unit struct when there is none.",
    note = "more: balise explain CMP0069"
)]
pub trait CommandArgs: Sized + Send + 'static {
    #[doc(hidden)]
    fn args() -> Vec<Arg>;
    /// Else the problem, which holds no value.
    #[doc(hidden)]
    fn from_args(args: &Args) -> Result<Self, String>;
}

/// A value a command takes as an argument.
#[diagnostic::on_unimplemented(
    message = "CMP0069: `{Self}` cannot be an argument of a command",
    label = "Balise cannot read it from the command line",
    note = "fix: Use text, an integer, a float, a date, a time, an enum that derives `Enum` or an id of a model, alone, in an `Option` or a `Vec`; a `bool` alone is a flag.",
    note = "more: balise explain CMP0069"
)]
#[doc(hidden)]
pub trait CommandValue: InputValue {
    /// What stands for it in the help: `integer`.
    fn value_name() -> String {
        Self::kind().to_string()
    }
}

macro_rules! command_value {
    ($($t:ty),*) => {$(impl CommandValue for $t {})*};
}

command_value!(
    String, i8, i16, i32, i64, isize, u8, u16, u32, u64, usize, f64, Date, DateTime, Time
);

#[diagnostic::do_not_recommend]
impl<T: Enum + InputValue> CommandValue for T {
    fn value_name() -> String {
        T::VALUES.join("|")
    }
}

/// What the arguments of a command ask.
pub enum Parsed {
    Run(Args),
    /// `--help`: [`usage`] is to be shown, and nothing run.
    Help,
}

/// Reads `given` as the arguments of `command`, which takes `args`: `CFG0019` for what it
/// does not take, or misses. After `--`, every word is a value.
#[allow(clippy::result_large_err)] // once per run: the size costs nothing
pub fn parse(command: &str, args: &[Arg], given: &[String]) -> Result<Parsed, Event> {
    let mut options = given.iter().take_while(|arg| *arg != "--");
    if options.any(|arg| arg == "--help") {
        return Ok(Parsed::Help);
    }
    let refuse = |problem: &str| Err(refused(command, problem));
    let mut values: Vec<(String, String)> = Vec::new();
    let mut positionals = args.iter().filter(|a| a.kind == ArgKind::Positional);
    let mut given = given.iter();
    let mut ended = false;
    while let Some(word) = given.next() {
        if !ended && word == "--" {
            ended = true;
            continue;
        }
        let Some(option) = word.strip_prefix("--").filter(|_| !ended) else {
            // A negative number is a value, not an option.
            let dashed = !ended && word.starts_with('-') && word.parse::<f64>().is_err();
            let next = match dashed {
                true => None,
                false => positionals.next(),
            };
            let Some(positional) = next else {
                return refuse("there is an argument too many, or one it does not take");
            };
            values.push((positional.name.clone(), word.clone()));
            continue;
        };
        let (name, attached) = match option.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (option, None),
        };
        let declared = args
            .iter()
            .find(|a| a.kind != ArgKind::Positional && a.name == name);
        let Some(declared) = declared else {
            let takes_password = args.iter().any(|a| a.name == "password-stdin");
            return match name {
                "password" if takes_password => refuse(
                    "there is no option `--password`: a password is never an argument, it is typed, or read from stdin with `--password-stdin`",
                ),
                name => refuse(&format!("unknown option `--{name}`")),
            };
        };
        if !declared.repeated && values.iter().any(|(known, _)| known == name) {
            return refuse(&format!("`--{name}` is given twice"));
        }
        let value = match (declared.kind, attached) {
            (ArgKind::Flag, None) => String::new(),
            (ArgKind::Flag, Some(_)) => return refuse(&format!("`--{name}` takes no value")),
            (_, Some(value)) => value.to_string(),
            (_, None) => match given.next().filter(|next| !next.starts_with("--")) {
                Some(value) => value.clone(),
                None => return refuse(&format!("`--{name}` needs a value")),
            },
        };
        values.push((name.to_string(), value));
    }
    if let Some(missing) = positionals.find(|a| a.required) {
        return refuse(&format!("`<{}>` is missing", missing.value_name));
    }
    Ok(Parsed::Run(Args { values }))
}

/// `CFG0019`: what `command` cannot do with its arguments, `problem`, which holds no value.
pub fn refused(command: &str, problem: &str) -> Event {
    Event::coded(
        Level::Error,
        CFG0019,
        &[("command", command), ("problem", problem)],
    )
}

/// How `command` is written: `./app import-prices <file> [--dry-run]`.
pub fn synopsis(command: &str, args: &[Arg]) -> String {
    let mut out = format!("./app {command}");
    for arg in args {
        out.push(' ');
        out.push_str(&arg.shown());
    }
    out
}

/// The help of `command`: how it is written, what it does, and each argument.
pub fn usage(command: &str, about: &str, args: &[Arg]) -> String {
    let shown: Vec<String> = args.iter().map(Arg::shown).collect();
    let mut out = synopsis(command, args);
    out.push_str(&format!("\n\n{about}"));
    if !args.is_empty() {
        out.push('\n');
    }
    let width = shown.iter().map(|s| s.chars().count()).max().unwrap_or(0);
    for (arg, shown) in args.iter().zip(&shown) {
        out.push_str(&format!("\n  {shown:<width$}  {}", arg.help));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declared() -> Vec<Arg> {
        vec![
            Arg::positional("email", "who"),
            Arg::option("display-name", "value", "the name"),
            Arg::flag("password-stdin", "from stdin"),
        ]
    }

    #[allow(clippy::result_large_err)]
    fn read(given: &[&str]) -> Result<Parsed, Event> {
        let given: Vec<String> = given.iter().map(|a| a.to_string()).collect();
        parse("user create", &declared(), &given)
    }

    #[test]
    fn values_are_read_by_name() {
        for given in [
            &[
                "ann@example.com",
                "--display-name",
                "Ann B",
                "--password-stdin",
            ][..],
            &[
                "--password-stdin",
                "--display-name=Ann B",
                "ann@example.com",
            ],
        ] {
            let Ok(Parsed::Run(args)) = read(given) else {
                panic!("{given:?}");
            };
            assert_eq!(args.value("email"), Some("ann@example.com"));
            assert_eq!(args.value("display-name"), Some("Ann B"));
            assert!(args.flag("password-stdin"));
        }
        let Ok(Parsed::Run(args)) = read(&[]) else {
            panic!("nothing given");
        };
        assert!(args.value("email").is_none() && !args.flag("password-stdin"));
        assert!(matches!(read(&["x", "--help"]), Ok(Parsed::Help)));
    }

    #[test]
    fn a_refusal_never_repeats_a_value() {
        for given in [
            &["ann", "s3cret"][..],
            &["ann", "-s3cret"],
            &["--password=s3cret"],
            &["--password", "s3cret"],
            &["--password-stdin=s3cret"],
            &["--nope=s3cret"],
            &["--display-name", "a", "--display-name", "s3cret"],
            &["--display-name"],
        ] {
            let Err(event) = read(given) else {
                panic!("{given:?} accepted");
            };
            assert_eq!(event.code, Some(CFG0019), "{given:?}");
            let text = event.render_text(false);
            assert!(!text.contains("s3cret"), "{given:?}: {text}");
            assert!(text.contains("./app user create --help"), "{text}");
        }
    }

    fn of_an_app() -> Vec<Arg> {
        vec![
            Arg::required("file", "what"),
            Arg::option("limit", "integer", "how many"),
            Arg::option("tag", "text", "of which").repeated(),
            Arg::flag("dry-run", "write nothing"),
        ]
    }

    #[allow(clippy::result_large_err)]
    fn read_app(given: &[&str]) -> Result<Parsed, Event> {
        let given: Vec<String> = given.iter().map(|a| a.to_string()).collect();
        parse("import", &of_an_app(), &given)
    }

    #[test]
    fn required_repeated_and_ended_arguments_are_read() {
        let Ok(Parsed::Run(args)) = read_app(&["--tag", "a", "--limit", "-5", "-3", "--tag=b"])
        else {
            panic!("refused");
        };
        assert_eq!(args.take::<i32>("file"), Ok(-3));
        assert_eq!(args.take_optional::<i32>("limit"), Ok(Some(-5)));
        assert_eq!(
            args.take_all::<String>("tag"),
            Ok(vec!["a".to_string(), "b".to_string()])
        );
        for given in [&["--", "--help"][..], &["--", "-x"], &["--", "--dry-run"]] {
            let Ok(Parsed::Run(args)) = read_app(given) else {
                panic!("{given:?}");
            };
            assert_eq!(args.value("file"), Some(given[1]));
            assert!(!args.flag("dry-run"));
        }
        let Err(event) = read_app(&["--dry-run"]) else {
            panic!("accepted");
        };
        assert_eq!(event.message, "`import`: `<file>` is missing");
        let Err(event) = read_app(&["a", "--password=s3cret"]) else {
            panic!("accepted");
        };
        assert_eq!(event.message, "`import`: unknown option `--password`");
    }

    #[test]
    fn a_value_that_cannot_be_read_is_not_repeated() {
        let Ok(Parsed::Run(args)) = read_app(&["a", "--limit", "s3cret"]) else {
            panic!("refused");
        };
        let problem = args.take_optional::<u32>("limit").unwrap_err();
        assert_eq!(problem, "`--limit` must be a whole number, 0 or more");
    }

    #[test]
    fn the_help_lists_every_argument() {
        assert_eq!(
            usage("import", "Imports.", &of_an_app()),
            "./app import <file> [--limit <integer>] [--tag <text>]… [--dry-run]\n\n\
             Imports.\n\n\
             \x20 <file>               what\n\
             \x20 [--limit <integer>]  how many\n\
             \x20 [--tag <text>]…      of which\n\
             \x20 [--dry-run]          write nothing"
        );
        let help = usage("user create", "Creates an account.", &declared());
        assert_eq!(
            help,
            "./app user create [email] [--display-name <value>] [--password-stdin]\n\n\
             Creates an account.\n\n\
             \x20 [email]                   who\n\
             \x20 [--display-name <value>]  the name\n\
             \x20 [--password-stdin]        from stdin"
        );
    }
}
