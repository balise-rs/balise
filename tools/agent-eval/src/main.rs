//! The agent evaluation of a version of Balise: `just eval [options]`.
//!
//! Each task of `tasks/` runs headless with each model, on a project `balise new` just made:
//! `claude -p`, the project's own `CLAUDE.md`, `.claude/settings.json` and `.mcp.json`, none
//! of the settings of the person who runs it. What the agent did is kept: its transcript,
//! condensed; the diff; `balise check` and `balise test` after it; the dev journal. Then an
//! agent reads each run (`reader.md`) and writes its findings, and the findings of every run
//! in one summary (`summary.md`). Nothing is scored: the reading is what counts.
//!
//! The runs go to `~/.local/share/balise-evals/<version>-<time>/`, out of any repository: an
//! agent there reads no `CLAUDE.md` but the project's.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use balise_core::json::{self, Number, Value};

/// What a run of the evaluation agent may do besides what the project's settings allow: edit
/// its files, read around, run cargo and the app. Anything else is refused without asking.
const ALLOWED: &[&str] = &[
    "Read",
    "Edit",
    "Write",
    "Glob",
    "Grep",
    "TodoWrite",
    "mcp__balise",
    "Bash(balise:*)",
    "Bash(cargo:*)",
    "Bash(curl:*)",
    "Bash(ls:*)",
    "Bash(cat:*)",
    "Bash(head:*)",
    "Bash(tail:*)",
    "Bash(grep:*)",
    "Bash(find:*)",
    "Bash(git status:*)",
    "Bash(git diff:*)",
    "Bash(git log:*)",
    "Bash(mkdir:*)",
    "Bash(pnpm:*)",
    // How agents edit files when they choose to, which a person would accept.
    "Bash(python3:*)",
    "Bash(sed:*)",
    // What a person would let through in a compound command without a second thought.
    "Bash(echo:*)",
    "Bash(printf:*)",
    "Bash(sleep:*)",
    "Bash(which:*)",
    "Bash(file:*)",
    "Bash(uname:*)",
    "Bash(wc:*)",
    "Bash(sort:*)",
    "Bash(uniq:*)",
    "Bash(cut:*)",
    "Bash(tr:*)",
    "Bash(jq:*)",
    "Bash(timeout:*)",
    "Bash(test:*)",
];

/// What the reader may do: read the run, nothing else.
const READER_ALLOWED: &[&str] = &["Read", "Glob", "Grep"];

/// The port of the first run's app; each run takes the next one, away from the usual 3000.
const FIRST_PORT: u16 = 3470;

struct Args {
    version: Option<String>,
    tasks: Vec<String>,
    models: Vec<String>,
    reader: String,
    budget: f64,
    minutes: u64,
    read: Option<PathBuf>,
    /// A long session runs with Opus too: most of an evaluation's cost for little it alone shows.
    long: bool,
}

const USAGE: &str = "usage: just eval [--version VERSION] [--tasks NAME,...] [--models MODEL,...] \
[--reader MODEL] [--budget USD] [--minutes N] [--read DIR] [--long]

  --version  a published version, its CLI installed from crates.io; the local checkout otherwise
  --tasks    the tasks of tools/agent-eval/tasks/ to run: all of them by default
  --models   the models each task runs with: opus,haiku by default
  --reader   the model that reads the runs: opus by default
  --budget   the most a prompt may spend, in US dollars: 10 by default
  --minutes  the most a prompt may take: 60 by default
  --read     read again the runs of an earlier evaluation, without running them
  --long     a long session runs with Opus too, which costs most of an evaluation: with the
             other models only by default";

fn main() {
    let args = match parse(std::env::args().skip(1).collect()) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    if let Err(message) = evaluate(args) {
        eprintln!("error: {message}");
        std::process::exit(1);
    }
}

fn parse(args: Vec<String>) -> Result<Args, String> {
    let mut parsed = Args {
        version: None,
        tasks: Vec::new(),
        models: vec!["opus".into(), "haiku".into()],
        reader: "opus".into(),
        budget: 10.0,
        minutes: 60,
        read: None,
        long: false,
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        let list = |text: String| text.split(',').map(str::to_string).collect();
        match arg.as_str() {
            "--version" => parsed.version = Some(value()?),
            "--tasks" => parsed.tasks = list(value()?),
            "--models" => parsed.models = list(value()?),
            "--reader" => parsed.reader = value()?,
            "--budget" => parsed.budget = value()?.parse().map_err(|_| "--budget: a number")?,
            "--minutes" => parsed.minutes = value()?.parse().map_err(|_| "--minutes: a number")?,
            "--read" => parsed.read = Some(value()?.into()),
            "--long" => parsed.long = true,
            "--help" => return Err("The agent evaluation of a version of Balise.".into()),
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    Ok(parsed)
}

/// The repository: this tool is `tools/agent-eval` in it.
fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn evaluate(args: Args) -> Result<(), String> {
    let repo = fs::canonicalize(repository()).map_err(|e| e.to_string())?;
    let tasks = tasks(&repo, &args.tasks)?;
    let root = match &args.read {
        Some(dir) => dir.clone(),
        None => {
            let label = match &args.version {
                Some(version) => version.clone(),
                None => checkout_label(&repo),
            };
            let home = std::env::var("HOME").map_err(|_| "HOME is not set")?;
            let started = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs();
            Path::new(&home)
                .join(".local/share/balise-evals")
                .join(format!("{label}-{started}"))
        }
    };
    let runs = root.join("runs");
    if args.read.is_none() {
        fs::create_dir_all(&runs).map_err(|e| format!("{}: {e}", runs.display()))?;
        let bin = cli(&repo, &root, args.version.as_deref())?;
        let mut port = FIRST_PORT;
        for task in &tasks {
            for model in &args.models {
                if !runs_with(task, model, args.long) {
                    println!("== {} with {model}: left out, `--long` runs it", task.name);
                    continue;
                }
                let dir = runs.join(format!("{}-{model}", task.name));
                println!("== {} with {model}", task.name);
                let started = Instant::now();
                match run(&args, &repo, &bin, task, model, &dir, port) {
                    Ok(summary) => println!("   {summary}, {:.0} min", minutes(started)),
                    Err(message) => println!("   failed: {message}"),
                }
                port += 1;
            }
        }
    }
    let mut read = Vec::new();
    for dir in dirs(&runs)? {
        println!("== reading {}", name(&dir));
        match reader(&repo, &args.reader, &dir) {
            Ok(()) => read.push(dir),
            Err(message) => println!("   failed: {message}"),
        }
    }
    summarize(&repo, &args.reader, &root, &read)?;
    println!("\n{}", root.join("summary.md").display());
    Ok(())
}

/// A task: a file of `tasks/`, its prompts separated by lines `---`, sent one after the
/// other in one session.
struct Task {
    name: String,
    prompts: Vec<String>,
    text: String,
}

/// Whether `task` runs with `model`: a long session, several prompts, runs with Opus only
/// with `--long`.
fn runs_with(task: &Task, model: &str, long: bool) -> bool {
    long || task.prompts.len() < 2 || !model.contains("opus")
}

fn tasks(repo: &Path, only: &[String]) -> Result<Vec<Task>, String> {
    let dir = repo.join("tools/agent-eval/tasks");
    let mut tasks = Vec::new();
    for path in markdown(&dir)? {
        let name = path.file_stem().unwrap().to_string_lossy().to_string();
        if !only.is_empty() && !only.contains(&name) {
            continue;
        }
        let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        // The lines before the first `---` say what the task looks for: for the reader only.
        let mut parts = text.split("\n---\n").map(str::trim);
        parts.next();
        let prompts: Vec<String> = parts
            .map(str::to_string)
            .filter(|p| !p.is_empty())
            .collect();
        if prompts.is_empty() {
            return Err(format!("{}: no prompt after a `---` line", path.display()));
        }
        tasks.push(Task {
            name,
            prompts,
            text,
        });
    }
    if let Some(unknown) = only
        .iter()
        .find(|name| !tasks.iter().any(|t| &t.name == *name))
    {
        return Err(format!("no task `{unknown}` in {}", dir.display()));
    }
    Ok(tasks)
}

/// The commit of the checkout, `-dirty` when it has changes.
fn checkout_label(repo: &Path) -> String {
    let commit = output(
        Command::new("git")
            .args(["rev-parse", "--short", "HEAD"])
            .current_dir(repo),
    )
    .unwrap_or_else(|_| "checkout".into());
    let dirty = output(
        Command::new("git")
            .args(["status", "--porcelain"])
            .current_dir(repo),
    )
    .is_ok_and(|status| !status.is_empty());
    match dirty {
        true => format!("{commit}-dirty"),
        false => commit,
    }
}

/// The folder whose `balise` the agent runs: the CLI of the checkout, built, or of the
/// version, installed from crates.io.
fn cli(repo: &Path, root: &Path, version: Option<&str>) -> Result<PathBuf, String> {
    let bin = root.join("bin");
    fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
    let built = match version {
        None => {
            println!("== building the CLI of the checkout");
            status(
                Command::new("cargo")
                    .args(["build", "--release", "--quiet", "-p", "balise-cli"])
                    .current_dir(repo),
            )?;
            repo.join("target/release/balise-cli")
        }
        Some(version) => {
            println!("== installing balise-cli {version}");
            let cli = root.join("cli");
            status(
                Command::new("cargo")
                    .args(["install", "--quiet", "--locked", "balise-cli"])
                    .args(["--version", &format!("={version}"), "--root"])
                    .arg(&cli),
            )?;
            cli.join("bin/balise-cli")
        }
    };
    std::os::unix::fs::symlink(&built, bin.join("balise")).map_err(|e| e.to_string())?;
    Ok(bin)
}

/// One task with one model: the project made, the prompts sent, what is left recorded.
fn run(
    args: &Args,
    repo: &Path,
    bin: &Path,
    task: &Task,
    model: &str,
    dir: &Path,
    port: u16,
) -> Result<String, String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    fs::write(dir.join("task.md"), &task.text).map_err(|e| e.to_string())?;
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    // Named after its port: compose names its containers and volumes after the folder, and a
    // run must not find another's database.
    let name = format!("shop{port}");
    let mut new = Command::new("balise");
    new.args(["new", &name, "--front", "react", "--no-input"]);
    if args.version.is_none() {
        new.arg("--balise-path").arg(repo);
    }
    status(new.current_dir(dir).env("PATH", &path))?;
    let project = dir.join(&name);
    // Given explicitly: the permissions of a folder never opened in Claude Code are ignored
    // until someone trusts it, and the run must have the project's.
    let settings = project.join(".claude/settings.json");
    let git = |args: &[&str]| {
        status(
            Command::new("git")
                .args(["-c", "user.name=eval", "-c", "user.email=eval@localhost"])
                .args(args)
                .current_dir(&project),
        )
    };
    git(&["add", "--all"])?;
    git(&[
        "commit",
        "--quiet",
        "--message",
        "the project balise new made",
    ])?;

    let session = fs::read_to_string("/proc/sys/kernel/random/uuid")
        .map_err(|e| e.to_string())?
        .trim()
        .to_string();
    let mut transcript = String::new();
    let mut totals = Totals::default();
    for (i, prompt) in task.prompts.iter().enumerate() {
        let _ = writeln!(transcript, "# Prompt {}\n\n{prompt}\n", i + 1);
        let mut claude = Command::new("claude");
        claude
            .args([
                "-p",
                prompt,
                "--model",
                model,
                "--output-format",
                "stream-json",
                "--verbose",
            ])
            .args([
                "--permission-mode",
                "dontAsk",
                "--setting-sources",
                "project,local",
            ])
            .arg("--settings")
            .arg(&settings)
            // The project's MCP server only: not the connectors of the account that runs it.
            .arg("--strict-mcp-config")
            .arg("--mcp-config")
            .arg(project.join(".mcp.json"))
            .arg("--max-budget-usd")
            .arg(args.budget.to_string())
            .arg("--allowedTools")
            .args(ALLOWED);
        match (task.prompts.len(), i) {
            (1, _) => claude.arg("--no-session-persistence"),
            (_, 0) => claude.args(["--session-id", &session]),
            _ => claude.args(["--resume", &session]),
        };
        let stream = dir.join(format!("stream-{}.jsonl", i + 1));
        let ended = timed(
            claude
                .current_dir(&project)
                .env("PATH", &path)
                .env("BALISE_PORT", port.to_string())
                .env("ENABLE_CLAUDEAI_MCP_SERVERS", "false")
                .stdin(Stdio::null())
                .stdout(fs::File::create(&stream).map_err(|e| e.to_string())?)
                .stderr(fs::File::create(dir.join("claude.log")).map_err(|e| e.to_string())?),
            Duration::from_secs(args.minutes * 60),
        )?;
        if !ended {
            let _ = writeln!(transcript, "**Stopped after {} minutes.**\n", args.minutes);
        }
        let text = fs::read_to_string(&stream).unwrap_or_default();
        condense(&text, &mut transcript, &mut totals);
    }
    fs::write(dir.join("transcript.md"), &transcript).map_err(|e| e.to_string())?;

    // What is left: the diff, then the checks and the tests the agent should have left green.
    let _ = git(&["add", "--all"]);
    let diff = output(
        Command::new("git")
            .args(["diff", "--cached", "HEAD"])
            .current_dir(&project),
    )
    .unwrap_or_default();
    fs::write(dir.join("diff.patch"), diff).map_err(|e| e.to_string())?;
    for (file, command) in [("check.txt", "check"), ("test.txt", "test")] {
        let out = Command::new("balise")
            .args([command, "--no-input"])
            .current_dir(&project)
            .env("PATH", &path)
            .env("BALISE_PORT", port.to_string())
            .output();
        let text = match out {
            Ok(out) => format!(
                "exit {}\n{}{}",
                out.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
            Err(error) => error.to_string(),
        };
        fs::write(dir.join(file), text).map_err(|e| e.to_string())?;
    }
    // The dev environment, its volumes included: each run compiles from nothing.
    let _ = Command::new("balise")
        .args(["dev", "stop", "--volumes", "--no-input"])
        .current_dir(&project)
        .env("PATH", &path)
        .output();
    let _ = Command::new("docker")
        .args(["image", "rm", &format!("{name}-app")])
        .output();
    // The builds of `balise check` and `balise test`, about a gigabyte: the reader reads the
    // code, the diff and the outputs, never them.
    let _ = fs::remove_dir_all(project.join("target"));
    let summary = totals.summary();
    fs::write(dir.join("run.txt"), format!("{summary}\n")).map_err(|e| e.to_string())?;
    Ok(summary)
}

/// What the stream of each prompt said at its end.
#[derive(Default)]
struct Totals {
    cost: f64,
    turns: u64,
    tools: u64,
    tool_errors: u64,
    errors: u64,
}

impl Totals {
    fn summary(&self) -> String {
        format!(
            "{:.2} USD, {} turns, {} tool calls ({} refused or failed){}",
            self.cost,
            self.turns,
            self.tools,
            self.tool_errors,
            match self.errors {
                0 => String::new(),
                n => format!(", {n} prompt(s) ended in error"),
            }
        )
    }
}

/// The stream of `claude -p` as a transcript a reader goes through: what the agent said,
/// each tool it called with its input, the start of each result.
fn condense(stream: &str, out: &mut String, totals: &mut Totals) {
    for line in stream.lines() {
        let Ok(event) = json::parse(line.as_bytes()) else {
            continue;
        };
        match text(&event, "type") {
            "assistant" | "user" => {
                let Some(Value::Array(content)) =
                    get(&event, "message").and_then(|m| get(m, "content"))
                else {
                    continue;
                };
                for part in content {
                    match text(part, "type") {
                        "text" => {
                            let _ = writeln!(out, "{}\n", text(part, "text").trim());
                        }
                        "tool_use" => {
                            totals.tools += 1;
                            let mut input = String::new();
                            if let Some(value) = get(part, "input") {
                                json::write_value(&mut input, value);
                            }
                            let _ = writeln!(
                                out,
                                "**{}** `{}`\n",
                                text(part, "name"),
                                clip(&input, 3000)
                            );
                        }
                        "tool_result" => {
                            let failed = matches!(get(part, "is_error"), Some(Value::Bool(true)));
                            totals.tool_errors += u64::from(failed);
                            let result = match get(part, "content") {
                                Some(Value::String(text)) => text.clone(),
                                Some(Value::Array(parts)) => parts
                                    .iter()
                                    .map(|p| text(p, "text"))
                                    .collect::<Vec<_>>()
                                    .join("\n"),
                                _ => String::new(),
                            };
                            let label = if failed { "error" } else { "result" };
                            let quoted = clip(&result, 2000).replace('\n', "\n> ");
                            let _ = writeln!(out, "> {label}: {quoted}\n");
                        }
                        _ => {}
                    }
                }
            }
            "result" => {
                totals.cost += number(get(&event, "total_cost_usd"));
                totals.turns += number(get(&event, "num_turns")) as u64;
                let failed = matches!(get(&event, "is_error"), Some(Value::Bool(true)));
                totals.errors += u64::from(failed);
                let _ = writeln!(
                    out,
                    "*End of the prompt: {}, {:.2} USD, {} turns, {:.0} s.*\n",
                    text(&event, "subtype"),
                    number(get(&event, "total_cost_usd")),
                    number(get(&event, "num_turns")),
                    number(get(&event, "duration_ms")) / 1000.0
                );
            }
            _ => {}
        }
    }
}

/// An agent reads the run of `dir` and writes `findings.md` there.
fn reader(repo: &Path, model: &str, dir: &Path) -> Result<(), String> {
    let instructions =
        fs::read_to_string(repo.join("tools/agent-eval/reader.md")).map_err(|e| e.to_string())?;
    // Copied once the run is over: the agent never sees it.
    entries(repo, dir)?;
    let findings = ask(model, dir, &instructions)?;
    fs::write(dir.join("findings.md"), findings).map_err(|e| e.to_string())
}

/// The findings of every run, read together: `summary.md`.
fn summarize(repo: &Path, model: &str, root: &Path, read: &[PathBuf]) -> Result<(), String> {
    if read.is_empty() {
        return Err("no run was read".into());
    }
    let mut instructions =
        fs::read_to_string(repo.join("tools/agent-eval/summary.md")).map_err(|e| e.to_string())?;
    entries(repo, root)?;
    instructions.push_str("\nThe runs:\n");
    for dir in read {
        let run = fs::read_to_string(dir.join("run.txt")).unwrap_or_default();
        let _ = writeln!(
            instructions,
            "- `runs/{}/findings.md`: {}",
            name(dir),
            run.trim()
        );
    }
    let summary = ask(model, root, &instructions)?;
    fs::write(root.join("summary.md"), summary).map_err(|e| e.to_string())
}

/// The open entries of the log of alternatives the readers look for, in `dir`.
fn entries(repo: &Path, dir: &Path) -> Result<(), String> {
    fs::copy(
        repo.join("tools/agent-eval/entries.md"),
        dir.join("entries.md"),
    )
    .map(|_| ())
    .map_err(|e| format!("entries.md: {e}"))
}

/// What a reader answers to `prompt` in `dir`, able to read there only.
fn ask(model: &str, dir: &Path, prompt: &str) -> Result<String, String> {
    let out = Command::new("claude")
        .args(["-p", prompt, "--model", model, "--output-format", "text"])
        .args(["--permission-mode", "dontAsk", "--setting-sources", "local"])
        .args(["--no-session-persistence", "--strict-mcp-config"])
        .arg("--allowedTools")
        .args(READER_ALLOWED)
        .current_dir(dir)
        .env("ENABLE_CLAUDEAI_MCP_SERVERS", "false")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("claude: {e}"))?;
    match out.status.success() {
        true => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
        false => Err(format!(
            "claude: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
    }
}

/// Runs `command` for `limit` at most: whether it ended by itself.
fn timed(command: &mut Command, limit: Duration) -> Result<bool, String> {
    let mut child = command.spawn().map_err(|e| format!("claude: {e}"))?;
    let start = Instant::now();
    loop {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            return Ok(true);
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn status(command: &mut Command) -> Result<(), String> {
    let out = command.output().map_err(|e| format!("{command:?}: {e}"))?;
    match out.status.success() {
        true => Ok(()),
        false => Err(format!(
            "{:?} failed:\n{}{}",
            command.get_program(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )),
    }
}

fn output(command: &mut Command) -> Result<String, String> {
    let out = command.output().map_err(|e| e.to_string())?;
    match out.status.success() {
        true => Ok(String::from_utf8_lossy(&out.stdout).trim().to_string()),
        false => Err(String::from_utf8_lossy(&out.stderr).into_owned()),
    }
}

/// The folders of `dir`, by name.
fn dirs(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut found: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    found.sort();
    Ok(found)
}

/// The Markdown files of `dir`, by name.
fn markdown(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut found: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "md"))
        .collect();
    found.sort();
    Ok(found)
}

fn name(dir: &Path) -> String {
    dir.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn minutes(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() / 60.0
}

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    match get(value, key) {
        Some(Value::String(text)) => text,
        _ => "",
    }
}

fn number(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(Number::Integer(n))) => *n as f64,
        Some(Value::Number(Number::Unsigned(n))) => *n as f64,
        Some(Value::Number(Number::Float(n))) => *n,
        _ => 0.0,
    }
}

/// `text` cut to `max` characters, saying how much was left out.
fn clip(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let kept: String = text.chars().take(max).collect();
    format!("{kept}… ({} characters more)", count - max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_is_condensed_and_counted() {
        let stream = [
            r#"{"type":"system","subtype":"init"}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Checking."},{"type":"tool_use","name":"Bash","input":{"command":"balise check"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","is_error":true,"content":"denied"}]}}"#,
            r#"{"type":"result","subtype":"success","total_cost_usd":0.25,"num_turns":3,"duration_ms":4000,"is_error":false}"#,
        ]
        .join("\n");
        let mut out = String::new();
        let mut totals = Totals::default();
        condense(&stream, &mut out, &mut totals);
        assert!(out.contains("Checking."), "{out}");
        assert!(
            out.contains(r#"**Bash** `{"command":"balise check"}`"#),
            "{out}"
        );
        assert!(out.contains("> error: denied"), "{out}");
        assert_eq!(
            totals.summary(),
            "0.25 USD, 3 turns, 1 tool calls (1 refused or failed)"
        );
    }

    #[test]
    fn every_task_has_a_prompt() {
        let repo = fs::canonicalize(repository()).unwrap();
        let tasks = tasks(&repo, &[]).unwrap();
        assert!(tasks.len() >= 5, "{}", tasks.len());
        assert!(tasks.iter().any(|t| t.prompts.len() > 1), "a long session");
    }

    #[test]
    fn a_long_session_runs_with_opus_only_when_asked() {
        let repo = fs::canonicalize(repository()).unwrap();
        let tasks = tasks(&repo, &[]).unwrap();
        let long = tasks.iter().find(|t| t.prompts.len() > 1).unwrap();
        let short = tasks.iter().find(|t| t.prompts.len() == 1).unwrap();
        assert!(!runs_with(long, "opus", false));
        assert!(runs_with(long, "opus", true));
        assert!(runs_with(long, "haiku", false));
        assert!(runs_with(short, "opus", false));
        assert!(parse(vec!["--long".into()]).unwrap().long);
    }
}
