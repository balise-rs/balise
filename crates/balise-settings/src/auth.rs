//! What `balise.toml` says of the `auth` module: how long sessions last, how many failed
//! sign-ins an identifier is allowed, how sign-up takes the password, and the links of its
//! mails.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::RwLock;
use std::time::Duration;

use balise_core::config::{Config, Environment, Kind, Requirement, Setting};
use balise_core::error_codes::AUTH0007;
use balise_core::event::{Event, Level};

/// How long a session lasts after it started, whatever its use.
const LIFETIME: &str = "session.lifetime";
/// How long a session lasts without a request.
const IDLE: &str = "session.idle";
/// How long a session read is kept in memory: the time another instance takes to see a
/// revocation. `0` keeps nothing.
const CACHE: &str = "session.cache";
/// How many failed sign-ins an identifier is allowed before it waits.
const MAX_FAILURES: &str = "auth.max_failures";
/// How long it waits the first time.
const LOCKOUT: &str = "auth.lockout";
/// How long the link of an email confirmation works.
const CONFIRM_TTL: &str = "auth.confirm_ttl";
/// How long the link of a password reset works.
const RESET_TTL: &str = "auth.reset_ttl";
/// When the password is chosen, by email: `link`, from the confirmation mail's link, or
/// `password`, at sign-up.
const SIGN_UP: &str = "auth.sign_up";
/// The address users open the app at, which the links of mails start with.
const APP_URL: &str = "app.url";

const DEFAULT_LIFETIME: Duration = Duration::from_secs(30 * 24 * 3600);
const DEFAULT_IDLE: Duration = Duration::from_secs(7 * 24 * 3600);
const DEFAULT_CACHE: Duration = Duration::from_secs(10);
const DEFAULT_MAX_FAILURES: u32 = 10;
const DEFAULT_LOCKOUT: Duration = Duration::from_secs(15 * 60);
const DEFAULT_CONFIRM_TTL: Duration = Duration::from_secs(24 * 3600);
const DEFAULT_RESET_TTL: Duration = Duration::from_secs(3600);

pub struct Settings {
    pub lifetime: Duration,
    pub idle: Duration,
    /// How long a session read is kept in memory; zero keeps nothing.
    pub cache: Duration,
    /// In production: cookies are sent over HTTPS only, and named `__Host-…`, which the
    /// browser keeps to this host. Browsers do not all keep a secure cookie of
    /// `http://localhost`.
    pub secure: bool,
    pub max_failures: u32,
    pub lockout: Duration,
    pub confirm_ttl: Duration,
    pub reset_ttl: Duration,
    /// `auth.sign_up = "password"`: sign-up takes the password.
    pub password_at_sign_up: bool,
    /// Without its last `/`. Always set in dev and tests; in production, when `balise.toml`
    /// sets it.
    pub app_url: Option<String>,
    pub environment: Environment,
}

static SETTINGS: RwLock<Settings> = RwLock::new(Settings {
    lifetime: DEFAULT_LIFETIME,
    idle: DEFAULT_IDLE,
    cache: DEFAULT_CACHE,
    secure: true,
    max_failures: DEFAULT_MAX_FAILURES,
    lockout: DEFAULT_LOCKOUT,
    confirm_ttl: DEFAULT_CONFIRM_TTL,
    reset_ttl: DEFAULT_RESET_TTL,
    password_at_sign_up: false,
    app_url: None,
    environment: Environment::Prod,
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

/// `session.cache`: a duration, or a bare `0`.
fn parse_cache(text: &str) -> Option<Duration> {
    match text.trim() {
        "0" => Some(Duration::ZERO),
        text => balise_core::text::parse_duration(text),
    }
}

fn cache_time(config: &Config) -> Duration {
    config
        .module(CACHE)
        .and_then(parse_cache)
        .unwrap_or(DEFAULT_CACHE)
}

fn max_failures(config: &Config) -> u32 {
    config
        .module(MAX_FAILURES)
        .and_then(|text| text.parse().ok())
        .unwrap_or(DEFAULT_MAX_FAILURES)
}

fn password_at_sign_up_in(config: &Config) -> bool {
    config.module(SIGN_UP) == Some("password")
}

/// Whether sign-up takes the password, `auth.sign_up = "password"`. `balise-auth` documents it.
pub fn password_at_sign_up() -> bool {
    settings(|s| s.password_at_sign_up)
}

/// The app's address: `app.url`, or in dev and tests, this machine at the app's port.
pub fn app_url(config: &Config) -> Option<String> {
    match (config.module(APP_URL), config.environment) {
        (Some(url), _) => Some(url.trim_end_matches('/').to_string()),
        (None, Environment::Prod) => None,
        (None, Environment::Dev | Environment::Test) => {
            Some(format!("http://localhost:{}", config.port))
        }
    }
}

/// In production, sessions use a `Secure` `__Host-` cookie, so an `http://` `app.url`
/// outside bare loopback fails startup and `config check` (`AUTH0007`).
pub fn requirements(config: &Config) -> Vec<Requirement> {
    if config.environment != Environment::Prod {
        return Vec::new();
    }
    let Some(url) = app_url(config) else {
        return Vec::new();
    };
    if !is_http_outside_localhost(&url) {
        return Vec::new();
    }
    vec![Requirement {
        name: APP_URL,
        secret: false,
        event: Event::coded(Level::Error, AUTH0007, &[("url", &url)]),
    }]
}

fn is_http_outside_localhost(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or_default();
    !is_localhost(host_of(authority))
}

fn host_of(authority: &str) -> &str {
    match authority
        .starts_with('[')
        .then(|| authority.find(']'))
        .flatten()
    {
        Some(end) => &authority[..=end],
        None => authority.split(':').next().unwrap_or(authority),
    }
}

fn is_localhost(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
        || host
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .and_then(|s| s.parse::<Ipv6Addr>().ok())
            .is_some_and(|ip| ip.is_loopback())
}

balise_core::__register_configure!(CONFIGURE, |config| {
    *SETTINGS.write().unwrap_or_else(|e| e.into_inner()) = Settings {
        lifetime: duration(config, LIFETIME, DEFAULT_LIFETIME),
        idle: duration(config, IDLE, DEFAULT_IDLE),
        cache: cache_time(config),
        secure: config.environment == Environment::Prod,
        max_failures: max_failures(config),
        lockout: duration(config, LOCKOUT, DEFAULT_LOCKOUT),
        confirm_ttl: duration(config, CONFIRM_TTL, DEFAULT_CONFIRM_TTL),
        reset_ttl: duration(config, RESET_TTL, DEFAULT_RESET_TTL),
        password_at_sign_up: password_at_sign_up_in(config),
        app_url: app_url(config),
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
pub fn toml_duration(duration: Duration) -> String {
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
    CACHE_SETTING,
    Setting {
        key: CACHE,
        // How long a revocation takes on the other instances: a wrong value never falls back
        // to a default.
        kind: Kind::Critical,
        expected: "`0` to keep nothing, or a duration such as `10s` or `1min`",
        also: &[],
        apply: |config, raw| match raw.text().filter(|text| parse_cache(text).is_some()) {
            Some(text) => {
                config.set_module(CACHE, text.trim().to_string());
                true
            }
            None => false,
        },
        value: |config| Some(toml_duration(cache_time(config))),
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

balise_core::__register_setting!(
    CONFIRM_TTL_SETTING,
    Setting {
        key: CONFIRM_TTL,
        kind: Kind::Critical,
        expected: "a duration such as `24h` or `3d`",
        also: &[],
        apply: |config, raw| set_duration(config, CONFIRM_TTL, raw.text()),
        value: |config| {
            Some(toml_duration(duration(
                config,
                CONFIRM_TTL,
                DEFAULT_CONFIRM_TTL,
            )))
        },
    }
);

balise_core::__register_setting!(
    RESET_TTL_SETTING,
    Setting {
        key: RESET_TTL,
        kind: Kind::Critical,
        expected: "a duration such as `1h` or `30min`",
        also: &[],
        apply: |config, raw| set_duration(config, RESET_TTL, raw.text()),
        value: |config| Some(toml_duration(duration(
            config,
            RESET_TTL,
            DEFAULT_RESET_TTL
        ))),
    }
);

balise_core::__register_setting!(
    SIGN_UP_SETTING,
    Setting {
        key: SIGN_UP,
        // Who chooses an account's password: a wrong value never falls back to a default.
        kind: Kind::Critical,
        expected: "`link`, the password chosen from the confirmation mail's link, or `password`, at sign-up",
        also: &[],
        apply: |config, raw| match raw.text() {
            Some(way @ ("link" | "password")) => {
                config.set_module(SIGN_UP, way.to_string());
                true
            }
            _ => false,
        },
        value: |config| {
            Some(match password_at_sign_up_in(config) {
                true => "password".to_string(),
                false => "link".to_string(),
            })
        },
    }
);

/// An address users open the app at: `https://` or `http://`, a host, and maybe a port and
/// a path, without a query.
fn is_app_url(text: &str) -> bool {
    let Some(rest) = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
    else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or_default();
    !host.is_empty() && !text.contains(['?', '#', '@', ' '])
}

balise_core::__register_setting!(
    APP_URL_SETTING,
    Setting {
        key: APP_URL,
        // Where the links of mails lead, with their tokens: never a default in production.
        kind: Kind::Critical,
        expected: "the address users open the app at: `https://shop.example.com` (in production, `https://` is required outside `localhost` because the session cookie is `Secure`)",
        also: &[],
        apply: |config, raw| match raw.text().map(str::trim) {
            Some(url) if is_app_url(url) => {
                config.set_module(APP_URL, url.to_string());
                true
            }
            _ => false,
        },
        value: app_url,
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

    #[test]
    fn the_session_cache_is_a_duration_or_zero() {
        assert_eq!(parse_cache("0"), Some(Duration::ZERO));
        assert_eq!(parse_cache("0s"), Some(Duration::ZERO));
        assert_eq!(parse_cache("10s"), Some(DEFAULT_CACHE));
        assert_eq!(parse_cache("1min"), Some(Duration::from_secs(60)));
        assert_eq!(parse_cache("soon"), None);
        let mut config = Config::defaults(Environment::Test);
        assert_eq!(cache_time(&config), DEFAULT_CACHE);
        config.set_module(CACHE, "0".into());
        assert_eq!(cache_time(&config), Duration::ZERO);
    }

    #[test]
    fn the_app_url_is_this_machine_until_production() {
        let mut config = Config::defaults(Environment::Dev);
        config.port = 3456;
        assert_eq!(app_url(&config).as_deref(), Some("http://localhost:3456"));
        config.environment = Environment::Prod;
        assert_eq!(app_url(&config), None);
        config.set_module(APP_URL, "https://shop.example.com/".into());
        assert_eq!(
            app_url(&config).as_deref(),
            Some("https://shop.example.com")
        );
        assert!(is_app_url("https://shop.example.com/app"));
        assert!(is_app_url("http://localhost:3000"));
        assert!(!is_app_url("shop.example.com"));
        assert!(!is_app_url("https://shop.example.com/?x=1"));
        assert!(!is_app_url("https:///path"));
    }

    #[test]
    fn production_refuses_http_app_url_outside_localhost() {
        for url in [
            "http://cada.test.localhost:18080",
            "http://cada.test.localhost:18080/",
            "http://app.localhost",
            "http://shop.example.com",
            "http://shop.example.com/app",
            "http://192.168.1.10:8080",
            "http://[2001:db8::1]:8080",
        ] {
            let mut config = Config::defaults(Environment::Prod);
            config.set_module(APP_URL, url.into());
            let needs = requirements(&config);
            assert_eq!(needs.len(), 1, "{url}");
            assert_eq!(needs[0].name, APP_URL);
            assert!(!needs[0].secret);
            assert_eq!(needs[0].event.level, Level::Error);
            assert_eq!(needs[0].event.code.map(|c| c.code()), Some("AUTH0007"));
        }

        let unset = Config::defaults(Environment::Prod);
        assert!(requirements(&unset).is_empty());

        for url in [
            "https://shop.example.com",
            "https://cada.test.localhost:18443",
            "http://localhost",
            "http://localhost:8080",
            "http://LOCALHOST:8080/app",
            "http://127.0.0.1:8080",
            "http://[::1]",
            "http://[::1]:8080",
        ] {
            let mut config = Config::defaults(Environment::Prod);
            config.set_module(APP_URL, url.into());
            assert!(requirements(&config).is_empty(), "{url}");
        }

        for environment in [Environment::Dev, Environment::Test] {
            let mut config = Config::defaults(environment);
            config.set_module(APP_URL, "http://cada.test.localhost:18080".into());
            assert!(requirements(&config).is_empty(), "{environment:?}");
        }
    }
}
