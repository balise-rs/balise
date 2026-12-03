//! The settings of the `http` module, the `[http]` table of `balise.toml`.

use std::sync::RwLock;
use std::time::Duration;

use balise_core::config::{Config, Environment, Kind, Setting};

/// How long a whole call may take, redirects included.
const TIMEOUT: &str = "http.timeout";
/// How long connecting may take, TLS included.
const CONNECT_TIMEOUT: &str = "http.connect_timeout";
/// The most an answer may hold, read into memory: `5MB`.
const MAX_RESPONSE: &str = "http.max_response";
/// How many redirects a call follows; 0 follows none.
const MAX_REDIRECTS: &str = "http.max_redirects";

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_MAX_RESPONSE: usize = 5 * 1024 * 1024;
const DEFAULT_MAX_REDIRECTS: u32 = 0;

#[derive(Clone, Copy)]
pub(crate) struct Settings {
    #[cfg_attr(not(feature = "test"), allow(dead_code))]
    pub environment: Environment,
    pub timeout: Duration,
    pub connect_timeout: Duration,
    pub max_response: usize,
    pub max_redirects: u32,
}

static SETTINGS: RwLock<Settings> = RwLock::new(Settings {
    environment: Environment::Prod,
    timeout: DEFAULT_TIMEOUT,
    connect_timeout: DEFAULT_CONNECT_TIMEOUT,
    max_response: DEFAULT_MAX_RESPONSE,
    max_redirects: DEFAULT_MAX_REDIRECTS,
});

pub(crate) fn settings() -> Settings {
    *SETTINGS.read().unwrap_or_else(|e| e.into_inner())
}

fn read(config: &Config) -> Settings {
    Settings {
        environment: config.environment,
        timeout: duration(config, TIMEOUT, DEFAULT_TIMEOUT),
        connect_timeout: duration(config, CONNECT_TIMEOUT, DEFAULT_CONNECT_TIMEOUT),
        max_response: config
            .module(MAX_RESPONSE)
            .and_then(balise_core::text::parse_size)
            .unwrap_or(DEFAULT_MAX_RESPONSE),
        max_redirects: config
            .module(MAX_REDIRECTS)
            .and_then(|n| n.parse().ok())
            .unwrap_or(DEFAULT_MAX_REDIRECTS),
    }
}

fn duration(config: &Config, key: &str, default: Duration) -> Duration {
    config
        .module(key)
        .and_then(balise_core::text::parse_duration)
        .unwrap_or(default)
}

balise_core::__register_configure!(CONFIGURE, |config| {
    *SETTINGS.write().unwrap_or_else(|e| e.into_inner()) = read(config);
});

fn show(duration: Duration) -> String {
    match duration.subsec_millis() {
        0 => format!("{}s", duration.as_secs()),
        _ => format!("{}ms", duration.as_millis()),
    }
}

macro_rules! duration_setting {
    ($static:ident, $key:ident, $default:ident) => {
        balise_core::__register_setting!(
            $static,
            Setting {
                key: $key,
                kind: Kind::Safe,
                expected: "a duration such as `500ms`, `10s` or `1m`",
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
                value: |config| Some(show(duration(config, $key, $default))),
            }
        );
    };
}

duration_setting!(TIMEOUT_SETTING, TIMEOUT, DEFAULT_TIMEOUT);
duration_setting!(
    CONNECT_TIMEOUT_SETTING,
    CONNECT_TIMEOUT,
    DEFAULT_CONNECT_TIMEOUT
);

balise_core::__register_setting!(
    MAX_RESPONSE_SETTING,
    Setting {
        key: MAX_RESPONSE,
        kind: Kind::Safe,
        expected: "a size such as `512KB` or `5MB`",
        also: &[],
        apply: |config, raw| match raw.text() {
            Some(text) if balise_core::text::parse_size(text).is_some_and(|n| n > 0) => {
                config.set_module(MAX_RESPONSE, text.to_string());
                true
            }
            _ => false,
        },
        value: |config| Some(show_size(read(config).max_response)),
    }
);

balise_core::__register_setting!(
    MAX_REDIRECTS_SETTING,
    Setting {
        key: MAX_REDIRECTS,
        kind: Kind::Safe,
        expected: "a number of redirects from 0 to 10",
        also: &[],
        apply: |config, raw| match raw.integer() {
            Some(n @ 0..=10) => {
                config.set_module(MAX_REDIRECTS, n.to_string());
                true
            }
            _ => false,
        },
        value: |config| Some(read(config).max_redirects.to_string()),
    }
);

/// A size as `parse_size` reads it back: `5MB`, `512KB`, `700B`.
pub(crate) fn show_size(bytes: usize) -> String {
    match bytes {
        n if n >= 1024 * 1024 && n % (1024 * 1024) == 0 => format!("{}MB", n / (1024 * 1024)),
        n if n >= 1024 && n % 1024 == 0 => format!("{}KB", n / 1024),
        n => format!("{n}B"),
    }
}

pub(crate) fn show_duration(duration: Duration) -> String {
    show(duration)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_read_when_nothing_is_set() {
        let settings = read(&Config::defaults(Environment::Prod));
        assert_eq!(settings.timeout, Duration::from_secs(10));
        assert_eq!(settings.connect_timeout, Duration::from_secs(5));
        assert_eq!(settings.max_response, 5 * 1024 * 1024);
        assert_eq!(settings.max_redirects, 0);
    }

    #[test]
    fn what_is_set_is_read() {
        let mut config = Config::defaults(Environment::Prod);
        config.set_module(TIMEOUT, "30s".into());
        config.set_module(MAX_RESPONSE, "1MB".into());
        config.set_module(MAX_REDIRECTS, "3".into());
        let settings = read(&config);
        assert_eq!(settings.timeout, Duration::from_secs(30));
        assert_eq!(settings.max_response, 1024 * 1024);
        assert_eq!(settings.max_redirects, 3);
        assert_eq!(show_size(settings.max_response), "1MB");
    }
}
