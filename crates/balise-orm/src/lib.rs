//! ORM: models, their ids, their schema and its migrations. With the driver of its engine
//! (feature `postgres` or `sqlite`), the app connects to the database when it starts and
//! applies the migrations. Queries come next.

#[cfg(any(feature = "postgres", feature = "sqlite"))]
mod apply;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
mod bridge;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
mod codec;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
mod database;
mod db;
mod id;
mod model;
mod owner;
#[cfg(feature = "postgres")]
mod pool;
mod query;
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

pub use db::{Db, Params, Row, row_column};
pub use id::Id;
pub use model::{
    BelongsTo, FieldInfo, MODELS, Model, ModelInfo, Owned, Ownership, field, models, owned,
};
pub use owner::Owner;
pub use query::{
    Bounded, Column, Comparable, Condition, Get, GetMany, HasOwners, IsBounded, Public, Query,
    Read, Rows, Sort, Unbounded,
};
pub use schema::{Engine, Table, check, tables, to_value};
pub use settings::{ENGINE, URL};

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
        apply::migrate(&db, &migrations, cfg!(feature = "dev")).await?;
        // The connection of the migrations is the first of the app's.
        db::set(match db {
            #[cfg(feature = "postgres")]
            database::Connection::Postgres(client) => db::Database::Postgres(pool::Pool::new(
                address,
                settings::pool_size(config),
                settings::pool_wait(config),
                client,
            )),
            #[cfg(feature = "sqlite")]
            sqlite => db::Database::Sqlite(sqlite),
        });
        Ok(())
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

/// For tests: connects to `url`, creates the tables of the models there, empty, and makes it
/// the database of `Db`.
#[doc(hidden)]
#[cfg(any(feature = "postgres", feature = "sqlite"))]
#[allow(clippy::result_large_err)]
pub async fn test_database(engine: Engine, url: &str) -> Result<Db, balise_core::event::Event> {
    let address = match engine {
        Engine::Postgres => database::Address::Postgres(url.to_string()),
        Engine::Sqlite => database::Address::Sqlite(url.trim_start_matches("sqlite://").into()),
    };
    let empty = snapshot::Snapshot::empty(engine);
    let models = snapshot::Snapshot::of(engine, &tables(engine)?);
    let changes = diff::diff(&empty, &models, &[])
        .map_err(|refused| refused.event)?
        .changes;
    let cascade = if engine == Engine::Postgres {
        " CASCADE"
    } else {
        ""
    };
    let mut statements = String::new();
    for table in models.tables.iter().rev() {
        let table = sql::ident(&table.name);
        statements.push_str(&format!("DROP TABLE IF EXISTS {table}{cascade};\n"));
    }
    for step in sql::steps(&changes, &empty, &models) {
        if let sql::Step::Generated(generated) = step {
            statements.push_str(&generated.join("\n"));
            statements.push('\n');
        }
    }
    let db = database::Connection::open(&address, engine).await?;
    db.batch(&statements).await.map_err(|cause| {
        balise_core::event::Event::new(
            balise_core::event::Level::Error,
            format!("the tables of the models: {cause}"),
        )
    })?;
    db::set(match db {
        #[cfg(feature = "postgres")]
        database::Connection::Postgres(client) => db::Database::Postgres(pool::Pool::new(
            address,
            4,
            std::time::Duration::from_secs(5),
            client,
        )),
        #[cfg(feature = "sqlite")]
        sqlite => db::Database::Sqlite(sqlite),
    });
    Ok(Db::new())
}
