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
    let mut command = match !postgres && context.machine.installed("cargo") {
        true => {
            let mut command = std::process::Command::new("cargo");
            command.arg("test").args(&args).current_dir(&root);
            command
        }
        false => {
            if !context.machine.installed("docker") {
                return Err(Failure::problem(CLI0013, &[("command", "test")], &[]));
            }
            let compose = Compose::new(&root, context.machine, false)?;
            if postgres {
                compose.database_up(context.machine)?;
            }
            let running = compose.running(context.machine)?;
            compose.command(running, r#"exec cargo test "$@""#, &args)?
        }
    };
    let (status, said) = shown(&mut command, context.output).map_err(|error| {
        Failure::problem(
            balise_core::error_codes::DEV0010,
            &[("command", "test"), ("cause", &error.to_string())],
            &[],
        )
    })?;
    let run = Run::read(&said);
    let p = Painter(context.color);
    let filter = args.iter().find(|arg| !arg.starts_with('-'));
    let passed = status.success() && !(run.ran() == 0 && filter.is_some());
    let mut text = match (status.success(), run.ran(), filter) {
        (true, 0, Some(filter)) => p.error(&format!(
            "✗ No test matches `{filter}`: none ran. A test's name is its module and function: `orders::tests::a_new_order_is_pending`"
        )),
        (true, 1, _) => p.success("✓ 1 test passes"),
        (true, n, _) => p.success(&format!("✓ {n} tests pass")),
        (false, _, _) if run.failed.is_empty() => p.error(
            "✗ The tests do not build or do not run: cargo's errors are above; `balise check` gives each with its fix",
        ),
        (false, n, _) => p.error(&format!(
            "✗ {} of {n} tests fail:",
            run.failed.len()
        )),
    };
    for (name, why) in &run.failed {
        text.push_str(&format!("\n  {name}"));
        for line in why {
            text.push_str(&format!("\n    {line}"));
        }
    }
    let failed = run
        .failed
        .iter()
        .map(|(name, _)| Value::String(name.clone()))
        .collect();
    Ok(Report {
        text,
        data: Value::Object(vec![
            ("passed".into(), Value::Bool(passed)),
            ("failed".into(), Value::Array(failed)),
        ]),
        exit: u8::from(!passed),
    })
}

/// Runs `command`, its standard output shown on `output` as it comes and kept; its errors,
/// cargo's progress, go where the command's go.
fn shown(
    command: &mut std::process::Command,
    output: &mut dyn std::io::Write,
) -> std::io::Result<(std::process::ExitStatus, String)> {
    use std::io::BufRead;
    let mut child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    let mut said = String::new();
    if let Some(out) = child.stdout.take() {
        for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
            let _ = writeln!(output, "{line}");
            said.push_str(&line);
            said.push('\n');
        }
    }
    Ok((child.wait()?, said))
}

/// What `cargo test` said: how many tests ran, and each one that failed with why.
#[derive(Debug, Default, PartialEq, Eq)]
struct Run {
    passed: usize,
    failed: Vec<(String, Vec<String>)>,
}

impl Run {
    fn ran(&self) -> usize {
        self.passed + self.failed.len()
    }

    fn read(said: &str) -> Run {
        let mut run = Run::default();
        let mut current: Option<(String, Vec<String>)> = None;
        for line in said.lines() {
            if let Some(rest) = line.strip_prefix("test result: ") {
                let count = |word: &str| -> usize {
                    rest.split(';')
                        .find_map(|part| part.trim().strip_suffix(word))
                        .and_then(|n| n.trim().rsplit(' ').next()?.parse().ok())
                        .unwrap_or(0)
                };
                run.passed += count(" passed");
                continue;
            }
            // `---- orders::tests::x stdout ----`, then what it printed and its panic.
            if let Some(name) = line
                .strip_prefix("---- ")
                .and_then(|rest| rest.strip_suffix(" stdout ----"))
            {
                run.failed.extend(current.take());
                current = Some((name.to_string(), Vec::new()));
                continue;
            }
            if line == "failures:" || line.starts_with("test result") {
                run.failed.extend(current.take());
                continue;
            }
            if let Some((_, why)) = current.as_mut()
                && !line.trim().is_empty()
                && !line.starts_with("note: run with `RUST_BACKTRACE")
                && why.len() < 6
            {
                why.push(line.trim_end().to_string());
            }
        }
        run.failed.extend(current);
        run
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tests_that_fail_are_read_with_why() {
        let said = "\nrunning 3 tests\ntest orders::tests::a ... ok\ntest orders::tests::b ... FAILED\ntest orders::tests::c ... ok\n\nfailures:\n\n---- orders::tests::b stdout ----\n\nthread 'orders::tests::b' panicked at src/orders/tests.rs:12:5:\nassertion `left == right` failed\n  left: 404\n right: 200\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n\n\nfailures:\n    orders::tests::b\n\ntest result: FAILED. 2 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s\n\n";
        let run = Run::read(said);
        assert_eq!(run.passed, 2);
        assert_eq!(
            run.failed,
            [(
                "orders::tests::b".to_string(),
                vec![
                    "thread 'orders::tests::b' panicked at src/orders/tests.rs:12:5:".to_string(),
                    "assertion `left == right` failed".to_string(),
                    "  left: 404".to_string(),
                    " right: 200".to_string(),
                ]
            )]
        );
        // Several binaries: their counts add up.
        let two = "test result: ok. 4 passed; 0 failed; 0 ignored\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out\n";
        assert_eq!(Run::read(two).ran(), 4);
    }
}
