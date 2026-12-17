//! Shared setup of the integration tests.

use std::path::PathBuf;
use std::sync::OnceLock;

/// Points the storage of files at a directory of this test process, and returns it.
///
/// The storage is process-wide and the first call decides it for good, so a test that
/// stores a file before any `set_storage` would write into the crate directory. Calling this
/// first (it is idempotent) makes the place independent of the order of the tests. The
/// directory is under the system's temporary directory, unique to `name` and to the process.
#[allow(dead_code)]
pub fn use_temp_storage(name: &str) -> PathBuf {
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
    std::env::temp_dir().join(format!("balise-{name}-{}.sqlite3", std::process::id()))
}
