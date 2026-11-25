// Builds the app again when a migration changes: `balise::run!()` embeds `migrations/`.
// A dev build reads them when the app starts instead, so the draft that `balise dev`
// rewrites needs no new build. A build script talks to cargo on its standard output, which
// the app never does.
#[allow(clippy::disallowed_macros)]
fn main() {
    match std::env::var_os("CARGO_FEATURE_DEV") {
        Some(_) => println!("cargo::rerun-if-changed=build.rs"),
        None => println!("cargo::rerun-if-changed=migrations"),
    }
}
