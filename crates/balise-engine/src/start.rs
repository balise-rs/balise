//! What the application's binary does when it starts: serve, or run `config check`.

use std::io::IsTerminal;

use balise_core::command::{self, Arg, Args, Parsed};
use balise_core::config::load::{self, Files, Mode};
use balise_core::config::{Config, Environment, Kind, Requirement, settings};
use balise_core::error_codes::{CFG0008, CFG0019};
use balise_core::event::{Event, Level};
use balise_core::json::Value;
use balise_core::limits::RouteLimits;
use balise_core::log::{self, Format, Logger, Sink};
use balise_core::registry::{self, BinaryCommand};

/// Starts the application. `build` is the environment the binary was built for.
///
/// Without arguments, it loads the configuration and serves. `config check [--env NAME]`
/// checks the configuration with the strictest rules and exits. `report` writes what an
/// agent needs of production. The optional modules add their commands, in every build:
/// `migrate`, `user create` and `user password`. A dev build also answers
/// `routes`, `why <METHOD> <path>`, `describe`, `seed <name>` and the commands of its
/// optional modules (`schema`), for the CLI.
pub fn start(files: Files, build: Environment) -> ! {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let variables: Vec<(String, String)> = std::env::vars().collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => serve(files, build, &variables),
        ["config", "check", rest @ ..] => std::process::exit(check(files, build, &variables, rest)),
        ["report"] => std::process::exit(report(files, build, &variables)),
        [first, ..]
            if registry::binary_commands()
                .iter()
                .any(|c| group(c) == *first) =>
        {
            std::process::exit(module_binary_command(files, build, &variables, &args))
        }
        #[cfg(feature = "dev")]
        ["routes"] => std::process::exit(crate::introspect::routes(files, build, &variables)),
        #[cfg(feature = "dev")]
        ["describe"] => {
            std::process::exit(crate::introspect::description(files, build, &variables))
        }
        #[cfg(feature = "dev")]
        ["why", method, path] => std::process::exit(crate::introspect::why(
            files, build, &variables, method, path,
        )),
        #[cfg(feature = "dev")]
        ["seed", name] => std::process::exit(crate::seeds::command(files, build, &variables, name)),
        #[cfg(feature = "dev")]
        [name, ..] if registry::app_commands().iter().any(|c| c.name == *name) => {
            std::process::exit(crate::introspect::module_command(
                files,
                build,
                &variables,
                name,
                &args[1..],
            ))
        }
        words => {
            // The first word only: what follows may be a password typed in the wrong place.
            let name = words[0].split('=').next().unwrap_or_default();
            let event = Event::coded(Level::Error, CFG0008, &[("command", name)]);
            complain(&event);
            std::process::exit(2)
        }
    }
}

fn serve(files: Files, build: Environment, variables: &[(String, String)]) -> ! {
    // In dev, every event from here on also goes to the journal of `balise logs`.
    #[cfg(feature = "dev")]
    balise_core::journal::open(std::path::Path::new(files.root));
    let environment = match load::environment(build, variables) {
        Ok(environment) => environment,
        Err(event) => fail(&[*event], build),
    };
    let loaded = match load::load(&files, environment, build, variables, Mode::Start) {
        Ok(loaded) => loaded,
        Err(errors) => fail(&errors, environment),
    };
    let config = loaded.config;
    let limits = match RouteLimits::resolve(registry::routes(), &config, files.budgets) {
        Ok(limits) => limits,
        Err(errors) => fail(&errors, environment),
    };
    log::install(Logger::stdout(config.log_format, config.log_level));
    // Crash reports go to the storage, which survives a restart.
    balise_core::file::set_storage(&config.storage_dir);
    balise_core::panic::install(files.crate_name, files.root);
    for warning in loaded.warnings {
        warning.emit();
    }
    crate::run(config, limits, files)
}

/// The first word of a command: `migrate`, `user`.
fn group(command: &BinaryCommand) -> &'static str {
    command.name.split(' ').next().unwrap_or(command.name)
}

/// The command of an optional module `words` names, `migrate` or `user create`, and its
/// arguments read. Returns the exit code.
fn module_binary_command(
    files: Files,
    build: Environment,
    variables: &[(String, String)],
    words: &[String],
) -> i32 {
    let commands = || registry::binary_commands().iter();
    let found = commands().find_map(|command| {
        let mut rest = words;
        for part in command.name.split(' ') {
            rest = rest.split_first().filter(|(word, _)| *word == part)?.1;
        }
        Some((command, rest))
    });
    let Some((command, given)) = found else {
        // The first word of a group, alone or with a word that is not one of its commands.
        let first = words[0].as_str();
        let mut group: Vec<&BinaryCommand> = commands().filter(|c| group(c) == first).collect();
        group.sort_by_key(|c| c.name);
        if words.get(1).is_some_and(|word| word == "--help") {
            let lines: Vec<String> = group
                .iter()
                .map(|c| format!("  ./app {}  {}", c.name, c.about))
                .collect();
            eprintln!("{}", lines.join("\n"));
            return 0;
        }
        let names: Vec<String> = group
            .iter()
            .map(|c| format!("`{}`", c.name.trim_start_matches(first).trim_start()))
            .collect();
        let problem = format!("it is followed by {}", names.join(" or "));
        complain(&command::refused(first, &problem));
        return 2;
    };
    let args = (command.args)();
    match command::parse(command.name, &args, given) {
        Ok(Parsed::Run(args)) => binary_command(files, build, variables, command, args),
        Ok(Parsed::Help) => {
            let usage = command::usage(command.name, command.about, &args);
            // The stdout of a command for people holds its result only.
            match command.for_people {
                true => eprintln!("{usage}"),
                false => println!("{usage}"),
            }
            0
        }
        Err(event) => {
            complain(&event);
            2
        }
    }
}

/// Runs a command of an optional module: the configuration loaded as to serve, the events
/// logged as the app logs them. Returns the exit code: `2` for arguments it refuses
/// (`CFG0019`), `1` for any other error.
#[allow(clippy::result_large_err)] // once per run: the size costs nothing
fn binary_command(
    files: Files,
    build: Environment,
    variables: &[(String, String)],
    command: &BinaryCommand,
    args: Args,
) -> i32 {
    let stop = |events: &[Event], environment| -> ! {
        if !command.for_people {
            fail(events, environment);
        }
        // For a person, the errors are written as text, not as the app's logs.
        for event in events {
            complain(event);
        }
        std::process::exit(1)
    };
    let environment = match load::environment(build, variables) {
        Ok(environment) => environment,
        Err(event) => stop(&[*event], build),
    };
    let config = match load::load(&files, environment, build, variables, Mode::Start) {
        Ok(loaded) => loaded.config,
        Err(errors) => stop(&errors, environment),
    };
    // The stdout of a command for people holds its result only.
    let logger = Logger::stdout(config.log_format, config.log_level);
    log::install(match command.for_people {
        true => Logger {
            sink: Sink::Stderr,
            color: false,
            ..logger
        },
        false => logger,
    });
    registry::configure(&config);
    let ran = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| Event::new(Level::Error, "The runtime cannot start").with_cause(error))
        .and_then(|runtime| {
            runtime.block_on(async {
                for check in registry::startup_checks() {
                    check()?;
                }
                (command.run)(&config, &files, args).await
            })
        });
    match ran {
        Ok(()) => 0,
        Err(event) => {
            let status = match event.code == Some(CFG0019) {
                true => 2,
                false => 1,
            };
            match command.for_people || status == 2 {
                true => complain(&event),
                false => event.emit(),
            }
            status
        }
    }
}

/// Reports what stops the startup, in the format of the environment, and exits.
fn fail(events: &[Event], environment: Environment) -> ! {
    let format = Config::defaults(environment).log_format;
    log::install(Logger::stdout(format, Level::Info));
    for event in events {
        event.clone().emit();
    }
    std::process::exit(1)
}

/// `config check [--env NAME]`: every problem is an error, whatever the environment. Returns
/// the exit code.
fn check(files: Files, build: Environment, variables: &[(String, String)], args: &[&str]) -> i32 {
    let declared = [Arg::option(
        "env",
        "dev|test|prod",
        "the environment checked, instead of the binary's",
    )];
    let given: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let environment = match command::parse("config check", &declared, &given) {
        Ok(Parsed::Run(args)) => match args.value("env") {
            Some(name) => load::environment(build, &[("BALISE_ENV".into(), name.to_string())]),
            None => load::environment(build, variables),
        },
        Ok(Parsed::Help) => {
            let about = "Checks the configuration with the strictest rules, then exits.";
            println!("{}", command::usage("config check", about, &declared));
            return 0;
        }
        Err(event) => {
            complain(&event);
            return 2;
        }
    };
    let environment = match environment {
        Ok(environment) => environment,
        Err(event) => {
            println!("{}", event.render_text(color()));
            return 1;
        }
    };
    let loaded = load::load(&files, environment, build, variables, Mode::Check);
    // Budgets are checked against the configuration loaded, or the defaults when it is not.
    let config = match &loaded {
        Ok(loaded) => loaded.config.clone(),
        Err(_) => Config::defaults(environment),
    };
    let budgets = RouteLimits::resolve(registry::routes(), &config, files.budgets).err();
    let valid = loaded.is_ok();
    // What the modules need, as the startup: a secret is given by the deploy, which is not
    // seen from here, so it is listed; the rest is an error.
    let needs: Vec<Requirement> = match valid {
        true => registry::config_checks()
            .iter()
            .flat_map(|check| check(&config))
            .collect(),
        false => Vec::new(),
    };
    let secrets: Vec<&str> = needs
        .iter()
        .filter(|need| need.secret)
        .map(|need| need.name)
        .collect();
    let mut errors: Vec<Event> = loaded
        .err()
        .into_iter()
        .flatten()
        .chain(budgets.into_iter().flatten())
        .chain(balise_core::settings::check().err())
        .collect();
    let mut shown: Vec<Event> = Vec::new();
    for need in needs.into_iter().filter(|need| !need.secret) {
        // One event may stand for several settings: show it once.
        if !shown.iter().any(|e| e.message == need.event.message) {
            shown.push(need.event.clone());
            errors.push(need.event);
        }
    }
    match errors.is_empty() {
        true => {
            println!("✓ The configuration is valid for {}", environment.name());
            if valid {
                println!("{}", values(&config, environment, variables));
            }
            if !secrets.is_empty() {
                println!(
                    "Secrets not set here, to give the app when it runs: {}",
                    secrets.join(", ")
                );
            }
            0
        }
        false => {
            for event in &errors {
                println!("{}", event.render_text(color()));
            }
            let noun = if errors.len() == 1 { "error" } else { "errors" };
            println!(
                "✗ {} {noun} in the configuration for {}",
                errors.len(),
                environment.name()
            );
            1
        }
    }
}

/// Each setting's value in `config`, and where it comes from: a variable, `balise.toml`, or
/// the default. A secret's value is never shown.
fn values(config: &Config, environment: Environment, variables: &[(String, String)]) -> String {
    let rows: Vec<(String, String)> = origins(config, environment, variables)
        .into_iter()
        .map(|(key, value, origin)| {
            // A setting of the app says where its struct is.
            let origin = match balise_core::settings::declared_at(key) {
                Some(at) => format!("{origin}; declared at {at}"),
                None => origin,
            };
            let shown = match value {
                None => "(not set)".to_string(),
                Some(value) if value == "***" || value.parse::<i64>().is_ok() => value,
                Some(value) => format!("\"{value}\""),
            };
            (format!("{key} = {shown}"), origin)
        })
        .collect();
    let width = rows
        .iter()
        .map(|(row, _)| row.chars().count())
        .max()
        .unwrap_or(0);
    rows.iter()
        .map(|(row, origin)| format!("  {row:<width$}  {origin}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Each setting, its value (`***` for a secret) and where it comes from: `balise.toml`, a
/// variable, or the default.
fn origins(
    config: &Config,
    environment: Environment,
    variables: &[(String, String)],
) -> Vec<(&'static str, Option<String>, String)> {
    let defaults = Config::defaults(environment);
    settings()
        .iter()
        .map(|setting| {
            let value = (setting.value)(config);
            let mut names = vec![load::variable_name(setting.key)];
            names.extend(setting.also.iter().map(|name| name.to_string()));
            let variable = names
                .into_iter()
                .find(|name| variables.iter().any(|(set, _)| set == name));
            let origin = match variable {
                Some(name) => format!("variable {name}"),
                None if value != (setting.value)(&defaults) => "balise.toml".to_string(),
                None => "default".to_string(),
            };
            let value = match matches!(setting.kind, Kind::Secret) {
                true => value.map(|_| "***".to_string()),
                false => value,
            };
            (setting.key, value, origin)
        })
        .collect()
}

/// `report`: what an agent needs of production, as one JSON object on stdout, the events of
/// the command on stderr. The modules add their parts: the ORM's findings, of every instance,
/// and its database. Returns the exit code: `1` when a part could not be read, the others
/// still given.
#[allow(clippy::result_large_err)] // once per run: the size costs nothing
fn report(files: Files, build: Environment, variables: &[(String, String)]) -> i32 {
    let stderr = |format| Logger {
        sink: Sink::Stderr,
        color: false,
        ..Logger::stdout(format, Level::Info)
    };
    let environment = match load::environment(build, variables) {
        Ok(environment) => environment,
        Err(event) => {
            log::install(stderr(Config::defaults(build).log_format));
            event.emit();
            return 1;
        }
    };
    let config = match load::load(&files, environment, build, variables, Mode::Start) {
        Ok(loaded) => loaded.config,
        Err(errors) => {
            log::install(stderr(Config::defaults(environment).log_format));
            for event in errors {
                event.emit();
            }
            return 1;
        }
    };
    log::install(stderr(config.log_format));
    let text = |text: &str| Value::Text(text.to_string());
    let settings = origins(&config, environment, variables)
        .into_iter()
        .map(|(key, value, origin)| {
            Value::Object(vec![
                ("key".to_string(), text(key)),
                ("value".to_string(), value.map_or(Value::Null, |v| text(&v))),
                ("origin".to_string(), text(&origin)),
            ])
        })
        .collect();
    let mut fields = vec![
        (
            "generated_at".to_string(),
            text(&balise_core::time::DateTime::now().to_string()),
        ),
        ("environment".to_string(), text(environment.name())),
        (
            "app".to_string(),
            Value::Object(vec![
                ("name".to_string(), text(files.crate_name)),
                ("version".to_string(), text(files.version)),
                ("commit".to_string(), files.commit.map_or(Value::Null, text)),
            ]),
        ),
        (
            "balise".to_string(),
            Value::Object(vec![(
                "version".to_string(),
                text(env!("CARGO_PKG_VERSION")),
            )]),
        ),
        ("config".to_string(), Value::Array(settings)),
    ];
    let mut failed = false;
    let parts = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| Event::new(Level::Error, "The runtime cannot start").with_cause(error))
        .map(|runtime| {
            runtime.block_on(async {
                let mut parts = Vec::new();
                for section in registry::report_sections() {
                    parts.push(section(&config, &files).await);
                }
                parts
            })
        });
    match parts {
        Ok(parts) => {
            for part in parts {
                match part {
                    Ok(part) => fields.extend(part),
                    Err(event) => {
                        failed = true;
                        fields.push(("error".to_string(), text(&event.message)));
                        event.emit();
                    }
                }
            }
        }
        Err(event) => {
            failed = true;
            event.emit();
        }
    }
    if !fields.iter().any(|(name, _)| name == "findings") && !failed {
        fields.push((
            "findings".to_string(),
            Value::Object(vec![(
                "note".to_string(),
                text("Findings are kept in the database, with the `orm` module; without it, its errors are in the logs only"),
            )]),
        ));
    }
    let mut out = String::new();
    balise_core::json::write_value(&mut out, &Value::Object(fields));
    println!("{out}");
    i32::from(failed)
}

/// Writes on stderr what a command refuses: its stdout is for its result.
fn complain(event: &Event) {
    let color = color() && std::io::stderr().is_terminal();
    eprintln!("{}", event.render_text(color));
}

/// Colors for a person at a terminal, never with `NO_COLOR`.
fn color() -> bool {
    Logger::stdout(Format::Text, Level::Info).color
}
