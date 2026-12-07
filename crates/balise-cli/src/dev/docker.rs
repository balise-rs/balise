//! `balise dev` in Docker. The project's `compose.yaml` runs the supervisor (`balise dev
//! --inside`) in a container; this side checks Docker and the port, gives compose what it
//! derives from the configuration, and relays the container's logs.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::Duration;

use balise_core::config::SETTINGS;
use balise_core::config::load::variable_name;
use balise_core::error_codes::{DEV0004, DEV0005, DEV0006, DEV0007};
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

/// The project's dev environment in Docker.
pub struct Compose {
    root: PathBuf,
    port: u16,
    api_base: String,
    /// The variables `compose.yaml` reads, derived from the configuration.
    variables: Vec<(String, String)>,
    /// The image is known to be up to date: a temporary container does not build it first.
    built: bool,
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
        write_env(root, &variables);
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
        })
    }

    /// Says the image of the dev container exists: a temporary container then starts from it
    /// without `compose build`, which takes a second even with nothing to build.
    pub fn assume_built(mut self) -> Compose {
        self.built = true;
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

    /// Builds the image and starts the container: in the foreground, its logs relayed until
    /// Ctrl-C stops it, or in the background. `quiet` hides compose's progress: nobody
    /// watches it, and an agent would pay for every line.
    pub fn up(&self, machine: &dyn Machine, detach: bool, quiet: bool) -> Result<(), Failure> {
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
        // The app's service: compose starts what it depends on (the database), without
        // showing its logs.
        let args: &[&str] = match detach {
            true => &["up", "--build", "--detach", "--wait", SERVICE],
            false => &["up", "--build", "--no-log-prefix", SERVICE],
        };
        // Docker would create the mount point of `target/` itself, as root on Linux, where
        // `cargo` on this machine could not write any more.
        let _ = std::fs::create_dir_all(self.root.join("target"));
        self.run(args, quiet)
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

    fn command_in(
        &self,
        running: bool,
        script: &str,
        args: &[&str],
    ) -> Result<(&'static str, Command), Failure> {
        let (name, how): (&str, &[&str]) = match running {
            true => ("exec", &["exec", "-T", SERVICE]),
            false => ("run", &["run", "--rm", "--no-deps", "-T", SERVICE]),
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

    /// Starts the dev database, and waits until it accepts connections. Already running and
    /// healthy, it is left as it is: `up --wait` takes 0.7 s even then, `ps` 0.1 s.
    pub fn database_up(&self, machine: &dyn Machine) -> Result<(), Failure> {
        let args = ["compose", "ps", "--format", "json", DATABASE];
        let healthy = machine
            .output("docker", &args, &self.root, &self.variables)
            .is_ok_and(|text| text.lines().any(is_healthy));
        if healthy {
            return Ok(());
        }
        self.run(&["up", "--detach", "--wait", DATABASE], true)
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
        let mut child = command
            .spawn()
            .map_err(|error| failed(args[0], &error.to_string()))?;
        let mut seen = 0;
        let status = loop {
            if let Some(status) = child
                .try_wait()
                .map_err(|e| failed(args[0], &e.to_string()))?
            {
                break status;
            }
            if let Some((received, signal)) = super::signal::received_since(seen) {
                // One signal at a time, so that compose reacts to each: the first stops the
                // container cleanly, the second forces it; past that, compose does not
                // answer, and is killed so that the terminal is given back.
                for count in seen + 1..=received {
                    match count {
                        1 => eprintln!("Stopping the app… Ctrl-C again to force."),
                        2 => eprintln!("Forcing… Ctrl-C again to leave without waiting."),
                        _ => {
                            let _ = child.kill();
                            let _ = child.wait();
                            eprintln!(
                                "Left without waiting for Docker: `balise dev status` says what runs, `balise dev stop` stops it."
                            );
                            return Ok(());
                        }
                    }
                    forward(&child, signal);
                }
                seen = received;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        match status.success() || super::stop_requested() {
            true => Ok(()),
            false => Err(failed(args[0], &super::app::describe(status))),
        }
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

/// What a command run without Rust on the machine says about it.
pub fn note(running: bool) -> &'static str {
    match running {
        true => {
            "No Rust on this machine: ran in the running dev container, which is slower. Installing Rust (https://rustup.rs) makes it faster."
        }
        false => {
            "No Rust on this machine: ran in a temporary dev container, which is slower. Installing Rust (https://rustup.rs), or keeping `balise dev` running, makes it faster."
        }
    }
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

/// Whether a line of `docker compose ps --format json` is a container running and healthy.
fn is_healthy(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    compact.contains(r#""State":"running""#) && compact.contains(r#""Health":"healthy""#)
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
            Ok(self.said.to_string())
        }
    }

    #[test]
    fn a_healthy_database_is_not_started_again() {
        let root = std::env::temp_dir().join("balise-database-up");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let machine = Asked {
            said: r#"{"Service":"db","State":"running","Health":"healthy"}"#,
            asked: Default::default(),
        };
        let compose = Compose::new(&root, &machine, false).unwrap();
        // Were it started, the real `docker compose up` would run here and fail: there is no
        // compose file in the folder.
        compose.database_up(&machine).unwrap();
        assert_eq!(
            *machine.asked.lock().unwrap(),
            ["compose ps --format json db"]
        );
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
}
