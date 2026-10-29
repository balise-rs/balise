//! `balise test`: runs `cargo test` with the test database started. Each `#[balise::test]`
//! with `db: Db` creates a database of its own there, a copy of a template that the
//! migrations build once per run. On PostgreSQL, the tests run in the dev container, next to
//! the database of `balise dev`; on SQLite, on this machine when it has Rust.

use balise_core::error_codes::CLI0013;
use balise_core::json::Value;

use crate::args::{Arg, Parsed};
use crate::dev::docker::Compose;
use crate::style::Painter;
use crate::{Command, Context, Failure, Report, project};

pub const COMMAND: Command = Command {
    name: "test",
    summary: "Run the tests, `cargo test`, with the test database started: each `#[balise::test]` gets a database of its own. Its arguments go to cargo: `balise test orders -- --nocapture`.",
    arguments: "[<cargo test arguments>]",
    options: &[],
    for_agents: true,
    tool: Some(&[Arg::optional(
        "filter",
        "the tests whose name holds this text: `orders`; left out, every test",
    )]),
    exclusive: &[],
    writes: false,
    run,
};

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let root = project::require(&context.cwd, "test")?;
    let args: Vec<&str> = parsed.positionals.iter().map(String::as_str).collect();
    let postgres = project::uses_postgres(&root);
    let status = match !postgres && context.machine.installed("cargo") {
        true => std::process::Command::new("cargo")
            .arg("test")
            .args(&args)
            .current_dir(&root)
            .stdin(std::process::Stdio::null())
            .status()
            .map_err(|error| {
                Failure::problem(
                    balise_core::error_codes::DEV0010,
                    &[("command", "test"), ("cause", &error.to_string())],
                    &[],
                )
            })?,
        false => {
            if !context.machine.installed("docker") {
                return Err(Failure::problem(CLI0013, &[("command", "test")], &[]));
            }
            let compose = Compose::new(&root, context.machine, false)?;
            if postgres {
                compose.database_up()?;
            }
            let running = compose.running(context.machine)?;
            compose.run_shown(running, r#"exec cargo test "$@""#, &args)?
        }
    };
    let passed = status.success();
    let p = Painter(context.color);
    let text = match passed {
        true => p.success("✓ The tests pass"),
        false => p.error("✗ The tests fail: cargo's output above says which, and why"),
    };
    Ok(Report {
        text,
        data: Value::Object(vec![("passed".into(), Value::Bool(passed))]),
        exit: u8::from(!passed),
    })
}
