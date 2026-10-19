//! ORM: models, their ids, their schema and its migrations. The database itself and queries
//! come next; everything here works without one.

mod id;
mod model;
mod schema;
mod settings;

// What `balise migrate` computes, without a database: the CLI links them, and so will the
// app, to bring its database to the models.
#[doc(hidden)]
pub mod diff;
#[doc(hidden)]
pub mod migration;
#[doc(hidden)]
pub mod snapshot;
#[doc(hidden)]
pub mod sql;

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
