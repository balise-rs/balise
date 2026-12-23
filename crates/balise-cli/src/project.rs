//! The project the CLI works on: found from the current folder upwards.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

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
    let output = Command::new("cargo")
        .args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--offline",
        ])
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    let value = balise_core::json::parse(&output.stdout).ok()?;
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
    let mut section = String::new();
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            section = line.trim_matches(['[', ']']).to_string();
            continue;
        }
        let compact: String = line.split_whitespace().collect();
        if inherits && (compact.contains("workspace=true")) {
            return Some(format!("`{line}` in `[{section}]` comes from a workspace"));
        }
        let (dependency, key) = match section.rsplit_once("dependencies.") {
            Some((_, name)) => (name, compact.as_str()),
            None if section.ends_with("dependencies") => {
                let name = compact.split(['=', '.']).next().unwrap_or_default();
                let start = compact.find("{path=").map(|at| at + 1);
                let start = start.or_else(|| compact.find(",path=").map(|at| at + 1));
                let start = start.or_else(|| compact.find(".path=").map(|at| at + 1));
                (name, start.map_or("", |at| &compact[at..]))
            }
            None => continue,
        };
        let path = key
            .strip_prefix("path=")
            .and_then(|value| value.split(['"', '\'']).nth(1));
        if let Some(path) = path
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
