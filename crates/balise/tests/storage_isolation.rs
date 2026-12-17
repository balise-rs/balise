//! Tests never write into the source tree: the storage of files is a directory of the
//! system's temporary directory, whichever test of the process stores a file first.

use std::path::Path;

use balise::prelude::*;

mod common;

#[test]
fn a_stored_file_is_written_outside_the_crate() {
    let storage = common::use_temp_storage("storage-isolation");
    let sample = StoredFile::sample("logo.png");
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));

    assert!(storage.starts_with(std::env::temp_dir()), "{storage:?}");
    assert!(!storage.starts_with(crate_dir), "{storage:?}");

    let file = sample.absolute();
    assert!(file.starts_with(&storage), "{file:?}");
    assert!(!file.starts_with(crate_dir), "{file:?}");
    drop(sample);
}

#[test]
fn naming_the_storage_twice_gives_the_same_directory() {
    let first = common::use_temp_storage("storage-isolation");
    let second = common::use_temp_storage("another-name");
    assert_eq!(first, second);
}

/// A test binary that stores a file before naming the storage would write into the crate
/// directory, shared by every run: the first call fixes the place for the whole process.
#[test]
fn a_test_binary_that_stores_files_names_the_storage_first() {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut offenders = Vec::new();
    for entry in std::fs::read_dir(&tests).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        let stores = ["StoredFile", "File::store", "::sample("]
            .iter()
            .any(|marker| source.contains(marker));
        if stores && !source.contains("use_temp_storage") {
            offenders.push(path.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    assert!(
        offenders.is_empty(),
        "these test binaries store files without `common::use_temp_storage`: {offenders:?}"
    );
}
