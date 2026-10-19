//! A connection to the database, whatever its engine, for what migrations need: run a batch
//! of SQL, read rows as text. The drivers are delegated; nothing of them leaves this module,
//! and their errors become Balise's, without the values of rows.

// At startup only: the size of an `Event` costs nothing there.
#![allow(clippy::result_large_err)]

use std::time::Duration;

use balise_core::config::Config;
use balise_core::error_codes::{DB0003, DB0015, DB0016, DB0017};
use balise_core::event::{Event, Level};

use balise_core::shape::Stored;

use crate::codec::{self, Rows};
use crate::schema::Engine;
use crate::settings::URL;

/// How long the app waits before each new attempt to connect: a database started with it may
/// not accept connections yet.
const RETRIES: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(3)];

/// The SQLite file when `DATABASE_URL` does not name one, in the storage folder.
const SQLITE_FILE: &str = "database.sqlite3";

/// Where the database is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Address {
    Postgres(String),
    Sqlite(String),
}

impl Address {
    /// The database of `config`: its URL, or for SQLite the file in the storage folder.
    pub fn of(config: &Config, engine: Engine) -> Result<Address, Event> {
        let url = config.module(URL);
        let other = |scheme: &str| {
            Event::coded(
                Level::Error,
                DB0017,
                &[("scheme", scheme), ("engine", engine.name())],
            )
        };
        match (engine, url) {
            (Engine::Postgres, None) => Err(Event::coded(Level::Error, DB0016, &[])),
            (Engine::Sqlite, None) => Ok(Address::Sqlite(format!(
                "{}/{SQLITE_FILE}",
                config.storage_dir.trim_end_matches('/')
            ))),
            (engine, Some(url)) => {
                let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
                match (engine, scheme) {
                    (Engine::Postgres, "postgres" | "postgresql") => {
                        Ok(Address::Postgres(url.to_string()))
                    }
                    (Engine::Sqlite, "sqlite") => Ok(Address::Sqlite(rest.to_string())),
                    _ => Err(other(scheme)),
                }
            }
        }
    }

    /// As messages show it, without credentials: `db:5432`, `storage/database.sqlite3`.
    pub fn shown(&self) -> String {
        match self {
            Address::Postgres(url) => {
                let rest = url.split_once("://").map_or(url.as_str(), |(_, rest)| rest);
                let host = rest.rsplit_once('@').map_or(rest, |(_, host)| host);
                host.split(['/', '?']).next().unwrap_or(host).to_string()
            }
            Address::Sqlite(path) => path.clone(),
        }
    }
}

/// An open connection.
pub enum Connection {
    #[cfg(feature = "postgres")]
    Postgres(tokio_postgres::Client),
    #[cfg(feature = "sqlite")]
    Sqlite(std::sync::Arc<std::sync::Mutex<rusqlite::Connection>>),
}

impl Connection {
    /// Connects, trying again for a few seconds before giving up with `DB0003`.
    pub async fn open(address: &Address, engine: Engine) -> Result<Connection, Event> {
        let mut waits = RETRIES.iter();
        loop {
            match Connection::try_open(address, engine).await {
                Ok(connection) => return Ok(connection),
                Err(Failure::Fatal(event)) => return Err(event),
                Err(Failure::Unreachable(cause)) => match waits.next() {
                    Some(wait) => tokio::time::sleep(*wait).await,
                    None => {
                        let attempts = RETRIES.len() + 1;
                        let waited: Duration = RETRIES.iter().sum();
                        return Err(Event::coded(
                            Level::Error,
                            DB0003,
                            &[("address", &address.shown())],
                        )
                        .with_cause(format!(
                            "{cause}, {attempts} attempts in {} s",
                            waited.as_secs()
                        )));
                    }
                },
            }
        }
    }

    #[allow(unused_variables)]
    async fn try_open(address: &Address, engine: Engine) -> Result<Connection, Failure> {
        let no_driver = || {
            Failure::Fatal(Event::coded(
                Level::Error,
                DB0015,
                &[("engine", engine.name())],
            ))
        };
        match address {
            #[cfg(feature = "postgres")]
            Address::Postgres(url) => {
                let (client, connection) = tokio_postgres::connect(url, tokio_postgres::NoTls)
                    .await
                    .map_err(|error| Failure::Unreachable(postgres_cause(&error)))?;
                tokio::spawn(async move {
                    if let Err(error) = connection.await {
                        Event::new(Level::Error, "The connection to the database closed")
                            .with_cause(postgres_cause(&error))
                            .emit();
                    }
                });
                Ok(Connection::Postgres(client))
            }
            #[cfg(feature = "sqlite")]
            Address::Sqlite(path) => {
                if let Some(parent) = std::path::Path::new(path).parent()
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent)
                        .map_err(|error| Failure::Unreachable(error.to_string()))?;
                }
                let connection = rusqlite::Connection::open(path)
                    .map_err(|error| Failure::Unreachable(error.to_string()))?;
                // SQLite checks foreign keys only when asked, on each connection.
                connection
                    // Readers do not wait for a writer, which waits for the others a while.
                    .execute_batch(
                        "PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL; PRAGMA busy_timeout = 5000;",
                    )
                    .map_err(|error| Failure::Unreachable(error.to_string()))?;
                Ok(Connection::Sqlite(std::sync::Arc::new(
                    std::sync::Mutex::new(connection),
                )))
            }
            #[allow(unreachable_patterns)]
            _ => Err(no_driver()),
        }
    }

    pub fn engine(&self) -> Engine {
        match self {
            #[cfg(feature = "postgres")]
            Connection::Postgres(_) => Engine::Postgres,
            #[cfg(feature = "sqlite")]
            Connection::Sqlite(_) => Engine::Sqlite,
        }
    }

    /// Runs statements, separated by `;`, comments included. The cause of a failure, without
    /// the values of rows.
    pub async fn batch(&self, sql: &str) -> Result<(), String> {
        match self {
            #[cfg(feature = "postgres")]
            Connection::Postgres(client) => client
                .batch_execute(sql)
                .await
                .map_err(|error| postgres_cause(&error)),
            #[cfg(feature = "sqlite")]
            Connection::Sqlite(connection) => {
                let (connection, sql) = (connection.clone(), sql.to_string());
                blocking(move || {
                    let connection = connection.lock().unwrap_or_else(|e| e.into_inner());
                    connection
                        .execute_batch(&sql)
                        .map_err(|error| error.to_string())
                })
                .await
            }
        }
    }

    /// The rows of a query, each column as text.
    pub async fn rows(&self, sql: &str) -> Result<Vec<Vec<Option<String>>>, String> {
        match self {
            #[cfg(feature = "postgres")]
            Connection::Postgres(client) => {
                let messages = client
                    .simple_query(sql)
                    .await
                    .map_err(|error| postgres_cause(&error))?;
                Ok(messages
                    .iter()
                    .filter_map(|message| match message {
                        tokio_postgres::SimpleQueryMessage::Row(row) => Some(
                            (0..row.len())
                                .map(|i| row.get(i).map(str::to_string))
                                .collect(),
                        ),
                        _ => None,
                    })
                    .collect())
            }
            #[cfg(feature = "sqlite")]
            Connection::Sqlite(connection) => {
                let (connection, sql) = (connection.clone(), sql.to_string());
                blocking(move || {
                    let connection = connection.lock().unwrap_or_else(|e| e.into_inner());
                    let mut statement = connection.prepare(&sql).map_err(|e| e.to_string())?;
                    let columns = statement.column_count();
                    let rows = statement
                        .query_map([], |row| {
                            (0..columns)
                                .map(|i| {
                                    use rusqlite::types::ValueRef;
                                    Ok(match row.get_ref(i)? {
                                        ValueRef::Null => None,
                                        ValueRef::Integer(n) => Some(n.to_string()),
                                        ValueRef::Real(n) => Some(n.to_string()),
                                        ValueRef::Text(text) | ValueRef::Blob(text) => {
                                            Some(String::from_utf8_lossy(text).into_owned())
                                        }
                                    })
                                })
                                .collect::<Result<Vec<_>, _>>()
                        })
                        .map_err(|e| e.to_string())?;
                    rows.collect::<Result<Vec<_>, _>>()
                        .map_err(|e| e.to_string())
                })
                .await
            }
        }
    }
}

// PostgreSQL's connections are the pool's, which calls `postgres_fetch` and `postgres_execute`.
#[cfg(feature = "sqlite")]
impl Connection {
    /// The rows of a statement with its parameters, `?1`… on SQLite.
    pub async fn fetch(&self, sql: &str, params: &[Stored]) -> Result<Rows, String> {
        match self {
            #[cfg(feature = "postgres")]
            Connection::Postgres(client) => postgres_fetch(client, sql, params).await,
            Connection::Sqlite(connection) => {
                let (connection, sql, params) =
                    (connection.clone(), sql.to_string(), params.to_vec());
                blocking(move || {
                    let connection = connection.lock().unwrap_or_else(|e| e.into_inner());
                    sqlite_fetch(&connection, &sql, &params)
                })
                .await
            }
        }
    }

    /// Runs a statement that returns no rows; how many rows it changed.
    pub async fn execute(&self, sql: &str, params: &[Stored]) -> Result<u64, String> {
        match self {
            #[cfg(feature = "postgres")]
            Connection::Postgres(client) => postgres_execute(client, sql, params).await,
            Connection::Sqlite(connection) => {
                let (connection, sql, params) =
                    (connection.clone(), sql.to_string(), params.to_vec());
                blocking(move || {
                    let connection = connection.lock().unwrap_or_else(|e| e.into_inner());
                    let params: Vec<_> = params.iter().map(codec::sqlite::param).collect();
                    connection
                        .execute(&sql, rusqlite::params_from_iter(params))
                        .map(|n| n as u64)
                        .map_err(|error| error.to_string())
                })
                .await
            }
        }
    }
}

#[cfg(feature = "postgres")]
pub(crate) async fn postgres_fetch(
    client: &tokio_postgres::Client,
    sql: &str,
    params: &[Stored],
) -> Result<Rows, String> {
    use codec::postgres::{Column, Param};
    let params: Vec<Param> = params.iter().map(Param).collect();
    let refs: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> =
        params.iter().map(|p| p as _).collect();
    let statement = client
        .prepare(sql)
        .await
        .map_err(|error| postgres_cause(&error))?;
    let rows = client
        .query(&statement, &refs)
        .await
        .map_err(|error| postgres_cause(&error))?;
    let names = statement
        .columns()
        .iter()
        .map(|column| column.name().to_string())
        .collect();
    let rows = rows
        .iter()
        .map(|row| {
            (0..row.len())
                .map(|i| {
                    row.try_get::<_, Column>(i)
                        .map(|column| column.0)
                        .map_err(|error| {
                            let source = std::error::Error::source(&error)
                                .map(|s| s.to_string())
                                .unwrap_or_else(|| error.to_string());
                            format!("column `{}`: {source}", statement.columns()[i].name())
                        })
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Rows { names, rows })
}

#[cfg(feature = "postgres")]
pub(crate) async fn postgres_execute(
    client: &tokio_postgres::Client,
    sql: &str,
    params: &[Stored],
) -> Result<u64, String> {
    use codec::postgres::Param;
    let params: Vec<Param> = params.iter().map(Param).collect();
    let refs: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> =
        params.iter().map(|p| p as _).collect();
    client
        .execute(sql, &refs)
        .await
        .map_err(|error| postgres_cause(&error))
}

#[cfg(feature = "sqlite")]
fn sqlite_fetch(
    connection: &rusqlite::Connection,
    sql: &str,
    params: &[Stored],
) -> Result<Rows, String> {
    let mut statement = connection.prepare(sql).map_err(|e| e.to_string())?;
    let names: Vec<String> = statement
        .column_names()
        .iter()
        .map(|name| name.to_string())
        .collect();
    let params: Vec<_> = params.iter().map(codec::sqlite::param).collect();
    let mut rows = statement
        .query(rusqlite::params_from_iter(params))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let values = (0..names.len())
            .map(|i| row.get_ref(i).map(codec::sqlite::column))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        out.push(values);
    }
    Ok(Rows { names, rows: out })
}

/// Why a connection could not open.
#[allow(clippy::large_enum_variant)] // at startup only: the size costs nothing
enum Failure {
    /// Worth trying again: the database may not be up yet.
    Unreachable(String),
    Fatal(Event),
}

/// SQLite's calls block: on the blocking pool, so that they never hold the event loop.
#[cfg(feature = "sqlite")]
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|error| Err(error.to_string()))
}

/// A PostgreSQL error as a cause: its code and message, never its detail, which can quote
/// the values of a row (`Key (email)=(…) already exists`).
#[cfg(feature = "postgres")]
pub(crate) fn postgres_cause(error: &tokio_postgres::Error) -> String {
    match error.as_db_error() {
        Some(db) => format!("{} ({})", db.message(), db.code().code()),
        None => {
            // The source says what the network or the server answered.
            let source = std::error::Error::source(error).map(|s| s.to_string());
            match source {
                Some(source) => format!("{error}: {source}"),
                None => error.to_string(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use balise_core::config::Environment;

    #[test]
    fn the_address_comes_from_the_url_or_the_storage() {
        let mut config = Config::defaults(Environment::Dev);
        assert_eq!(
            Address::of(&config, Engine::Postgres).unwrap_err().code,
            Some(DB0016)
        );
        let sqlite = Address::of(&config, Engine::Sqlite).unwrap();
        assert_eq!(
            sqlite.shown(),
            format!("{}/database.sqlite3", config.storage_dir)
        );

        config.set_module(URL, "postgres://app:secret@db:5432/app".into());
        let postgres = Address::of(&config, Engine::Postgres).unwrap();
        assert_eq!(postgres.shown(), "db:5432");
        let error = Address::of(&config, Engine::Sqlite).unwrap_err();
        assert_eq!(error.code, Some(DB0017));
        assert!(!error.message.contains("secret"), "{}", error.message);
    }
}
