//! ORM: models, their ids, their schema and its migrations, queries and writes. With the
//! driver of its engine (feature `postgres` or `sqlite`), the app connects to the database
//! when it starts and applies the migrations; each request and each task writes in a
//! transaction of its own.

pub mod accept;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
mod apply;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
mod bridge;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
mod codec;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
mod database;
mod db;
#[cfg(feature = "dev")]
mod describe;
#[cfg(feature = "fake")]
mod factory;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
mod files;
/// Without a driver, no database to delete in: the statement says so.
#[cfg(not(any(feature = "postgres", feature = "sqlite")))]
mod files {
    use std::panic::Location;

    use balise_core::error::Error;
    use balise_core::shape::Stored;

    use crate::db::Db;

    pub(crate) async fn delete_rows(
        db: Db,
        table: &'static str,
        filter: String,
        params: Vec<Stored>,
        at: &'static Location<'static>,
    ) -> Result<u64, Error> {
        let sql = format!("DELETE FROM {}{filter}", crate::sql::ident(table));
        db.run(&sql, &params, at).await
    }

    pub(crate) fn file_columns(_table: &'static str) -> std::sync::Arc<Vec<&'static str>> {
        std::sync::Arc::new(Vec::new())
    }

    pub(crate) async fn replacing<T, F, Fut>(
        db: Db,
        _tracked: bool,
        _adopted: Vec<String>,
        work: F,
    ) -> Result<T, Error>
    where
        F: FnOnce(Db) -> Fut + Send,
        Fut: std::future::Future<Output = Result<(T, Vec<String>), Error>> + Send,
        T: Send,
    {
        work(db).await.map(|(value, _)| value)
    }

    pub(crate) async fn replaced_by(
        _db: Db,
        _table: &'static str,
        _column: &'static str,
        _filter: &str,
        _params: Vec<Stored>,
        _new: Option<&Stored>,
    ) -> Result<Vec<String>, Error> {
        Ok(Vec::new())
    }
}
#[cfg(all(feature = "fake", any(feature = "postgres", feature = "sqlite")))]
mod fill;
mod id;
#[cfg(all(feature = "dev", any(feature = "postgres", feature = "sqlite")))]
mod instrument;
mod model;
mod owner;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
mod pool;
mod query;
#[cfg(all(feature = "fake", any(feature = "postgres", feature = "sqlite")))]
mod rehearse;
mod relation;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
mod report;
mod schema;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
mod scope;
mod settings;
#[cfg(all(feature = "fake", any(feature = "postgres", feature = "sqlite")))]
pub mod testing;
mod tls;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
mod violation;
mod write;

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
// For `balise seed`, which empties the database: whether it is on this machine.
#[doc(hidden)]
pub use tls::database_on_this_machine;

pub use db::{Db, Params, RawUnscoped, Row, row_column};
#[cfg(feature = "fake")]
pub use factory::{Fake, FakeModel};
#[cfg(all(feature = "fake", any(feature = "postgres", feature = "sqlite")))]
#[doc(hidden)]
pub use fill::{FILLERS, Filler, fill, fill_rows};
pub use id::Id;
#[doc(hidden)]
pub use id::{internal_id_bits, internal_id_text, load_bits};
pub use model::{
    FieldInfo, IndexInfo, KeyCondition, KeyValue, LARGE_TABLE, MODELS, Model, ModelInfo, Owned,
    Ownership, Stamped, field, models, owned, ranked,
};
pub use owner::Owner;
pub use query::{
    Areal, Bounded, Calc, Calculable, Column, Comparable, Condition, Distance, First, ForUpdate,
    Get, GetMany, GetPage, HasOwners, IsBounded, Measured, Measuring, Mix, Mixed, Node, One,
    Operand, Ordered, PageIds, Placed, Public, Query, Read, Rows, Sort, Summable, Through,
    Unbounded, Whole,
};
pub use relation::{
    BelongsTo, Extreme, Free, HasMany, Load, Loader, Parent, Related, Relation, RelationBounded,
    RelationField, RelationId, ScopeChosen, Scoped, ToMany, ToOne, Unscoped, Via,
};
pub use schema::{Engine, Table, check, tables, to_value};
pub use settings::{ENGINE, MIGRATIONS, URL};
#[doc(hidden)]
pub use write::KeyColumn;
pub use write::{
    Assignments, Independent, Key, Locked, NewRow, NotLocked, Number, Set, Writable, Write,
};

#[doc(hidden)]
pub use linkme as __linkme;

/// Registers the factory of a model for the audit at scale. Used by `#[derive(Model)]`.
#[doc(hidden)]
#[macro_export]
#[cfg(all(feature = "fake", any(feature = "postgres", feature = "sqlite")))]
macro_rules! __register_filler {
    ($name:ident, $model:ty) => {
        #[$crate::__linkme::distributed_slice($crate::FILLERS)]
        #[linkme(crate = $crate::__linkme)]
        static $name: $crate::Filler = $crate::Filler {
            table: <$model as $crate::Model>::TABLE,
            rows: $crate::fill_rows::<$model>,
        };
    };
}

/// Without a database, nothing to fill.
#[doc(hidden)]
#[macro_export]
#[cfg(not(all(feature = "fake", any(feature = "postgres", feature = "sqlite"))))]
macro_rules! __register_filler {
    ($($tokens:tt)*) => {};
}

balise_core::__register_startup_check!(MODELS_CHECK, check);
balise_core::__register_config_check!(DATABASE_CONFIG, requirements);
balise_core::__register_startup_task!(MIGRATIONS_TASK, |config, files| Box::pin(start(
    config, files
)));
balise_core::__register_command_task!(COMMAND_DATABASE, |config, files| Box::pin(open_applied(
    config, files
)));
balise_core::__register_binary_command!(
    MIGRATE_COMMAND,
    balise_core::registry::BinaryCommand {
        name: "migrate",
        about: "Applies the migrations embedded in this binary, then exits: the step of a deploy that migrates apart.",
        args: Vec::new,
        for_people: false,
        run: |config, files, _| Box::pin(migrate(config, files)),
    }
);
#[cfg(any(feature = "postgres", feature = "sqlite"))]
balise_core::__register_findings_store!(FINDINGS_STORE, report::store);
#[cfg(any(feature = "postgres", feature = "sqlite"))]
balise_core::__register_report_section!(REPORT_SECTION, report::section);
balise_core::__register_app_command!(
    SCHEMA_COMMAND,
    balise_core::registry::AppCommand {
        name: "schema",
        run: schema::command,
    }
);

#[cfg(feature = "dev")]
balise_core::__register_module_description!(
    ORM_DESCRIPTION,
    balise_core::describe::Module {
        name: "orm",
        describe: describe::describe,
    }
);

#[cfg(all(feature = "fake", any(feature = "postgres", feature = "sqlite")))]
balise_core::__register_app_command!(
    CHECK_DRAFT_COMMAND,
    balise_core::registry::AppCommand {
        name: "check-draft",
        run: testing::check_draft_command,
    }
);
#[cfg(all(feature = "fake", any(feature = "postgres", feature = "sqlite")))]
balise_core::__register_app_command!(
    REHEARSE_DRAFT_COMMAND,
    balise_core::registry::AppCommand {
        name: "rehearse-draft",
        run: rehearse::command,
    }
);

/// What the database needs of the configuration, before any connection: an engine, built
/// in, and for PostgreSQL a URL, a secret the deploy gives, of the engine's scheme.
fn requirements(config: &balise_core::config::Config) -> Vec<balise_core::config::Requirement> {
    use balise_core::config::Requirement;
    use balise_core::event::{Event, Level};
    let engine = match Engine::of(config) {
        Ok(engine) => engine,
        Err(event) => {
            return vec![Requirement {
                name: "database.engine",
                secret: false,
                event,
            }];
        }
    };
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    {
        let missing = engine == Engine::Postgres && config.module(settings::URL).is_none();
        if missing {
            return vec![Requirement {
                name: "DATABASE_URL",
                secret: true,
                event: Event::coded(Level::Error, balise_core::error_codes::DB0016, &[]),
            }];
        }
        match database::Address::of(config, engine) {
            Ok(_) => Vec::new(),
            Err(event) => vec![Requirement {
                name: "database.url",
                secret: false,
                event,
            }],
        }
    }
    #[cfg(not(any(feature = "postgres", feature = "sqlite")))]
    vec![Requirement {
        name: "database.engine",
        secret: false,
        event: Event::coded(
            Level::Error,
            balise_core::error_codes::DB0015,
            &[("engine", engine.name())],
        ),
    }]
}

/// At startup: connects to the database and applies the migrations embedded in the binary,
/// once the models are known to be those of the last one. With `database.migrations =
/// "separate"`, outside dev, only checks that the database applied them.
#[allow(clippy::result_large_err)]
async fn start(
    config: &balise_core::config::Config,
    files: &balise_core::config::Files,
) -> Result<(), balise_core::event::Event> {
    let engine = Engine::of(config)?;
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    {
        let (migrations, address, db) = connect(config, files, engine).await?;
        match settings::migrations_apart(config) && !cfg!(feature = "dev") {
            true => apply::check_applied(&db, &migrations).await?,
            false => apply::migrate(&db, &migrations, cfg!(feature = "dev")).await?,
        }
        // The connection of the migrations is the first of the app's.
        db::set(connections(
            address,
            db,
            settings::pool_size(config),
            settings::pool_wait(config),
        ));
        files::start();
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

/// `./app migrate`: applies the migrations embedded in the binary, whatever
/// `database.migrations` says, then exits; the step of a deploy that migrates apart.
#[allow(clippy::result_large_err)]
async fn migrate(
    config: &balise_core::config::Config,
    files: &balise_core::config::Files,
) -> Result<(), balise_core::event::Event> {
    let engine = Engine::of(config)?;
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    {
        let (migrations, _, db) = connect(config, files, engine).await?;
        apply::migrate(&db, &migrations, cfg!(feature = "dev")).await?;
        balise_core::event::Event::new(
            balise_core::event::Level::Info,
            "The database has applied every migration of this version",
        )
        .emit();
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

/// The migrations embedded, checked against the models, and the first connection.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
#[allow(clippy::result_large_err)]
async fn connect(
    config: &balise_core::config::Config,
    files: &balise_core::config::Files,
    engine: Engine,
) -> Result<(apply::Migrations, database::Address, database::Connection), balise_core::event::Event>
{
    let migrations = apply::Migrations::read(files.migrations)?;
    let models = snapshot::Snapshot::of(engine, &tables(engine)?);
    apply::check_drift(&migrations, &models)?;
    bridge::install();
    let address = database::Address::of(config, engine)?;
    let db = database::Connection::open(&address, engine).await?;
    Ok((migrations, address, db))
}

/// For the commands of a dev build that read or change the dev database: connects to it as
/// the app does, without applying a migration, and makes it the database of `Db`.
#[doc(hidden)]
#[allow(clippy::result_large_err)]
pub async fn open_database(
    config: &balise_core::config::Config,
    files: &balise_core::config::Files,
) -> Result<(), balise_core::event::Event> {
    let engine = Engine::of(config)?;
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    {
        let (_, address, db) = connect(config, files, engine).await?;
        db::set(connections(
            address,
            db,
            settings::pool_size(config),
            settings::pool_wait(config),
        ));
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

/// For a command of the app's binary that writes to the database of the app: connects to it
/// as the app does, and makes it the database of `Db`, without applying a migration.
/// Outside a dev build, `DB0043` while one is pending.
#[doc(hidden)]
#[allow(clippy::result_large_err)]
pub async fn open_applied(
    config: &balise_core::config::Config,
    files: &balise_core::config::Files,
) -> Result<(), balise_core::event::Event> {
    let engine = Engine::of(config)?;
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    {
        let (migrations, address, db) = connect(config, files, engine).await?;
        if !cfg!(feature = "dev") {
            apply::check_applied(&db, &migrations).await?;
        }
        db::set(connections(
            address,
            db,
            settings::pool_size(config),
            settings::pool_wait(config),
        ));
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
    db::set(connections(
        address,
        db,
        4,
        std::time::Duration::from_secs(5),
    ));
    Ok(Db::free())
}

/// The pools of the app's connections, starting with `first`: on SQLite, it is the writer.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
fn connections(
    address: database::Address,
    first: database::Connection,
    size: u32,
    wait: std::time::Duration,
) -> db::Database {
    match first {
        #[cfg(feature = "postgres")]
        database::Connection::Postgres(first) => db::Database::Postgres(pool::Pool::new(
            size,
            wait,
            Some(first),
            opener(address, false, postgres),
        )),
        #[cfg(feature = "sqlite")]
        database::Connection::Sqlite(first) => {
            let sqlite = |connection| match connection {
                database::Connection::Sqlite(connection) => Some(connection),
                #[allow(unreachable_patterns)]
                _ => None,
            };
            db::Database::Sqlite {
                writer: pool::Pool::new(
                    1,
                    wait,
                    Some(first),
                    opener(address.clone(), false, sqlite),
                ),
                readers: pool::Pool::new(size, wait, None, opener(address, true, sqlite)),
            }
        }
    }
}

#[cfg(feature = "postgres")]
fn postgres(connection: database::Connection) -> Option<database::PgConnection> {
    match connection {
        database::Connection::Postgres(connection) => Some(connection),
        #[allow(unreachable_patterns)]
        _ => None,
    }
}

/// For tests: makes the PostgreSQL database at `url` the database of `Db` without connecting
/// to it; the first query does, as when the database goes down while the app runs.
#[doc(hidden)]
#[cfg(feature = "postgres")]
pub fn test_database_unopened(url: &str) -> Db {
    let address = database::Address::Postgres(url.to_string());
    let wait = std::time::Duration::from_secs(5);
    let open = opener(address, false, postgres);
    db::set(db::Database::Postgres(pool::Pool::new(4, wait, None, open)));
    Db::free()
}

/// How a pool opens a connection to `address`; a reader of SQLite never writes, so what would
/// is a bug of Balise, not a wait for a lock.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
fn opener<C: Send + 'static>(
    address: database::Address,
    reader: bool,
    pick: fn(database::Connection) -> Option<C>,
) -> pool::Opener<C> {
    use balise_core::event::{Event, Level};
    Box::new(move || {
        let address = address.clone();
        Box::pin(async move {
            let engine = match address {
                database::Address::Postgres(_) => Engine::Postgres,
                database::Address::Sqlite(_) => Engine::Sqlite,
            };
            let connection = database::Connection::open(&address, engine).await?;
            if reader {
                connection
                    .batch("PRAGMA query_only = ON")
                    .await
                    .map_err(|cause| {
                        Event::new(Level::Error, "A reader connection to SQLite could not open")
                            .with_cause(cause)
                    })?;
            }
            Ok(pick(connection).expect("an address opens a connection of its engine"))
        })
    })
}
