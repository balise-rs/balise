//! `balise test`: runs `cargo test` with the test database started. Each `#[balise::test]`
//! with `db: Db` creates a database of its own there, a copy of a template that the
//! migrations build once per run. On PostgreSQL, the tests run in the dev container, next to
//! the database of `balise dev`, or with this machine's cargo and `DATABASE_URL` for a member
//! of a workspace the container cannot build; on SQLite, on this machine when it has Rust.
//! With a `test`
//! script in `frontend/package.json`, the front-end tests run after cargo's, both always;
//! `--only` runs one side.

use balise_core::error_codes::CLI0013;
use balise_core::json::Value;

use crate::args::{Arg, Opt, Parsed};
use crate::commands::check;
use crate::dev::docker::Compose;
use crate::front_tests::{self, Script};
use crate::style::Painter;
use crate::{Command, Context, Failure, Report, app, project};

pub const COMMAND: Command = Command {
    name: "test",
    summary: "Run the tests, `cargo test`, with the test database started: each `#[balise::test]` gets a database of its own; then the front-end tests, the `test` script of `frontend/package.json`. Its arguments go to cargo: `balise test orders -- --nocapture`; a filter alone goes to both sides, and `--only front` gives the arguments to the front end's runner.",
    arguments: "[<test arguments>]",
    options: &[Opt::value(
        "--only",
        "side",
        &["front", "back"],
        "run one side only, `front` or `back`: the arguments go to its runner",
    )],
    for_agents: true,
    tool: Some(&[Arg::optional(
        "filter",
        "the tests whose name holds this text, or the front-end test files whose path does: `orders`; left out, every test",
    )]),
    exclusive: &[],
    writes: false,
    run,
};

/// What runs for the arguments of `balise test`.
#[derive(Debug, PartialEq, Eq)]
struct Sides<'a> {
    cargo: bool,
    /// The arguments of the front end's runner, when it runs.
    front: Option<Vec<&'a str>>,
    /// Why the front end does not run, when it has tests to.
    skipped: Option<&'static str>,
}

fn sides<'a>(only: Option<&str>, args: &[&'a str], script: Option<Script>) -> Sides<'a> {
    let mut sides = Sides {
        cargo: only != Some("front"),
        front: None,
        skipped: None,
    };
    match only {
        Some("back") => {}
        // `--only front -- --coverage`: what follows `--` is the runner's.
        Some(_) => {
            sides.front = Some(match args.split_first() {
                Some((&"--", rest)) => rest.to_vec(),
                _ => args.to_vec(),
            });
        }
        None if script.is_none() => {}
        None if args.iter().any(|arg| arg.starts_with('-')) => {
            sides.skipped = Some(
                "note: the front end was not run: these arguments are cargo's. `balise test --only front` runs it",
            );
        }
        None if !args.is_empty() && script == Some(Script::Other) => {
            sides.skipped = Some(
                "note: the front end was not run: only vitest is given a filter. `balise test --only front` runs it",
            );
        }
        None => sides.front = Some(args.to_vec()),
    }
    sides
}

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let root = project::require(&context.cwd, "test")?;
    let args: Vec<&str> = parsed.positionals.iter().map(String::as_str).collect();
    let only = parsed.value("--only");
    // `--only front` runs what it is asked to, with or without a test file.
    let script = match only {
        Some("front") => front_tests::script(&root),
        _ => front_tests::wanted(&root),
    };
    let sides = sides(only, &args, script);
    let filter = args.iter().find(|arg| !arg.starts_with('-')).copied();
    let p = Painter(context.color);
    // Decided once: the run and its note cannot disagree.
    let here = sides.cargo && app::runs_here(&root, context.machine);
    let cargo = match sides.cargo {
        true => Some(cargo(&root, context, &args, here)?),
        false => None,
    };
    // Cargo's results are said even when the front end cannot run.
    let front = match &sides.front {
        Some(args) => Some(match front_tests::run(&root, context, args, true) {
            Err(failure) if cargo.is_none() => return Err(failure),
            run => run,
        }),
        None => None,
    };
    let mut note = sides.skipped.map(str::to_string);
    // Said once: a project made before the template had a `test` script.
    if only.is_none()
        && front_tests::script(&root).is_none()
        && front_tests::has_test_files(&root)
        && !check::unseen(&root, &["front-tests.script".to_string()]).is_empty()
    {
        note = Some(
            "note: `frontend/` holds test files that `balise test` does not run: add `\"test\": \"vitest run --passWithNoTests\"` to the `scripts` of `frontend/package.json`, and vitest with `balise add npm vitest --dev`".to_string(),
        );
    }
    let mut report = summary(cargo, front, filter, p);
    if let Some(note) = note {
        report.text.push_str(&format!("\n{}", p.dim(&note)));
    }
    if here && project::uses_postgres(&root) {
        let note = format!("note: {}", app::HERE_NOTE);
        report.text.push_str(&format!("\n{}", p.dim(&note)));
    }
    Ok(report)
}

/// What `cargo test` did: whether it exited well, and its tests.
struct Cargo {
    success: bool,
    run: Run,
}

/// Runs `cargo test` with `args`, the test database started.
fn cargo(
    root: &std::path::Path,
    context: &mut Context,
    args: &[&str],
    here: bool,
) -> Result<Cargo, Failure> {
    let postgres = project::uses_postgres(root);
    let mut command = match here {
        true => {
            let mut command = std::process::Command::new("cargo");
            command.arg("test").args(args).current_dir(root);
            command
        }
        false => {
            if !context.machine.installed("docker") {
                return Err(Failure::problem(CLI0013, &[("command", "test")], &[]));
            }
            let compose = Compose::new(root, context.machine, false)?;
            if postgres {
                compose.database_up(context.machine)?;
            }
            let running = compose.running(context.machine)?;
            compose.command(running, r#"exec cargo test "$@""#, args)?
        }
    };
    let prefix = project::prefix(root);
    let (status, said) = shown(&mut command, &prefix, context.output).map_err(|error| {
        Failure::problem(
            balise_core::error_codes::DEV0010,
            &[("command", "test"), ("cause", &error.to_string())],
            &[],
        )
    })?;
    Ok(Cargo {
        success: status.success(),
        run: Run::read(&said),
    })
}

/// The answer, from what each side that ran did.
fn summary(
    cargo: Option<Cargo>,
    front: Option<Result<front_tests::Run, Failure>>,
    filter: Option<&str>,
    p: Painter,
) -> Report {
    // Neither side ran a test the filter names; a runner that counts none may have.
    let cargo_ran = cargo.as_ref().map_or(0, |c| c.run.ran());
    let front_ran = match &front {
        Some(Ok(run)) if run.counted => run.passed + run.failed.len(),
        Some(Ok(_)) => 1,
        _ => 0,
    };
    let cargo_success = cargo.as_ref().is_none_or(|c| c.success);
    let front_success = match &front {
        Some(Ok(run)) => run.failed.is_empty(),
        Some(Err(_)) => false,
        None => true,
    };
    let unmatched = filter.filter(|_| cargo_ran + front_ran == 0 && cargo_success && front_success);
    let mut said = Vec::new();
    let mut failed = Vec::new();
    if let Some(filter) = unmatched {
        let front = match &front {
            Some(_) => "; a front-end test is found by its file's path",
            None => "",
        };
        said.push(p.error(&format!(
            "✗ No test matches `{filter}`: none ran. A test's name is its module and function: `orders::tests::a_new_order_is_pending`{front}"
        )));
    } else {
        if let Some(cargo) = &cargo {
            said.push(cargo.said(p));
            failed.extend(cargo.run.failed.iter().map(|(name, _)| name.clone()));
        }
        match &front {
            Some(Ok(run)) => {
                said.push(run.said(p));
                failed.extend(run.failed.iter().map(|(name, _)| name.clone()));
            }
            Some(Err(failure)) => said.push(p.error(&format!("✗ {}", failure.report()))),
            None => {}
        }
    }
    let passed = cargo_success && front_success && unmatched.is_none();
    Report {
        text: said.join("\n"),
        data: Value::Object(vec![
            ("passed".into(), Value::Bool(passed)),
            (
                "failed".into(),
                Value::Array(failed.into_iter().map(Value::Text).collect()),
            ),
        ]),
        exit: u8::from(!passed),
    }
}

impl Cargo {
    fn said(&self, p: Painter) -> String {
        let run = &self.run;
        let mut text = match (self.success, run.ran()) {
            (true, 1) => p.success("✓ 1 test passes"),
            (true, n) => p.success(&format!("✓ {n} tests pass")),
            (false, _) if run.failed.is_empty() => p.error(
                "✗ The tests do not build or do not run: cargo's errors are above; `balise check` gives each with its fix",
            ),
            (false, n) => p.error(&format!("✗ {} of {n} tests fail:", run.failed.len())),
        };
        for (name, why) in &run.failed {
            text.push_str(&format!("\n  {name}"));
            for line in why {
                text.push_str(&format!("\n    {line}"));
            }
        }
        text
    }
}

/// Runs `command`, its standard output shown on `output` as it comes and kept; its errors,
/// cargo's progress, go where the command's go.
fn shown(
    command: &mut std::process::Command,
    prefix: &str,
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
            let line = project::without_prefix(prefix, &line);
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
    fn each_form_of_the_arguments_runs_its_sides() {
        let vitest = Some(Script::Vitest);
        let run = |only, args: &[&'static str], script| {
            let sides = sides(only, args, script);
            (sides.cargo, sides.front, sides.skipped.is_some())
        };
        assert_eq!(run(None, &[], vitest), (true, Some(vec![]), false));
        assert_eq!(
            run(None, &["orders"], vitest),
            (true, Some(vec!["orders"]), false)
        );
        assert_eq!(run(None, &["-p", "x"], vitest), (true, None, true));
        assert_eq!(
            run(None, &["--", "--nocapture"], vitest),
            (true, None, true)
        );
        assert_eq!(
            run(None, &[], Some(Script::Other)),
            (true, Some(vec![]), false)
        );
        assert_eq!(
            run(None, &["orders"], Some(Script::Other)),
            (true, None, true)
        );
        assert_eq!(run(None, &["orders"], None), (true, None, false));
        assert_eq!(run(Some("back"), &["orders"], vitest), (true, None, false));
        assert_eq!(
            run(Some("front"), &["--", "--coverage"], vitest),
            (false, Some(vec!["--coverage"]), false)
        );
    }

    #[test]
    fn a_filter_matches_on_either_side() {
        let cargo = || {
            Some(Cargo {
                success: true,
                run: Run::default(),
            })
        };
        let front = |passed| {
            Some(Ok(front_tests::Run {
                passed,
                counted: true,
                ..Default::default()
            }))
        };
        let p = Painter(false);
        let found = summary(cargo(), front(2), Some("credit"), p);
        assert_eq!(found.exit, 0, "{}", found.text);
        assert_eq!(found.text, "✓ 0 tests pass\n✓ 2 front-end tests pass");
        let none = summary(cargo(), front(0), Some("zzz"), p);
        assert_eq!(none.exit, 1);
        assert!(
            none.text.starts_with("✗ No test matches `zzz`"),
            "{}",
            none.text
        );
    }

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
