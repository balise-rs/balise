//! Watching the project's files by reading their dates at a regular interval.
//!
//! Notifications from the system do not always cross the mount between a machine and a
//! Docker container; reading the dates always works, and costs little for a project.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::project::{self, Shared};

/// The files whose change rebuilds the app, besides everything under `src/` and
/// `migrations/`, which the app embeds, and the shared crates of a workspace.
const FILES: &[&str] = &["Cargo.toml", "balise.toml", "budgets.toml", "build.rs"];

type Files = HashMap<PathBuf, (SystemTime, u64)>;

/// The state of the watched files at one moment.
pub struct Snapshot(Files);

/// The state of the watched files, to compare with the next one.
pub struct Watcher {
    root: PathBuf,
    shared: Shared,
    files: Files,
}

impl Watcher {
    pub fn new(root: &Path) -> Watcher {
        let shared = project::shared_crates(root);
        let files = scan(root, &shared);
        Watcher {
            root: root.to_path_buf(),
            shared,
            files,
        }
    }

    /// The watched files as they are now, to ask later whether they moved.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot(scan(&self.root, &self.shared))
    }

    /// Whether the watched files are still those of the snapshot.
    pub fn unchanged_since(&self, snapshot: &Snapshot) -> bool {
        scan(&self.root, &self.shared) == snapshot.0
    }

    /// The files changed, added or removed since the last call, relative to the project.
    pub fn changes(&mut self) -> Vec<PathBuf> {
        let now = scan(&self.root, &self.shared);
        let mut changed: Vec<PathBuf> = now
            .iter()
            .filter(|(path, state)| self.files.get(*path) != Some(state))
            .map(|(path, _)| path.clone())
            .collect();
        changed.extend(
            self.files
                .keys()
                .filter(|path| !now.contains_key(*path))
                .cloned(),
        );
        self.files = now;
        let manifest = changed.iter().any(|path| path.ends_with("Cargo.toml"));
        // A crate that was missing may be there now, whatever the file that changed.
        if manifest || (!self.shared.complete && !changed.is_empty()) {
            self.follow();
        }
        changed
            .into_iter()
            .map(|path| project::shown(&self.root, &path))
            .collect()
    }

    /// Reads again which crates are shared. The files they add are the new baseline: the
    /// manifest that changed already rebuilds.
    fn follow(&mut self) {
        let mut shared = project::shared_crates(&self.root);
        // Cargo could not read a manifest, half-written maybe: the crates known stay.
        if !shared.complete {
            for krate in &self.shared.crates {
                if !shared.crates.iter().any(|k| k.folder == krate.folder) {
                    shared.crates.push(krate.clone());
                }
            }
            shared.workspace = shared.workspace.or_else(|| self.shared.workspace.clone());
        }
        let mut files = scan(&self.root, &shared);
        // What was read for `changes` stays, so that a later edit is not lost.
        for (path, state) in &mut files {
            if let Some(seen) = self.files.get(path) {
                *state = *seen;
            }
        }
        self.shared = shared;
        self.files = files;
    }
}

/// The changes that are not in `migrations/draft/`: what is left to build once the
/// supervisor has absorbed its own write of the draft.
pub fn outside_draft(changes: &[PathBuf]) -> Vec<PathBuf> {
    let draft = Path::new("migrations").join("draft");
    changes
        .iter()
        .filter(|path| !path.starts_with(&draft))
        .cloned()
        .collect()
}

/// When the newest of the watched files changed, in milliseconds since the Unix epoch.
pub fn newest(root: &Path) -> u64 {
    scan(root, &project::shared_crates(root))
        .values()
        .filter_map(|(modified, _)| modified.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|age| age.as_millis() as u64)
        .max()
        .unwrap_or(0)
}

fn scan(root: &Path, shared: &Shared) -> Files {
    let mut files = HashMap::new();
    let mut paths: Vec<PathBuf> = FILES.iter().map(|name| root.join(name)).collect();
    project::files_under(&root.join("src"), false, &mut paths);
    project::files_under(&root.join("migrations"), false, &mut paths);
    paths.extend(project::shared_files(shared, false));
    for path in paths {
        if let Ok(meta) = std::fs::metadata(&path) {
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            files.insert(path, (modified, meta.len()));
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_are_seen_once() {
        let root = std::env::temp_dir().join("balise-watch-tests");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src/orders")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "a").unwrap();
        std::fs::write(root.join("src/main.rs"), "a").unwrap();
        let mut watcher = Watcher::new(&root);
        assert!(watcher.changes().is_empty());
        std::fs::write(root.join("src/orders/mod.rs"), "new").unwrap();
        std::fs::write(root.join("src/main.rs"), "longer").unwrap();
        let mut changes = watcher.changes();
        changes.sort();
        assert_eq!(
            changes,
            [
                PathBuf::from("src/main.rs"),
                PathBuf::from("src/orders/mod.rs")
            ]
        );
        assert!(watcher.changes().is_empty());
        std::fs::remove_file(root.join("src/main.rs")).unwrap();
        assert_eq!(watcher.changes(), [PathBuf::from("src/main.rs")]);
    }

    #[test]
    fn a_snapshot_sees_changes_and_the_draft_is_told_apart() {
        let root = std::env::temp_dir().join("balise-watch-snapshot-tests");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("migrations/draft")).unwrap();
        std::fs::write(root.join("src/main.rs"), "a").unwrap();
        let mut watcher = Watcher::new(&root);
        let snapshot = watcher.snapshot();
        assert!(watcher.unchanged_since(&snapshot));
        std::fs::write(root.join("migrations/draft/up.sql"), "draft").unwrap();
        assert!(!watcher.unchanged_since(&snapshot));
        let changes = watcher.changes();
        assert_eq!(changes, [PathBuf::from("migrations/draft/up.sql")]);
        assert!(outside_draft(&changes).is_empty());
        std::fs::write(root.join("migrations/draft/up.sql"), "draft, longer").unwrap();
        std::fs::write(root.join("src/main.rs"), "longer").unwrap();
        let mut changes = watcher.changes();
        changes.sort();
        assert_eq!(outside_draft(&changes), [PathBuf::from("src/main.rs")]);
    }

    #[test]
    fn the_shared_crates_of_a_workspace_are_followed() {
        use crate::project::workspace_fixture::{create, package, write};
        let folder = create("watch-workspace");
        let ws = folder.join("ws");
        let root = ws.join("app");
        let mut watcher = Watcher::new(&root);
        let edit = |watcher: &mut Watcher, file: &str, content: &str| {
            write(&folder, file, content);
            let mut changes = watcher.changes();
            changes.sort();
            changes
        };
        let seen = |name: &str| vec![PathBuf::from(name)];
        assert!(watcher.changes().is_empty());
        assert_eq!(
            edit(&mut watcher, "ws/deeper/src/lib.rs", "// 1"),
            seen("../deeper/src/lib.rs")
        );
        assert_eq!(
            edit(&mut watcher, "away/src/lib.rs", "// 1"),
            seen("../../away/src/lib.rs")
        );
        for unseen in [
            "ws/testing/src/lib.rs",
            "ws/balise/src/lib.rs",
            "ws/shared/src/target/out.rs",
            "ws/shared/src/.cache/out.rs",
        ] {
            assert!(
                edit(&mut watcher, unseen, "// changed").is_empty(),
                "{unseen}"
            );
        }

        // A dependency added before its crate exists: cargo cannot read the project.
        let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
        let manifest = manifest.replace("[dev-", "later = { path = \"../later\" }\n[dev-");
        assert_eq!(
            edit(&mut watcher, "ws/app/Cargo.toml", &manifest),
            seen("Cargo.toml")
        );
        assert!(watcher.changes().is_empty());
        assert_eq!(
            edit(&mut watcher, "ws/deeper/src/lib.rs", "// 22"),
            seen("../deeper/src/lib.rs")
        );
        // It appears, its manifest first: cargo refuses a package without a source.
        assert_eq!(
            edit(&mut watcher, "ws/later/Cargo.toml", &package("later", "")),
            seen("../later/Cargo.toml")
        );
        assert_eq!(
            edit(&mut watcher, "ws/later/src/lib.rs", ""),
            seen("../later/src/lib.rs")
        );
        assert!(watcher.changes().is_empty());
        assert_eq!(
            edit(&mut watcher, "ws/later/src/lib.rs", "// 1"),
            seen("../later/src/lib.rs")
        );

        // A shared manifest half-written: the crates known stay, and nothing rebuilds by
        // itself.
        let shared = std::fs::read_to_string(ws.join("shared/Cargo.toml")).unwrap();
        assert_eq!(
            edit(&mut watcher, "ws/shared/Cargo.toml", "[package"),
            seen("../shared/Cargo.toml")
        );
        assert!(watcher.changes().is_empty());
        assert_eq!(
            edit(&mut watcher, "ws/deeper/src/lib.rs", "// 333"),
            seen("../deeper/src/lib.rs")
        );
        assert_eq!(
            edit(&mut watcher, "ws/shared/Cargo.toml", &shared),
            seen("../shared/Cargo.toml")
        );
        assert!(watcher.changes().is_empty());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
