//! `balise dev` in Docker. The project's `compose.yaml` runs the supervisor (`balise dev
//! --inside`) in a container; this side checks Docker and the port, gives compose what it
//! derives from the configuration, and relays the container's logs.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

use balise_core::config::SETTINGS;
use balise_core::config::load::variable_name;
use balise_core::error_codes::{DEV0004, DEV0005, DEV0006, DEV0007, DEV0040, DEV0044};
use balise_core::router::HEALTH_PATHS;

use balise_core::json;

use crate::check::Checked;
use crate::tools::{DOCKER, Machine};
use crate::{Failure, project};

/// How much longer than `shutdown.timeout` Docker waits before it kills the container: the
/// supervisor's own margin, and the time it takes to stop.
const STOP_MARGIN: Duration = Duration::from_secs(5);

/// The service of `compose.yaml` that runs the app.
const SERVICE: &str = "app";
/// The service of the dev database, on PostgreSQL.
const DATABASE: &str = "db";
/// The user and the database `compose.yaml` creates in it.
const DATABASE_USER: &str = "balise";
const DATABASE_NAME: &str = "app";
/// The headless browser of `balise page`, and the port of its DevTools.
const BROWSER: &str = "browser";
const BROWSER_PORT: &str = "9222";

/// How long a command waits for a container that a stop is still removing, and how often it
/// looks.
const REMOVAL_LIMIT: Duration = Duration::from_secs(30);
const REMOVAL_POLL: Duration = Duration::from_millis(500);

/// How long a command waits for a database that recovers from an unclean stop (PostgreSQL
/// replays its write-ahead log for 10 to 60 s), polled at `REMOVAL_POLL`.
const RECOVERY_LIMIT: Duration = Duration::from_secs(120);

/// How much of compose's standard error a failure keeps: its last lines, bounded.
const TAIL_LINES: usize = 20;
const TAIL_BYTES: usize = 4096;

/// The project's dev environment in Docker.
pub struct Compose {
    root: PathBuf,
    port: u16,
    api_base: String,
    /// The variables `compose.yaml` reads, derived from the configuration.
    variables: Vec<(String, String)>,
    /// The image is known to be up to date: a temporary container does not build it first.
    built: bool,
    /// How often, and how long, to look at a container that is being removed.
    patience: (Duration, Duration),
    recovery_limit: Duration,
}

/// The state of a service of `compose.yaml`, read from `docker compose ps`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceStatus {
    pub name: String,
    pub state: String,
    pub healthy: bool,
}

/// An extra service of `compose.yaml` that has a `build:` section, resolved by compose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extra {
    pub name: String,
    pub context: String,
    pub dockerfile: Option<String>,
    pub target: Option<String>,
    pub args: Vec<(String, Option<String>)>,
    pub image: Option<String>,
}

impl Compose {
    /// Checks that Docker answers, and reads what compose needs from the project at `root`.
    pub fn new(root: &Path, machine: &dyn Machine, color: bool) -> Result<Compose, Failure> {
        if !machine.installed(DOCKER.program) {
            return Err(Failure::problem(DEV0004, &[], &[]));
        }
        if !machine.docker_running() {
            return Err(Failure::problem(DEV0005, &[], &[]));
        }
        // The port can come from this machine's variables, as outside Docker: compose gives
        // it to the container. No other variable of this machine reaches it.
        let config = project::config(root, &port_variables());
        let grace = config.shutdown_timeout + STOP_MARGIN;
        let mut variables = vec![
            ("BALISE_VERSION", env!("CARGO_PKG_VERSION").to_string()),
            ("BALISE_DEV_PORT", config.port.to_string()),
            ("BALISE_DEV_STOP_GRACE", format!("{}ms", grace.as_millis())),
            ("BALISE_DEV_USER", user()),
        ];
        let mut written = variables.clone();
        written.extend(compose_files(root));
        write_env(root, &written);
        // The `target` volume is mounted at `target/` of the project: missing, Docker would
        // create it as root, and nothing built on this machine could write there.
        let _ = std::fs::create_dir_all(root.join("target"));
        if color {
            variables.push(("CLICOLOR_FORCE", "1".to_string()));
        }
        Ok(Compose {
            root: root.to_path_buf(),
            port: config.port,
            api_base: config.api_base(),
            variables: variables
                .into_iter()
                .map(|(name, value)| (name.to_string(), value))
                .collect(),
            built: false,
            patience: (REMOVAL_POLL, REMOVAL_LIMIT),
            recovery_limit: RECOVERY_LIMIT,
        })
    }

    /// Says the image of the dev container exists: a temporary container then starts from it
    /// without `compose build`, which takes a second even with nothing to build.
    pub fn assume_built(mut self) -> Compose {
        self.built = true;
        self
    }

    /// How often, and for how long, a command looks at a container a stop is still removing.
    #[cfg(test)]
    fn with_patience(mut self, poll: Duration, limit: Duration) -> Compose {
        self.patience = (poll, limit);
        self.recovery_limit = limit;
        self
    }

    /// Where the API answers on this machine.
    pub fn url(&self) -> String {
        format!("{}{}", self.origin(), self.api_base)
    }

    /// Where the app answers on this machine: its pages, with a front end.
    pub fn origin(&self) -> String {
        format!("http://localhost:{}", self.port)
    }

    /// Takes the port the running container publishes: the one it was started with, which
    /// the variables of this command may not say.
    pub fn attach(&mut self, machine: &dyn Machine) {
        let args = ["compose", "ps", "--format", "json", SERVICE];
        let Ok(text) = machine.output("docker", &args, &self.root, &self.variables) else {
            return;
        };
        if let Some(port) = text.lines().find_map(published_port) {
            self.port = port;
        }
    }

    /// Whether the app's container runs.
    pub fn running(&self, machine: &dyn Machine) -> Result<bool, Failure> {
        let args = ["compose", "ps", "--status", "running", "--quiet", SERVICE];
        let ids = machine
            .output("docker", &args, &self.root, &self.variables)
            .map_err(|cause| failed("ps", &cause))?;
        Ok(!ids.trim().is_empty())
    }

    /// Whether the image of the dev container is built: a temporary container then starts
    /// without a build of minutes.
    pub fn built(&self, machine: &dyn Machine) -> bool {
        let args = ["compose", "config", "--images", SERVICE];
        let Ok(images) = machine.output("docker", &args, &self.root, &self.variables) else {
            return false;
        };
        let Some(image) = images.lines().map(str::trim).find(|l| !l.is_empty()) else {
            return false;
        };
        let inspect = ["image", "inspect", "--format", "{{.Id}}", image];
        machine
            .output("docker", &inspect, &self.root, &self.variables)
            .is_ok_and(|id| !id.trim().is_empty())
    }

    /// Whether the app answers its health check.
    pub fn answers(&self) -> bool {
        let Ok(mut stream) = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)) else {
            return false;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let request = format!(
            "GET {} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            HEALTH_PATHS[0]
        );
        let mut response = String::new();
        stream.write_all(request.as_bytes()).is_ok()
            && stream.read_to_string(&mut response).is_ok()
            && response.starts_with("HTTP/1.1 200")
    }

    /// Every service of `compose.yaml` to start with the app: `app` first, `browser` left out
    /// (it stays lazy for `balise page`). Services under `profiles:` are omitted by
    /// `docker compose config --services` (so neither started nor built). Falls back to `[app]`
    /// if compose fails.
    pub fn services(&self, machine: &dyn Machine) -> Vec<String> {
        let args = ["compose", "config", "--services"];
        match machine.output("docker", &args, &self.root, &self.variables) {
            Ok(text) => parse_services(&text),
            Err(_) => vec![SERVICE.to_string()],
        }
    }

    /// The state of every service of `compose.yaml` other than the app and `balise page`'s
    /// browser, read from `docker compose ps`.
    pub fn service_statuses(&self, machine: &dyn Machine) -> Vec<ServiceStatus> {
        let args = ["compose", "ps", "--all", "--format", "json"];
        let Ok(text) = machine.output("docker", &args, &self.root, &self.variables) else {
            return Vec::new();
        };
        parse_service_statuses(&text)
    }

    /// Extra services of `compose.yaml` (other than `app` and `browser`) that declare a
    /// `build:` section, resolved by `docker compose config --format json`. Services under
    /// `profiles:` are omitted by compose's config (so neither started nor built).
    pub fn build_services(&self, machine: &dyn Machine) -> Vec<Extra> {
        let args = ["compose", "config", "--format", "json"];
        let Ok(text) = machine.output("docker", &args, &self.root, &self.variables) else {
            return Vec::new();
        };
        parse_build_services(&text)
    }

    /// Builds the images and starts the containers: in the foreground, their logs relayed
    /// until Ctrl-C stops them, or in the background. `quiet` hides compose's progress:
    /// nobody watches it, and an agent would pay for every line.
    pub fn up(&self, machine: &dyn Machine, detach: bool, quiet: bool) -> Result<(), Failure> {
        project::builds_in_a_container(&self.root)?;
        // A container of this project already holds the port: compose attaches to it.
        if !self.running(machine)? && TcpListener::bind((Ipv4Addr::LOCALHOST, self.port)).is_err() {
            let other = self.port.saturating_add(1).to_string();
            let (holder, stop) = self.holder(machine);
            return Err(Failure::problem(
                DEV0006,
                &[("port", &self.port.to_string()), ("holder", &holder)],
                &[("other", &other), ("stop", &stop)],
            ));
        }
        let services = self.services(machine);
        let owned = up_args(detach, &services);
        let args: Vec<&str> = owned.iter().map(String::as_str).collect();
        // Docker would create the mount point of `target/` itself, as root on Linux, where
        // `cargo` on this machine could not write any more.
        let _ = std::fs::create_dir_all(self.root.join("target"));
        self.run(&args, quiet)
    }

    /// Who holds the port, and how to stop it: the dev app of another project, which agents
    /// often leave running, or another program.
    fn holder(&self, machine: &dyn Machine) -> (String, String) {
        let filter = format!("publish={}", self.port);
        let format = r#"{{.Label "com.docker.compose.project.working_dir"}}"#;
        let args = ["ps", "--filter", &filter, "--format", format];
        let folder = machine
            .output("docker", &args, &self.root, &[])
            .ok()
            .and_then(|text| {
                text.lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .map(PathBuf::from)
            });
        match folder {
            Some(folder) if folder.join("balise.toml").is_file() => (
                format!("the app in dev of `{}`", folder.display()),
                format!("Stop it with `balise dev stop` in `{}`", folder.display()),
            ),
            Some(folder) => (
                format!("a container of `{}`", folder.display()),
                format!(
                    "Stop it with `docker compose down` in `{}`",
                    folder.display()
                ),
            ),
            None => (
                "another program".to_string(),
                "Stop the program that uses it".to_string(),
            ),
        }
    }

    /// Runs `balise check` in the dev container, the running one or a temporary one, and
    /// reads what it found.
    pub fn check(&self, running: bool, ci: bool) -> Result<Checked, Failure> {
        let mut args = vec!["--json"];
        if ci {
            args.push("--ci");
        }
        let (command, output) = self.run_in(running, r#"exec balise-cli check "$@""#, &args)?;
        let value = last_json(&output).ok_or_else(|| failed(command, &cause(&output)))?;
        if let Some(failure) = Failure::from_json(&value) {
            return Err(failure);
        }
        Checked::from_value(&value).ok_or_else(|| failed(command, "unexpected output"))
    }

    /// Runs a shell `script` with `args` in the dev container: `docker compose exec` in the
    /// running one, `docker compose run` in a temporary one. Its standard error is shown.
    pub fn run_in(
        &self,
        running: bool,
        script: &str,
        args: &[&str],
    ) -> Result<(&'static str, Output), Failure> {
        let (name, mut command) = self.command_in(running, script, args)?;
        let output = command
            .stdin(Stdio::null())
            .stderr(Stdio::inherit())
            .output()
            .map_err(|error| failed(name, &error.to_string()))?;
        Ok((name, output))
    }

    /// Runs `script` with `args` in the dev container, and gives what it wrote on standard
    /// output, or on standard error when it failed.
    pub fn output_in(
        &self,
        running: bool,
        script: &str,
        args: &[&str],
    ) -> Result<Result<String, String>, Failure> {
        let (name, mut command) = self.command_in(running, script, args)?;
        let output = command
            .stdin(Stdio::null())
            .output()
            .map_err(|error| failed(name, &error.to_string()))?;
        Ok(match output.status.success() {
            true => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
            false => Err(String::from_utf8_lossy(&output.stderr).trim().to_string()),
        })
    }

    /// Runs `script` with `args` in the app's container, its output shown as it comes.
    pub fn run_shown(
        &self,
        running: bool,
        script: &str,
        args: &[&str],
    ) -> Result<ExitStatus, Failure> {
        let (name, mut command) = self.command_in(running, script, args)?;
        command
            .stdin(Stdio::null())
            .status()
            .map_err(|error| failed(name, &error.to_string()))
    }

    /// The command that runs `script` with `args` in the app's container, to run as the
    /// caller wants its output.
    pub fn command(&self, running: bool, script: &str, args: &[&str]) -> Result<Command, Failure> {
        self.command_in(running, script, args)
            .map(|(_, command)| command)
    }

    /// [`command`](Self::command) with a terminal in the container, for a command someone
    /// talks to.
    pub fn command_at_terminal(
        &self,
        running: bool,
        script: &str,
        args: &[&str],
    ) -> Result<Command, Failure> {
        self.command_how(running, script, args, true)
            .map(|(_, command)| command)
    }

    fn command_in(
        &self,
        running: bool,
        script: &str,
        args: &[&str],
    ) -> Result<(&'static str, Command), Failure> {
        self.command_how(running, script, args, false)
    }

    fn command_how(
        &self,
        running: bool,
        script: &str,
        args: &[&str],
        terminal: bool,
    ) -> Result<(&'static str, Command), Failure> {
        project::builds_in_a_container(&self.root)?;
        let (name, how): (&str, &[&str]) = match (running, terminal) {
            (true, false) => ("exec", &["exec", "-T", SERVICE]),
            (true, true) => ("exec", &["exec", SERVICE]),
            (false, false) => ("run", &["run", "--rm", "--no-deps", "-T", SERVICE]),
            (false, true) => ("run", &["run", "--rm", "--no-deps", SERVICE]),
        };
        // A temporary container starts from an image up to date; building it and creating the
        // container quietly keeps their progress out of the answer, and their errors still show.
        if !running && !self.built {
            let built = Command::new("docker")
                .args([
                    "compose",
                    "--progress",
                    "quiet",
                    "build",
                    "--quiet",
                    SERVICE,
                ])
                .current_dir(&self.root)
                .envs(self.variables.iter().map(|(name, value)| (name, value)))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .status()
                .map_err(|error| failed("build", &error.to_string()))?;
            if !built.success() {
                return Err(failed("build", &super::app::describe(built)));
            }
        }
        let mut command = Command::new("docker");
        command.arg("compose");
        if !running {
            command.args(["--progress", "quiet"]);
        }
        command
            .args(how)
            .args(["sh", "-c", script, "sh"])
            .args(args)
            .current_dir(&self.root)
            .envs(self.variables.iter().map(|(name, value)| (name, value)));
        Ok((name, command))
    }

    /// The app's port: the one the running container publishes, once [`Compose::attach`]ed.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Starts the headless browser of `balise page` when it does not run, and gives where
    /// its port answers on this machine: `127.0.0.1:49153`.
    pub fn browser_up(&self, machine: &dyn Machine) -> Result<String, Failure> {
        self.wait_removed(machine, BROWSER)?;
        self.run(&["up", "--detach", "--wait", BROWSER], true)?;
        let args = ["compose", "port", BROWSER, BROWSER_PORT];
        let text = machine
            .output("docker", &args, &self.root, &self.variables)
            .map_err(|cause| failed("port", &cause))?;
        text.lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_string)
            .ok_or_else(|| failed("port", "the browser publishes no port"))
    }

    /// Starts the dev database, and waits until it accepts connections. Already running,
    /// healthy and on the image `compose.yaml` names, it is left as it is: `up --wait` takes
    /// 0.7 s even then, `ps` 0.1 s. On another image (a merge changed it), `up` recreates the
    /// container and keeps the volume.
    pub fn database_up(&self, machine: &dyn Machine) -> Result<(), Failure> {
        let states = self.states(machine, DATABASE);
        let healthy = states
            .as_deref()
            .is_some_and(|text| text.lines().any(is_healthy));
        if healthy && self.image_is_current(machine, states.as_deref().unwrap_or_default()) {
            return Ok(());
        }
        // A stop that has not returned is still removing the container: `up` then fails
        // with an error of Docker's that says nothing about waiting.
        self.wait_removed(machine, DATABASE)?;
        match self.up_database(machine) {
            // The removal began between the look and `up`: once more, after it.
            Err(_) if self.is_removing(machine, DATABASE) => {
                self.wait_removed(machine, DATABASE)?;
                self.up_database(machine)
            }
            other => other,
        }
    }

    /// `up --wait` on the database, then, when it failed because the container is still
    /// recovering, the wait for the end of the recovery.
    fn up_database(&self, machine: &dyn Machine) -> Result<(), Failure> {
        match self.run(&["up", "--detach", "--wait", DATABASE], true) {
            Err(error) => self.wait_recovered(machine, error),
            ok => ok,
        }
    }

    /// After a failed `up`: while the database container runs without being healthy yet,
    /// PostgreSQL is replaying its log after an unclean stop, and Docker goes on probing it.
    /// Waits until it is healthy; `DEV0044` after the limit. A container that is not running
    /// is a real failure: `error`, Docker's own, is returned.
    fn wait_recovered(&self, machine: &dyn Machine, error: Failure) -> Result<(), Failure> {
        let poll = self.patience.0;
        let started = Instant::now();
        let mut said = false;
        loop {
            let Some(text) = self.states(machine, DATABASE) else {
                return Err(error);
            };
            if said && text.lines().any(is_healthy) {
                return Ok(());
            }
            // Healthy before any wait is a container `up` failed on for another reason.
            if !text.lines().any(is_recovering) {
                return Err(error);
            }
            if started.elapsed() >= self.recovery_limit {
                return Err(Failure::problem(DEV0044, &[], &[]));
            }
            if !said {
                said = true;
                eprintln!(
                    "The dev database is recovering from an unclean shutdown; waiting for it (up to {} s)…",
                    self.recovery_limit.as_secs()
                );
            }
            std::thread::sleep(poll);
        }
    }

    /// Whether the container `ps_output` describes runs the image `compose.yaml` names for
    /// the database. A check that cannot answer says yes: it must not recreate a container.
    fn image_is_current(&self, machine: &dyn Machine, ps_output: &str) -> bool {
        let Some(running) = ps_output.lines().find_map(image_of) else {
            return true;
        };
        let args = ["compose", "config", "--images", DATABASE];
        let Ok(images) = machine.output("docker", &args, &self.root, &self.variables) else {
            return true;
        };
        match images.lines().map(str::trim).find(|l| !l.is_empty()) {
            Some(wanted) => wanted == running,
            None => true,
        }
    }

    /// What `compose ps` says of a service's containers, the stopped ones too.
    fn states(&self, machine: &dyn Machine, service: &str) -> Option<String> {
        let args = ["compose", "ps", "--all", "--format", "json", service];
        machine
            .output("docker", &args, &self.root, &self.variables)
            .ok()
    }

    fn is_removing(&self, machine: &dyn Machine, service: &str) -> bool {
        self.states(machine, service)
            .is_some_and(|text| text.lines().any(is_removing))
    }

    /// Waits while a container of `service` is being removed, by a `balise dev stop` or a
    /// `docker compose down` that has not returned; `DEV0040` when it still is after the limit.
    fn wait_removed(&self, machine: &dyn Machine, service: &str) -> Result<(), Failure> {
        let (poll, limit) = self.patience;
        let started = Instant::now();
        while self.is_removing(machine, service) {
            if started.elapsed() >= limit {
                return Err(Failure::problem(DEV0040, &[("service", service)], &[]));
            }
            std::thread::sleep(poll);
        }
        Ok(())
    }

    /// Recreates the dev database from the image `compose.yaml` names now, on the same volume,
    /// and waits until it is healthy: what `balise add postgis` does after the image changed.
    /// `Err` holds what Docker said.
    pub fn recreate_database(&self, machine: &dyn Machine) -> Result<(), String> {
        let args = [
            "compose",
            "--progress",
            "quiet",
            "up",
            "--detach",
            "--wait",
            "--force-recreate",
            DATABASE,
        ];
        machine
            .output("docker", &args, &self.root, &self.variables)
            .map(|_| ())
    }

    /// Whether the dev database accepts connections, by its own `pg_isready`.
    pub fn database_ready(&self, machine: &dyn Machine) -> Result<(), String> {
        let args = [
            "compose",
            "exec",
            "-T",
            DATABASE,
            "pg_isready",
            "-U",
            DATABASE_USER,
            "-d",
            DATABASE_NAME,
        ];
        machine
            .output("docker", &args, &self.root, &self.variables)
            .map(|_| ())
    }

    /// Runs `sql` in the dev database, and gives its rows without headers or alignment. It
    /// stops at the first statement that fails: `Err` holds what PostgreSQL said.
    pub fn database_sql(&self, machine: &dyn Machine, sql: &str) -> Result<String, String> {
        let args = [
            "compose",
            "exec",
            "-T",
            DATABASE,
            "psql",
            "-U",
            DATABASE_USER,
            "-d",
            DATABASE_NAME,
            "--no-psqlrc",
            "--tuples-only",
            "--no-align",
            "-v",
            "ON_ERROR_STOP=1",
            "-c",
            sql,
        ];
        machine
            .output("docker", &args, &self.root, &self.variables)
            .map(|text| text.trim().to_string())
    }

    /// Stops and removes the container. The volumes stay: the next start does not compile
    /// everything again.
    pub fn down(&self, volumes: bool, quiet: bool) -> Result<(), Failure> {
        match volumes {
            true => self.run(&["down", "--volumes"], quiet),
            false => self.run(&["down"], quiet),
        }
    }

    /// Runs `docker compose`, its output shown. Ctrl-C and `SIGTERM` reach it through this
    /// process, one by one: the first stops the container cleanly, a second one kills it.
    fn run(&self, args: &[&str], quiet: bool) -> Result<(), Failure> {
        super::catch_signals();
        let mut command = Command::new("docker");
        command.arg("compose");
        // Its errors still show.
        if quiet {
            command.args(["--progress", "quiet"]);
        }
        command
            .args(args)
            .current_dir(&self.root)
            .envs(self.variables.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::null());
        // Its own group: the terminal's Ctrl-C reaches it only once, through this process.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut seen = 0;
        let run = run_capturing(command, |child| {
            let Some((received, signal)) = super::signal::received_since(seen) else {
                return false;
            };
            // One signal at a time, so that compose reacts to each: the first stops the
            // container cleanly, the second forces it; past that, compose does not
            // answer, and is killed so that the terminal is given back.
            for count in seen + 1..=received {
                match count {
                    1 => eprintln!("Stopping the app… Ctrl-C again to force."),
                    2 => eprintln!("Forcing… Ctrl-C again to leave without waiting."),
                    _ => {
                        eprintln!(
                            "Left without waiting for Docker: `balise dev status` says what runs, `balise dev stop` stops it."
                        );
                        return true;
                    }
                }
                forward(child, signal);
            }
            seen = received;
            false
        })
        .map_err(|error| failed(args[0], &error.to_string()))?;
        let Some((status, tail)) = run else {
            return Ok(());
        };
        match status.success() || super::stop_requested() {
            true => Ok(()),
            false => {
                let mut cause = super::app::describe(status);
                if !tail.is_empty() {
                    cause = format!("{cause}: {tail}");
                }
                Err(failed(args[0], &cause))
            }
        }
    }
}

/// Runs `command` with its standard error relayed as it comes, and kept: the last lines,
/// on one line, so that a failure says what Docker said even where nobody sees the
/// terminal. `tick` runs every 50 ms while it runs, and returns `true` to leave without
/// waiting: the command is killed, and the result is `None`.
fn run_capturing(
    mut command: Command,
    mut tick: impl FnMut(&Child) -> bool,
) -> std::io::Result<Option<(ExitStatus, String)>> {
    let mut child = command.stderr(Stdio::piped()).spawn()?;
    let stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut tail = VecDeque::new();
        if let Some(stderr) = stderr {
            let mut lines = std::io::BufReader::new(stderr);
            let mut line = Vec::new();
            while std::io::BufRead::read_until(&mut lines, b'\n', &mut line).is_ok_and(|n| n > 0) {
                let _ = std::io::stderr().write_all(&line);
                let text = String::from_utf8_lossy(&line).trim().to_string();
                if !text.is_empty() {
                    if tail.len() == TAIL_LINES {
                        tail.pop_front();
                    }
                    tail.push_back(text);
                }
                line.clear();
            }
        }
        collapse(tail)
    });
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if tick(&child) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let tail = reader.join().unwrap_or_default();
    Ok(Some((status, tail)))
}

/// The lines on one line, the end kept when it is too long.
fn collapse(lines: VecDeque<String>) -> String {
    let text = Vec::from(lines).join(" | ");
    let mut start = text.len().saturating_sub(TAIL_BYTES);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    match start {
        0 => text,
        _ => format!("…{}", &text[start..]),
    }
}

#[cfg(unix)]
fn forward(child: &Child, signal: i32) {
    // To its whole group, as the terminal would: `docker` runs compose as a plugin, a
    // process of its own that a signal to `docker` alone never reaches.
    // SAFETY: signalling the group of a process this one started in a group of its own, and
    // has not reaped.
    unsafe {
        libc::killpg(child.id() as libc::pid_t, signal);
    }
}

#[cfg(not(unix))]
fn forward(_: &Child, _: i32) {
    // Ctrl-C reaches every process of the console on Windows: compose already has it.
}

/// The variables of this machine that set the port: `BALISE_PORT`, `PORT`.
fn port_variables() -> Vec<(String, String)> {
    let names: Vec<String> = SETTINGS
        .iter()
        .filter(|setting| setting.key == "port")
        .flat_map(|setting| {
            std::iter::once(variable_name(setting.key))
                .chain(setting.also.iter().map(|name| name.to_string()))
        })
        .collect();
    std::env::vars()
        .filter(|(name, _)| names.contains(name))
        .collect()
}

/// The port a container publishes, from a line of `docker compose ps --format json`.
fn published_port(line: &str) -> Option<u16> {
    let value = json::parse(line.as_bytes()).ok()?;
    crate::value::array(&value, "Publishers")
        .iter()
        .find_map(|publisher| u16::try_from(crate::value::number(publisher, "PublishedPort")).ok())
        .filter(|port| *port > 0)
}

/// The variables that make compose read the file of the app's settings (`balise dev` writes it
/// after a build) next to `compose.yaml`: none while the app declares no setting. Setting
/// `COMPOSE_FILE` turns off compose's own pick-up of `compose.override.yaml`, so it is listed
/// when it exists.
fn compose_files(root: &Path) -> Vec<(&'static str, String)> {
    if !root.join(super::APP_VARIABLES).is_file() {
        return Vec::new();
    }
    let mut files = vec!["compose.yaml"];
    if let Some(over) = ["compose.override.yaml", "compose.override.yml"]
        .into_iter()
        .find(|name| root.join(name).is_file())
    {
        files.push(over);
    }
    files.push(super::APP_VARIABLES);
    vec![
        ("COMPOSE_PATH_SEPARATOR", ":".to_string()),
        ("COMPOSE_FILE", files.join(":")),
    ]
}

/// The block of `.env` that `balise dev` writes, between these lines.
const ENV_START: &str =
    "# Written by `balise dev` from balise.toml, for `docker compose`: change balise.toml instead.";
const ENV_END: &str = "# End of what `balise dev` writes.";

/// Writes the variables `compose.yaml` reads in the project's `.env`, which compose reads on
/// its own: `docker compose` then works by hand too, with the values of the last `balise`
/// command. The rest of the file is the user's, and kept as it is. A failure only costs
/// `docker compose` by hand, so it is not reported.
fn write_env(root: &Path, variables: &[(&str, String)]) {
    let path = root.join(".env");
    let current = std::fs::read_to_string(&path).unwrap_or_default();
    let mut block = format!("{ENV_START}\n");
    for (name, value) in variables {
        block.push_str(&format!("{name}={value}\n"));
    }
    block.push_str(ENV_END);
    let updated = match (current.find(ENV_START), current.find(ENV_END)) {
        (Some(start), Some(end)) if end > start => {
            format!(
                "{}{block}{}",
                &current[..start],
                &current[end + ENV_END.len()..]
            )
        }
        _ => {
            let mut text = current.clone();
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&block);
            text.push('\n');
            text
        }
    };
    if updated != current {
        let _ = std::fs::write(&path, updated);
    }
}

/// What a command run in the dev container says about it when this machine has no Rust.
/// `None` when it has: there is nothing to install.
pub fn note(running: bool, machine: &dyn Machine) -> Option<&'static str> {
    if machine.installed("cargo") {
        return None;
    }
    Some(match running {
        true => {
            "No Rust on this machine: ran in the running dev container, which is slower. Installing Rust (https://rustup.rs) makes it faster."
        }
        false => {
            "No Rust on this machine: ran in a temporary dev container, which is slower. Installing Rust (https://rustup.rs), or keeping `balise dev` running, makes it faster."
        }
    })
}

/// The last line of standard output as JSON.
pub fn last_json(output: &Output) -> Option<json::Value> {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let last = stdout.trim().lines().last()?;
    json::parse(last.as_bytes()).ok()
}

/// Why a run gave nothing usable: its last line, or how it ended.
pub fn cause(output: &Output) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout);
    match stdout.trim().lines().last() {
        Some(last) => last.to_string(),
        None => super::app::describe(output.status),
    }
}

fn failed(command: &str, cause: &str) -> Failure {
    Failure::problem(DEV0007, &[("command", command), ("cause", cause)], &[])
}

/// The user the container runs as: this machine's, so that what the app writes in the
/// project (uploads, crash reports) belongs to the user.
#[cfg(unix)]
fn user() -> String {
    // SAFETY: these calls only read the process's ids.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    format!("{uid}:{gid}")
}

#[cfg(not(unix))]
fn user() -> String {
    // Docker Desktop maps the files of the project to the user on its own.
    "root".to_string()
}

/// Whether a line of `docker compose ps --format json` is a container being removed.
fn is_removing(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    compact.contains(r#""State":"removing""#)
}

/// Whether a line of `docker compose ps --format json` is a container running whose health
/// is not settled: starting, or unhealthy (Docker keeps probing it).
fn is_recovering(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    compact.contains(r#""State":"running""#)
        && (compact.contains(r#""Health":"starting""#)
            || compact.contains(r#""Health":"unhealthy""#))
}

/// Whether a line of `docker compose ps --format json` is a container running and healthy.
fn is_healthy(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    compact.contains(r#""State":"running""#) && compact.contains(r#""Health":"healthy""#)
}

/// The image of a line of `docker compose ps --format json`, when it names one.
fn image_of(line: &str) -> Option<String> {
    let value = json::parse(line.trim().as_bytes()).ok()?;
    let image = crate::value::text(&value, "Image")?;
    (!image.is_empty()).then(|| image.to_string())
}

/// Services to start, from `docker compose config --services`: `app` first, `browser` left
/// out; falls back to `[app]` when empty.
fn parse_services(text: &str) -> Vec<String> {
    let mut others = Vec::new();
    let mut any = false;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        any = true;
        if line != SERVICE && line != BROWSER && !others.iter().any(|s| s == line) {
            others.push(line.to_string());
        }
    }
    if !any {
        return vec![SERVICE.to_string()];
    }
    let mut services = Vec::with_capacity(others.len() + 1);
    services.push(SERVICE.to_string());
    services.extend(others);
    services
}

/// The `docker compose` arguments for [`Compose::up`].
fn up_args(detach: bool, services: &[String]) -> Vec<String> {
    let base: &[&str] = match detach {
        true => &["up", "--build", "--detach", "--wait"],
        false => &["up", "--build", "--no-log-prefix"],
    };
    let mut args: Vec<String> = base.iter().map(|arg| (*arg).to_string()).collect();
    args.extend(services.iter().cloned());
    args
}

/// Reads the state of extra services from `docker compose ps --all --format json` (one JSON
/// object per line, or a JSON array).
fn parse_service_statuses(text: &str) -> Vec<ServiceStatus> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut statuses = Vec::new();
    if trimmed.starts_with('[')
        && let Ok(json::Value::Array(items)) = json::parse(trimmed.as_bytes())
    {
        for item in &items {
            if let Some(status) = service_status_from(item) {
                statuses.push(status);
            }
        }
    } else {
        for line in trimmed.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if let Ok(value) = json::parse(line.as_bytes())
                && let Some(status) = service_status_from(&value)
            {
                statuses.push(status);
            }
        }
    }
    statuses.sort_by(|a, b| a.name.cmp(&b.name));
    statuses
}

fn service_status_from(value: &json::Value) -> Option<ServiceStatus> {
    let name = crate::value::text(value, "Service")?;
    if name.is_empty() || name == SERVICE || name == BROWSER {
        return None;
    }
    let state = crate::value::text(value, "State").unwrap_or_default();
    let health = crate::value::text(value, "Health").unwrap_or_default();
    let healthy = state == "running" && health == "healthy";
    Some(ServiceStatus {
        name: name.to_string(),
        state: state.to_string(),
        healthy,
    })
}

/// Reads the extra services with a `build:` section from `docker compose config --format json`.
pub(crate) fn parse_build_services(text: &str) -> Vec<Extra> {
    let Ok(root) = json::parse(text.as_bytes()) else {
        return Vec::new();
    };
    let Some(json::Value::Object(services)) = crate::value::get(&root, "services") else {
        return Vec::new();
    };
    let mut extras = Vec::new();
    for (name, service) in services {
        if name == SERVICE || name == BROWSER {
            continue;
        }
        let Some(build) = crate::value::get(service, "build") else {
            continue;
        };
        let (context, dockerfile, target, args) = match build {
            json::Value::Text(context) if !context.is_empty() => {
                (context.clone(), None, None, Vec::new())
            }
            json::Value::Object(_) => {
                let Some(context) = crate::value::text(build, "context")
                    .filter(|c| !c.is_empty())
                    .map(str::to_string)
                else {
                    continue;
                };
                let dockerfile = crate::value::text(build, "dockerfile")
                    .filter(|d| !d.is_empty())
                    .map(str::to_string);
                let target = crate::value::text(build, "target")
                    .filter(|t| !t.is_empty())
                    .map(str::to_string);
                let args = parse_build_args(crate::value::get(build, "args"));
                (context, dockerfile, target, args)
            }
            _ => continue,
        };
        let image = crate::value::text(service, "image")
            .filter(|i| !i.is_empty())
            .map(str::to_string);
        extras.push(Extra {
            name: name.clone(),
            context,
            dockerfile,
            target,
            args,
            image,
        });
    }
    extras.sort_by(|a, b| a.name.cmp(&b.name));
    extras
}

fn parse_build_args(value: Option<&json::Value>) -> Vec<(String, Option<String>)> {
    let mut args = Vec::new();
    match value {
        Some(json::Value::Object(fields)) => {
            for (key, val) in fields {
                let rendered = match val {
                    json::Value::Null => None,
                    json::Value::Text(s) => Some(s.clone()),
                    json::Value::Bool(b) => Some(b.to_string()),
                    json::Value::Number(json::Number::Integer(n)) => Some(n.to_string()),
                    json::Value::Number(json::Number::Unsigned(n)) => Some(n.to_string()),
                    json::Value::Number(json::Number::Float(n)) => Some(n.to_string()),
                    _ => None,
                };
                args.push((key.clone(), rendered));
            }
            args.sort_by(|a, b| a.0.cmp(&b.0));
        }
        Some(json::Value::Array(items)) => {
            for item in items {
                if let json::Value::Text(entry) = item {
                    match entry.split_once('=') {
                        Some((k, v)) => args.push((k.to_string(), Some(v.to_string()))),
                        None => args.push((entry.clone(), None)),
                    }
                }
            }
        }
        _ => {}
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_running_healthy_database_is_left_alone() {
        let healthy = r#"{"Service":"db","State":"running","Health":"healthy"}"#;
        assert!(is_healthy(healthy));
        assert!(!is_healthy(
            r#"{"Service":"db","State":"running","Health":"starting"}"#
        ));
        assert!(!is_healthy(
            r#"{"Service":"db","State":"exited","Health":""}"#
        ));
        assert!(!is_healthy(""));
    }

    /// A machine that says what `compose ps` answers, and counts the asks.
    struct Asked {
        said: &'static str,
        /// What `compose config --images` answers; `None` makes it fail.
        images: Option<&'static str>,
        asked: std::sync::Mutex<Vec<String>>,
    }

    impl Machine for Asked {
        fn installed(&self, _: &str) -> bool {
            true
        }
        fn docker_running(&self) -> bool {
            true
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
            args: &[&str],
            _: &Path,
            _: &[(String, String)],
        ) -> Result<String, String> {
            self.asked.lock().unwrap().push(args.join(" "));
            if args.contains(&"--images") {
                return self.images.map(str::to_string).ok_or("failed".to_string());
            }
            Ok(self.said.to_string())
        }
    }

    /// A machine that answers each `compose ps` with the next of `states`, the last one
    /// again and again, and counts the asks.
    struct Sequence {
        states: Vec<&'static str>,
        asked: std::sync::Mutex<usize>,
    }

    impl Machine for Sequence {
        fn installed(&self, _: &str) -> bool {
            true
        }
        fn docker_running(&self) -> bool {
            true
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
            let mut asked = self.asked.lock().unwrap();
            let said = self.states[(*asked).min(self.states.len() - 1)];
            *asked += 1;
            Ok(said.to_string())
        }
    }

    fn quick(name: &str, machine: &Sequence) -> Compose {
        let root = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Compose::new(&root, machine, false)
            .unwrap()
            .with_patience(Duration::from_millis(5), Duration::from_millis(100))
    }

    #[test]
    fn a_container_being_removed_is_waited_for() {
        let removing = r#"{"Service":"db","State":"removing","Health":""}"#;
        let machine = Sequence {
            states: vec![removing, removing, removing, ""],
            asked: Default::default(),
        };
        let compose = quick("balise-database-removing", &machine);
        // After the wait, `up` runs for real and fails: there is no compose file here. What
        // counts is that it was not `DEV0040`, and that the waiting looked three times.
        let error = compose.database_up(&machine).unwrap_err();
        assert_ne!(error.code.code(), "DEV0040", "{}", error.report());
        assert!(*machine.asked.lock().unwrap() >= 4);
    }

    #[test]
    fn a_database_that_recovers_is_waited_for() {
        let unhealthy = r#"{"Service":"db","State":"running","Health":"unhealthy"}"#;
        let healthy = r#"{"Service":"db","State":"running","Health":"healthy"}"#;
        let machine = Sequence {
            states: vec![unhealthy, unhealthy, unhealthy, unhealthy, healthy],
            asked: Default::default(),
        };
        let compose = quick("balise-database-recovering", &machine);
        // `up` fails for real (no compose file here); the recovery then ends.
        compose.database_up(&machine).unwrap();
        assert!(*machine.asked.lock().unwrap() >= 5);
    }

    #[test]
    fn a_database_that_never_recovers_is_its_own_error() {
        let machine = Sequence {
            states: vec![r#"{"Service":"db","State":"running","Health":"starting"}"#],
            asked: Default::default(),
        };
        let compose = quick("balise-database-never", &machine);
        let error = compose.database_up(&machine).unwrap_err();
        assert_eq!(error.code.code(), "DEV0044", "{}", error.report());
    }

    #[test]
    fn a_database_that_exited_keeps_docker_s_error() {
        let machine = Sequence {
            states: vec![r#"{"Service":"db","State":"exited","Health":""}"#],
            asked: Default::default(),
        };
        let compose = quick("balise-database-exited", &machine);
        let error = compose.database_up(&machine).unwrap_err();
        assert_ne!(error.code.code(), "DEV0044", "{}", error.report());
    }

    #[test]
    fn only_a_running_unsettled_database_is_recovering() {
        assert!(is_recovering(r#"{"State":"running","Health":"starting"}"#));
        assert!(is_recovering(
            r#"{"State": "running", "Health": "unhealthy"}"#
        ));
        assert!(!is_recovering(r#"{"State":"running","Health":"healthy"}"#));
        assert!(!is_recovering(r#"{"State":"exited","Health":"unhealthy"}"#));
        assert!(!is_recovering(r#"{"State":"running","Health":""}"#));
    }

    #[test]
    fn a_container_removed_too_long_is_its_own_error() {
        let machine = Sequence {
            states: vec![r#"{"Service":"db","State":"removing"}"#],
            asked: Default::default(),
        };
        let compose = quick("balise-database-stuck", &machine);
        let error = compose.database_up(&machine).unwrap_err();
        assert_eq!(error.code.code(), "DEV0040", "{}", error.report());
        assert!(error.report().contains("`db` container"));
    }

    #[test]
    fn what_compose_said_ends_the_failure() {
        let mut command = Command::new("sh");
        command.args(["-c", "echo first >&2; echo boom >&2; exit 1"]);
        let (status, tail) = run_capturing(command, |_| false).unwrap().unwrap();
        assert!(!status.success());
        assert_eq!(tail, "first | boom");
    }

    #[test]
    fn what_compose_said_is_bounded() {
        let mut command = Command::new("sh");
        command.args([
            "-c",
            "i=0; while [ $i -lt 100 ]; do echo line-$i >&2; i=$((i+1)); done; exit 1",
        ]);
        let (_, tail) = run_capturing(command, |_| false).unwrap().unwrap();
        assert!(tail.starts_with("line-80 | "), "{tail}");
        assert!(tail.ends_with("line-99"), "{tail}");
        let long = VecDeque::from(["é".repeat(3000)]);
        let kept = collapse(long);
        assert!(
            kept.starts_with('…') && kept.len() <= TAIL_BYTES + 3,
            "{}",
            kept.len()
        );
    }

    #[test]
    fn a_command_left_without_waiting_is_killed() {
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 30"]);
        assert!(run_capturing(command, |_| true).unwrap().is_none());
    }

    const HEALTHY_POSTGRES: &str =
        r#"{"Service":"db","State":"running","Health":"healthy","Image":"postgres:19"}"#;

    fn asked_root(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn a_healthy_database_is_not_started_again() {
        let root = asked_root("balise-database-up");
        let machine = Asked {
            said: HEALTHY_POSTGRES,
            images: Some("postgres:19\n"),
            asked: Default::default(),
        };
        let compose = Compose::new(&root, &machine, false).unwrap();
        // Were it started, the real `docker compose up` would run here and fail: there is no
        // compose file in the folder.
        compose.database_up(&machine).unwrap();
        assert_eq!(
            *machine.asked.lock().unwrap(),
            [
                "compose ps --all --format json db",
                "compose config --images db"
            ]
        );
    }

    #[test]
    fn a_database_on_another_image_is_started_again() {
        let root = asked_root("balise-database-image");
        let machine = Asked {
            said: HEALTHY_POSTGRES,
            images: Some("postgis/postgis:19-3.7\n"),
            asked: Default::default(),
        };
        let compose = Compose::new(&root, &machine, false).unwrap();
        // `up` runs for real and fails: there is no compose file here.
        let error = compose.database_up(&machine).unwrap_err();
        assert_ne!(error.code.code(), "DEV0040", "{}", error.report());
    }

    #[test]
    fn a_check_that_cannot_answer_leaves_the_database_alone() {
        let root = asked_root("balise-database-unsure");
        let failing = Asked {
            said: HEALTHY_POSTGRES,
            images: None,
            asked: Default::default(),
        };
        let compose = Compose::new(&root, &failing, false).unwrap();
        compose.database_up(&failing).unwrap();
        let no_image = Asked {
            said: r#"{"Service":"db","State":"running","Health":"healthy"}"#,
            images: Some("postgis/postgis:19-3.7\n"),
            asked: Default::default(),
        };
        compose.database_up(&no_image).unwrap();
    }

    #[test]
    fn the_image_of_a_container_is_read_whole() {
        let line = r#"{"Service":"db","Image":"postgres:19@sha256:abc123","State":"running"}"#;
        assert_eq!(image_of(line).as_deref(), Some("postgres:19@sha256:abc123"));
        assert_eq!(image_of(r#"{"Service":"db","Image":""}"#), None);
        assert_eq!(image_of("not json"), None);
    }

    #[test]
    fn the_published_port_is_read_from_compose() {
        let line = r#"{"Service":"app","Publishers":[{"URL":"127.0.0.1","TargetPort":3101,"PublishedPort":3101,"Protocol":"tcp"}]}"#;
        assert_eq!(published_port(line), Some(3101));
        assert_eq!(published_port(r#"{"Service":"app","Publishers":[]}"#), None);
    }

    #[test]
    fn the_env_block_is_written_once_and_the_rest_kept() {
        let root = std::env::temp_dir().join("balise-env-block");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(".env"), "SECRET=1").unwrap();
        write_env(&root, &[("BALISE_DEV_PORT", "3000".to_string())]);
        write_env(&root, &[("BALISE_DEV_PORT", "3001".to_string())]);
        let text = std::fs::read_to_string(root.join(".env")).unwrap();
        assert_eq!(
            text,
            format!("SECRET=1\n\n{ENV_START}\nBALISE_DEV_PORT=3001\n{ENV_END}\n")
        );
    }

    #[test]
    fn the_env_block_lists_the_compose_files_only_with_the_app_settings() {
        let root = std::env::temp_dir().join("balise-env-files");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".balise/dev")).unwrap();
        assert!(compose_files(&root).is_empty());
        std::fs::write(root.join(super::super::APP_VARIABLES), "x").unwrap();
        assert_eq!(
            compose_files(&root),
            vec![
                ("COMPOSE_PATH_SEPARATOR", ":".to_string()),
                (
                    "COMPOSE_FILE",
                    "compose.yaml:.balise/dev/compose.app.yaml".to_string()
                )
            ]
        );
        std::fs::write(root.join("compose.override.yaml"), "x").unwrap();
        assert_eq!(
            compose_files(&root)[1].1,
            "compose.yaml:compose.override.yaml:.balise/dev/compose.app.yaml"
        );
        write_env(&root, &compose_files(&root));
        assert!(
            std::fs::read_to_string(root.join(".env"))
                .unwrap()
                .contains("COMPOSE_FILE=")
        );
        std::fs::remove_file(root.join(super::super::APP_VARIABLES)).unwrap();
        write_env(&root, &compose_files(&root));
        let text = std::fs::read_to_string(root.join(".env")).unwrap();
        assert!(!text.contains("COMPOSE_FILE"));
    }

    struct Failing;

    impl Machine for Failing {
        fn installed(&self, _: &str) -> bool {
            true
        }
        fn docker_running(&self) -> bool {
            true
        }
        fn os(&self) -> String {
            "Linux".into()
        }
        fn run(&self, _: &str, _: &[&str], _: &Path) -> Result<(), String> {
            Err("failed".into())
        }
        fn output(
            &self,
            _: &str,
            _: &[&str],
            _: &Path,
            _: &[(String, String)],
        ) -> Result<String, String> {
            Err("failed".into())
        }
    }

    /// A machine with Docker, and Rust only when `cargo` says so.
    struct Tools {
        cargo: bool,
    }

    impl Machine for Tools {
        fn installed(&self, program: &str) -> bool {
            match program {
                "cargo" => self.cargo,
                _ => true,
            }
        }
        fn docker_running(&self) -> bool {
            true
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

    #[test]
    fn note_is_said_only_without_rust() {
        let without = Tools { cargo: false };
        let with = Tools { cargo: true };
        assert_eq!(
            note(true, &without),
            Some(
                "No Rust on this machine: ran in the running dev container, which is slower. Installing Rust (https://rustup.rs) makes it faster."
            )
        );
        assert_eq!(
            note(false, &without),
            Some(
                "No Rust on this machine: ran in a temporary dev container, which is slower. Installing Rust (https://rustup.rs), or keeping `balise dev` running, makes it faster."
            )
        );
        assert_eq!(note(true, &with), None);
        assert_eq!(note(false, &with), None);
    }

    #[test]
    fn services_removes_browser_and_puts_app_first() {
        let machine = Sequence {
            states: vec!["db\nbrowser\nrender\napp\n"],
            asked: Default::default(),
        };
        let compose = quick("balise-services-order", &machine);
        assert_eq!(compose.services(&machine), vec!["app", "db", "render"]);
    }

    #[test]
    fn services_falls_back_to_app_on_error_or_empty() {
        let failing = Failing;
        let root = std::env::temp_dir().join("balise-services-fallback");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let compose = Compose::new(&root, &failing, false).unwrap();
        assert_eq!(compose.services(&failing), vec!["app"]);

        let empty = Sequence {
            states: vec![""],
            asked: Default::default(),
        };
        assert_eq!(compose.services(&empty), vec!["app"]);
    }

    #[test]
    fn up_arguments_include_extras_detached_and_foreground() {
        let services = vec!["app".into(), "db".into(), "render".into()];
        assert_eq!(
            up_args(true, &services),
            vec!["up", "--build", "--detach", "--wait", "app", "db", "render"]
        );
        assert_eq!(
            up_args(false, &services),
            vec!["up", "--build", "--no-log-prefix", "app", "db", "render"]
        );
    }

    #[test]
    fn service_statuses_are_read_from_ps_json_lines_and_arrays() {
        let ndjson = concat!(
            r#"{"Service":"app","State":"running","Health":""}"#,
            "\n",
            r#"{"Service":"browser","State":"running","Health":""}"#,
            "\n",
            r#"{"Service":"render","State":"running","Health":""}"#,
            "\n",
            r#"{"Service":"db","State":"running","Health":"healthy"}"#,
            "\n",
        );
        let machine = Sequence {
            states: vec![ndjson],
            asked: Default::default(),
        };
        let compose = quick("balise-service-statuses", &machine);
        let expected = vec![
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
        assert_eq!(compose.service_statuses(&machine), expected);

        let array = r#"[{"Service":"app","State":"running","Health":""},{"Service":"render","State":"running","Health":""},{"Service":"db","State":"running","Health":"healthy"}]"#;
        assert_eq!(parse_service_statuses(array), expected);
    }
}
