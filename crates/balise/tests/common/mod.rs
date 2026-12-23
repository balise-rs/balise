//! Shared setup of the integration tests.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// Points the storage of files at a directory of this test process, and returns it.
///
/// The storage is process-wide and the first call decides it for good, so a test that
/// stores a file before any `set_storage` would write into the crate directory. Calling this
/// first (it is idempotent) makes the place independent of the order of the tests. The
/// directory is under the system's temporary directory, unique to `name` and to the process.
#[allow(dead_code)]
pub fn use_temp_storage(name: &str) -> PathBuf {
    clean_stale_once();
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("balise-{name}-{}", std::process::id()));
        balise_core::file::set_storage(&dir.display().to_string());
        dir
    })
    .clone()
}

/// The file of a SQLite test database, unique to `name` and to the process.
///
/// Every test deletes its database when it starts, so two test runs at once (two worktrees
/// sharing the temporary directory, or two `cargo test` of one checkout) would delete each
/// other's databases if the name were the same.
#[allow(dead_code)]
pub fn temp_sqlite(name: &str) -> PathBuf {
    clean_stale_once();
    std::env::temp_dir().join(format!("balise-{name}-{}.sqlite3", std::process::id()))
}

/// Waits, for 10 s at most, until the captured log holds every text of `expected`, and returns
/// it. For what a task logs on its own schedule, after the response of its route.
#[allow(dead_code)]
pub async fn wait_for_log(lines: &Mutex<Vec<String>>, expected: &[&str]) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let logged = lines.lock().unwrap().join("\n");
        let missing: Vec<&&str> = expected
            .iter()
            .filter(|text| !logged.contains(**text))
            .collect();
        if missing.is_empty() {
            return logged;
        }
        assert!(
            Instant::now() < deadline,
            "not logged after 10 s: {missing:?}\nin:\n{logged}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// How old the leftovers of another process must be to be removed: a run at the same time is
/// younger.
const STALE_AFTER: Duration = Duration::from_secs(60 * 60);

/// Removes, once per process, what earlier runs left in the temporary directory.
fn clean_stale_once() {
    static DONE: OnceLock<()> = OnceLock::new();
    DONE.get_or_init(|| remove_stale(&std::env::temp_dir(), STALE_AFTER));
}

/// Removes the entries of `dir` named `balise-<name>-<pid>.sqlite3` (with `-wal` or `-shm`) or
/// `balise-<name>-<pid>`, whose pid is not this process and which were modified more than
/// `max_age` ago. Errors are ignored: a leftover is only disk space.
#[allow(dead_code)]
pub fn remove_stale(dir: &Path, max_age: Duration) {
    let own = std::process::id().to_string();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix("balise-") else {
            continue;
        };
        let stem = [".sqlite3", ".sqlite3-wal", ".sqlite3-shm"]
            .iter()
            .find_map(|suffix| rest.strip_suffix(suffix))
            .unwrap_or(rest);
        let Some((_, pid)) = stem.rsplit_once('-') else {
            continue;
        };
        if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) || pid == own {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age > max_age);
        if !old {
            continue;
        }
        let path = entry.path();
        let _ = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
    }
}
