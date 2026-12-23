//! Reading a command's arguments from what its declaration allows.
//!
//! Every mistake has a `CLI` code: an unknown option with the closest one, a missing value, a
//! value outside the allowed ones, two options of a group that excludes the others.

use balise_core::error_codes::{CLI0002, CLI0003, CLI0004, CLI0005};
use balise_core::text::closest;

use crate::Failure;

/// An option of a command: `--no-example`, or `--front <framework>`.
pub struct Opt {
    pub name: &'static str,
    /// What the value is called in help (`framework`), for an option that takes one.
    pub value: Option<&'static str>,
    /// The values accepted, when they are a fixed list.
    pub values: &'static [&'static str],
    pub help: &'static str,
    /// Only for a person or a hook at the command line: not a parameter of the MCP tool.
    pub cli_only: bool,
    /// Only a parameter of the MCP tool, an array of strings, each one the command line's own
    /// words (`fill Quantity=2`) for the repeated options it stands for: not an option.
    pub tool_list: bool,
    /// May be given several times, each value kept in order: an array in the MCP tool. An
    /// error never says its value, which may be a secret.
    pub repeated: bool,
    /// A short form of the name, `-H`: only where another tool made typing it a habit.
    pub short: Option<&'static str>,
}

impl Opt {
    pub const fn flag(name: &'static str, help: &'static str) -> Opt {
        Opt {
            name,
            value: None,
            values: &[],
            help,
            cli_only: false,
            tool_list: false,
            repeated: false,
            short: None,
        }
    }

    pub const fn value(
        name: &'static str,
        value: &'static str,
        values: &'static [&'static str],
        help: &'static str,
    ) -> Opt {
        Opt {
            name,
            value: Some(value),
            values,
            help,
            cli_only: false,
            tool_list: false,
            repeated: false,
            short: None,
        }
    }

    /// A parameter of the MCP tool that is a list of actions, each `<option> <value>` in the
    /// command line's words, in order; the command line has no option of its name.
    pub const fn tool_list(name: &'static str, help: &'static str) -> Opt {
        Opt {
            name,
            value: Some("action"),
            values: &[],
            help,
            cli_only: false,
            tool_list: true,
            repeated: false,
            short: None,
        }
    }

    /// The same option, left out of the MCP tool.
    pub const fn cli_only(self) -> Opt {
        Opt {
            cli_only: true,
            ..self
        }
    }

    /// The same option, which may be given several times.
    pub const fn repeated(self) -> Opt {
        Opt {
            repeated: true,
            ..self
        }
    }

    /// The same option, also written `short`.
    pub const fn short(self, short: &'static str) -> Opt {
        Opt {
            short: Some(short),
            ..self
        }
    }
}

/// A positional argument of a command that is an MCP tool: the tool's parameter of the same
/// name. Arguments are given in order; an optional one is left out with every one after it.
pub struct Arg {
    pub name: &'static str,
    pub help: &'static str,
    /// The values accepted, when they are a fixed list. A single value is a subcommand the
    /// tool always runs (`config check`): not a parameter.
    pub values: &'static [&'static str],
    pub required: bool,
    /// The last argument, several words: an array of strings in the MCP tool.
    pub list: bool,
}

impl Arg {
    pub const fn required(name: &'static str, help: &'static str) -> Arg {
        Arg {
            name,
            help,
            values: &[],
            required: true,
            list: false,
        }
    }

    /// An argument the tool may leave out, with every one after it.
    pub const fn optional(name: &'static str, help: &'static str) -> Arg {
        Arg {
            name,
            help,
            values: &[],
            required: false,
            list: false,
        }
    }

    /// An argument that takes one of `values`.
    pub const fn one_of(
        name: &'static str,
        values: &'static [&'static str],
        required: bool,
        help: &'static str,
    ) -> Arg {
        Arg {
            name,
            help,
            values,
            required,
            list: false,
        }
    }

    /// Several words the tool may leave out, the last argument: the MCP tool takes an array.
    pub const fn list(name: &'static str, help: &'static str) -> Arg {
        Arg {
            list: true,
            ..Arg::optional(name, help)
        }
    }

    /// The subcommand a tool always runs: `config` runs `config check`.
    pub const fn fixed(value: &'static [&'static str]) -> Arg {
        Arg {
            name: "",
            help: "",
            values: value,
            required: true,
            list: false,
        }
    }
}

/// Options shared by every command.
pub const GLOBAL: &[Opt] = &[
    Opt::flag("--json", "print the result as JSON, for programs"),
    Opt::flag("--no-input", "never ask a question, even in a terminal"),
    Opt::flag("--help", "describe the command"),
];

/// What a command was given.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    pub positionals: Vec<String>,
    pub flags: Vec<&'static str>,
    pub values: Vec<(&'static str, String)>,
}

impl Parsed {
    pub fn has(&self, name: &str) -> bool {
        self.flags.contains(&name)
    }

    pub fn value(&self, name: &str) -> Option<&str> {
        self.values
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    }

    /// Every value of a repeated option, in order.
    pub fn values_of<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.values
            .iter()
            .filter(move |(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    }

    /// Whether the option was given, with or without a value.
    pub fn given(&self, name: &str) -> bool {
        self.has(name) || self.value(name).is_some()
    }
}

/// The arguments `balise` reads itself: all of them, but for `balise run`, which passes on
/// to the app its command's name and everything after it.
pub fn own(args: &[String]) -> &[String] {
    match args.split_first() {
        Some((command, rest)) if command == "run" => {
            let name = rest.iter().position(|arg| !arg.starts_with('-'));
            &args[..name.map_or(args.len(), |at| at + 1)]
        }
        _ => args,
    }
}

/// Reads `args` for `command`, whose options are `options` and the global ones. `exclusive`
/// lists groups of options of which at most one may be given.
pub fn parse(
    command: &str,
    args: &[String],
    options: &'static [Opt],
    exclusive: &[&[&str]],
) -> Result<Parsed, Failure> {
    let mut parsed = Parsed::default();
    let all = || options.iter().filter(|opt| !opt.tool_list).chain(GLOBAL);
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        i += 1;
        // What follows `--` is passed on as it is: `balise test -- --nocapture`.
        if arg == "--" {
            parsed.positionals.extend(args[i - 1..].iter().cloned());
            break;
        }
        let short = all().find(|opt| opt.short == Some(arg.as_str()));
        if short.is_none() && !arg.starts_with("--") {
            parsed.positionals.push(arg.clone());
            // What follows the name of the app's command is the command's.
            if command == "run" {
                parsed.positionals.extend(args[i..].iter().cloned());
                break;
            }
            continue;
        }
        let (name, inline) = match arg.split_once('=') {
            _ if short.is_some() => (arg.as_str(), None),
            Some((name, value)) => (name, Some(value.to_string())),
            None => (arg.as_str(), None),
        };
        let Some(opt) = short.or_else(|| all().find(|opt| opt.name == name)) else {
            let names: Vec<&str> = all().map(|opt| opt.name).collect();
            let suggestion = closest(name, &names)
                .map(|name| format!("; did you mean `{name}`?"))
                .unwrap_or_default();
            return Err(Failure::usage(
                CLI0002,
                &[
                    ("option", name),
                    ("command", command),
                    ("suggestion", &suggestion),
                ],
                &[("command", command)],
            ));
        };
        match opt.value {
            None => parsed.flags.push(opt.name),
            Some(placeholder) => {
                let value = match inline {
                    Some(value) => value,
                    None if i < args.len() && !args[i].starts_with("--") => {
                        i += 1;
                        args[i - 1].clone()
                    }
                    None => {
                        let missing = format!("a value after `{name}`");
                        let example = format!("balise {command} {} <{placeholder}>", opt.name);
                        return Err(Failure::usage(
                            CLI0003,
                            &[("command", command), ("missing", &missing)],
                            &[("example", &example)],
                        ));
                    }
                };
                if !opt.values.is_empty() && !opt.values.contains(&value.as_str()) {
                    let expected = opt
                        .values
                        .iter()
                        .map(|v| format!("`{v}`"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Err(Failure::usage(
                        CLI0004,
                        &[
                            ("value", &value),
                            ("option", opt.name),
                            ("expected", &expected),
                        ],
                        &[],
                    ));
                }
                parsed.values.push((opt.name, value));
            }
        }
    }
    for group in exclusive {
        let given: Vec<&&str> = group.iter().filter(|name| parsed.given(name)).collect();
        if let [first, second, ..] = given.as_slice() {
            return Err(Failure::usage(
                CLI0005,
                &[("first", first), ("second", second)],
                &[],
            ));
        }
    }
    Ok(parsed)
}

/// `--front <framework>` as help shows it, followed by its short form.
pub fn usage(opt: &Opt) -> String {
    let long = match opt.value {
        Some(value) => format!("{} <{value}>", opt.name),
        None => opt.name.to_string(),
    };
    match opt.short {
        Some(short) => format!("{long}, {short}"),
        None => long,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPTIONS: &[Opt] = &[
        Opt::value("--front", "framework", &["react", "vue"], "the front end"),
        Opt::flag("--no-front", "no front end"),
        Opt::flag("--no-example", "no example"),
        Opt::value("--tag", "tag", &[], "a tag")
            .repeated()
            .short("-T"),
    ];

    fn run(args: &[&str]) -> Result<Parsed, String> {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        parse("new", &args, OPTIONS, &[&["--front", "--no-front"]])
            .map_err(|failure| failure.report())
    }

    #[test]
    fn options_and_positionals_are_read() {
        let parsed = run(&["shop", "--front", "react", "--no-example"]).unwrap();
        assert_eq!(parsed.positionals, ["shop"]);
        assert_eq!(parsed.value("--front"), Some("react"));
        assert!(parsed.has("--no-example"));
        assert_eq!(run(&["--front=vue"]).unwrap().value("--front"), Some("vue"));
    }

    #[test]
    fn a_repeated_option_keeps_its_values_in_order() {
        let parsed = run(&["--tag", "b", "-T", "a: x=1", "--tag=c", "-X"]).unwrap();
        let tags: Vec<&str> = parsed.values_of("--tag").collect();
        assert_eq!(tags, ["b", "a: x=1", "c"]);
        // Only a declared short form is an option.
        assert_eq!(parsed.positionals, ["-X"]);
        let missing = run(&["-T"]).unwrap_err();
        assert!(missing.contains("a value after `-T`"), "{missing}");
    }

    #[test]
    fn what_follows_the_name_of_an_app_command_is_passed_on() {
        let given: Vec<String> = ["run", "--json", "purge", "--json", "--help", "--", "x"]
            .map(String::from)
            .to_vec();
        assert_eq!(own(&given), &given[..2]);
        let parsed = parse("run", &given[1..], &[], &[]).unwrap();
        assert_eq!(parsed.flags, ["--json"]);
        assert_eq!(parsed.positionals, ["purge", "--json", "--help", "--", "x"]);
        assert_eq!(own(&given[3..]), &given[3..]);
    }

    #[test]
    fn mistakes_have_their_codes() {
        assert_eq!(
            run(&["--no-exemple"]).unwrap_err(),
            "CLI0002: `--no-exemple` is not an option of `balise new`; did you mean `--no-example`?\n  fix: Run `balise help new` to list its options.\n  more: balise explain CLI0002"
        );
        assert!(run(&["--front"]).unwrap_err().starts_with("CLI0003"));
        assert!(run(&["--front", "angular"]).unwrap_err().starts_with(
            "CLI0004: `angular` is not a valid value for `--front`; expected `react`, `vue`"
        ));
        assert!(
            run(&["--front", "react", "--no-front"])
                .unwrap_err()
                .starts_with("CLI0005: `--front` and `--no-front` cannot be used together")
        );
    }
}
