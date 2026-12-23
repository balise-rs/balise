//! The arguments of a command of the app's binary: what it declares, what was given, and its
//! help.
//!
//! An error names the command or the option only, never a value: what was typed where it does
//! not belong may be a password.

use crate::error_codes::CFG0019;
use crate::event::{Event, Level};

/// One argument a command takes.
pub struct Arg {
    /// `identifier`, or `display-name` for `--display-name`.
    pub name: String,
    pub kind: ArgKind,
    /// What stands for its value in the help: `email`.
    pub value_name: String,
    pub help: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgKind {
    /// A value by itself, optional, in the order declared.
    Positional,
    /// `--name value` or `--name=value`.
    Option,
    /// `--name`, without a value.
    Flag,
}

impl Arg {
    pub fn positional(value_name: impl Into<String>, help: impl Into<String>) -> Arg {
        let value_name = value_name.into();
        Arg {
            name: value_name.clone(),
            kind: ArgKind::Positional,
            value_name,
            help: help.into(),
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
        }
    }

    pub fn flag(name: impl Into<String>, help: impl Into<String>) -> Arg {
        Arg {
            name: name.into(),
            kind: ArgKind::Flag,
            value_name: String::new(),
            help: help.into(),
        }
    }

    /// As the help writes it: `[email]`, `[--name <value>]`, `[--flag]`.
    fn shown(&self) -> String {
        match self.kind {
            ArgKind::Positional => format!("[{}]", self.value_name),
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

    pub fn flag(&self, name: &str) -> bool {
        self.value(name).is_some()
    }
}

/// What the arguments of a command ask.
pub enum Parsed {
    Run(Args),
    /// `--help`: [`usage`] is to be shown, and nothing run.
    Help,
}

/// Reads `given` as the arguments of `command`, which takes `args`: `CFG0019` for what it
/// does not take.
#[allow(clippy::result_large_err)] // once per run: the size costs nothing
pub fn parse(command: &str, args: &[Arg], given: &[String]) -> Result<Parsed, Event> {
    if given.iter().any(|arg| arg == "--help") {
        return Ok(Parsed::Help);
    }
    let refuse = |problem: &str| Err(refused(command, problem));
    let mut values: Vec<(String, String)> = Vec::new();
    let mut positionals = args.iter().filter(|a| a.kind == ArgKind::Positional);
    let mut given = given.iter();
    while let Some(word) = given.next() {
        let Some(option) = word.strip_prefix("--") else {
            let next = match word.starts_with('-') {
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
            return match name {
                "password" => refuse(
                    "there is no option `--password`: a password is never an argument, it is typed, or read from stdin with `--password-stdin`",
                ),
                name => refuse(&format!("unknown option `--{name}`")),
            };
        };
        if values.iter().any(|(known, _)| known == name) {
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

/// The help of `command`: how it is written, what it does, and each argument.
pub fn usage(command: &str, about: &str, args: &[Arg]) -> String {
    let shown: Vec<String> = args.iter().map(Arg::shown).collect();
    let mut out = format!("./app {command}");
    for arg in &shown {
        out.push(' ');
        out.push_str(arg);
    }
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

    #[test]
    fn the_help_lists_every_argument() {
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
