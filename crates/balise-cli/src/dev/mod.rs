//! The dev supervisor, the same on the machine (`--native`) and in the container
//! (`--inside`): it watches the files, rebuilds, restarts the app, and writes one stream of
//! logs. While a build runs, or fails, the last version that built keeps answering.

pub(crate) mod app;
mod build;
pub mod cdp;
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
                    if client::wanted(root)
                        && let Some(event) = generate_client(root, &binary)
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
fn generate_client(root: &Path, binary: &Path) -> Option<Event> {
    let generated = (|| {
        let alone = |failure| (failure, None);
        let answer = crate::app::run_built(binary, root, "dev", &["describe"]).map_err(alone)?;
        let description = answer.json("dev").map_err(alone)?;
        let files =
            client::generate(root, &description).map_err(|(failure, at)| (failure, Some(at)))?;
        client::write(root, &files).map_err(alone)
    })();
    let written = match generated {
        Ok(written) => written,
        Err((failure, at)) => {
            return Some(Event {
                fix: Some(failure.fix),
                location: at,
                ..Event::new(Level::Error, failure.message).with_code(failure.code)
            });
        }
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
