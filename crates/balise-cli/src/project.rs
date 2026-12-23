//! The project the CLI works on: found from the current folder upwards.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use balise_core::config::load::{self, Files, Mode};
use balise_core::config::{Config, Environment};
use balise_core::error_codes::{CLI0010, DEV0046};
use balise_core::event::Event;
use balise_core::json::Value;

use crate::Failure;

/// The project around `dir`: the first folder upwards with `Cargo.toml` and `balise.toml`.
pub fn root(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|dir| dir.join("Cargo.toml").is_file() && dir.join("balise.toml").is_file())
        .map(Path::to_path_buf)
}

/// The project around `dir`, or `CLI0010` for `command`.
pub fn require(dir: &Path, command: &str) -> Result<PathBuf, Failure> {
    root(dir).ok_or_else(|| {
        Failure::problem(
            CLI0010,
            &[("command", command), ("path", &dir.display().to_string())],
            &[],
        )
    })
}

/// The package's name in `Cargo.toml`: the name of the app's binary.
pub fn package_name(root: &Path) -> Option<String> {
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).ok()?;
    let mut in_package = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            in_package = line == "[package]";
        } else if in_package && let Some(value) = line.strip_prefix("name") {
            let value = value.trim_start().strip_prefix('=')?.trim();
            return Some(value.trim_matches('"').to_string());
        }
    }
    None
}

/// Whether the project has the `orm` module: alone, or with the driver of its engine, which
/// enables it.
pub fn has_orm(root: &Path) -> bool {
    ["orm", "postgres", "sqlite"]
        .iter()
        .any(|feature| has_feature(root, feature))
}

/// Whether the project's database is PostgreSQL, which runs in the dev environment.
pub fn uses_postgres(root: &Path) -> bool {
    has_feature(root, "postgres")
}

/// Whether the project enables a feature of `balise`: `orm` in
/// `balise = { version = "…", features = ["orm"] }`.
pub fn has_feature(root: &Path, feature: &str) -> bool {
    let Ok(manifest) = std::fs::read_to_string(root.join("Cargo.toml")) else {
        return false;
    };
    let quoted = format!("\"{feature}\"");
    let mut section = String::new();
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line.to_string();
        } else if section == "[dependencies.balise]" && line.starts_with("features") {
            return line.contains(&quoted);
        } else if section == "[dependencies]"
            && line.starts_with("balise")
            && line[6..].trim_start().starts_with('=')
        {
            return line.contains("features") && line.contains(&quoted);
        }
    }
    false
}

/// Where cargo writes what it builds: `CARGO_TARGET_DIR`, or what cargo says, which knows of
/// a workspace and of its own configuration. `target/` of the project without cargo.
pub fn target_dir(root: &Path) -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) => root.join(dir),
        None => cargo_metadata(root).map_or_else(|| root.join("target"), |found| found.target),
    }
}

/// The folder of `Cargo.lock`: the workspace's, or the project's.
pub fn workspace_root(root: &Path) -> PathBuf {
    match alone(root) {
        true => root.to_path_buf(),
        false => cargo_metadata(root).map_or_else(|| root.to_path_buf(), |found| found.workspace),
    }
}

/// What cargo says of the project's folders.
#[derive(Clone)]
struct Metadata {
    target: PathBuf,
    workspace: PathBuf,
    /// The project's folder, spelled as cargo spells it, like `workspace`.
    package: PathBuf,
}

/// Asks `cargo metadata`, once per project in this process: about 30 ms. `None` without
/// cargo, or when it cannot read the project, which the next build says why.
fn cargo_metadata(root: &Path) -> Option<Metadata> {
    static ASKED: Mutex<BTreeMap<PathBuf, Metadata>> = Mutex::new(BTreeMap::new());
    let mut asked = ASKED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(found) = asked.get(root) {
        return Some(found.clone());
    }
    let value = ask_metadata(root, None)?;
    let path = |value: &Value, key| crate::value::text(value, key).map(PathBuf::from);
    let here = std::fs::canonicalize(root).ok()?;
    let package = crate::value::array(&value, "packages")
        .iter()
        .filter_map(|package| Some(path(package, "manifest_path")?.parent()?.to_path_buf()))
        .find(|folder| std::fs::canonicalize(folder).is_ok_and(|folder| folder == here))?;
    let found = Metadata {
        target: path(&value, "target_directory")?,
        workspace: path(&value, "workspace_root")?,
        package,
    };
    asked.insert(root.to_path_buf(), found.clone());
    Some(found)
}

/// What `cargo metadata --no-deps` answers for the project at `root`, or for another
/// `manifest`: the packages of its workspace and what each depends on. No resolution, so no
/// network, no `Cargo.lock` written, and nothing to download.
fn ask_metadata(root: &Path, manifest: Option<&Path>) -> Option<Value> {
    let mut command = Command::new("cargo");
    command.args([
        "metadata",
        "--no-deps",
        "--format-version",
        "1",
        "--offline",
    ]);
    if let Some(manifest) = manifest {
        command.arg("--manifest-path").arg(manifest);
    }
    let output = command
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    balise_core::json::parse(&output.stdout).ok()
}

/// Whether the project is surely not a member of a workspace above it, without asking cargo.
fn alone(root: &Path) -> bool {
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap_or_default();
    let above = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    has_workspace_table(&manifest)
        || (!names_its_workspace(&manifest)
            && !above
                .ancestors()
                .skip(1)
                .any(|folder| folder.join("Cargo.toml").is_file()))
}

/// Whether `[package]` says where its workspace is, `workspace = "../ws"`: how a member outside
/// the workspace's folder is declared.
fn names_its_workspace(manifest: &str) -> bool {
    let mut in_package = false;
    manifest.lines().map(str::trim).any(|line| {
        if line.starts_with('[') {
            in_package = line == "[package]";
        }
        in_package
            && line
                .strip_prefix("workspace")
                .is_some_and(|rest| rest.trim_start().starts_with('='))
    })
}

fn has_workspace_table(manifest: &str) -> bool {
    manifest
        .lines()
        .map(str::trim)
        .any(|line| line.starts_with("[workspace]") || line.starts_with("[workspace."))
}

/// What cargo puts before the project's source files in the paths it gives the compiler, and
/// so in every location of the app: the project's folder relative to the workspace's root
/// (`crates/shop/`), or its absolute path when it is outside that folder. Empty for a project
/// alone.
pub fn prefix(root: &Path) -> String {
    if alone(root) {
        return String::new();
    }
    cargo_metadata(root).map_or_else(String::new, |found| {
        prefix_of(&found.workspace, &found.package)
    })
}

fn prefix_of(workspace: &Path, package: &Path) -> String {
    let folder = package.strip_prefix(workspace).unwrap_or(package);
    match folder.as_os_str().is_empty() {
        true => String::new(),
        false => format!("{}{}", folder.display(), std::path::MAIN_SEPARATOR),
    }
}

/// `text` from the app or from cargo, with its locations relative to the project, as for a
/// project alone. See [`without_prefix`].
pub fn local(root: &Path, text: String) -> String {
    match without_prefix(&prefix(root), &text) {
        Cow::Borrowed(_) => text,
        Cow::Owned(local) => local,
    }
}

/// `text` without `prefix` where it begins a location: a path to a source file of the
/// project, not a part of a longer path. `text` may be JSON, or colored for a terminal.
pub fn without_prefix<'a>(prefix: &str, text: &'a str) -> Cow<'a, str> {
    if prefix.is_empty() || !text.contains(prefix.trim_end_matches(['/', '\\'])) {
        return Cow::Borrowed(text);
    }
    let strip = |text: &str, prefix: &str| {
        let mut out = String::with_capacity(text.len());
        let mut copied = 0;
        for (at, found) in text.match_indices(prefix) {
            let rest = &text[at + found.len()..];
            if starts_a_path(&text[..at]) && is_source(rest) {
                out.push_str(&text[copied..at]);
                copied = at + found.len();
            }
        }
        out.push_str(&text[copied..]);
        out
    };
    let mut out = strip(text, prefix);
    // As JSON writes a Windows path.
    if prefix.contains('\\') {
        out = strip(&out, &prefix.replace('\\', "\\\\"));
    }
    Cow::Owned(out)
}

fn starts_a_path(before: &str) -> bool {
    let Some(last) = before.chars().next_back() else {
        return true;
    };
    if last.is_whitespace() || "\"'`([{<=:,".contains(last) {
        return true;
    }
    // A line break or a tab in a JSON string.
    if before.ends_with("\\n") || before.ends_with("\\t") {
        return true;
    }
    // The end of a terminal's color, raw or in a JSON string.
    before.strip_suffix('m').is_some_and(|color| {
        let color = color.trim_end_matches(|c: char| c.is_ascii_digit() || c == ';');
        color.ends_with("\x1b[") || color.ends_with("\\u001b[")
    })
}

fn is_source(path: &str) -> bool {
    path.starts_with("build.rs")
        || ["src", "tests", "benches", "examples", "migrations"]
            .iter()
            .any(|folder| {
                path.strip_prefix(folder)
                    .is_some_and(|rest| rest.starts_with(['/', '\\']))
            })
}

/// A file of a compiler's diagnostic, relative to the project: `src/main.rs`, or
/// `../shared/src/lib.rs` for another member of the workspace. A dependency's absolute path
/// is left as it is.
pub fn compiler_path(root: &Path, file: &str) -> String {
    let prefix = prefix(root);
    if prefix.is_empty() {
        return file.to_string();
    }
    match file.strip_prefix(&prefix) {
        Some(local) => local.to_string(),
        None if Path::new(file).is_absolute() => file.to_string(),
        None => cargo_metadata(root).map_or_else(
            || file.to_string(),
            |found| relative(&found.package, &found.workspace.join(file)),
        ),
    }
}

/// `file` as the project at `root` names it: `src/main.rs`, or `../shared/src/lib.rs` for a
/// file of a shared crate, which is canonical.
pub(crate) fn shown(root: &Path, file: &Path) -> PathBuf {
    match file.strip_prefix(root) {
        Ok(local) => local.to_path_buf(),
        Err(_) => PathBuf::from(relative(&canonical(root), file)),
    }
}

/// `file` from `folder`, both absolute.
fn relative(folder: &Path, file: &Path) -> String {
    let shared = folder
        .components()
        .zip(file.components())
        .take_while(|(a, b)| a == b)
        .count();
    folder
        .components()
        .skip(shared)
        .map(|_| Component::ParentDir)
        .chain(file.components().skip(shared))
        .collect::<PathBuf>()
        .display()
        .to_string()
}

/// What of the project lies outside its folder, the only one the dev container and `balise
/// build` see: what it inherits from a workspace, or a dependency by path. A local checkout of
/// Balise is not one: they mount it.
fn outside_folder(root: &Path) -> Option<String> {
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).ok()?;
    let inherits = !has_workspace_table(&manifest);
    for line in manifest_lines(&manifest) {
        if inherits && line.compact.contains("workspace=true") {
            return Some(format!(
                "`{}` in `[{}]` comes from a workspace",
                line.text, line.section
            ));
        }
        if let Some((dependency, path)) = line.path_dependency()
            && dependency != "balise"
            && leaves(Path::new(path))
        {
            return Some(format!(
                "`{dependency}` is at `{path}`, outside the project"
            ));
        }
    }
    None
}

/// A line of a manifest, under its section.
struct ManifestLine<'a> {
    section: String,
    text: &'a str,
    /// Without its spaces.
    compact: String,
}

/// The lines of a manifest that are neither comments nor section headers.
fn manifest_lines(manifest: &str) -> impl Iterator<Item = ManifestLine<'_>> {
    let mut section = String::new();
    manifest.lines().map(str::trim).filter_map(move |text| {
        if text.starts_with('#') {
            return None;
        }
        if text.starts_with('[') {
            section = text.trim_matches(['[', ']']).to_string();
            return None;
        }
        Some(ManifestLine {
            section: section.clone(),
            text,
            compact: text.split_whitespace().collect(),
        })
    })
}

impl ManifestLine<'_> {
    /// The dependency this line gives a path to, and that path, as written.
    fn path_dependency(&self) -> Option<(&str, &str)> {
        let compact = self.compact.as_str();
        let (dependency, key) = match self.section.rsplit_once("dependencies.") {
            Some((_, name)) => (name, compact),
            None if self.section.ends_with("dependencies") => {
                let name = compact.split(['=', '.']).next().unwrap_or_default();
                let start = compact.find("{path=").map(|at| at + 1);
                let start = start.or_else(|| compact.find(",path=").map(|at| at + 1));
                let start = start.or_else(|| compact.find(".path=").map(|at| at + 1));
                (name, start.map_or("", |at| &compact[at..]))
            }
            None => return None,
        };
        let path = key.strip_prefix("path=")?.split(['"', '\'']).nth(1)?;
        Some((dependency, path))
    }
}

/// A crate of this machine the project depends on by a path, directly or not: what the app
/// is built from besides its own folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedCrate {
    /// Canonical when it exists.
    pub folder: PathBuf,
    /// The folder of its library, when it is not under `src/`.
    pub lib: Option<PathBuf>,
    /// Only the project's tests are built from it.
    pub dev_only: bool,
}

/// The shared crates of a project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shared {
    pub crates: Vec<SharedCrate>,
    /// The `Cargo.toml` of the workspace the project is a member of.
    pub workspace: Option<PathBuf>,
    /// Cargo could read every manifest; otherwise some crates may be missing from the list.
    pub complete: bool,
}

/// A manifest as it was when read: when it changed, and its size.
type Stamp = Option<(SystemTime, u64)>;

fn stamp(file: &Path) -> Stamp {
    let meta = std::fs::metadata(file).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// The crates the project at `root` depends on by a path. A dependency named `balise` is not
/// one: a checkout of Balise builds the CLI too. Cargo is asked only for a project that is a
/// member of a workspace or has such a dependency, and again once one of the manifests read
/// changed.
pub fn shared_crates(root: &Path) -> Shared {
    type Answers = BTreeMap<PathBuf, (Vec<(PathBuf, Stamp)>, Shared)>;
    static ASKED: Mutex<Answers> = Mutex::new(BTreeMap::new());
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap_or_default();
    if alone(root)
        && manifest_lines(&manifest)
            .filter_map(|line| Some(line.path_dependency()?.0 == "balise"))
            .all(|balise| balise)
    {
        return Shared {
            complete: true,
            ..Shared::default()
        };
    }
    let mut asked = ASKED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((stamps, found)) = asked.get(root)
        && stamps.iter().all(|(file, then)| stamp(file) == *then)
    {
        return found.clone();
    }
    let started = SystemTime::now() - Duration::from_millis(100);
    let found = walk(root, &manifest);
    let stamps: Vec<(PathBuf, Stamp)> = found
        .crates
        .iter()
        .map(|shared| shared.folder.join("Cargo.toml"))
        .chain(found.workspace.clone())
        .chain([root.join("Cargo.toml")])
        .map(|file| {
            let now = stamp(&file);
            (file, now)
        })
        .collect();
    // A manifest written while cargo was reading may not be the one it read.
    let settled = stamps
        .iter()
        .all(|(_, stamp)| stamp.is_some_and(|(modified, _)| modified < started));
    match found.complete && settled {
        true => asked.insert(root.to_path_buf(), (stamps, found.clone())),
        false => asked.remove(root),
    };
    found
}

/// What one package of cargo's answers says.
#[derive(Default)]
struct Package {
    /// Its dependencies by a path: the folder, and whether it is a dev-dependency.
    paths: Vec<(PathBuf, bool)>,
    lib: Option<PathBuf>,
}

/// The packages of an answer of `cargo metadata`, by canonical folder.
fn packages(answer: &Value, into: &mut BTreeMap<PathBuf, Package>) {
    use crate::value::{array, text};
    for package in array(answer, "packages") {
        let Some(folder) = text(package, "manifest_path").and_then(|m| Path::new(m).parent())
        else {
            continue;
        };
        let folder = canonical(folder);
        let paths = array(package, "dependencies")
            .iter()
            .filter(|dependency| text(dependency, "name") != Some("balise"))
            .filter_map(|dependency| {
                let path = canonical(Path::new(text(dependency, "path")?));
                Some((path, text(dependency, "kind") == Some("dev")))
            })
            .collect();
        let lib = array(package, "targets")
            .iter()
            .filter(|target| {
                !array(target, "kind").iter().any(|kind| {
                    matches!(
                        kind,
                        Value::Text(kind)
                            if ["bin", "test", "bench", "example", "custom-build"]
                                .contains(&kind.as_str())
                    )
                })
            })
            .filter_map(|target| Path::new(text(target, "src_path")?).parent())
            .map(canonical)
            .find(|lib| !lib.starts_with(folder.join("src")));
        into.insert(folder, Package { paths, lib });
    }
}

/// Follows the dependencies by a path from the project: all of its own, then the normal and
/// build ones of each crate, as cargo builds them.
fn walk(root: &Path, manifest: &str) -> Shared {
    let here = canonical(root);
    let mut known = BTreeMap::new();
    let first = ask_metadata(root, None);
    if let Some(answer) = &first {
        packages(answer, &mut known);
    }
    let workspace = match alone(root) {
        true => None,
        false => first
            .as_ref()
            .and_then(|answer| crate::value::text(answer, "workspace_root"))
            .map(|folder| Path::new(folder).join("Cargo.toml"))
            .or_else(|| {
                here.ancestors()
                    .skip(1)
                    .map(|folder| folder.join("Cargo.toml"))
                    .find(|file| {
                        std::fs::read_to_string(file).is_ok_and(|text| has_workspace_table(&text))
                    })
            }),
    };
    let mut found = Shared {
        crates: Vec::new(),
        workspace,
        complete: true,
    };
    let Some(root_paths) = known.get(&here).map(|package| package.paths.clone()) else {
        // Cargo cannot read the project: what its manifests name is still watched, so that
        // the crate that is missing is seen when it appears.
        found.complete = false;
        let above = found
            .workspace
            .as_ref()
            .and_then(|file| Some((file.parent()?, std::fs::read_to_string(file).ok()?)));
        for (folder, text) in [(here.as_path(), manifest.to_string())]
            .into_iter()
            .chain(above)
        {
            for line in manifest_lines(&text) {
                let Some((name, path)) = line.path_dependency() else {
                    continue;
                };
                let path = canonical(&folder.join(path));
                if name != "balise" && path != here {
                    add(
                        &mut found.crates,
                        &here,
                        SharedCrate {
                            folder: path,
                            lib: None,
                            dev_only: line.section.contains("dev-dependencies"),
                        },
                    );
                }
            }
        }
        return found;
    };
    let mut visited = std::collections::BTreeSet::from([here.clone()]);
    for dev_only in [false, true] {
        let mut queue: std::collections::VecDeque<PathBuf> = root_paths
            .iter()
            .filter(|(_, dev)| *dev == dev_only)
            .map(|(path, _)| path.clone())
            .collect();
        while let Some(folder) = queue.pop_front() {
            if !visited.insert(folder.clone()) {
                continue;
            }
            // Not a member of the project's workspace: asked for itself.
            if !known.contains_key(&folder)
                && let Some(answer) = ask_metadata(root, Some(&folder.join("Cargo.toml")))
            {
                packages(&answer, &mut known);
            }
            let lib = match known.get(&folder) {
                Some(package) => {
                    let below = package.paths.iter().filter(|(_, dev)| !dev);
                    queue.extend(below.map(|(path, _)| path.clone()));
                    package.lib.clone()
                }
                None => {
                    found.complete = false;
                    None
                }
            };
            add(
                &mut found.crates,
                &here,
                SharedCrate {
                    folder,
                    lib,
                    dev_only,
                },
            );
        }
    }
    found
}

/// Adds a shared crate, unless the project's `src/` already holds it.
fn add(crates: &mut Vec<SharedCrate>, root: &Path, shared: SharedCrate) {
    if !shared.folder.starts_with(root.join("src")) {
        crates.push(shared);
    }
}

/// `path` canonical, or without its `.` and `..` when nothing is there yet.
fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| {
        let mut plain = PathBuf::new();
        for part in path.components() {
            match part {
                Component::CurDir => {}
                Component::ParentDir => {
                    plain.pop();
                }
                part => plain.push(part),
            }
        }
        plain
    })
}

/// The files the project is built from outside its own folders: of each shared crate its
/// manifest, build script and sources, and the workspace's manifest. With `dev`, those of the
/// crates only the tests use too. Some may not exist.
pub fn shared_files(shared: &Shared, dev: bool) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = shared.workspace.clone().into_iter().collect();
    for krate in shared.crates.iter().filter(|krate| dev || !krate.dev_only) {
        files.push(krate.folder.join("Cargo.toml"));
        files.push(krate.folder.join("build.rs"));
        files_under(&krate.folder.join("src"), true, &mut files);
        if let Some(lib) = &krate.lib {
            files_under(lib, true, &mut files);
        }
    }
    files
}

/// Adds the files under `dir` to `files`; with `skip`, not those of `target/` folders and of
/// hidden ones.
pub fn files_under(dir: &Path, skip: bool, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        // The type the directory gives, without reading each file's metadata a second time;
        // a link is read through, as its target.
        let directory = match entry.file_type() {
            Ok(kind) if kind.is_symlink() => entry.path().is_dir(),
            Ok(kind) => kind.is_dir(),
            Err(_) => false,
        };
        if !directory {
            files.push(entry.path());
            continue;
        }
        let name = entry.file_name();
        if !(skip && (name == "target" || name.to_string_lossy().starts_with('.'))) {
            files_under(&entry.path(), skip, files);
        }
    }
}

/// Whether a relative `path` goes out of the folder it starts from.
fn leaves(path: &Path) -> bool {
    let mut depth = 0i32;
    path.components().any(|part| {
        match part {
            Component::Normal(_) => depth += 1,
            Component::ParentDir => depth -= 1,
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return true,
        }
        depth < 0
    })
}

/// `DEV0046` when a container of the project's folder cannot build the app.
pub fn builds_in_a_container(root: &Path) -> Result<(), Failure> {
    match outside_folder(root) {
        Some(cause) => Err(Failure::problem(DEV0046, &[("cause", &cause)], &[])),
        None => Ok(()),
    }
}

/// The project's dev configuration, read as the app reads it with these environment
/// variables. Balise's defaults when it cannot be read: the app reports why when it starts.
pub fn config(root: &Path, variables: &[(String, String)]) -> Config {
    loaded(root, variables).unwrap_or_else(|_| Config::defaults(Environment::Dev))
}

/// [`config`], or why it cannot be read, for a command that needs one of its values.
pub fn loaded(root: &Path, variables: &[(String, String)]) -> Result<Config, Vec<Event>> {
    let read = |name: &str| -> &'static str {
        let text = std::fs::read_to_string(root.join(name)).unwrap_or_default();
        Box::leak(text.into_boxed_str())
    };
    let files = Files {
        migrations: &[],
        assets: &[],
        config: read("balise.toml"),
        budgets: read("budgets.toml"),
        crate_name: "app",
        version: "0.1.0",
        commit: None,
        root: "",
    };
    let dev = Environment::Dev;
    load::load(&files, dev, dev, variables, Mode::Tool).map(|loaded| loaded.config)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"
port = 4100

[session]
idle = "2d"
cache = "0"

[auth]
lockout = "30min"

[mail]
from = "Shop <no-reply@example.com>"

[http]
timeout = "20s"
"#;

    #[test]
    fn a_workspace_gives_its_folders_and_the_prefix_of_its_members() {
        let parent = std::env::temp_dir().join(format!("balise-project-ws-{}", std::process::id()));
        let folder = parent.join("ws");
        let elsewhere = parent.join("elsewhere");
        let member = folder.join("crates/shop");
        let alone = folder.join("alone");
        for dir in [&member, &alone, &elsewhere] {
            std::fs::create_dir_all(dir.join("src")).unwrap();
            std::fs::write(dir.join("src/lib.rs"), "").unwrap();
        }
        let package = "[package]\nname = \"shop\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
        std::fs::write(
            folder.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/shop\", \"../elsewhere\"]\nexclude = [\"alone\"]\nresolver = \"3\"\n",
        )
        .unwrap();
        std::fs::write(member.join("Cargo.toml"), package).unwrap();
        std::fs::write(alone.join("Cargo.toml"), package).unwrap();
        // A member outside the workspace's folder names it.
        std::fs::write(
            elsewhere.join("Cargo.toml"),
            format!(
                "{}workspace = \"../ws\"\n",
                package.replace("\"shop\"", "\"away\"")
            ),
        )
        .unwrap();

        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(prefix(&member), format!("crates{sep}shop{sep}"));
        assert!(workspace_root(&member).join("crates").is_dir());
        assert_eq!(prefix(&alone), "");
        assert_eq!(workspace_root(&alone), alone);
        // Its files are given by their absolute path.
        let outside = prefix(&elsewhere);
        assert!(Path::new(&outside).is_absolute(), "{outside}");
        assert!(outside.ends_with(&format!("elsewhere{sep}")), "{outside}");
        assert!(workspace_root(&elsewhere).ends_with("ws"));
        assert_eq!(
            compiler_path(&elsewhere, &format!("{outside}src{sep}lib.rs")),
            format!("src{sep}lib.rs")
        );
        // `CARGO_TARGET_DIR`, which the tests may run with, wins over what cargo says.
        match std::env::var_os("CARGO_TARGET_DIR") {
            Some(dir) => assert_eq!(target_dir(&member), member.join(dir)),
            None => {
                assert!(!target_dir(&member).starts_with(&member));
                assert!(target_dir(&alone).ends_with("alone/target"));
            }
        }
        assert_eq!(
            compiler_path(&member, "crates/shop/src/main.rs"),
            "src/main.rs"
        );
        assert_eq!(
            compiler_path(&member, "crates/shared/src/lib.rs"),
            format!("..{sep}shared{sep}src{sep}lib.rs")
        );
        std::fs::remove_dir_all(&parent).unwrap();
    }

    #[test]
    fn the_prefix_is_removed_from_locations_only() {
        let local = |text| without_prefix("crates/shop/", text).into_owned();
        assert_eq!(local("crates/shop/src/a.rs:3"), "src/a.rs:3");
        assert_eq!(
            local(r#"{"location":"crates/shop/src/a.rs:3","m":"at\ncrates/shop/tests/b.rs"}"#),
            r#"{"location":"src/a.rs:3","m":"at\ntests/b.rs"}"#
        );
        assert_eq!(
            local("\x1b[2mcrates/shop/src/a.rs\x1b[0m"),
            "\x1b[2msrc/a.rs\x1b[0m"
        );
        for kept in [
            "my-crates/shop/src/a.rs",
            "../crates/shop/src/a.rs",
            "the folder crates/shop/ of the app",
            "crates/shared/src/a.rs",
        ] {
            assert_eq!(local(kept), kept);
        }
        assert_eq!(prefix_of(Path::new("/w"), Path::new("/w")), "");
        assert_eq!(
            prefix_of(Path::new("/w"), Path::new("/elsewhere/shop")),
            format!("/elsewhere/shop{}", std::path::MAIN_SEPARATOR)
        );
    }

    #[test]
    fn what_a_container_would_not_see_is_said() {
        let root =
            std::env::temp_dir().join(format!("balise-project-outside-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let outside = |manifest: &str| {
            std::fs::write(root.join("Cargo.toml"), manifest).unwrap();
            outside_folder(&root).is_some()
        };
        for seen in [
            "[dependencies]\nbalise = { path = \"../balise/crates/balise\" }\nserde = \"1\"\n",
            "[dependencies]\nshared = { path = \"shared\" }\n[lib]\npath = \"../x.rs\"\n",
            "[workspace]\n[dependencies]\nserde = { workspace = true }\n",
        ] {
            assert!(!outside(seen), "{seen}");
        }
        for unseen in [
            "[dependencies]\nshared = { path = \"../shared\" }\n",
            "[dev-dependencies]\nshared = { version = \"1\", path = \"../shared\" }\n",
            "[dependencies.shared]\npath = \"../shared\"\n",
            "[dependencies]\nserde.workspace = true\n",
            "[package]\nedition.workspace = true\n",
        ] {
            assert!(outside(unseen), "{unseen}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_settings_of_the_modules_are_known_to_the_cli() {
        let root = std::env::temp_dir().join("balise-project-module-settings");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("balise.toml"), FILE).unwrap();
        let variables = vec![("BALISE_SESSION_CACHE".to_string(), "0".to_string())];
        let loaded = loaded(&root, &variables).unwrap_or_else(|events| {
            let messages: Vec<_> = events.iter().map(|e| e.message.clone()).collect();
            panic!("the file is rejected: {messages:?}")
        });
        assert_eq!(loaded.port, 4100);
        assert_eq!(config(&root, &variables).port, 4100);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The keys of the app's own settings are unknown to the CLI, which does not stop at them:
    /// only the app checks them (`balise config check`).
    #[test]
    fn the_settings_of_the_app_do_not_stop_the_cli() {
        let root = std::env::temp_dir().join("balise-project-app-settings");
        std::fs::create_dir_all(&root).unwrap();
        let file = "port = 4200\n[cron]\nrender_url = \"http://renderer\"\n[env.prod.signup]\nopen = false\n";
        std::fs::write(root.join("balise.toml"), file).unwrap();
        let variables = vec![("BALISE_CRON_TOKEN".to_string(), "s3cret".to_string())];
        let loaded = loaded(&root, &variables).unwrap_or_else(|events| {
            let messages: Vec<_> = events.iter().map(|e| e.message.clone()).collect();
            panic!("the file is rejected: {messages:?}")
        });
        assert_eq!(loaded.port, 4200);
        std::fs::remove_dir_all(&root).unwrap();
    }
}

/// A workspace whose `app` shares crates, for the tests of what follows them: `app` uses
/// `shared`, which uses `deeper`; its tests use `testing`; `away` is outside the workspace,
/// and `balise` stands for a checkout of Balise. `shared` uses `app` in its own tests.
#[cfg(test)]
pub(crate) mod workspace_fixture {
    use std::path::{Path, PathBuf};

    pub fn write(root: &Path, file: &str, content: &str) {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    pub fn package(name: &str, rest: &str) -> String {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{rest}")
    }

    /// The folder that holds the workspace `ws/` and `away/`.
    pub fn create(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("balise-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        write(
            &folder,
            "ws/Cargo.toml",
            "[workspace]\nmembers = [\"app\"]\nresolver = \"3\"\n",
        );
        let app = "[dependencies]\nbalise = { path = \"../balise\" }\nshared = { path = \"../shared\" }\naway = { path = \"../../away\" }\n[dev-dependencies]\ntesting = { path = \"../testing\" }\n";
        for (at, name, dependencies) in [
            ("ws/app", "app", app),
            (
                "ws/shared",
                "shared",
                "[dependencies]\ndeeper = { path = \"../deeper\" }\n[dev-dependencies]\napp = { path = \"../app\" }\n",
            ),
            ("ws/deeper", "deeper", ""),
            ("ws/testing", "testing", ""),
            ("ws/balise", "balise", ""),
            ("away", "away", "[workspace]\n"),
        ] {
            write(
                &folder,
                &format!("{at}/Cargo.toml"),
                &package(name, dependencies),
            );
            write(&folder, &format!("{at}/src/lib.rs"), "");
        }
        folder
    }
}
