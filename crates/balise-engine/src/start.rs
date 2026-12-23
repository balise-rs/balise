//! What the application's binary does when it starts: serve, or run `config check`.

use std::io::IsTerminal;

use balise_core::command::{self, Arg, Args, Parsed};
use balise_core::config::load::{self, Files, Mode};
use balise_core::config::{Config, Environment, Kind, Requirement, settings};
use balise_core::console::Console;
use balise_core::error_codes::CFG0019;
use balise_core::event::{Event, Level};
use balise_core::json::Value;
use balise_core::limits::RouteLimits;
use balise_core::log::{self, Format, Logger, Sink};
use balise_core::registry::{self, BinaryCommand};
use balise_core::state;
use balise_core::terminal::Tty;

use crate::commands::{self, Invocation};

/// Starts the application. `build` is the environment the binary was built for.
///
/// Without arguments, it loads the configuration and serves. `--help` lists its commands:
/// those the app declares with `#[balise::command]`, and Balise's. `config check
/// [--env NAME]` checks the configuration with the strictest rules and exits. `report` writes
/// what an agent needs of production. The optional modules add their commands, in every
/// build: `migrate`, `user create` and `user password`. A dev build also answers
/// `routes`, `why <METHOD> <path>`, `describe`, `seed <name>` and the commands of its
/// optional modules (`schema`), for the CLI.
pub fn start(files: Files, build: Environment) -> ! {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let variables: Vec<(String, String)> = std::env::vars().collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let status = match words.as_slice() {
        [] => serve(files, build, &variables),
        ["--help"] => help(),
        _ => match own(&words) {
            Some(Own::Check(rest)) => check(files, build, &variables, rest),
            Some(Own::Report) => report(files, build, &variables),
            Some(Own::Help(name, about)) => {
                println!("{}", command::usage(name, about, &[]));
                0
            }
            Some(Own::Module) => module_binary_command(files, build, &variables, &args),
            #[cfg(feature = "dev")]
            Some(Own::Routes) => crate::introspect::routes(files, build, &variables),
            #[cfg(feature = "dev")]
            Some(Own::Describe) => crate::introspect::description(files, build, &variables),
            #[cfg(feature = "dev")]
            Some(Own::Why(method, path)) => {
                crate::introspect::why(files, build, &variables, method, path)
            }
            #[cfg(feature = "dev")]
            Some(Own::Seed(name)) => crate::seeds::command(files, build, &variables, name),
            #[cfg(feature = "dev")]
            Some(Own::Schema(name)) => {
                crate::introspect::module_command(files, build, &variables, name, &args[1..])
            }
            None => app_command(files, build, &variables, &args),
        },
    };
    std::process::exit(status)
}

/// A command of Balise or of one of its modules.
enum Own<'a> {
    Check(&'a [&'a str]),
    Report,
    /// `--help` of a command that takes nothing.
    Help(&'static str, &'static str),
    Module,
    #[cfg(feature = "dev")]
    Routes,
    #[cfg(feature = "dev")]
    Describe,
    #[cfg(feature = "dev")]
    Why(&'a str, &'a str),
    #[cfg(feature = "dev")]
    Seed(&'a str),
    #[cfg(feature = "dev")]
    Schema(&'a str),
}

const CHECK: &str = "Checks the configuration with the strictest rules, then exits.";
const REPORT: &str = "Writes what an agent needs of production, as JSON.";

/// The command of Balise `words` asks for. Only a name of [`command::RESERVED`] can be one, so
/// that the app's commands never meet them.
fn own<'a>(words: &'a [&'a str]) -> Option<Own<'a>> {
    let first = *words.first()?;
    if !command::RESERVED.contains(&first) {
        return None;
    }
    let module = registry::binary_commands()
        .iter()
        .any(|c| group(c) == first);
    Some(match words {
        ["config", "--help"] => Own::Check(&words[1..]),
        ["config", "check", rest @ ..] => Own::Check(rest),
        ["report"] => Own::Report,
        ["report", "--help"] => Own::Help("report", REPORT),
        _ if module => Own::Module,
        #[cfg(feature = "dev")]
        ["routes"] => Own::Routes,
        #[cfg(feature = "dev")]
        ["describe"] => Own::Describe,
        #[cfg(feature = "dev")]
        ["why", method, path] => Own::Why(method, path),
        #[cfg(feature = "dev")]
        ["seed", name] => Own::Seed(name),
        #[cfg(feature = "dev")]
        [name, ..] if registry::app_commands().iter().any(|c| c.name == *name) => Own::Schema(name),
        _ => return None,
    })
}

/// Whether the binary of this build answers `words` itself: for the test that keeps
/// [`command::RESERVED`] equal to the names it takes.
#[doc(hidden)]
pub fn balise_command(words: &[&str]) -> bool {
    own(words).is_some()
}

/// `--help`: the commands of the app and of Balise, without loading anything.
fn help() -> i32 {
    #[allow(clippy::result_large_err)]
    if let Err(event) = registry::check_commands() {
        complain(&event);
        return 1;
    }
    let app: Vec<(&str, &str)> = registry::commands()
        .into_iter()
        .map(|c| (c.name, c.about.lines().next().unwrap_or_default()))
        .collect();
    let mut balise = vec![("config check", CHECK), ("report", REPORT)];
    balise.extend(
        registry::binary_commands()
            .iter()
            .map(|c| (c.name, c.about)),
    );
    balise.sort_unstable();
    let width = app
        .iter()
        .chain(&balise)
        .map(|(name, _)| name.len())
        .max()
        .unwrap_or(0);
    let list = |title: &str, commands: &[(&str, &str)]| {
        if commands.is_empty() {
            return;
        }
        println!("\n{title}:");
        for (name, about) in commands {
            println!("  {name:<width$}  {about}");
        }
    };
    println!("./app                   serves the app");
    println!("./app <command> --help  what a command takes");
    list("Commands of the app", &app);
    list("Commands of Balise", &balise);
    0
}

/// A command the app declares, or `CFG0008` for a word that is none. Returns the exit code:
/// `2` for arguments refused (`CFG0019`) or an unknown command, `1` for any failure.
#[allow(clippy::result_large_err)] // once per run: the size costs nothing
fn app_command(
    files: Files,
    build: Environment,
    variables: &[(String, String)],
    words: &[String],
) -> i32 {
    let (command, work) = match commands::read_command(words) {
        Ok(Invocation::Run(command, work)) => (command, work),
        Ok(Invocation::Help(usage)) => {
            println!("{usage}");
            return 0;
        }
        Ok(Invocation::Refused { event, usage }) => {
            complain(&event);
            if let Some(usage) = usage {
                eprintln!("{usage}");
            }
            return 2;
        }
        Err(event) => {
            complain(&event);
            return 1;
        }
    };
    let stop = |events: &[Event]| -> i32 {
        for event in events {
            complain(event);
        }
        1
    };
    let environment = match load::environment(build, variables) {
        Ok(environment) => environment,
        Err(event) => return stop(&[*event]),
    };
    let config = match load::load(&files, environment, build, variables, Mode::Start) {
        Ok(loaded) => loaded.config,
        Err(errors) => return stop(&errors),
    };
    // The stdout of a command holds its result only.
    log::install(Logger {
        sink: Sink::Stderr,
        color: false,
        ..Logger::stdout(config.log_format, config.log_level)
    });
    balise_core::file::set_storage(&config.storage_dir);
    balise_core::panic::install(files.crate_name, files.root);
    registry::configure(&config);
    if let Err(event) = crate::checks(&config) {
        return stop(&[event]);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let runtime = match runtime {
        Ok(runtime) => runtime,
        Err(error) => {
            let event = Event::new(Level::Error, "The runtime cannot start").with_cause(error);
            return stop(&[event]);
        }
    };
    let ran = runtime.block_on(async {
        commands::exit_on_signals()?;
        for task in registry::command_tasks() {
            task(&config, &files).await?;
        }
        state::create(&state::STATES, registry::routes(), &config).await?;
        let terminal = Tty;
        let console = Console::new(std::io::stdout(), terminal);
        let ran = commands::run_command(command, work, console).await;
        // What it spawned, and what was detached from it, before the process ends.
        crate::tasks::tasks_done().await;
        balise_core::after::detached_done().await;
        ran.map_err(|error| error.event())
    });
    match ran {
        Ok(()) => 0,
        Err(event) => stop(&[event]),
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
            println!("{}", lines.join("\n"));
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
            println!("{}", command::usage(command.name, command.about, &args));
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
