//! `balise dev`: the dev environment, with rebuild on change. In Docker by default, on this
//! machine with `--native`; `start`, the same as `--detach`, then `status` and `stop` for the
//! container in the background. The tool `dev` is these three: it never runs in front.

use std::io::IsTerminal;

use balise_core::error_codes::{CLI0004, CLI0005};
use balise_core::json::Value;

use crate::args::{Arg, Opt, Parsed};
use crate::dev::docker::{Compose, ServiceStatus};
use crate::dev::ready;
use crate::{Command, Context, Failure, Report, dev, project, style};

pub const COMMAND: Command = Command {
    name: "dev",
    summary: "Run the app (and any extra services in `compose.yaml`) in dev: rebuilt and restarted at each change, one stream of logs. `balise dev start` (or `--detach`) runs them in the background, then `balise dev status` and `balise dev stop`.",
    arguments: "[start|status|stop]",
    options: &[
        Opt::flag(
            "--detach",
            "run in the background, as `balise dev start`; `balise dev stop` stops it",
        )
        .cli_only(),
        Opt::flag(
            "--volumes",
            "with `stop`: also remove the volumes of `target/` and the registry; the next start compiles everything",
        ),
        Opt::flag(
            "--native",
            "build and run on this machine, with its Rust, without Docker",
        )
        .cli_only(),
        Opt::flag(
            "--inside",
            "the supervisor inside the dev container; run by the container",
        )
        .cli_only(),
    ],
    for_agents: true,
    tool: Some(&[Arg::one_of(
        "action",
        ACTIONS,
        true,
        "`start` the app in the background, and wait until it answers or says why not; its `status`; `stop` it",
    )]),
    exclusive: &[&["--native", "--inside", "--detach"]],
    writes: true,
    run,
};

const ACTIONS: &[&str] = &["start", "status", "stop"];

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let action = parsed.positionals.first().map(String::as_str);
    if let Some(action) = action {
        if !ACTIONS.contains(&action) {
            return Err(Failure::usage(
                CLI0004,
                &[
                    ("value", action),
                    ("option", "dev"),
                    ("expected", "`start`, `status`, `stop`, or nothing"),
                ],
                &[],
            ));
        }
        if let Some(flag) = ["--native", "--inside", "--detach"]
            .into_iter()
            .find(|flag| parsed.has(flag) && !(action == "start" && *flag == "--detach"))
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
                let services = compose.service_statuses(context.machine);
                return Ok(Report {
                    text: "The app is stopped. Start it with `balise dev start`.".into(),
                    data: Value::Object(vec![
                        ("running".into(), Value::Bool(false)),
                        ("answers".into(), Value::Bool(false)),
                        ("url".into(), Value::Text(compose.url())),
                        ("services".into(), services_value(&services)),
                    ]),
                    exit: 1,
                });
            }
            compose.attach(context.machine);
            waited(&root, 0, &compose, context, "`balise dev stop` stops it.")
        }
        Some("stop") => {
            let volumes = parsed.has("--volumes");
            compose.down(volumes, !context.interactive)?;
            // The sessions kept by `--session` point to a database that may be gone.
            if volumes {
                balise_core::sessions::Jar::forget_all(&root.join(balise_core::journal::DIR));
            }
            Ok(crate::text(match volumes {
                true => "The app is stopped, and its volumes and the sessions kept by `--session` removed: the next `balise dev` compiles everything.".into(),
                false => "The app is stopped.".into(),
            }))
        }
        Some("start") | None if action.is_some() || parsed.has("--detach") => {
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
        _ => {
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
    let front = crate::dev::has_front(root);
    if context.interactive {
        let p = style::Painter(context.color);
        let _ = writeln!(
            context.output,
            "{}",
            p.dim(match front {
                true => "Waiting for the app and the front end…",
                false => "Waiting for the app to build and answer…",
            })
        );
    }
    let url = compose.url();
    let runs = match front {
        true => format!(
            "The app runs: its pages on {}/, its API on {url}",
            compose.origin()
        ),
        false => format!("The app runs and answers on {url}"),
    };
    let (mut text, answers, exit) = match ready::wait(root, since, &|| compose.answers()) {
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
        ready::State::Building { waiting } => (
            match waiting {
                Some(waiting) => format!(
                    "The app is still starting after {} s: {waiting}. `balise dev status` waits for it again, and `balise logs` has the front end's lines.",
                    ready::WAIT.as_secs()
                ),
                None => format!(
                    "The app is still building after {} s: `balise dev status` waits for it again.",
                    ready::WAIT.as_secs()
                ),
            },
            false,
            1,
        ),
    };
    let services = compose.service_statuses(context.machine);
    if let Some(line) = services_line(&services) {
        text.push('\n');
        text.push_str(&line);
    }
    Ok(Report {
        text,
        data: Value::Object(vec![
            ("running".into(), Value::Bool(true)),
            ("answers".into(), Value::Bool(answers)),
            ("url".into(), Value::Text(url)),
            ("services".into(), services_value(&services)),
        ]),
        exit,
    })
}

fn services_line(services: &[ServiceStatus]) -> Option<String> {
    if services.is_empty() {
        return None;
    }
    let summary = services
        .iter()
        .map(|service| {
            let label = match service.healthy {
                true => "healthy",
                false => service.state.as_str(),
            };
            format!("{} ({label})", service.name)
        })
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!("Services: {summary}."))
}

fn services_value(services: &[ServiceStatus]) -> Value {
    Value::Array(
        services
            .iter()
            .map(|service| {
                Value::Object(vec![
                    ("name".into(), Value::Text(service.name.clone())),
                    ("state".into(), Value::Text(service.state.clone())),
                    ("healthy".into(), Value::Bool(service.healthy)),
                ])
            })
            .collect(),
    )
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_statuses_format_for_text_and_json() {
        assert_eq!(services_line(&[]), None);
        let services = vec![
            ServiceStatus {
                name: "db".into(),
                state: "running".into(),
                healthy: true,
            },
            ServiceStatus {
                name: "render".into(),
                state: "running".into(),
                healthy: false,
            },
        ];
        assert_eq!(
            services_line(&services).as_deref(),
            Some("Services: db (healthy), render (running).")
        );
        let mut json = String::new();
        balise_core::json::write_value(&mut json, &services_value(&services));
        assert_eq!(
            json,
            r#"[{"name":"db","state":"running","healthy":true},{"name":"render","state":"running","healthy":false}]"#
        );
    }
}
