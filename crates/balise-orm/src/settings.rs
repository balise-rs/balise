//! The settings of the `orm` module, the `[database]` table of `balise.toml`, read with the
//! core's.

use std::time::Duration;

use balise_core::config::{Config, Kind, Setting};

use crate::schema::Engine;

/// The engine: `engine = "postgres"` or `"sqlite"`.
pub const ENGINE: &str = "database.engine";

/// Where the database is: `DATABASE_URL=postgres://…`, or a SQLite file, `sqlite://data.db`.
/// A secret: it holds a password.
pub const URL: &str = "database.url";

/// How many connections the app keeps at most: to PostgreSQL, or SQLite's readers beside its
/// one writer.
pub const POOL_SIZE: &str = "database.pool_size";

/// How long a request waits for a free connection before failing.
pub const POOL_WAIT: &str = "database.pool_wait";

/// When the migrations are applied: `at_startup`, by the app, or `separate`, by `./app
/// migrate` in a step of the deploy, the app refusing to start while one is pending.
pub const MIGRATIONS: &str = "database.migrations";

/// The defaults of the pool: enough for a small server, short enough to fail before a
/// client gives up.
const DEFAULT_POOL_SIZE: u32 = 10;
const DEFAULT_POOL_WAIT: Duration = Duration::from_secs(5);

/// The pool's size in `config`.
pub fn pool_size(config: &Config) -> u32 {
    config
        .module(POOL_SIZE)
        .and_then(|size| size.parse().ok())
        .unwrap_or(DEFAULT_POOL_SIZE)
}

/// Whether a step of the deploy applies the migrations, rather than the app at startup.
pub fn migrations_apart(config: &Config) -> bool {
    config.module(MIGRATIONS) == Some("separate")
}

/// The pool's wait in `config`.
pub fn pool_wait(config: &Config) -> Duration {
    config
        .module(POOL_WAIT)
        .and_then(balise_core::text::parse_duration)
        .unwrap_or(DEFAULT_POOL_WAIT)
}

balise_core::__register_setting!(
    ENGINE_SETTING,
    Setting {
        key: ENGINE,
        // The engine decides every SQL type: a wrong one never falls back to a default.
        kind: Kind::Critical,
        expected: "`postgres` or `sqlite`",
        also: &[],
        apply: |config, raw| match raw.text().and_then(Engine::parse) {
            Some(engine) => {
                config.set_module(ENGINE, engine.name().to_string());
                true
            }
            None => false,
        },
        value: |config| config.module(ENGINE).map(str::to_string),
    }
);

balise_core::__register_setting!(
    URL_SETTING,
    Setting {
        key: URL,
        kind: Kind::Secret,
        expected: "a URL: `postgres://user:password@host:5432/name`, with `?sslmode=` `disable`, `prefer`, `require`, `verify-ca` or `verify-full`, or `sqlite://path/to/file.db`",
        also: &["DATABASE_URL"],
        apply: |config, raw| match raw.text() {
            Some(url) if url.contains("://") && crate::tls::of(url).is_ok() => {
                config.set_module(URL, url.to_string());
                true
            }
            _ => false,
        },
        value: |config| config.module(URL).map(|_| "***".to_string()),
    }
);

balise_core::__register_setting!(
    POOL_SIZE_SETTING,
    Setting {
        key: POOL_SIZE,
        kind: Kind::Safe,
        expected: "a number of connections from 1 to 1000",
        also: &[],
        apply: |config, raw| match raw.integer() {
            Some(size @ 1..=1000) => {
                config.set_module(POOL_SIZE, size.to_string());
                true
            }
            _ => false,
        },
        value: |config| Some(pool_size(config).to_string()),
    }
);

balise_core::__register_setting!(
    POOL_WAIT_SETTING,
    Setting {
        key: POOL_WAIT,
        kind: Kind::Safe,
        expected: "a duration such as `5s` or `500ms`",
        also: &[],
        apply: |config, raw| match raw.text() {
            Some(text) if balise_core::text::parse_duration(text).is_some() => {
                config.set_module(POOL_WAIT, text.to_string());
                true
            }
            _ => false,
        },
        value: |config| {
            let wait = pool_wait(config);
            Some(match wait.subsec_millis() {
                0 => format!("{}s", wait.as_secs()),
                _ => format!("{}ms", wait.as_millis()),
            })
        },
    }
);

balise_core::__register_setting!(
    MIGRATIONS_SETTING,
    Setting {
        key: MIGRATIONS,
        // What the database holds: a wrong value never falls back to a default.
        kind: Kind::Critical,
        expected: "`at_startup` or `separate`",
        also: &[],
        apply: |config, raw| match raw.text() {
            Some(when @ ("at_startup" | "separate")) => {
                config.set_module(MIGRATIONS, when.to_string());
                true
            }
            _ => false,
        },
        value: |config| {
            Some(match migrations_apart(config) {
                true => "separate".to_string(),
                false => "at_startup".to_string(),
            })
        },
    }
);
