//! The settings of the `orm` module, read with the core's.

use balise_core::config::{Kind, Setting};

use crate::schema::Engine;

/// The engine: `database = "postgres"` or `"sqlite"`.
pub const DATABASE: &str = "database";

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
