//! What `balise.toml` says of the `auth` module: how long sessions last, and how many failed
//! sign-ins an identifier is allowed.

use std::sync::RwLock;
use std::time::Duration;

use balise_core::config::{Config, Environment, Kind, Setting};

/// How long a session lasts after it started, whatever its use.
const LIFETIME: &str = "session.lifetime";
/// How long a session lasts without a request.
const IDLE: &str = "session.idle";
/// How many failed sign-ins an identifier is allowed before it waits.
const MAX_FAILURES: &str = "auth.max_failures";
/// How long it waits the first time.
const LOCKOUT: &str = "auth.lockout";

const DEFAULT_LIFETIME: Duration = Duration::from_secs(30 * 24 * 3600);
const DEFAULT_IDLE: Duration = Duration::from_secs(7 * 24 * 3600);
const DEFAULT_MAX_FAILURES: u32 = 10;
const DEFAULT_LOCKOUT: Duration = Duration::from_secs(15 * 60);

pub(crate) struct Settings {
    pub lifetime: Duration,
    pub idle: Duration,
    /// In production: cookies are sent over HTTPS only, and named `__Host-…`, which the
    /// browser keeps to this host. Browsers do not all keep a secure cookie of
    /// `http://localhost`.
    pub secure: bool,
    pub max_failures: u32,
    pub lockout: Duration,
    pub environment: Environment,
}

static SETTINGS: RwLock<Settings> = RwLock::new(Settings {
    lifetime: DEFAULT_LIFETIME,
    idle: DEFAULT_IDLE,
    secure: true,
    max_failures: DEFAULT_MAX_FAILURES,
    lockout: DEFAULT_LOCKOUT,
    environment: Environment::Prod,
});

pub(crate) fn settings<T>(read: impl FnOnce(&Settings) -> T) -> T {
    read(&SETTINGS.read().unwrap_or_else(|e| e.into_inner()))
}

fn duration(config: &Config, key: &str, default: Duration) -> Duration {
    config
        .module(key)
        .and_then(balise_core::text::parse_duration)
        .unwrap_or(default)
}

fn max_failures(config: &Config) -> u32 {
    config
        .module(MAX_FAILURES)
        .and_then(|text| text.parse().ok())
        .unwrap_or(DEFAULT_MAX_FAILURES)
}

balise_core::__register_configure!(CONFIGURE, |config| {
    *SETTINGS.write().unwrap_or_else(|e| e.into_inner()) = Settings {
        lifetime: duration(config, LIFETIME, DEFAULT_LIFETIME),
        idle: duration(config, IDLE, DEFAULT_IDLE),
        secure: config.environment == Environment::Prod,
        max_failures: max_failures(config),
        lockout: duration(config, LOCKOUT, DEFAULT_LOCKOUT),
        environment: config.environment,
    };
});

/// A duration, as `balise.toml` writes it.
fn set_duration(config: &mut Config, key: &'static str, text: Option<&str>) -> bool {
    match text {
        Some(text) if balise_core::text::parse_duration(text).is_some_and(|d| !d.is_zero()) => {
            config.set_module(key, text.to_string());
            true
        }
        _ => false,
    }
}

/// A duration as `balise.toml` writes it, in the largest unit that is whole.
pub(crate) fn toml_duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    match seconds {
        s if s % 86_400 == 0 => format!("{}d", s / 86_400),
        s if s % 3600 == 0 => format!("{}h", s / 3600),
        s if s % 60 == 0 => format!("{}min", s / 60),
        s => format!("{s}s"),
    }
}

balise_core::__register_setting!(
    LIFETIME_SETTING,
    Setting {
        key: LIFETIME,
        // How long someone stays signed in: a wrong value never falls back to a default.
        kind: Kind::Critical,
        expected: "a duration such as `30d`, `12h` or `30min`",
        also: &[],
        apply: |config, raw| set_duration(config, LIFETIME, raw.text()),
        value: |config| Some(toml_duration(duration(config, LIFETIME, DEFAULT_LIFETIME))),
    }
);

balise_core::__register_setting!(
    IDLE_SETTING,
    Setting {
        key: IDLE,
        kind: Kind::Critical,
        expected: "a duration such as `7d`, `12h` or `30min`",
        also: &[],
        apply: |config, raw| set_duration(config, IDLE, raw.text()),
        value: |config| Some(toml_duration(duration(config, IDLE, DEFAULT_IDLE))),
    }
);

balise_core::__register_setting!(
    MAX_FAILURES_SETTING,
    Setting {
        key: MAX_FAILURES,
        // How many passwords an attacker may try: a wrong value never falls back to a default.
        kind: Kind::Critical,
        expected: "a number of failed sign-ins, from 1: `10`",
        also: &[],
        apply: |config, raw| match raw.text().map(str::parse::<u32>) {
            Some(Ok(n)) if n > 0 => {
                config.set_module(MAX_FAILURES, n.to_string());
                true
            }
            _ => false,
        },
        value: |config| Some(max_failures(config).to_string()),
    }
);

balise_core::__register_setting!(
    LOCKOUT_SETTING,
    Setting {
        key: LOCKOUT,
        kind: Kind::Critical,
        expected: "a duration such as `15min` or `1h`",
        also: &[],
        apply: |config, raw| set_duration(config, LOCKOUT, raw.text()),
        value: |config| Some(toml_duration(duration(config, LOCKOUT, DEFAULT_LOCKOUT))),
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_are_written_in_their_largest_whole_unit() {
        assert_eq!(toml_duration(DEFAULT_LIFETIME), "30d");
        assert_eq!(toml_duration(Duration::from_secs(5400)), "90min");
        assert_eq!(toml_duration(Duration::from_secs(7200)), "2h");
    }
}
