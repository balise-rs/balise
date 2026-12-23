//! Commands answered by the app itself, built with `dev`, so that the answer is always the one
//! of the code as it is: `./app routes`, `./app why GET /orders/5`, `./app config check`.
//! Built and run on this machine with its Rust, or in the dev container without it; see
//! [`runs_here`] for the commands that use the database.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

use balise_core::error_codes::{CLI0013, DEV0009, DEV0010, DEV0047};
use balise_core::json::Value;

use crate::dev::docker::{self, Compose};
use crate::tools::Machine;
use crate::{Context, Failure, project};

/// Exit code of the container's script when the app does not build.
const DOES_NOT_BUILD: i32 = 86;

/// What the app answered.
pub struct Answer {
    pub stdout: String,
    pub exit: i32,
    /// Where it ran, when that is worth saying: in the dev container without Rust, or with
    /// this machine's cargo on the database of `DATABASE_URL`.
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

/// What a command that ran with this machine's cargo on PostgreSQL says about it.
pub const HERE_NOTE: &str = "Ran with this machine's cargo, on the database of `DATABASE_URL`: the dev container cannot build this member of a workspace.";

/// Whether a command that uses the database runs with this machine's cargo. On SQLite, when
/// it has Rust. On PostgreSQL, in the dev container next to the database, unless that
/// container cannot build the project, `DATABASE_URL` names a database and this machine has
/// Rust. Asked once per command.
pub fn runs_here(root: &Path, machine: &dyn Machine) -> bool {
    let url = std::env::var_os("DATABASE_URL").is_some_and(|url| !url.is_empty());
    runs_here_with(root, machine, url)
}

fn runs_here_with(root: &Path, machine: &dyn Machine, url: bool) -> bool {
    let chosen =
        !project::uses_postgres(root) || (url && project::builds_in_a_container(root).is_err());
    chosen && machine.installed("cargo")
}

/// [`ask`] for a command that uses the dev database: on PostgreSQL, the app runs in the dev
/// container, next to the database, started if needed, or `here`, as [`runs_here`] says.
pub fn ask_with_database(
    context: &mut Context,
    root: &Path,
    command: &str,
    args: &[&str],
    here: bool,
) -> Result<Answer, Failure> {
    match (project::uses_postgres(root), here) {
        (true, true) => Ok(Answer {
            note: Some(HERE_NOTE),
            ..ask_here(root, command, args)?
        }),
        (true, false) => ask_in_container(context, root, command, args, true),
        (false, _) => ask(context, root, command, args),
    }
}

/// `DEV0047` unless the database the app connects to is on this machine: for `seed`, which
/// empties it. The address is read as the app reads it, from the same variables and files,
/// and only its host is ever named.
pub fn empties_this_machine_only(root: &Path) -> Result<(), Failure> {
    let variables: Vec<(String, String)> = std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect();
    on_this_machine(root, variables)
}

fn on_this_machine(root: &Path, mut variables: Vec<(String, String)>) -> Result<(), Failure> {
    // The app runs from the project's folder: a relative `…_FILE` is read from there.
    for (name, value) in &mut variables {
        if name.ends_with("DATABASE_URL_FILE") {
            *value = root.join(&*value).display().to_string();
        }
    }
    let unreadable = "the host of the database's address cannot be read".to_string();
    let refused = |cause: &str| Failure::problem(DEV0047, &[("cause", cause)], &[]);
    let config = match project::loaded(root, &variables) {
        Ok(config) => config,
        Err(mut events) => {
            return Err(match events.first().is_some_and(|e| e.code.is_some()) {
                true => Failure::from_event(events.remove(0)),
                false => refused("the app's configuration cannot be read"),
            });
        }
    };
    let Some(url) = config.module("database.url") else {
        return Err(refused(&unreadable));
    };
    balise_orm::database_on_this_machine(url).map_err(|host| match host {
        Some(host) => refused(&format!("this one is on `{host}`, not this machine")),
        None => refused(&unreadable),
    })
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
/// project's root, with this machine's cargo or in the dev container, as [`runs_here`] says.
/// What it writes is left as it is.
pub fn run_command(
    context: &mut Context,
    root: &Path,
    args: &[&str],
    stdio: Link,
) -> Result<Output, Failure> {
    const COMMAND: &str = "run";
    let postgres = project::uses_postgres(root);
    let here = runs_here(root, context.machine);
    if here && postgres {
        // `balise run seed dev` empties the database as `balise seed dev` does.
        if let ["seed", _] = args {
            empties_this_machine_only(root)?;
        }
        if context.interactive {
            let _ = writeln!(context.output, "{HERE_NOTE}");
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    struct Rust(bool);

    impl Machine for Rust {
        fn installed(&self, _: &str) -> bool {
            self.0
        }
        fn docker_running(&self) -> bool {
            false
        }
        fn os(&self) -> String {
            "Linux".into()
        }
        fn run(&self, _: &str, _: &[&str], _: &Path) -> Result<(), String> {
            Ok(())
        }
        fn output(
            &self,
            _: &str,
            _: &[&str],
            _: &Path,
            _: &[(String, String)],
        ) -> Result<String, String> {
            Ok(String::new())
        }
    }

    fn project(name: &str, dependencies: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("balise-app-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let manifest = format!("[package]\nname = \"app\"\n\n[dependencies]\n{dependencies}");
        std::fs::write(root.join("Cargo.toml"), manifest).unwrap();
        std::fs::write(
            root.join("balise.toml"),
            "[database]\nengine = \"postgres\"\n",
        )
        .unwrap();
        root
    }

    #[test]
    fn a_project_alone_on_postgres_stays_in_the_container() {
        let postgres = "balise = { version = \"0.1\", features = [\"postgres\"] }\n";
        let alone = project("alone", postgres);
        assert!(!runs_here_with(&alone, &Rust(true), true));
        let member = project(
            "member",
            &format!("{postgres}shared = {{ path = \"../shared\" }}\n"),
        );
        assert!(runs_here_with(&member, &Rust(true), true));
        assert!(!runs_here_with(&member, &Rust(true), false));
        assert!(!runs_here_with(&member, &Rust(false), true));
        let sqlite = project("sqlite", "balise = \"0.1\"\n");
        assert!(runs_here_with(&sqlite, &Rust(true), false));
        for root in [alone, member, sqlite] {
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn seed_refuses_a_database_elsewhere_as_the_app_reads_it() {
        let root = project("guard", "");
        std::fs::write(root.join("url"), "postgres://u:pw@db.example.com/app\n").unwrap();
        std::fs::write(root.join("local"), "postgres://u:pw@localhost/app\n").unwrap();
        let check = |variables: &[(&str, &str)]| {
            let variables = variables
                .iter()
                .map(|(n, v)| (n.to_string(), v.to_string()))
                .collect();
            on_this_machine(&root, variables).map_err(|failure| failure.report())
        };
        let local = "postgres://u:pw@localhost:5432/app";
        let away = "postgres://u:s3cret@db.example.com:5432/app";
        assert_eq!(check(&[("DATABASE_URL", local)]), Ok(()));
        let refused = check(&[("DATABASE_URL", away)]).unwrap_err();
        assert!(refused.starts_with("DEV0047"), "{refused}");
        assert!(refused.contains("`db.example.com`"), "{refused}");
        assert!(!refused.contains("s3cret"), "{refused}");
        // `BALISE_DATABASE_URL` wins, as in the app.
        let both = [("DATABASE_URL", local), ("BALISE_DATABASE_URL", away)];
        assert!(check(&both).is_err());
        let both = [("DATABASE_URL", away), ("BALISE_DATABASE_URL", local)];
        assert_eq!(check(&both), Ok(()));
        // A file the variable names, from the project's folder.
        let file = [("BALISE_DATABASE_URL_FILE", "url"), ("DATABASE_URL", local)];
        assert!(check(&file).is_err());
        assert_eq!(check(&[("DATABASE_URL_FILE", "local")]), Ok(()));
        // What the app would refuse is refused too.
        for variables in [
            &[("DATABASE_URL", "not a url")][..],
            &[("DATABASE_URL", "sqlite://data.db")],
            &[("DATABASE_URL", local), ("DATABASE_URL_FILE", "local")],
            &[("DATABASE_URL_FILE", "nothing")],
            &[],
        ] {
            let refused = check(variables).unwrap_err();
            assert!(!refused.contains("s3cret"), "{refused}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
