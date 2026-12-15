//! The settings of the `jobs` module, the `[jobs]` table of `balise.toml`, and what the
//! configuration the app runs with says of them.

use std::sync::RwLock;
use std::time::Duration;

use balise_core::config::{Config, Kind, Setting};

/// How often the worker looks for jobs due, besides being woken by those queued.
const POLL: &str = "jobs.poll";
/// How many jobs one instance runs at once.
const CONCURRENCY: &str = "jobs.concurrency";
/// How many times a job is tried before it is given up.
const ATTEMPTS: &str = "jobs.attempts";
/// The wait after a job's first failure, doubled after each one.
const BACKOFF: &str = "jobs.backoff";
/// How long one attempt of a job may take.
const TIMEOUT: &str = "jobs.timeout";

const DEFAULT_POLL: Duration = Duration::from_secs(5);
const DEFAULT_CONCURRENCY: u32 = 4;
const DEFAULT_ATTEMPTS: u32 = 5;
const DEFAULT_BACKOFF: Duration = Duration::from_secs(30);
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10 * 60);

pub struct Settings {
    pub poll: Duration,
    pub concurrency: u32,
    pub attempts: u32,
    pub backoff: Duration,
    pub timeout: Duration,
}

static SETTINGS: RwLock<Settings> = RwLock::new(Settings {
    poll: DEFAULT_POLL,
    concurrency: DEFAULT_CONCURRENCY,
    attempts: DEFAULT_ATTEMPTS,
    backoff: DEFAULT_BACKOFF,
    timeout: DEFAULT_TIMEOUT,
});

pub fn settings<T>(read: impl FnOnce(&Settings) -> T) -> T {
    read(&SETTINGS.read().unwrap_or_else(|e| e.into_inner()))
}

fn duration(config: &Config, key: &str, default: Duration) -> Duration {
    config
        .module(key)
        .and_then(balise_core::text::parse_duration)
        .unwrap_or(default)
}

fn number(config: &Config, key: &str, default: u32) -> u32 {
    config
        .module(key)
        .and_then(|n| n.parse().ok())
        .unwrap_or(default)
}

balise_core::__register_configure!(CONFIGURE, |config| {
    *SETTINGS.write().unwrap_or_else(|e| e.into_inner()) = Settings {
        poll: duration(config, POLL, DEFAULT_POLL),
        concurrency: number(config, CONCURRENCY, DEFAULT_CONCURRENCY),
        attempts: number(config, ATTEMPTS, DEFAULT_ATTEMPTS),
        backoff: duration(config, BACKOFF, DEFAULT_BACKOFF),
        timeout: duration(config, TIMEOUT, DEFAULT_TIMEOUT),
    };
});

/// A setting that is a duration, `5s`, `2m`, `1h`: never zero.
macro_rules! duration_setting {
    ($name:ident, $key:ident, $default:ident) => {
        balise_core::__register_setting!(
            $name,
            Setting {
                key: $key,
                kind: Kind::Safe,
                expected: "a duration such as `5s`, `2m` or `1h`",
                also: &[],
                apply: |config, raw| match raw.text() {
                    Some(text)
                        if balise_core::text::parse_duration(text)
                            .is_some_and(|d| !d.is_zero()) =>
                    {
                        config.set_module($key, text.to_string());
                        true
                    }
                    _ => false,
                },
                value: |config| {
                    Some(balise_core::text::format_duration(duration(
                        config, $key, $default,
                    )))
                },
            }
        );
    };
}

/// A setting that is a number from 1 to 100.
macro_rules! count_setting {
    ($name:ident, $key:ident, $default:ident, $expected:literal) => {
        balise_core::__register_setting!(
            $name,
            Setting {
                key: $key,
                kind: Kind::Safe,
                expected: $expected,
                also: &[],
                apply: |config, raw| match raw.integer() {
                    Some(n @ 1..=100) => {
                        config.set_module($key, n.to_string());
                        true
                    }
                    _ => false,
                },
                value: |config| Some(number(config, $key, $default).to_string()),
            }
        );
    };
}

duration_setting!(POLL_SETTING, POLL, DEFAULT_POLL);
duration_setting!(BACKOFF_SETTING, BACKOFF, DEFAULT_BACKOFF);
duration_setting!(TIMEOUT_SETTING, TIMEOUT, DEFAULT_TIMEOUT);
count_setting!(
    CONCURRENCY_SETTING,
    CONCURRENCY,
    DEFAULT_CONCURRENCY,
    "a number of jobs from 1 to 100"
);
count_setting!(
    ATTEMPTS_SETTING,
    ATTEMPTS,
    DEFAULT_ATTEMPTS,
    "a number of attempts from 1 to 100"
);

#[cfg(test)]
mod tests {
    use super::*;
    use balise_core::config::Environment;

    #[test]
    fn the_defaults_are_the_documented_ones() {
        let config = Config::defaults(Environment::Dev);
        assert_eq!(
            duration(&config, POLL, DEFAULT_POLL),
            Duration::from_secs(5)
        );
        assert_eq!(number(&config, ATTEMPTS, DEFAULT_ATTEMPTS), 5);
        assert_eq!(number(&config, CONCURRENCY, DEFAULT_CONCURRENCY), 4);
        assert_eq!(
            duration(&config, TIMEOUT, DEFAULT_TIMEOUT),
            Duration::from_secs(600)
        );
    }
}
