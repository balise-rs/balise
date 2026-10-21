//! The runtime of a test of `#[balise::test]`: its own, on its thread, so that its fake values
//! are drawn in order from its seed. Test builds only.

use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use balise_core::fake;

/// Runs `test` on a runtime of its own, its fake values drawn from its seed; a failure says
/// how to draw them again.
pub fn run_test(name: &'static str, test: impl Future<Output = ()>) {
    fake::reseed(fake::seed_of(name));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime for the test");
    let result = catch_unwind(AssertUnwindSafe(|| runtime.block_on(test)));
    if let Err(panic) = result {
        let short = name.split_once("::").map_or(name, |(_, rest)| rest);
        let seed = fake::run_seed();
        eprintln!(
            "Fake values of seed {seed}: `BALISE_SEED={seed} cargo test {short}` draws them again"
        );
        resume_unwind(panic);
    }
}
