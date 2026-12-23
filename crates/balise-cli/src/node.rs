//! Where `pnpm` runs in `frontend/`, for `balise check`'s TypeScript and for the front-end
//! tests: in the dev container, or with the pnpm of this machine. It never installs the
//! packages on this machine.

use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use crate::dev::docker::Compose;
use crate::frontend;
use crate::tools::Machine;

/// In the dev container when it runs, whose pnpm installed the packages; in a temporary one
/// of its image, which installs them first; or with the pnpm of this machine; or nowhere,
/// without one.
pub enum Runner {
    Here,
    /// On this machine, with the packages installed and the same system as the container's;
    /// where it does not start, in a temporary container.
    HereOrTemporary(Box<Compose>),
    Container(Box<Compose>),
    Temporary(Box<Compose>),
    Nowhere,
}

/// The exit status of a container whose install failed, its output after.
pub const NOT_INSTALLED: i32 = 97;

/// The shell version of `frontend::adopt_store`, run in `frontend/` before the install: the
/// CLI cannot be called here (it is the container's, and this script has to work with any
/// `balise-cli` the image has). It rewrites the `storeDir` entry of `node_modules/.modules.yaml`
/// when it names another path's `node_modules/.pnpm-store`, and keeps the file's mtime.
pub(crate) const ADOPT_STORE: &str = r#"if [ -f node_modules/.modules.yaml ]; then ref=$(mktemp) && cp -p node_modules/.modules.yaml "$ref" && sed -i -E 's|("?storeDir"?: *"?)/[^"]*/node_modules/\.pnpm-store/|\1'"$PWD"'/node_modules/.pnpm-store/|' node_modules/.modules.yaml && touch -r "$ref" node_modules/.modules.yaml; rm -f "$ref"; fi"#;

impl Runner {
    /// Where `balise check` runs pnpm: a temporary container only from an image already
    /// built, so that a check never builds one.
    pub fn select(root: &Path, machine: &dyn Machine) -> Runner {
        if machine.installed("docker")
            && let Ok(compose) = Compose::new(root, machine, false)
        {
            if compose.running(machine).unwrap_or(false) {
                return Runner::Container(Box::new(compose));
            }
            if compose.built(machine) {
                // A Linux host runs what the container's Linux installed, in a tenth of the
                // time of a container (0.2 s, against 4 s). Elsewhere the packages are not
                // those of this machine.
                if machine.os().contains("Linux")
                    && machine.installed("pnpm")
                    && not_installed(&root.join("frontend")).is_none()
                {
                    return Runner::HereOrTemporary(Box::new(compose.assume_built()));
                }
                return Runner::Temporary(Box::new(compose.assume_built()));
            }
        }
        match machine.installed("pnpm") {
            true => Runner::Here,
            false => Runner::Nowhere,
        }
    }

    /// Where the front-end tests run: as [`Runner::select`], but they have to run, so a
    /// temporary container builds its image when needed, and this machine only counts with
    /// the packages installed.
    pub fn for_tests(root: &Path, machine: &dyn Machine) -> Runner {
        let here = machine.installed("pnpm") && not_installed(&root.join("frontend")).is_none();
        if machine.installed("docker")
            && let Ok(compose) = Compose::new(root, machine, false)
        {
            if compose.running(machine).unwrap_or(false) {
                return Runner::Container(Box::new(compose));
            }
            let built = compose.built(machine);
            let compose = Box::new(match built {
                true => compose.assume_built(),
                false => compose,
            });
            return match here && (!built || machine.os().contains("Linux")) {
                true => Runner::HereOrTemporary(compose),
                false => Runner::Temporary(compose),
            };
        }
        match here {
            true => Runner::Here,
            false => Runner::Nowhere,
        }
    }

    /// Gives `run` the command of `pnpm <args>` in the `frontend/` folder `dir`, and whether
    /// it runs in a container; `None` when there is nowhere to run it. A temporary container
    /// installs the packages first, the running one only with `install`: a failed install
    /// exits with [`NOT_INSTALLED`].
    pub fn execute<T>(
        &self,
        dir: &Path,
        args: &[&str],
        install: bool,
        mut run: impl FnMut(Command, bool) -> io::Result<T>,
    ) -> Option<io::Result<T>> {
        let here = || {
            let mut command = Command::new("pnpm");
            command.args(args).current_dir(dir).stdin(Stdio::null());
            command
        };
        let contained = |compose: &Compose, running: bool, install: bool| {
            let script = match install {
                true => format!(
                    r#"cd frontend && {ADOPT_STORE}; if ! said=$(pnpm install --frozen-lockfile 2>&1); then printf '%s\n' "$said"; exit {NOT_INSTALLED}; fi; exec pnpm "$@""#
                ),
                false => r#"cd frontend && exec pnpm "$@""#.to_string(),
            };
            compose
                .command(running, &script, args)
                .map_err(|failure| io::Error::other(failure.message))
        };
        let temporary = |compose: &Compose| contained(compose, false, true);
        match self {
            Runner::Here => Some(run(here(), false)),
            Runner::HereOrTemporary(compose) => match run(here(), false) {
                Ok(done) => Some(Ok(done)),
                Err(_) => Some(temporary(compose).and_then(|command| run(command, true))),
            },
            Runner::Container(compose) => {
                Some(contained(compose, true, install).and_then(|command| run(command, true)))
            }
            Runner::Temporary(compose) => {
                Some(temporary(compose).and_then(|command| run(command, true)))
            }
            Runner::Nowhere => None,
        }
    }
}

/// Why the packages of a front end are not installed as its files say.
pub struct NotInstalled {
    why: &'static str,
    /// The packages `package.json` names that `node_modules` lacks, if any.
    missing: Vec<String>,
}

impl std::fmt::Display for NotInstalled {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.why)?;
        if !self.missing.is_empty() {
            let shown: Vec<String> = self
                .missing
                .iter()
                .take(SHOWN)
                .map(|p| format!("`{p}`"))
                .collect();
            write!(f, " (not linked in `node_modules`: {}", shown.join(", "))?;
            if self.missing.len() > SHOWN {
                write!(f, " and {} more", self.missing.len() - SHOWN)?;
            }
            f.write_str(")")?;
        }
        Ok(())
    }
}

/// `pnpm add` writes `package.json` a few milliseconds after it records its install: files
/// written this soon after are the install's own.
const WRITTEN_AFTER: Duration = Duration::from_secs(2);

/// The packages named at most in a message: the rest are counted.
const SHOWN: usize = 5;

/// Why the packages of `dir` are not installed as its files say, or `None` when they are:
/// installed since `package.json` and the lockfile last changed, and each package they name
/// linked in `node_modules`.
pub fn not_installed(dir: &Path) -> Option<NotInstalled> {
    let modified = |name: &str| -> Option<SystemTime> {
        std::fs::metadata(dir.join(name)).ok()?.modified().ok()
    };
    let packages = modified("package.json").max(modified("pnpm-lock.yaml"));
    let missing = frontend::missing_packages(dir);
    let why = match modified("node_modules/.modules.yaml") {
        None => "its packages are not installed yet",
        Some(installed) if packages.is_some_and(|p| p > installed + WRITTEN_AFTER) => {
            "its packages are not installed since `package.json` or the lockfile changed"
        }
        Some(_) if !missing.is_empty() => "its packages are installed but not all linked",
        Some(_) => return None,
    };
    Some(NotInstalled { why, missing })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_pnpm_writes_just_after_its_record_is_installed() {
        let dir = std::env::temp_dir().join(format!("balise-installed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("node_modules")).unwrap();
        std::fs::write(dir.join("package.json"), "{}").unwrap();
        std::fs::write(dir.join("node_modules/.modules.yaml"), "").unwrap();
        let written = SystemTime::now();
        let installed = |ago: u64| {
            std::fs::OpenOptions::new()
                .write(true)
                .open(dir.join("node_modules/.modules.yaml"))
                .unwrap()
                .set_modified(written - Duration::from_secs(ago))
                .unwrap();
            not_installed(&dir).is_none()
        };
        assert!(installed(1));
        assert!(!installed(60));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
