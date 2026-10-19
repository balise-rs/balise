//! ORM: models, their ids and their schema. The database itself, its migrations and queries
//! come next; everything here works without one.

mod id;
mod model;
mod schema;
mod settings;

pub use id::Id;
pub use model::{BelongsTo, FieldInfo, MODELS, Model, ModelInfo, Owned, Ownership, models, owned};
pub use schema::{Column, Engine, Table, check, column, tables, to_value};
pub use settings::DATABASE;

#[doc(hidden)]
pub use linkme as __linkme;

balise_core::__register_startup_check!(MODELS_CHECK, check);
balise_core::__register_app_command!(
    SCHEMA_COMMAND,
    balise_core::registry::AppCommand {
        name: "schema",
        run: schema::command,
    }
);
