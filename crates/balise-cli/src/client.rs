//! The generated client of the front end, in `frontend/src/balise/`: generated from the
//! description the app's dev build gives, written by `balise dev` after each build and by
//! `balise check` when it differs; `balise check --ci` only compares.

use std::path::Path;

use balise_core::error_codes::{CLI0012, CMP0047};
use balise_core::json::Value;
use balise_ts::{DIR, File, Framework};

use crate::Failure;

/// Whether the project has a front end, which the client is generated for.
pub fn wanted(root: &Path) -> bool {
    root.join("frontend").is_dir()
}

/// The framework the client has hooks for: the one `frontend/package.json` depends on.
pub fn framework(root: &Path) -> Option<Framework> {
    let text = std::fs::read(root.join("frontend/package.json")).ok()?;
    let package = balise_core::json::parse(&text).ok()?;
    let depends = |name: &str| {
        ["dependencies", "devDependencies"].iter().any(|list| {
            crate::value::get(&package, list).is_some_and(|d| crate::value::get(d, name).is_some())
        })
    };
    depends("react").then_some(Framework::React)
}

/// The files of the client of the project at `root` for `description`, or the two names of
/// the API that are one in it (`CMP0047`), with where the second is.
pub fn generate(root: &Path, description: &Value) -> Result<Vec<File>, (Failure, String)> {
    balise_ts::generate(description, framework(root)).map_err(|clash| {
        let failure = Failure::problem(
            CMP0047,
            &[
                ("name", &clash.name),
                ("what", &clash.what),
                ("first", &clash.first),
                ("second", &clash.second),
            ],
            &[],
        );
        (failure, clash.second)
    })
}

/// The files of the client that differ from `files`, or that it no longer has.
pub fn differs(root: &Path, files: &[File]) -> Vec<String> {
    let dir = root.join(DIR);
    let mut differ: Vec<String> = files
        .iter()
        .filter(|file| {
            std::fs::read_to_string(dir.join(file.name)).ok().as_deref() != Some(&file.text)
        })
        .map(|file| file.name.to_string())
        .collect();
    differ.extend(stale(&dir, files));
    differ
}

/// Writes the files that differ, and removes those the client no longer has: their names.
pub fn write(root: &Path, files: &[File]) -> Result<Vec<String>, Failure> {
    let dir = root.join(DIR);
    let changed = differs(root, files);
    if changed.is_empty() {
        return Ok(changed);
    }
    std::fs::create_dir_all(&dir).map_err(|error| cannot_write(&dir, &error))?;
    for name in stale(&dir, files) {
        let path = dir.join(&name);
        std::fs::remove_file(&path).map_err(|error| cannot_write(&path, &error))?;
    }
    for file in files
        .iter()
        .filter(|file| changed.iter().any(|c| c == file.name))
    {
        let path = dir.join(file.name);
        std::fs::write(&path, &file.text).map_err(|error| cannot_write(&path, &error))?;
    }
    Ok(changed)
}

/// The files of the folder that the client does not have: the folder is Balise's.
fn stale(dir: &Path, files: &[File]) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut stale: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !files.iter().any(|file| file.name == name))
        .collect();
    stale.sort();
    stale
}

fn cannot_write(path: &Path, error: &std::io::Error) -> Failure {
    Failure::problem(
        CLI0012,
        &[
            ("path", &path.display().to_string()),
            ("cause", &error.to_string()),
        ],
        &[],
    )
}
