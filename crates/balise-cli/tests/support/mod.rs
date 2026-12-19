//! Shared by the test files of the CLI.

use std::hash::{Hash, Hasher};
use std::path::PathBuf;

/// The folder `name` of a test file, in the temporary folder and apart for each checkout:
/// two worktrees running the same test at once do not delete each other's project.
pub fn temp(name: &str) -> PathBuf {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    env!("CARGO_MANIFEST_DIR").hash(&mut hasher);
    std::env::temp_dir().join(format!("{name}-{:08x}", hasher.finish() as u32))
}

/// A project name apart for each run: the name of the folder is the name of its Compose
/// project, and other checkouts may run Docker at the same time.
#[allow(dead_code)]
pub fn unique(name: &str) -> String {
    format!("{name}-{}", std::process::id())
}
