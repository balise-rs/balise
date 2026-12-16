//! Watching the project's files by reading their dates at a regular interval.
//!
//! Notifications from the system do not always cross the mount between a machine and a
//! Docker container; reading the dates always works, and costs little for a project.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The files whose change rebuilds the app, besides everything under `src/` and
/// `migrations/`, which the app embeds.
const FILES: &[&str] = &["Cargo.toml", "balise.toml", "budgets.toml", "build.rs"];

type Files = HashMap<PathBuf, (SystemTime, u64)>;

/// The state of the watched files at one moment.
pub struct Snapshot(Files);

/// The state of the watched files, to compare with the next one.
pub struct Watcher {
    root: PathBuf,
    files: Files,
}

impl Watcher {
    pub fn new(root: &Path) -> Watcher {
        let files = scan(root);
        Watcher {
            root: root.to_path_buf(),
            files,
        }
    }

    /// The watched files as they are now, to ask later whether they moved.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot(scan(&self.root))
    }

    /// Whether the watched files are still those of the snapshot.
    pub fn unchanged_since(&self, snapshot: &Snapshot) -> bool {
        scan(&self.root) == snapshot.0
    }

    /// The files changed, added or removed since the last call, relative to the project.
    pub fn changes(&mut self) -> Vec<PathBuf> {
        let now = scan(&self.root);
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
        changed
            .into_iter()
            .map(|path| {
                path.strip_prefix(&self.root)
                    .map(Path::to_path_buf)
                    .unwrap_or(path)
            })
            .collect()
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
    scan(root)
        .values()
        .filter_map(|(modified, _)| modified.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|age| age.as_millis() as u64)
        .max()
        .unwrap_or(0)
}

fn scan(root: &Path) -> Files {
    let mut files = HashMap::new();
    let mut paths: Vec<PathBuf> = FILES.iter().map(|name| root.join(name)).collect();
    collect(&root.join("src"), &mut paths);
    collect(&root.join("migrations"), &mut paths);
    for path in paths {
        if let Ok(meta) = std::fs::metadata(&path) {
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            files.insert(path, (modified, meta.len()));
        }
    }
    files
}

fn collect(dir: &Path, paths: &mut Vec<PathBuf>) {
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
        match directory {
            true => collect(&entry.path(), paths),
            false => paths.push(entry.path()),
        }
    }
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
}
