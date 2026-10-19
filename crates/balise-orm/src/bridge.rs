//! The drivers log through the `log` crate: what they warn about becomes Balise's events. Their
//! debug lines are left out, since they can quote the parameters of a query, and so are their
//! notices (`relation already exists, skipping`), which say nothing to act on.

use balise_core::event::{Event, Level};

struct Bridge;

impl log::Log for Bridge {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let level = match record.level() {
            log::Level::Error => Level::Error,
            _ => Level::Warn,
        };
        let driver = record.target().split("::").next().unwrap_or_default();
        Event::new(level, format!("{driver}: {}", record.args())).emit();
    }

    fn flush(&self) {}
}

/// Sends the drivers' warnings to Balise's events, unless the app installed a logger of its
/// own.
pub fn install() {
    if log::set_logger(&Bridge).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
}
