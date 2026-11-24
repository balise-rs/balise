//! What the application's binary does when it starts: serve, or run `config check`.

use balise_core::config::load::{self, Files, Mode};
use balise_core::config::{Config, Environment, Kind, settings};
use balise_core::error_codes::CFG0008;
use balise_core::event::{Event, Level};
use balise_core::limits::RouteLimits;
use balise_core::log::{self, Format, Logger};
use balise_core::registry;

/// Starts the application. `build` is the environment the binary was built for.
///
/// Without arguments, it loads the configuration and serves. `config check [--env NAME]`
/// checks the configuration with the strictest rules and exits. The optional modules add
/// their commands, in every build: `migrate`. A dev build also answers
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
        [name] if registry::binary_commands().iter().any(|c| c.name == *name) => {
            std::process::exit(binary_command(files, build, &variables, name))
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
        [name] if registry::app_commands().iter().any(|c| c.name == *name) => std::process::exit(
            crate::introspect::module_command(files, build, &variables, name),
        ),
        _ => {
            let event = Event::coded(Level::Error, CFG0008, &[("command", &args.join(" "))]);
            println!("{}", event.render_text(color()));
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

/// A command of an optional module, `migrate`: the configuration loaded as to serve, the
/// events logged as the app logs them. Returns the exit code.
#[allow(clippy::result_large_err)] // once per run: the size costs nothing
fn binary_command(
    files: Files,
    build: Environment,
    variables: &[(String, String)],
    name: &str,
) -> i32 {
    let Some(command) = registry::binary_commands().iter().find(|c| c.name == name) else {
        return 2;
    };
    let environment = match load::environment(build, variables) {
        Ok(environment) => environment,
        Err(event) => fail(&[*event], build),
    };
    let config = match load::load(&files, environment, build, variables, Mode::Start) {
        Ok(loaded) => loaded.config,
        Err(errors) => fail(&errors, environment),
    };
    log::install(Logger::stdout(config.log_format, config.log_level));
    let ran = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| Event::new(Level::Error, "The runtime cannot start").with_cause(error))
        .and_then(|runtime| {
            runtime.block_on(async {
                for check in registry::startup_checks() {
                    check()?;
                }
                (command.run)(&config, &files).await
            })
        });
    match ran {
        Ok(()) => 0,
        Err(event) => {
            event.emit();
            1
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
    let environment = match args {
        [] => load::environment(build, variables),
        ["--env", name] => load::environment(build, &[("BALISE_ENV".into(), name.to_string())]),
        _ => {
            let command = format!("config check {}", args.join(" "));
            let event = Event::coded(Level::Error, CFG0008, &[("command", &command)]);
            println!("{}", event.render_text(color()));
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
    let errors: Vec<Event> = loaded
        .err()
        .into_iter()
        .flatten()
        .chain(budgets.into_iter().flatten())
        .collect();
    match errors.is_empty() {
        true => {
            println!("✓ The configuration is valid for {}", environment.name());
            if valid {
                println!("{}", values(&config, environment, variables));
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
    let defaults = Config::defaults(environment);
    let rows: Vec<(String, String)> = settings()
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
            let shown = match (&value, matches!(setting.kind, Kind::Secret)) {
                (None, _) => "(not set)".to_string(),
                (Some(_), true) => "***".to_string(),
                (Some(value), false) if value.parse::<i64>().is_ok() => value.clone(),
                (Some(value), false) => format!("\"{value}\""),
            };
            (format!("{} = {shown}", setting.key), origin)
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

/// Colors for a person at a terminal, never with `NO_COLOR`.
fn color() -> bool {
    Logger::stdout(Format::Text, Level::Info).color
}
