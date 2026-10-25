//! Embeds the project template (`template/`) and the generators' skeletons (`generate/`) in
//! the binary, so that `balise new` and `balise generate` need no file next to them.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let mut out = String::new();
    embed(
        &manifest.join("template"),
        "FILES",
        "the template",
        &mut out,
    );
    embed(
        &manifest.join("generate"),
        "GENERATE",
        "the generators' skeletons",
        &mut out,
    );
    let dest = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("template.rs");
    std::fs::write(dest, out).unwrap();
}

/// Every file of `root` as a static named `name`: its path, then its content.
fn embed(root: &Path, name: &str, what: &str, out: &mut String) {
    println!("cargo::rerun-if-changed={}", root.display());
    let mut files = Vec::new();
    collect(root, root, &mut files);
    files.sort();
    let _ = writeln!(out, "/// Every file of {what}: its path, then its content.");
    let _ = writeln!(out, "pub static {name}: &[(&str, &[u8])] = &[");
    for (relative, absolute) in files {
        let _ = writeln!(out, "    ({relative:?}, include_bytes!({absolute:?})),");
    }
    out.push_str("];\n");
}

fn collect(root: &Path, dir: &Path, files: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            println!("cargo::rerun-if-changed={}", path.display());
            collect(root, &path, files);
        } else {
            let relative = path.strip_prefix(root).unwrap();
            let relative = relative.to_string_lossy().replace('\\', "/");
            files.push((relative, path.display().to_string()));
        }
    }
}
