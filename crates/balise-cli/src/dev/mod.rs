//! The dev supervisor, the same on the machine (`--native`) and in the container
//! (`--inside`): it watches the files, rebuilds, restarts the app, and writes one stream of
//! logs. While a build runs, or fails, the last version that built keeps answering.

pub(crate) mod app;
mod build;
pub mod cdp;
pub(crate) mod dialogs;
pub mod docker;
pub mod front;
pub mod ready;
mod signal;
mod watch;

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use balise_core::error_codes::{DEV0001, DEV0002};
use balise_core::event::{Event, Level};

use crate::{Failure, client, migrations, project};
use app::App;
use build::Built;
use front::Front;
use watch::Watcher;

pub(crate) use front::wanted as has_front;
pub use signal::install as catch_signals;

/// How often the files are read.
const POLL: Duration = Duration::from_millis(25);

/// How often an app starting is asked whether it listens.
const LISTEN_POLL: Duration = Duration::from_millis(10);

/// A change is complete once the files stop changing for this long: an editor saving several
/// files is one change.
const SETTLE: Duration = Duration::from_millis(40);

/// An app that stops sooner than this after starting would stop again: `balise dev` waits
/// for a change instead of starting it again.
const STARTUP: Duration = Duration::from_secs(2);

/// How much longer than `shutdown.timeout` the app is given to stop before it is killed.
pub const GRACE_MARGIN: Duration = Duration::from_secs(2);

/// Runs the supervisor of the project at `root` until `stop` says so.
pub fn supervise(
    root: &Path,
    out: &mut dyn Write,
    color: bool,
    stop: &dyn Fn() -> bool,
) -> Result<(), Failure> {
    let name = project::package_name(root).unwrap_or_else(|| "app".to_string());
    let target = project::target_dir(root);
    let binary = target
        .join("debug")
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let runs = target.join("balise-dev");
    // The app gets the time its own shutdown takes, and a little more. The app inherits
    // this process's variables: the configuration is read with them.
    let variables: Vec<(String, String)> = std::env::vars().collect();
    let config = project::config(root, &variables);
    let grace = config.shutdown_timeout + GRACE_MARGIN;
    // The front end's dev server, which the app passes the page's requests to.
    let mut front = front::wanted(root).then(|| Front::new(root));
    let front_port = front.as_ref().map(|front| front.port);
    // In a container, the port is published on the machine as it is.
    let ready = match front_port {
        Some(_) => format!(
            "{READY}http://localhost:{}, the API under {}",
            config.port,
            config.api_base()
        ),
        None => format!(
            "{READY}http://localhost:{}{}",
            config.port,
            config.api_base()
        ),
    };
    balise_core::journal::open(root);
    let say = |out: &mut dyn Write, event: Event| {
        let _ = writeln!(out, "{}", event.render_text(color));
        let _ = out.flush();
        balise_core::journal::event(&event);
    };

    if let Some(front) = front.as_mut() {
        front.start(&mut |event| say(out, event));
    }
    let mut watcher = Watcher::new(root);
    let mut app: Option<App> = None;
    let mut generation = 0;
    // Whether the app started and does not listen yet.
    let mut starting = false;
    let mut rebuild = Some(format!("{BUILDING}{name}"));
    loop {
        if stop() {
            if let Some(app) = app.take() {
                app.stop(grace);
            }
            return Ok(());
        }
        if let Some(front) = front.as_mut() {
            front.poll(&mut |event| say(out, event));
        }
        if let Some(reason) = rebuild.take() {
            say(out, Event::new(Level::Info, reason));
            // The sources the build starts from: if they move before it ends, the binary
            // does not match the disk, and nothing is generated from it.
            let sources = watcher.snapshot();
            match build::build(root)? {
                Built::Ok { seconds, warnings } => {
                    let warnings = warnings.map(|w| format!(", {w}")).unwrap_or_default();
                    let restart = if app.is_some() {
                        "; restarting the app"
                    } else {
                        ""
                    };
                    say(
                        out,
                        Event::new(
                            Level::Info,
                            format!("{BUILT}{seconds:.1} s{warnings}{restart}"),
                        ),
                    );
                    if !watcher.unchanged_since(&sources) {
                        // The draft and the client would come from the old models, read
                        // against the new migrations. The previous app keeps running, as
                        // after a build that fails.
                        watcher.changes();
                        rebuild = Some(format!("{REBUILDING}files changed during the build"));
                        continue;
                    }
                    // Read at each build: `Cargo.toml` may have just enabled the module.
                    if project::has_orm(root) {
                        let (events, draft) = rewrite_draft(root, &binary);
                        for event in events {
                            say(out, event);
                        }
                        match draft {
                            Draft::Unchanged => {}
                            // What the supervisor wrote is not a change to build; anything
                            // else that moved meanwhile is.
                            Draft::Rewritten => {
                                let other = watch::outside_draft(&watcher.changes());
                                if !other.is_empty() {
                                    rebuild = Some(format!(
                                        "{REBUILDING}{} files changed during the build",
                                        other.len()
                                    ));
                                }
                            }
                            // The models are ahead of the migrations: like a build that fails,
                            // the last version keeps running.
                            Draft::Failed => continue,
                        }
                    }
                    // The client of the front end follows the API before the app starts.
                    // One `describe` serves the client and the variables the container gets.
                    let described = crate::app::run_built(&binary, root, "dev", &["describe"])
                        .and_then(|answer| answer.json("dev"));
                    if client::wanted(root) {
                        let event = match &described {
                            Ok(description) => generate_client(root, description),
                            Err(failure) => Some(failure_event(failure, None)),
                        };
                        if let Some(event) = event {
                            say(out, event);
                        }
                    }
                    if let Ok(description) = &described
                        && let Some(event) = write_settings(root, description)
                    {
                        say(out, event);
                    }
                    if let Some(old) = app.take() {
                        old.stop(grace);
                    }
                    generation += 1;
                    app = Some(start(&binary, root, &runs, generation, front_port)?);
                    starting = true;
                }
                Built::Failed { errors, lines } => {
                    // The errors in the journal too: `balise logs` and `dev status` show them.
                    let mut event = Event::coded(Level::Warn, DEV0002, &[("errors", &errors)]);
                    event.cause = (!lines.is_empty()).then(|| lines.join("\n"));
                    say(out, event);
                }
            }
        }
        // Until the files are read again, an app starting is asked whether it listens, so
        // that `Ready` is said as soon as it does.
        let pause = Instant::now();
        while starting && app.is_some() && pause.elapsed() < POLL {
            if listens(config.port) {
                starting = false;
                say(out, Event::new(Level::Info, ready.as_str()));
            } else {
                std::thread::sleep(LISTEN_POLL);
            }
        }
        std::thread::sleep(POLL.saturating_sub(pause.elapsed()));

        let mut changes = watcher.changes();
        if !changes.is_empty() {
            let since = Instant::now();
            while since.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(SETTLE);
                let more = watcher.changes();
                if more.is_empty() {
                    break;
                }
                changes.extend(more);
            }
            changes.sort();
            changes.dedup();
            let what = match changes.as_slice() {
                [one] => format!("{} changed", one.display()),
                many => format!("{} files changed", many.len()),
            };
            rebuild = Some(format!("{REBUILDING}{what}"));
        }

        if let Some(running) = app.as_mut()
            && let Some(status) = running.exited()
        {
            // Ctrl-C reaches the whole group: the app may stop before the supervisor sees it.
            if stop() {
                if let Some(app) = app.take() {
                    app.stop(grace);
                }
                return Ok(());
            }
            let uptime = running.uptime();
            app = None;
            say(
                out,
                Event::coded(Level::Error, DEV0001, &[("status", &app::describe(status))]),
            );
            if uptime > STARTUP && rebuild.is_none() {
                say(out, Event::new(Level::Info, RESTARTING));
                generation += 1;
                app = Some(start(&binary, root, &runs, generation, front_port)?);
                starting = true;
            }
        }
    }
}

/// What became of the draft migration after a build.
enum Draft {
    Unchanged,
    Rewritten,
    /// It cannot be written: a question to answer, a broken `migrations/`.
    Failed,
}

/// After a build, the draft migration rewritten from the models, and what it says: its
/// changes, what is left to write, or why it cannot be written.
fn rewrite_draft(root: &Path, binary: &Path) -> (Vec<Event>, Draft) {
    let rewritten = (|| {
        let answer = crate::app::run_built(binary, root, "dev", &["schema"])?;
        let models = migrations::models(&answer.json("dev")?)?;
        let found = migrations::read(root)?;
        let rewrite = migrations::rewrite(&found, models, &[], false)?;
        let changed = migrations::write_draft(root, &found, &rewrite)?;
        Ok::<_, Failure>((changed, rewrite))
    })();
    let event = |level, failure: Failure| Event {
        fix: Some(failure.fix),
        ..Event::new(level, failure.message).with_code(failure.code)
    };
    let rewrite = match rewritten {
        Ok((true, rewrite)) => rewrite,
        Ok((false, _)) => return (Vec::new(), Draft::Unchanged),
        Err(failure) => return (vec![event(Level::Error, failure)], Draft::Failed),
    };
    let mut events = vec![Event::new(
        Level::Info,
        match rewrite.text {
            Some(_) => {
                let changes: Vec<String> = rewrite.changes.iter().map(|c| c.summary()).collect();
                match changes.is_empty() {
                    true => format!("{DRAFT_REWRITTEN}SQL written by hand"),
                    false => format!("{DRAFT_REWRITTEN}{}", changes.join(", ")),
                }
            }
            None => "Draft migration removed: the models are those of the last migration".into(),
        },
    )];
    let left = migrations::unwritten(&rewrite);
    if !left.is_empty() {
        events.push(event(
            Level::Warn,
            crate::commands::migrate::unwritten("The draft migration", &left),
        ));
    }
    for column in &rewrite.lost {
        events.push(Event::new(
            Level::Warn,
            format!(
                "Not kept: the data step written for `{column}`, which the models no longer need"
            ),
        ));
    }
    (events, Draft::Rewritten)
}

/// After a build, the client of the front end written again from the app's description:
/// what it changed, or why it cannot be.
fn generate_client(root: &Path, description: &balise_core::json::Value) -> Option<Event> {
    let generated = (|| {
        let files =
            client::generate(root, description).map_err(|(failure, at)| (failure, Some(at)))?;
        client::write(root, &files).map_err(|failure| (failure, None))
    })();
    let written = match generated {
        Ok(written) => written,
        Err((failure, at)) => return Some(failure_event(&failure, at)),
    };
    (!written.is_empty()).then(|| {
        Event::new(
            Level::Info,
            format!(
                "{CLIENT_GENERATED}{} in `{}/`",
                written.join(", "),
                balise_ts::DIR
            ),
        )
    })
}

fn failure_event(failure: &Failure, at: Option<String>) -> Event {
    Event {
        fix: Some(failure.fix.clone()),
        location: at,
        ..Event::new(Level::Error, failure.message.clone()).with_code(failure.code)
    }
}

/// The file `balise dev` writes for compose: the variables of the settings the app declares,
/// by name only. Compose reads each value from the shell or from `.env`.
pub const APP_VARIABLES: &str = ".balise/dev/compose.app.yaml";

/// After a build, the variables of the app's own settings written for the container, from the
/// app's description. Says once, when the set changes, that a start passes them on.
fn write_settings(root: &Path, description: &balise_core::json::Value) -> Option<Event> {
    let names: Vec<&str> = crate::value::array(description, "variables")
        .iter()
        .filter_map(|name| match name {
            balise_core::json::Value::Text(name) => Some(name.as_str()),
            _ => None,
        })
        .collect();
    let path = root.join(APP_VARIABLES);
    let before = std::fs::read_to_string(&path).ok();
    if names.is_empty() {
        if before.is_some() {
            let _ = std::fs::remove_file(&path);
        }
        return None;
    }
    let mut text = String::from(
        "# Written by `balise dev` from the app's #[derive(Settings)]: names only.\nservices:\n  app:\n    environment:\n",
    );
    for name in &names {
        text.push_str(&format!("      - {name}\n"));
    }
    if before.as_deref() == Some(text.as_str()) {
        return None;
    }
    std::fs::create_dir_all(path.parent()?).ok()?;
    std::fs::write(&path, text).ok()?;
    Some(Event::new(
        Level::Info,
        format!(
            "The app declares {}. Set them in the shell or in `.env`, then run `balise dev start`: it passes them to the app's container",
            names
                .iter()
                .filter(|name| !name.ends_with("_FILE"))
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    ))
}

/// How the supervisor's messages start, which [`ready`] reads back from the journal.
pub const BUILDING: &str = "Building ";
pub const REBUILDING: &str = "Rebuilding: ";
pub const BUILT: &str = "Built in ";
pub const READY: &str = "Ready: ";
pub const RESTARTING: &str = "Starting the app again";
pub const DRAFT_REWRITTEN: &str = "Draft migration rewritten: ";
pub const CLIENT_GENERATED: &str = "Client generated again: ";

/// Whether the app accepts connections: a connection alone, which the app does not log.
fn listens(port: u16) -> bool {
    let address = (std::net::Ipv4Addr::LOCALHOST, port).into();
    std::net::TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok()
}

fn start(
    binary: &Path,
    root: &Path,
    runs: &Path,
    generation: u64,
    front: Option<u16>,
) -> Result<App, Failure> {
    App::start(binary, root, runs, generation, front).map_err(|error| {
        Failure::problem(
            balise_core::error_codes::DEV0003,
            &[(
                "cause",
                &format!("cannot start {}: {error}", binary.display()),
            )],
            &[],
        )
    })
}

/// Whether Ctrl-C or `SIGTERM` asked the supervisor to stop.
pub fn stop_requested() -> bool {
    signal::requested()
}

#[cfg(test)]
mod tests {
    use super::*;
    use balise_core::json::Value;

    fn described(names: &[&str]) -> Value {
        Value::Object(vec![(
            "variables".into(),
            Value::Array(names.iter().map(|n| Value::Text(n.to_string())).collect()),
        )])
    }

    fn folder(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("balise-settings-{name}"));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn the_variables_are_written_as_names_only() {
        let root = folder("render");
        let event = write_settings(
            &root,
            &described(&["BALISE_CRON_TOKEN", "BALISE_CRON_TOKEN_FILE"]),
        );
        assert!(event.unwrap().message.contains("`BALISE_CRON_TOKEN`"));
        assert_eq!(
            std::fs::read_to_string(root.join(APP_VARIABLES)).unwrap(),
            "# Written by `balise dev` from the app's #[derive(Settings)]: names only.\nservices:\n  app:\n    environment:\n      - BALISE_CRON_TOKEN\n      - BALISE_CRON_TOKEN_FILE\n"
        );
    }

    #[test]
    fn nothing_is_said_or_rewritten_while_the_names_stay() {
        let root = folder("same");
        let names = described(&["BALISE_CRON_TOKEN"]);
        assert!(write_settings(&root, &names).is_some());
        let modified = std::fs::metadata(root.join(APP_VARIABLES))
            .unwrap()
            .modified()
            .unwrap();
        assert!(write_settings(&root, &names).is_none());
        assert_eq!(
            std::fs::metadata(root.join(APP_VARIABLES))
                .unwrap()
                .modified()
                .unwrap(),
            modified
        );
        assert!(
            write_settings(&root, &described(&["BALISE_CRON_TOKEN", "BALISE_CRON_URL"])).is_some()
        );
    }

    #[test]
    fn the_file_goes_when_the_app_declares_nothing() {
        let root = folder("none");
        write_settings(&root, &described(&["BALISE_CRON_TOKEN"]));
        assert!(write_settings(&root, &described(&[])).is_none());
        assert!(!root.join(APP_VARIABLES).exists());
    }
}
