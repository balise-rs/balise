//! Commands answered by the app itself, built with `dev`, so that the answer is always the one
//! of the code as it is: `./app routes`, `./app why GET /orders/5`, `./app config check`.
//! Built and run on this machine with its Rust, or in the dev container without it.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

use balise_core::error_codes::{CLI0013, DEV0009, DEV0010};
use balise_core::json::Value;

use crate::dev::docker::{self, Compose};
use crate::{Context, Failure, project};

/// Exit code of the container's script when the app does not build.
const DOES_NOT_BUILD: i32 = 86;

/// What the app answered.
pub struct Answer {
    pub stdout: String,
    pub exit: i32,
    /// Set when it ran in the dev container: why it was slower.
    pub note: Option<&'static str>,
}

impl Answer {
    /// The answer as JSON, or the error it reports, which is the command's.
    pub fn json(&self, command: &str) -> Result<Value, Failure> {
        let last = self.stdout.trim().lines().last().unwrap_or_default();
        let value = balise_core::json::parse(last.as_bytes())
            .map_err(|_| does_not_answer(command, last))?;
        match Failure::from_json(&value) {
            Some(failure) => Err(failure),
            None => Ok(value),
        }
    }
}

/// Builds the app with `dev`, then runs it with `args`, for `balise <command>`.
pub fn ask(
    context: &mut Context,
    root: &Path,
    command: &str,
    args: &[&str],
) -> Result<Answer, Failure> {
    if context.machine.installed("cargo") {
        return ask_here(root, command, args);
    }
    if !context.machine.installed("docker") {
        return Err(Failure::problem(CLI0013, &[("command", command)], &[]));
    }
    ask_in_container(context, root, command, args, false)
}

/// [`ask`] for a command that uses the dev database: on PostgreSQL, the app runs in the dev
/// container, next to the database, started if needed.
pub fn ask_with_database(
    context: &mut Context,
    root: &Path,
    command: &str,
    args: &[&str],
) -> Result<Answer, Failure> {
    match project::uses_postgres(root) {
        true => ask_in_container(context, root, command, args, true),
        false => ask(context, root, command, args),
    }
}

/// Builds the app with `dev` in the dev container, then runs it with `args`; with
/// `database`, the dev database is started first.
pub fn ask_in_container(
    context: &mut Context,
    root: &Path,
    command: &str,
    args: &[&str],
    database: bool,
) -> Result<Answer, Failure> {
    let compose = Compose::new(root, context.machine, false)?;
    if database {
        compose.database_up(context.machine)?;
    }
    let running = compose.running(context.machine)?;
    let note = docker::note(running, context.machine);
    if let (true, Some(note)) = (context.interactive, note) {
        let _ = writeln!(context.output, "{note}");
    }
    let name = project::package_name(root).unwrap_or_default();
    let script = format!(
        r#"cargo build --features dev --quiet 2>/dev/null || exit {DOES_NOT_BUILD}; exec target/debug/{name} "$@""#
    );
    let (_, output) = compose.run_in(running, &script, args)?;
    if output.status.code() == Some(DOES_NOT_BUILD) {
        return Err(Failure::problem(
            DEV0009,
            &[("command", command)],
            &[("command", command)],
        ));
    }
    Ok(answer(root, output, note))
}

/// How the app's process is linked to this one's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    /// It reads and writes what this process does; `terminal` when all three are one.
    Passed { terminal: bool },
    /// It reads nothing, and what it writes is kept.
    Kept,
}

/// Builds the app with `dev` and runs a command of it, `args`, for `balise run`: from the
/// project's root, in the dev container when the database is PostgreSQL or this machine has
/// no Rust. What it writes is left as it is.
pub fn run_command(
    context: &mut Context,
    root: &Path,
    args: &[&str],
    stdio: Link,
) -> Result<Output, Failure> {
    const COMMAND: &str = "run";
    let postgres = project::uses_postgres(root);
    let here = !postgres && context.machine.installed("cargo");
    let mut command = if here {
        let built = Building::start(root).built(COMMAND)?;
        let mut command = Command::new(&built.binary);
        command.args(args).current_dir(root);
        command
    } else {
        if !context.machine.installed("docker") {
            return Err(Failure::problem(CLI0013, &[("command", COMMAND)], &[]));
        }
        let compose = Compose::new(root, context.machine, false)?;
        if postgres {
            compose.database_up(context.machine)?;
        }
        let running = compose.running(context.machine)?;
        if let (true, Some(note)) = (context.interactive, docker::note(running, context.machine)) {
            let _ = writeln!(context.output, "{note}");
        }
        let name = project::package_name(root).unwrap_or_default();
        // Built apart from the run, whose input is the command's.
        let build = format!(
            r#"cargo build --features dev --quiet 2>/dev/null </dev/null || exit {DOES_NOT_BUILD}"#
        );
        let (_, built) = compose.run_in(running, &build, &[])?;
        if !built.status.success() {
            return Err(does_not_build(COMMAND));
        }
        let script = format!(r#"exec target/debug/{name} "$@""#);
        match stdio {
            Link::Passed { terminal: true } => {
                compose.command_at_terminal(running, &script, args)?
            }
            // Without a terminal, `exec` leaves the command running in the container when
            // this process is interrupted, and it would commit: a container of its own is
            // passed the signal.
            _ => compose.command(false, &script, args)?,
        }
    };
    let ran = match stdio {
        Link::Passed { .. } => command.status().map(|status| Output {
            status,
            stdout: Vec::new(),
            stderr: Vec::new(),
        }),
        Link::Kept => command.stdin(Stdio::null()).output(),
    };
    ran.map_err(|error| does_not_answer(COMMAND, &error.to_string()))
}

fn does_not_build(command: &str) -> Failure {
    Failure::problem(DEV0009, &[("command", command)], &[("command", command)])
}

/// Builds the app with `dev` with this machine's cargo, then runs it with `args`.
pub fn ask_here(root: &Path, command: &str, args: &[&str]) -> Result<Answer, Failure> {
    Building::start(root).built(command)?.ask(command, args)
}

/// The app being built with `dev` with this machine's cargo, from [`start`](Self::start)
/// on: `balise check` builds it while clippy runs. Dropped, it waits for the build, so
/// that no build outlives the command.
pub struct Building {
    root: PathBuf,
    build: std::io::Result<Child>,
}

impl Building {
    pub fn start(root: &Path) -> Building {
        let build = Command::new("cargo")
            .args(["build", "--features", "dev", "--quiet"])
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        Building {
            root: root.to_path_buf(),
            build,
        }
    }

    /// Waits for the build: the app built, or why not.
    pub fn built(mut self, command: &str) -> Result<Built, Failure> {
        let status = match &mut self.build {
            Ok(child) => child.wait(),
            Err(error) => Err(std::io::Error::new(error.kind(), error.to_string())),
        };
        let status = status.map_err(|error| does_not_answer(command, &error.to_string()))?;
        if !status.success() {
            return Err(Failure::problem(
                DEV0009,
                &[("command", command)],
                &[("command", command)],
            ));
        }
        let name = project::package_name(&self.root).unwrap_or_default();
        let binary = project::target_dir(&self.root)
            .join("debug")
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        Ok(Built {
            root: self.root.clone(),
            binary,
        })
    }
}

impl Drop for Building {
    fn drop(&mut self) {
        if let Ok(child) = &mut self.build {
            let _ = child.wait();
        }
    }
}

/// The app built with `dev` on this machine, asked as many times as needed.
pub struct Built {
    root: PathBuf,
    binary: PathBuf,
}

impl Built {
    pub fn ask(&self, command: &str, args: &[&str]) -> Result<Answer, Failure> {
        run_built(&self.binary, &self.root, command, args)
    }
}

/// Runs the app already built at `binary` with `args`.
pub fn run_built(
    binary: &Path,
    root: &Path,
    command: &str,
    args: &[&str],
) -> Result<Answer, Failure> {
    let output = Command::new(binary)
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|error| does_not_answer(command, &error.to_string()))?;
    Ok(answer(root, output, None))
}

/// What the app answered, its locations relative to the project: in a workspace, the
/// compiler gave them from the workspace's root.
fn answer(root: &Path, output: Output, note: Option<&'static str>) -> Answer {
    Answer {
        stdout: project::local(root, String::from_utf8_lossy(&output.stdout).into_owned()),
        exit: output.status.code().unwrap_or(1),
        note,
    }
}

fn does_not_answer(command: &str, cause: &str) -> Failure {
    Failure::problem(DEV0010, &[("command", command), ("cause", cause)], &[])
}
