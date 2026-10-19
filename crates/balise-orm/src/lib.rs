//! ORM: models, their ids, their schema and its migrations. With the driver of its engine
//! (feature `postgres` or `sqlite`), the app connects to the database when it starts and
//! applies the migrations. Queries come next.

#[cfg(any(feature = "postgres", feature = "sqlite"))]
mod apply;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
mod bridge;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
mod database;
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
pub use settings::{DATABASE, DATABASE_URL};

#[doc(hidden)]
pub use linkme as __linkme;

balise_core::__register_startup_check!(MODELS_CHECK, check);
balise_core::__register_startup_task!(MIGRATIONS_TASK, |config, files| Box::pin(start(
    config, files
)));
balise_core::__register_app_command!(
    SCHEMA_COMMAND,
    balise_core::registry::AppCommand {
        name: "schema",
        run: schema::command,
    }
);

/// At startup: connects to the database and applies the migrations embedded in the binary,
/// once the models are known to be those of the last one.
#[allow(clippy::result_large_err)]
async fn start(
    config: &balise_core::config::Config,
    files: &balise_core::config::Files,
) -> Result<(), balise_core::event::Event> {
    let engine = Engine::of(config)?;
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    {
        let migrations = apply::Migrations::read(files.migrations)?;
        let models = snapshot::Snapshot::of(engine, &tables(engine)?);
        apply::check_drift(&migrations, &models)?;
        bridge::install();
        let address = database::Address::of(config, engine)?;
        let db = database::Connection::open(&address, engine).await?;
        apply::migrate(&db, &migrations, cfg!(feature = "dev")).await
    }
    #[cfg(not(any(feature = "postgres", feature = "sqlite")))]
    {
        let _ = files;
        Err(balise_core::event::Event::coded(
            balise_core::event::Level::Error,
            balise_core::error_codes::DB0015,
            &[("engine", engine.name())],
        ))
    }
}
