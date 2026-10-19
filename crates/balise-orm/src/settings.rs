//! The settings of the `orm` module, read with the core's.

use balise_core::config::{Kind, Setting};

use crate::schema::Engine;

/// The engine: `database = "postgres"` or `"sqlite"`.
pub const DATABASE: &str = "database";

/// Where the database is: `DATABASE_URL=postgres://…`, or a SQLite file, `sqlite://data.db`.
/// A secret: it holds a password.
pub const DATABASE_URL: &str = "database_url";

balise_core::__register_setting!(
    DATABASE_SETTING,
    Setting {
        key: DATABASE,
        // The engine decides every SQL type: a wrong one never falls back to a default.
        kind: Kind::Critical,
        expected: "`postgres` or `sqlite`",
        also: &[],
        apply: |config, raw| match raw.text().and_then(Engine::parse) {
            Some(engine) => {
                config.set_module(DATABASE, engine.name().to_string());
                true
            }
            None => false,
        },
        value: |config| config.module(DATABASE).map(str::to_string),
    }
);

balise_core::__register_setting!(
    DATABASE_URL_SETTING,
    Setting {
        key: DATABASE_URL,
        kind: Kind::Secret,
        expected: "a URL: `postgres://user:password@host:5432/name`, or `sqlite://path/to/file.db`",
        also: &["DATABASE_URL"],
        apply: |config, raw| match raw.text() {
            Some(url) if url.contains("://") => {
                config.set_module(DATABASE_URL, url.to_string());
                true
            }
            _ => false,
        },
        value: |config| config.module(DATABASE_URL).map(|_| "***".to_string()),
    }
);
