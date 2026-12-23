//! The front-end tests: `pnpm run test`, the `test` script of `frontend/package.json`, run
//! by `balise test` and `balise audit`. A script that is one `vitest` command also writes
//! its report as JSON, which says each test; another runner says only whether it passed.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc::{Sender, channel};

use balise_core::error_codes::DEV0045;
use balise_core::json::{self, Value};

use crate::node::{NOT_INSTALLED, Runner, not_installed};
use crate::style::{Painter, plain};
use crate::value::{array, get, text};
use crate::{Context, Failure, frontend, pnpm};

/// Where vitest writes its report, in the project.
const RESULTS: &str = ".balise/dev/front-tests.json";

/// The lines of a runner's output kept to say why it failed.
const TAIL: usize = 15;

/// The test that stands for the whole script, when its tests are not said one by one.
const WHOLE: &str = "front end: `pnpm run test`";

/// The `test` script of `frontend/package.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Script {
    /// One `vitest` command: it takes filters, and its report is read.
    Vitest,
    Other,
}

/// The `test` script of the project at `root`, when its front end has one.
pub fn script(root: &Path) -> Option<Script> {
    let package = json::parse(&std::fs::read(root.join("frontend/package.json")).ok()?).ok()?;
    let script = text(get(&package, "scripts")?, "test")?;
    let vitest = script.split_whitespace().next() == Some("vitest")
        && !script.contains([';', '&', '|', '<', '>', '\n']);
    Some(match vitest {
        true => Script::Vitest,
        false => Script::Other,
    })
}

/// The `test` script that `balise test` and `balise audit` run: none for vitest without a
/// test file, which would start pnpm, or a container, to run nothing. Another runner's
/// files are not known: it always runs.
pub fn wanted(root: &Path) -> Option<Script> {
    script(root).filter(|script| *script == Script::Other || has_test_files(root))
}

/// The extensions of the files vitest takes for tests.
const TEST_EXTENSIONS: &[&str] = &["js", "ts", "jsx", "tsx", "mjs", "mts", "cjs", "cts"];

/// Whether `frontend/` holds a test file, searched where vitest does: everywhere but in
/// `node_modules`, `dist` and hidden folders.
pub fn has_test_files(root: &Path) -> bool {
    let mut folders = vec![root.join("frontend")];
    // By their real path: a link to a folder above is read once.
    let mut read = HashSet::new();
    while let Some(folder) = folders.pop() {
        if !folder.canonicalize().is_ok_and(|real| read.insert(real)) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if path.is_dir() {
                if name != "node_modules" && name != "dist" && !name.starts_with('.') {
                    folders.push(path);
                }
            } else if frontend::is_test(&path)
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| TEST_EXTENSIONS.contains(&ext))
            {
                return true;
            }
        }
    }
    false
}

/// What the front-end tests did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Run {
    pub passed: usize,
    /// Each test that failed, with why.
    pub failed: Vec<(String, Vec<String>)>,
    /// The tests were counted, from vitest's report.
    pub counted: bool,
    /// For a runner whose tests are not counted, the last lines it wrote.
    pub tail: Vec<String>,
}

impl Run {
    /// The tests of the report vitest writes with `--reporter=json`.
    fn read(report: &[u8]) -> Option<Run> {
        let report = json::parse(report).ok()?;
        get(&report, "testResults")?;
        let mut run = Run {
            counted: true,
            ..Run::default()
        };
        for file in array(&report, "testResults") {
            // `/app/frontend/src/a.test.ts` in a container: from `frontend/` on.
            let path = text(file, "name").unwrap_or_default();
            let path = path.rfind("/frontend/").map_or(path, |at| &path[at + 1..]);
            let failed = run.failed.len();
            for test in array(file, "assertionResults") {
                match text(test, "status") {
                    Some("passed") => run.passed += 1,
                    Some("failed") => {
                        let name = text(test, "fullName").unwrap_or_default();
                        let why = match array(test, "failureMessages").first() {
                            Some(Value::Text(message)) => why(message),
                            _ => Vec::new(),
                        };
                        run.failed.push((format!("{path} > {name}"), why));
                    }
                    _ => {}
                }
            }
            // A file that does not load, or whose hook fails, has no test that says so.
            if text(file, "status") == Some("failed") && run.failed.len() == failed {
                let message = text(file, "message").unwrap_or_default();
                run.failed.push((path.to_string(), why(message)));
            }
        }
        Some(run)
    }

    /// The run as `balise test` says it.
    pub fn said(&self, p: Painter) -> String {
        let mut said = match (self.failed.len(), self.counted) {
            (0, true) if self.passed == 1 => p.success("✓ 1 front-end test passes"),
            (0, true) => p.success(&format!("✓ {} front-end tests pass", self.passed)),
            (0, false) => p.success("✓ The front-end tests pass (`pnpm run test`)"),
            (n, true) => p.error(&format!(
                "✗ {n} of {} front-end tests fail:",
                self.passed + n
            )),
            (_, false) => p.error("✗ The front-end tests fail:"),
        };
        for (name, why) in &self.failed {
            said.push_str(&format!("\n  {name}"));
            for line in why {
                said.push_str(&format!("\n    {line}"));
            }
        }
        if self.failed.is_empty() {
            for line in &self.tail {
                said.push_str(&format!("\n    {line}"));
            }
        }
        said
    }
}

/// The first line of a failure, and where the test's code is.
fn why(message: &str) -> Vec<String> {
    // A container's vitest colors them.
    let message = plain(message);
    let first = message.lines().next().unwrap_or_default().trim();
    let at = message.lines().map(str::trim).find_map(|line| {
        let line = line.strip_prefix("at ")?;
        if line.contains("node_modules") {
            return None;
        }
        let at = line.find("/frontend/")?;
        Some(format!("at {}", line[at + 1..].trim_end_matches(')')))
    });
    std::iter::once(first.to_string())
        .filter(|line| !line.is_empty())
        .chain(at)
        .collect()
}

/// Runs the `test` script of the project at `root`, with `args` for its runner; what it
/// writes is shown as it comes with `shown`. `DEV0045` when the tests could not run, a
/// refusal of pnpm's policies as its own error.
pub fn run(root: &Path, context: &mut Context, args: &[&str], shown: bool) -> Result<Run, Failure> {
    let not_run = |cause: &str| Failure::problem(DEV0045, &[("cause", cause)], &[]);
    let Some(script) = script(root) else {
        return Err(not_run(
            "`frontend/package.json` has no `test` script: add `\"test\": \"vitest run --passWithNoTests\"` to its `scripts`, and vitest with `balise add npm vitest --dev`",
        ));
    };
    let dir = root.join("frontend");
    let results = root.join(RESULTS);
    let _ = std::fs::create_dir_all(root.join(".balise/dev"));
    let _ = std::fs::remove_file(&results);
    // Without this setting, pnpm installs on this machine what it finds out of date.
    let mut pnpm_args = vec!["--config.verify-deps-before-run=false", "run", "test"];
    pnpm_args.extend(args);
    let report = format!("--outputFile.json=../{RESULTS}");
    if script == Script::Vitest {
        pnpm_args.extend(["--reporter=default", "--reporter=json", &report]);
    }
    let runner = Runner::for_tests(root, context.machine);
    if matches!(runner, Runner::Here | Runner::HereOrTemporary(_)) {
        // Installed by the dev container: the same store, under this machine's path.
        frontend::adopt_store(&dir);
    }
    let install = not_installed(&dir);
    let color = context.color;
    let output = &mut context.output;
    let done = runner.execute(&dir, &pnpm_args, install.is_some(), |command, _| {
        collected(command, shown.then_some(&mut **output), color)
    });
    let (status, lines) = match done {
        Some(Ok(done)) => done,
        Some(Err(error)) => return Err(not_run(&format!("pnpm did not start ({error})"))),
        None => {
            let packages = install.map_or_else(
                || "pnpm is not installed on this machine".to_string(),
                |why| format!("on this machine, {why} or pnpm is missing"),
            );
            return Err(not_run(&format!("{packages}, and Docker is not available")));
        }
    };
    let tail: Vec<String> = {
        let lines: Vec<&String> = lines.iter().filter(|l| !l.trim().is_empty()).collect();
        lines[lines.len().saturating_sub(TAIL)..]
            .iter()
            .map(|line| line.trim_end().to_string())
            .collect()
    };
    if status.code() == Some(NOT_INSTALLED) {
        let said = lines.join("\n");
        if let Some(refusal) = pnpm::refusal(&said) {
            return Err(Failure::problem(
                refusal.code,
                &[("packages", &refusal.packages)],
                &[],
            ));
        }
        return Err(not_run(&format!(
            "the packages did not install: {}",
            tail.join(" ")
        )));
    }
    // The shell's: no such command, or one that cannot run.
    if matches!(status.code(), Some(126 | 127)) {
        return Err(not_run(&format!(
            "the `test` script did not start: {}",
            tail.join(" ")
        )));
    }
    let report = std::fs::read(&results).ok().and_then(|r| Run::read(&r));
    Ok(finished(report, status.success(), tail))
}

/// The run, from vitest's report when there is one and the exit status.
fn finished(report: Option<Run>, success: bool, tail: Vec<String>) -> Run {
    let mut run = match report {
        Some(run) => run,
        None => Run {
            tail: tail.clone(),
            ..Run::default()
        },
    };
    // Failed with no test that says so: an error outside the tests, or an unread runner.
    if !success && run.failed.is_empty() {
        run.failed.push((WHOLE.to_string(), tail));
    }
    run
}

/// Runs `command`, and gives the lines of its output and of its errors, without colors,
/// each shown on `output` as it comes, with its colors only with `color`.
fn collected(
    mut command: Command,
    mut output: Option<&mut dyn Write>,
    color: bool,
) -> std::io::Result<(ExitStatus, Vec<String>)> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (sender, received) = channel();
    if let Some(out) = child.stdout.take() {
        forward(out, sender.clone());
    }
    if let Some(err) = child.stderr.take() {
        forward(err, sender.clone());
    }
    drop(sender);
    let mut lines = Vec::new();
    for line in received {
        let text = plain(&line);
        if let Some(output) = output.as_mut() {
            let _ = writeln!(output, "{}", if color { &line } else { &text });
        }
        lines.push(text);
    }
    Ok((child.wait()?, lines))
}

fn forward(from: impl Read + Send + 'static, to: Sender<String>) {
    std::thread::spawn(move || {
        for line in BufReader::new(from).lines().map_while(Result::ok) {
            let _ = to.send(line);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project whose front end has this `test` script.
    fn project(name: &str, script: Option<&str>) -> std::path::PathBuf {
        let root =
            std::env::temp_dir().join(format!("balise-front-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("frontend")).unwrap();
        let script = script.map_or(String::new(), |s| format!(r#""test":"{s}""#));
        std::fs::write(
            root.join("frontend/package.json"),
            format!(r#"{{"scripts":{{{script}}}}}"#),
        )
        .unwrap();
        root
    }

    #[test]
    fn a_vitest_command_alone_is_read() {
        let found = |text: Option<&str>| {
            let root = project("script", text);
            let found = script(&root);
            std::fs::remove_dir_all(&root).unwrap();
            found
        };
        assert_eq!(found(None), None);
        assert_eq!(
            found(Some("vitest run --passWithNoTests")),
            Some(Script::Vitest)
        );
        assert_eq!(found(Some("vitest")), Some(Script::Vitest));
        assert_eq!(
            found(Some("node --test src/lib/*.test.ts")),
            Some(Script::Other)
        );
        assert_eq!(found(Some("vitest run && node x.js")), Some(Script::Other));
    }

    #[test]
    fn test_files_are_searched_where_vitest_does() {
        let root = project("search", Some("vitest run"));
        let write = |path: &str| {
            let path = root.join("frontend").join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        };
        for path in [
            "node_modules/pkg/a.test.ts",
            "dist/a.test.js",
            ".cache/a.spec.ts",
            "src/test.ts",
            "src/a.test.json",
        ] {
            write(path);
        }
        assert!(!has_test_files(&root));
        assert_eq!(wanted(&root), None);
        write("scripts/price.spec.mjs");
        assert!(has_test_files(&root));
        assert_eq!(wanted(&root), Some(Script::Vitest));
        std::fs::remove_dir_all(&root).unwrap();
        // Another runner's files are not known.
        let root = project("search-other", Some("node --test"));
        assert_eq!(wanted(&root), Some(Script::Other));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_report_of_vitest_is_read() {
        let report = br#"{"numTotalTests":3,"startTime":1.5,"testResults":[
{"name":"/app/frontend/src/lib/a.test.ts","status":"failed","message":"","assertionResults":[
{"fullName":"credit rounds","status":"failed","duration":4.79,"failureMessages":["AssertionError: expected 1 to be 2\n    at /app/frontend/src/lib/a.test.ts:3:61\n    at file:///app/frontend/node_modules/x.js:1:1"]},
{"fullName":"credit ok","status":"passed","failureMessages":[]},
{"fullName":"credit later","status":"skipped","failureMessages":[]}]},
{"name":"/app/frontend/src/lib/b.test.ts","status":"failed","message":"Cannot find module './nope'","assertionResults":[]}]}"#;
        let run = Run::read(report).unwrap();
        assert_eq!(run.passed, 1);
        assert_eq!(
            run.failed,
            [
                (
                    "frontend/src/lib/a.test.ts > credit rounds".to_string(),
                    vec![
                        "AssertionError: expected 1 to be 2".to_string(),
                        "at frontend/src/lib/a.test.ts:3:61".to_string(),
                    ]
                ),
                (
                    "frontend/src/lib/b.test.ts".to_string(),
                    vec!["Cannot find module './nope'".to_string()]
                ),
            ]
        );
        assert!(
            run.said(Painter(false))
                .starts_with("✗ 2 of 3 front-end tests fail:")
        );
        let none = Run::read(br#"{"testResults":[]}"#).unwrap();
        assert_eq!(none.said(Painter(false)), "✓ 0 front-end tests pass");
        assert_eq!(Run::read(b"not a report"), None);
        // An error outside the tests fails the run.
        let outside = finished(Some(none), false, vec!["Unhandled Rejection".into()]);
        assert_eq!(outside.failed[0].0, WHOLE);
    }

    /// Without a `test` script nothing runs; the output of another runner is what is said.
    #[cfg(unix)]
    #[test]
    fn another_runner_is_said_by_its_output() {
        let run = |script: &str| {
            let mut command = Command::new("sh");
            command.args(["-c", script]);
            let mut shown = Vec::new();
            let (status, lines) = collected(command, Some(&mut shown), false).unwrap();
            assert!(!shown.is_empty());
            finished(None, status.success(), lines)
        };
        let failed = run("echo 'not ok 1 - a'; echo oops >&2; exit 1");
        assert_eq!(failed.failed.len(), 1);
        assert_eq!(failed.failed[0].1.len(), 2);
        let said = failed.said(Painter(false));
        assert!(
            said.contains("not ok 1 - a") && said.contains("oops"),
            "{said}"
        );
        let passed = run("echo 'ok 1 - a'");
        assert!(passed.failed.is_empty());
        assert!(passed.said(Painter(false)).contains("ok 1 - a"));
    }
}
