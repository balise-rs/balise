//! The front end's dev server: `pnpm dev` in `frontend/`, when `frontend/package.json` has a
//! `dev` script, whatever the framework. It listens on a port of its own, given in
//! `BALISE_DEV_FRONT_PORT`, to it and to the app, which passes it every request outside the
//! API: one origin for the page and the API. Its lines join the supervisor's.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant, SystemTime};

use balise_core::error_codes::{DEV0016, DEV0017, DEV0018, DEV0021};
use balise_core::event::{Event, Level};

use super::app;

/// The variable that gives the dev server's port, to it and to the app.
pub const PORT: &str = "BALISE_DEV_FRONT_PORT";

/// How the dev server's lines start, and pnpm's.
pub const LINE: &str = "Front end: ";

/// Whether the project has a front end to serve: a `dev` script in `frontend/package.json`.
pub fn wanted(root: &Path) -> bool {
    let Ok(text) = std::fs::read(root.join("frontend/package.json")) else {
        return false;
    };
    let Ok(package) = balise_core::json::parse(&text) else {
        return false;
    };
    crate::value::get(&package, "scripts").is_some_and(|s| crate::value::text(s, "dev").is_some())
}

/// The dev server, while the supervisor runs.
pub struct Front {
    dir: PathBuf,
    pub port: u16,
    child: Option<Child>,
    /// When the files of `frontend/` itself last changed, as last seen.
    changed: Option<SystemTime>,
    /// When `package.json` or the lockfile last changed, as last installed, and as they
    /// last failed to install.
    installed: Option<SystemTime>,
    failed: Option<SystemTime>,
    lines: Receiver<Event>,
    sender: Sender<Event>,
}

impl Front {
    /// The dev server of the project at `root`, on a free port, not started.
    pub fn new(root: &Path) -> Front {
        let port = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .and_then(|listener| listener.local_addr())
            .map_or(5173, |address| address.port());
        let (sender, lines) = channel();
        let dir = root.join("frontend");
        Front {
            changed: changed(&dir, None),
            dir,
            port,
            child: None,
            installed: None,
            failed: None,
            lines,
            sender,
        }
    }

    /// Installs the packages when `package.json` or the lockfile changed since, then starts
    /// the server. What to say about it.
    pub fn start(&mut self) -> Vec<Event> {
        let packages = changed_packages(&self.dir);
        let modules = modified(&self.dir.join("node_modules/.modules.yaml"));
        let missing = crate::frontend::missing_packages(&self.dir);
        let mut events = Vec::new();
        // A package `package.json` names and `node_modules` lacks is linked again, even when
        // the install is newer than the files (a pull, a stash, a `node_modules` that moved).
        if (modules.is_none() || modules < packages || !missing.is_empty())
            && self.installed != packages
        {
            // They failed to install as they are: once they change.
            if self.failed == packages {
                return events;
            }
            let linking = match missing.is_empty() {
                true => String::new(),
                false => format!(" (not linked: {})", missing.join(", ")),
            };
            events.push(Event::new(
                Level::Info,
                format!("{LINE}installing its packages{linking}"),
            ));
            if let Some(event) = self.install() {
                self.failed = packages;
                events.extend(self.lines.try_iter());
                events.push(event);
                return events;
            }
        }
        self.installed = packages;
        events.extend(self.start_server());
        events
    }

    /// `pnpm install`, whose lines are said only when it fails; why it failed.
    fn install(&self) -> Option<Event> {
        let output = match Command::new("pnpm")
            .arg("install")
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .output()
        {
            Ok(output) => output,
            Err(error) => return Some(not_installed(error)),
        };
        if output.status.success() {
            return None;
        }
        let mut said = String::new();
        for text in [&output.stdout, &output.stderr] {
            for line in String::from_utf8_lossy(text).lines() {
                if !line.trim().is_empty() {
                    said.push_str(line);
                    said.push('\n');
                    let _ = self
                        .sender
                        .send(Event::new(Level::Info, format!("{LINE}{line}")));
                }
            }
        }
        // A refusal of the project's policies has its own code.
        if let Some(refusal) = crate::pnpm::refusal(&said) {
            return Some(Event::coded(
                Level::Error,
                refusal.code,
                &[("packages", &refusal.packages)],
            ));
        }
        Some(Event::coded(
            Level::Error,
            DEV0017,
            &[("status", &app::describe(output.status))],
        ))
    }

    fn start_server(&mut self) -> Vec<Event> {
        let mut command = Command::new("pnpm");
        command
            .args(["run", "--silent", "dev"])
            .current_dir(&self.dir)
            .env(PORT, self.port.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // A group of its own, stopped as a whole: pnpm, and the server it started.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => return vec![not_installed(error)],
        };
        if let Some(out) = child.stdout.take() {
            forward(out, Level::Info, self.sender.clone());
        }
        if let Some(err) = child.stderr.take() {
            forward(err, Level::Warn, self.sender.clone());
        }
        self.child = Some(child);
        Vec::new()
    }

    /// What it wrote since, and whether it stopped. Started again when a file of
    /// `frontend/` itself changes: its packages, installed again, or its configuration
    /// once it stopped.
    pub fn poll(&mut self) -> Vec<Event> {
        let mut events: Vec<Event> = self.lines.try_iter().collect();
        if let Some(child) = self.child.as_mut()
            && let Ok(Some(status)) = child.try_wait()
        {
            self.child = None;
            events.extend(self.lines.try_iter());
            events.push(Event::coded(
                Level::Error,
                DEV0018,
                &[("status", &app::describe(status))],
            ));
        }
        let changed = changed(&self.dir, None);
        if changed != self.changed {
            self.changed = changed;
            let packages = changed_packages(&self.dir) != self.installed;
            if packages || self.child.is_none() {
                self.stop();
                events.extend(self.start());
                events.extend(self.lines.try_iter());
            }
        }
        events
    }

    /// Stops the server, as the supervisor stops the app, and the processes it started.
    pub fn stop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        signal_group(&child, false);
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        signal_group(&child, true);
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Drop for Front {
    fn drop(&mut self) {
        self.stop();
    }
}

/// `DEV0016`, pnpm is not found; `DEV0021`, it is but cannot be run.
fn not_installed(error: std::io::Error) -> Event {
    let code = match error.kind() {
        std::io::ErrorKind::NotFound => DEV0016,
        _ => DEV0021,
    };
    Event::coded(Level::Warn, code, &[("cause", &error.to_string())])
}

/// Sends each line of `from` as an event, from a thread of its own.
fn forward(from: impl Read + Send + 'static, level: Level, to: Sender<Event>) {
    std::thread::spawn(move || {
        for line in BufReader::new(from).lines().map_while(Result::ok) {
            if !line.trim().is_empty() {
                let _ = to.send(Event::new(level, format!("{LINE}{line}")));
            }
        }
    });
}

fn changed_packages(dir: &Path) -> Option<SystemTime> {
    changed(dir, Some(&["package.json", "pnpm-lock.yaml"]))
}

/// When the files of `dir` itself last changed, or only those `named`.
fn changed(dir: &Path, named: Option<&[&str]>) -> Option<SystemTime> {
    let entries = std::fs::read_dir(dir).ok()?;
    entries
        .filter_map(Result::ok)
        .filter(|entry| named.is_none_or(|names| names.iter().any(|n| entry.file_name() == **n)))
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            metadata.is_file().then(|| metadata.modified().ok())?
        })
        .max()
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

/// `SIGTERM`, or `SIGKILL` with `kill`, to the child's group.
#[cfg(unix)]
fn signal_group(child: &Child, kill: bool) {
    let signal = if kill { libc::SIGKILL } else { libc::SIGTERM };
    // SAFETY: signalling the group of a process this supervisor started in a group of its
    // own, and has not reaped.
    unsafe {
        libc::killpg(child.id() as libc::pid_t, signal);
    }
}

#[cfg(not(unix))]
fn signal_group(_: &Child, _: bool) {
    // Without groups, the child is killed after the grace period.
}
