//! The project the CLI works on: found from the current folder upwards.

use std::path::{Path, PathBuf};

use balise_core::config::load::{self, Files, Mode};
use balise_core::config::{Config, Environment};
use balise_core::error_codes::CLI0010;
use balise_core::event::Event;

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

/// Where cargo writes what it builds.
pub fn target_dir(root: &Path) -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) => root.join(dir),
        None => root.join("target"),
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
