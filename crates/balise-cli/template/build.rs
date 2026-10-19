// Builds the app again when a migration changes: `balise::run!()` embeds `migrations/`.
// A build script talks to cargo on its standard output, which the app never does.
#[allow(clippy::disallowed_macros)]
fn main() {
    println!("cargo::rerun-if-changed=migrations");
}
