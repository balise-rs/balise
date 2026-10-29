//! `balise dev`: the dev environment, with rebuild on change. In Docker by default, on this
//! machine with `--native`; `status` and `stop` for the container started with `--detach`.

use std::io::IsTerminal;

use balise_core::error_codes::{CLI0004, CLI0005};
use balise_core::json::Value;

use crate::args::{Opt, Parsed};
use crate::dev::docker::Compose;
use crate::dev::ready;
use crate::{Command, Context, Failure, Report, dev, project, style};

pub const COMMAND: Command = Command {
    name: "dev",
    summary: "Run the app in dev: rebuilt and restarted at each change, one stream of logs. `balise dev status` and `balise dev stop` for a detached one.",
    arguments: "[status|stop]",
    options: &[
        Opt::flag(
            "--detach",
            "run in the background; `balise dev stop` stops it",
        ),
        Opt::flag(
            "--volumes",
            "with `stop`: also remove the volumes of `target/` and the registry; the next start compiles everything",
        ),
        Opt::flag(
            "--native",
            "build and run on this machine, with its Rust, without Docker",
        ),
        Opt::flag(
            "--inside",
            "the supervisor inside the dev container; run by the container",
        ),
    ],
    for_agents: true,
    tool: None,
    exclusive: &[&["--native", "--inside", "--detach"]],
    writes: true,
    run,
};

const ACTIONS: &[&str] = &["status", "stop"];

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let action = parsed.positionals.first().map(String::as_str);
    if let Some(action) = action {
        if !ACTIONS.contains(&action) {
            return Err(Failure::usage(
                CLI0004,
                &[
                    ("value", action),
                    ("option", "dev"),
                    ("expected", "`status`, `stop`, or nothing"),
                ],
                &[],
            ));
        }
        if let Some(flag) = ["--native", "--inside", "--detach"]
            .into_iter()
            .find(|flag| parsed.has(flag))
        {
            return Err(Failure::usage(
                CLI0005,
                &[("first", action), ("second", flag)],
                &[],
            ));
        }
    }
    if parsed.has("--volumes") && action != Some("stop") {
        return Err(crate::missing(
            "dev --volumes",
            "`stop`",
            "balise dev stop --volumes",
        ));
    }
    let root = project::require(&context.cwd, "dev")?;
    let color = style::wanted(std::io::stdout().is_terminal());

    if parsed.has("--native") || parsed.has("--inside") {
        dev::catch_signals();
        let mut out = std::io::stdout();
        dev::supervise(&root, &mut out, color, &dev::stop_requested)?;
        return Ok(crate::text("balise dev stopped.".into()));
    }

    let mut compose = Compose::new(&root, context.machine, color)?;
    match action {
        Some("status") => {
            if !compose.running(context.machine)? {
                return Ok(Report {
                    text: "The app is stopped. Start it with `balise dev --detach`.".into(),
                    data: Value::Object(vec![
                        ("running".into(), Value::Bool(false)),
                        ("answers".into(), Value::Bool(false)),
                        ("url".into(), Value::String(compose.url())),
                    ]),
                    exit: 1,
                });
            }
            compose.attach(context.machine);
            waited(&root, 0, &compose, context, "`balise dev stop` stops it.")
        }
        Some(_) => {
            let volumes = parsed.has("--volumes");
            compose.down(volumes, !context.interactive)?;
            Ok(crate::text(match volumes {
                true => "The app is stopped, and its volumes removed: the next `balise dev` compiles everything.".into(),
                false => "The app is stopped.".into(),
            }))
        }
        None if parsed.has("--detach") => {
            // A container that already runs keeps its journal; a new one counts from now.
            let since = match compose.running(context.machine)? {
                true => 0,
                false => now_ms(),
            };
            compose.up(context.machine, true, !context.interactive)?;
            waited(
                &root,
                since,
                &compose,
                context,
                "It rebuilds at each change; `balise dev stop` stops it.",
            )
        }
        None => {
            compose.up(context.machine, false, false)?;
            Ok(crate::text("balise dev stopped.".into()))
        }
    }
}

/// Waits for the detached app to answer, and says how it went: an app that does not build or
/// stopped is a failure with its code; one still building after [`ready::WAIT`] says to wait
/// again.
fn waited(
    root: &std::path::Path,
    since: u64,
    compose: &Compose,
    context: &mut Context,
    then: &str,
) -> Result<Report, Failure> {
    if context.interactive {
        let p = style::Painter(context.color);
        let _ = writeln!(
            context.output,
            "{}",
            p.dim("Waiting for the app to build and answer…")
        );
    }
    let url = compose.url();
    let runs = match crate::dev::has_front(root) {
        true => format!(
            "The app runs: its pages on {}/, its API on {url}",
            compose.origin()
        ),
        false => format!("The app runs and answers on {url}"),
    };
    let (text, answers, exit) = match ready::wait(root, since, &|| compose.answers()) {
        ready::State::Failed(failure) => return Err(failure),
        ready::State::Answers { failed: None } => (format!("{runs}\n{then}"), true, 0),
        // The address ends its line, so that a script reads it without punctuation.
        ready::State::Answers {
            failed: Some(errors),
        } => (
            format!(
                "The app answers, with the last version that built, on {url}\nThe last build failed with {errors}: `balise check` shows them."
            ),
            true,
            0,
        ),
        ready::State::Building => (
            format!(
                "The app is still building after {} s: `balise dev status` waits for it again.",
                ready::WAIT.as_secs()
            ),
            false,
            1,
        ),
    };
    Ok(Report {
        text,
        data: Value::Object(vec![
            ("running".into(), Value::Bool(true)),
            ("answers".into(), Value::Bool(answers)),
            ("url".into(), Value::String(url)),
        ]),
        exit,
    })
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}
