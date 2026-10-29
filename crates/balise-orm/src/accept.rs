//! Findings a query accepts: `.accept(PERF0007, "a name search on a table capped at 10k
//! rows")`, with why it is right. A sensitive decision, approved with `balise approve`; the
//! instrumentation of dev and `balise check` say nothing of it at that line.

use std::panic::Location;

/// A finding about a query that the query may accept: the constants of the prelude,
/// `PERF0001` to `PERF0009`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Acceptable(&'static str);

impl Acceptable {
    /// Its code: `PERF0007`.
    pub fn code(self) -> &'static str {
        self.0
    }
}

/// N+1 queries: the same read in a loop.
pub const PERF0001: Acceptable = Acceptable("PERF0001");
/// The same rows read twice in a request.
pub const PERF0003: Acceptable = Acceptable("PERF0003");
/// A full scan in the plan, in dev.
pub const PERF0005: Acceptable = Acceptable("PERF0005");
/// No index for the query, read by `balise check`.
pub const PERF0007: Acceptable = Acceptable("PERF0007");
/// `.with_total()` on a large table.
pub const PERF0008: Acceptable = Acceptable("PERF0008");
/// Numbered pages on a large table.
pub const PERF0009: Acceptable = Acceptable("PERF0009");

/// The findings accepted for the queries of `table` run at `at`.
pub(crate) fn register(
    at: &'static Location<'static>,
    table: &'static str,
    codes: &[&'static str],
) {
    #[cfg(all(feature = "dev", any(feature = "postgres", feature = "sqlite")))]
    if !codes.is_empty() {
        crate::instrument::accept(at, table, codes);
    }
    #[cfg(not(all(feature = "dev", any(feature = "postgres", feature = "sqlite"))))]
    let _ = (at, table, codes);
}
