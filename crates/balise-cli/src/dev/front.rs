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

/// What is said before the packages install, and once the dev server listens: [`ready`]
/// and the audit read them back from the journal.
///
/// [`ready`]: super::ready
pub const INSTALLING: &str = "Front end: installing its packages";
pub const STARTING: &str = "Front end: starting its dev server";
pub const FRONT_READY: &str = "Front end: ready on port ";

/// The codes with which the front end does not run, until a change: pnpm missing or not
/// run, its install refused or failed, the server stopped.
pub const FAILURES: &[&str] = &[
    "DEV0016", "DEV0017", "DEV0018", "DEV0021", "DEP0001", "DEP0002", "DEP0003",
];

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
    /// Whether the server listens, as said.
    listening: bool,
    /// What runs pnpm: `pnpm`.
    program: PathBuf,
    /// The foreign store already said, so it is said once.
    foreign: Option<String>,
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
            listening: false,
            program: PathBuf::from("pnpm"),
            foreign: None,
        }
    }

    /// Installs the packages when `package.json` or the lockfile changed since, then starts
    /// the server. What happens is said as it happens, not once the install ends.
    pub fn start(&mut self, say: &mut dyn FnMut(Event)) {
        // A `node_modules` installed from another path (the host's) names its store there:
        // pnpm would reinstall everything. Adopted before the mtime of the install is read.
        match crate::frontend::adopt_store(&self.dir) {
            crate::frontend::Adopted::Same => {}
            crate::frontend::Adopted::Moved(old) => say(Event::new(
                Level::Info,
                format!(
                    "{LINE}node_modules was installed from another path ({old}); its store is used where it is, nothing reinstalled"
                ),
            )),
            crate::frontend::Adopted::Foreign(recorded, expected) => {
                if self.foreign.as_ref() != Some(&recorded) {
                    say(Event::new(
                        Level::Info,
                        format!(
                            "{LINE}pnpm will reinstall: node_modules uses the store {recorded}, this one is {expected}; run pnpm install through balise dev"
                        ),
                    ));
                    self.foreign = Some(recorded);
                }
            }
        }
        let packages = changed_packages(&self.dir);
        let modules = modified(&self.dir.join("node_modules/.modules.yaml"));
        let missing = crate::frontend::missing_packages(&self.dir);
        // A package `package.json` names and `node_modules` lacks is linked again, even when
        // the install is newer than the files (a pull, a stash, a `node_modules` that moved).
        if (modules.is_none() || modules < packages || !missing.is_empty())
            && self.installed != packages
        {
            // They failed to install as they are: once they change.
            if self.failed == packages {
                return;
            }
            let linking = match missing.is_empty() {
                true => String::new(),
                false => format!(" (not linked: {})", missing.join(", ")),
            };
            say(Event::new(Level::Info, format!("{INSTALLING}{linking}")));
            let began = Instant::now();
            if let Some(event) = self.install(say) {
                self.failed = packages;
                say(event);
                return;
            }
            say(Event::new(
                Level::Info,
                format!(
                    "{LINE}packages installed in {:.1} s",
                    began.elapsed().as_secs_f64()
                ),
            ));
        }
        self.installed = packages;
        // A definite line at each start: the journal keeps only its last two files, and a
        // `ready` line alone could rotate out.
        say(Event::new(Level::Info, STARTING));
        if let Some(event) = self.start_server() {
            say(event);
        }
    }

    /// `pnpm install`, whose lines are said as they come; why it failed.
    fn install(&self, say: &mut dyn FnMut(Event)) -> Option<Event> {
        let mut child = match Command::new(&self.program)
            .arg("install")
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(error) => return Some(not_installed(error)),
        };
        let (sender, lines) = channel();
        if let Some(out) = child.stdout.take() {
            forward(out, Level::Info, sender.clone());
        }
        if let Some(err) = child.stderr.take() {
            forward(err, Level::Info, sender);
        }
        let mut said = String::new();
        // The channel closes when both pipes do, at the end of pnpm and of what it started.
        while let Ok(event) = lines.recv() {
            said.push_str(event.message.trim_start_matches(LINE));
            said.push('\n');
            say(event);
        }
        let status = match child.wait() {
            Ok(status) => status,
            Err(error) => return Some(not_installed(error)),
        };
        if status.success() {
            return None;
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
            &[("status", &app::describe(status))],
        ))
    }

    fn start_server(&mut self) -> Option<Event> {
        self.listening = false;
        let mut command = Command::new(&self.program);
        command
            .args(["run", "dev"])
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
            Err(error) => return Some(not_installed(error)),
        };
        if let Some(out) = child.stdout.take() {
            forward(out, Level::Info, self.sender.clone());
        }
        if let Some(err) = child.stderr.take() {
            forward(err, Level::Warn, self.sender.clone());
        }
        self.child = Some(child);
        None
    }

    /// What it wrote since, and whether it stopped. Started again when a file of
    /// `frontend/` itself changes: its packages, installed again, or its configuration
    /// once it stopped.
    pub fn poll(&mut self, say: &mut dyn FnMut(Event)) {
        for line in self.lines.try_iter() {
            say(line);
        }
        if let Some(child) = self.child.as_mut()
            && let Ok(Some(status)) = child.try_wait()
        {
            self.child = None;
            self.listening = false;
            for line in self.lines.try_iter() {
                say(line);
            }
            say(Event::coded(
                Level::Error,
                DEV0018,
                &[("status", &app::describe(status))],
            ));
        }
        // Said once, when the server accepts connections: the page answers from then on.
        if self.child.is_some() && !self.listening && super::listens(self.port) {
            self.listening = true;
            say(Event::new(
                Level::Info,
                format!("{FRONT_READY}{}", self.port),
            ));
        }
        let changed = changed(&self.dir, None);
        if changed != self.changed {
            self.changed = changed;
            let packages = changed_packages(&self.dir) != self.installed;
            if packages || self.child.is_none() {
                self.stop();
                self.listening = false;
                self.start(say);
                for line in self.lines.try_iter() {
                    say(line);
                }
            }
        }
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// The install is said as it runs, not once it ends.
    #[test]
    fn the_install_is_said_while_it_runs() {
        let root = std::env::temp_dir().join("balise-front-tests/install");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("frontend")).unwrap();
        std::fs::write(
            root.join("frontend/package.json"),
            r#"{"scripts":{"dev":"x"}}"#,
        )
        .unwrap();
        let pnpm = root.join("pnpm");
        std::fs::write(
            &pnpm,
            "#!/bin/sh\nif [ \"$1\" = install ]; then echo resolving; sleep 2; echo done; fi\nexit 0\n",
        )
        .unwrap();
        std::fs::set_permissions(&pnpm, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let mut front = Front::new(&root);
        front.program = pnpm;
        let mut said: Vec<(Instant, String)> = Vec::new();
        front.start(&mut |event| said.push((Instant::now(), event.message)));
        front.stop();
        let at = |start: &str| {
            said.iter()
                .find(|(_, m)| m.starts_with(start))
                .map(|(t, _)| *t)
        };
        let installing = at(INSTALLING).expect("said before the install");
        let resolving = at("Front end: resolving").expect("a line of pnpm");
        let installed = at("Front end: packages installed").expect("said after");
        // The line of pnpm is said a second before the install ends, whatever the load.
        assert!(installing <= resolving, "{said:?}");
        assert!(
            installed.duration_since(resolving) >= Duration::from_secs(1),
            "{said:?}"
        );
    }

    /// A `node_modules` installed on the host is adopted, and said once.
    #[test]
    fn a_node_modules_from_another_path_is_adopted() {
        let root = std::env::temp_dir().join("balise-front-tests/adopt");
        let _ = std::fs::remove_dir_all(&root);
        let front_dir = root.join("frontend");
        std::fs::create_dir_all(front_dir.join("node_modules")).unwrap();
        std::fs::write(front_dir.join("package.json"), r#"{"scripts":{"dev":"x"}}"#).unwrap();
        let modules = front_dir.join("node_modules/.modules.yaml");
        std::fs::write(
            &modules,
            "{\n  \"layoutVersion\": 5,\n  \"storeDir\": \"/host/p/frontend/node_modules/.pnpm-store/v11\"\n}\n",
        )
        .unwrap();
        let pnpm = root.join("pnpm");
        std::fs::write(
            &pnpm,
            "#!/bin/sh\nif [ \"$1\" = install ]; then echo installing; fi\nexit 0\n",
        )
        .unwrap();
        std::fs::set_permissions(&pnpm, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let mut front = Front::new(&root);
        front.program = pnpm;
        let mut said = Vec::new();
        front.start(&mut |event| said.push(event.message));
        front.stop();
        front.start(&mut |event| said.push(event.message));
        front.stop();
        let adopted: Vec<_> = said.iter().filter(|m| m.contains("another path")).collect();
        assert_eq!(adopted.len(), 1, "{said:?}");
        assert!(adopted[0].contains("/host/p/frontend/node_modules/.pnpm-store/v11"));
        assert!(!said.iter().any(|m| m.starts_with(INSTALLING)), "{said:?}");
        let text = std::fs::read_to_string(&modules).unwrap();
        let store = front_dir
            .canonicalize()
            .unwrap()
            .join("node_modules/.pnpm-store/v11");
        assert!(
            text.contains(&store.to_string_lossy().to_string()),
            "{text}"
        );
    }
}
