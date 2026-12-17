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
