//! A connection to the database, whatever its engine, for what migrations need: run a batch
//! of SQL, read rows as text. The drivers are delegated; nothing of them leaves this module,
//! and their errors become Balise's, without the values of rows.

// At startup only: the size of an `Event` costs nothing there.
#![allow(clippy::result_large_err)]

use std::time::Duration;

use balise_core::config::Config;
use balise_core::error_codes::{DB0003, DB0015, DB0016, DB0017};
#[cfg(feature = "postgres")]
use balise_core::error_codes::{DB0044, DB0045, DB0046};
use balise_core::event::{Event, Level};

use balise_core::shape::Stored;

use crate::codec::{self, Rows};
use crate::schema::Engine;
use crate::settings::URL;
use crate::violation::Violation;

/// How long the app waits before each new attempt to connect: a database started with it may
/// not accept connections yet.
const RETRIES: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(4)];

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
    Postgres(PgConnection),
    #[cfg(feature = "sqlite")]
    Sqlite(SqliteConnection),
}

/// A connection to PostgreSQL, with the id of its server process, which errors about locks
/// name, and the statements it prepared.
#[cfg(feature = "postgres")]
pub struct PgConnection {
    pub client: tokio_postgres::Client,
    pub pid: i32,
    /// Boxed: a connection is moved often, its statements stay where they are.
    statements: Box<std::sync::Mutex<std::collections::HashMap<String, tokio_postgres::Statement>>>,
}

/// The statements a connection keeps prepared; past them, PostgreSQL's forgets them all and
/// starts again, SQLite's its oldest: SQL written with values inside, each text once, does
/// not grow it forever.
const STATEMENTS: usize = 256;

#[cfg(feature = "postgres")]
impl PgConnection {
    /// The statement of `sql`, prepared once by this connection: run again, it costs one
    /// round trip instead of two.
    async fn statement(&self, sql: &str) -> Result<tokio_postgres::Statement, Failure> {
        let cached = self.cache().get(sql).cloned();
        if let Some(statement) = cached {
            return Ok(statement);
        }
        let statement = self
            .client
            .prepare(sql)
            .await
            .map_err(|error| postgres_failure(&error))?;
        let mut cache = self.cache();
        if cache.len() >= STATEMENTS {
            cache.clear();
        }
        cache.insert(sql.to_string(), statement.clone());
        Ok(statement)
    }

    fn cache(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, tokio_postgres::Statement>>
    {
        self.statements.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs `run` with the statement of `sql`; a statement prepared before a migration
    /// changed its table is prepared again, once.
    async fn with_statement<T, F>(
        &self,
        sql: &str,
        run: impl Fn(tokio_postgres::Statement) -> F,
    ) -> Result<(tokio_postgres::Statement, T), Failure>
    where
        F: Future<Output = Result<T, tokio_postgres::Error>>,
    {
        let statement = self.statement(sql).await?;
        match run(statement.clone()).await {
            Ok(value) => Ok((statement, value)),
            Err(error) if stale(&error) => {
                self.cache().remove(sql);
                let statement = self.statement(sql).await?;
                let value = run(statement.clone())
                    .await
                    .map_err(|error| postgres_failure(&error))?;
                Ok((statement, value))
            }
            Err(error) => Err(postgres_failure(&error)),
        }
    }
}

/// What PostgreSQL says of a prepared statement whose table a migration changed since.
#[cfg(feature = "postgres")]
fn stale(error: &tokio_postgres::Error) -> bool {
    error.as_db_error().is_some_and(|db| {
        *db.code() == tokio_postgres::error::SqlState::FEATURE_NOT_SUPPORTED
            && db
                .message()
                .contains("cached plan must not change result type")
    })
}

/// A connection to SQLite, whose calls run on the blocking pool.
#[cfg(feature = "sqlite")]
#[derive(Clone)]
pub struct SqliteConnection(std::sync::Arc<std::sync::Mutex<rusqlite::Connection>>);

#[cfg(feature = "postgres")]
impl crate::pool::Pooled for PgConnection {
    fn is_closed(&self) -> bool {
        self.client.is_closed()
    }
}

#[cfg(feature = "sqlite")]
impl crate::pool::Pooled for SqliteConnection {
    fn is_closed(&self) -> bool {
        false
    }
}

/// A connection a statement runs on, wherever it comes from: a pool, a transaction.
#[derive(Clone, Copy)]
pub(crate) enum Link<'a> {
    #[cfg(feature = "postgres")]
    Postgres(&'a PgConnection),
    #[cfg(feature = "sqlite")]
    Sqlite(&'a SqliteConnection),
}

/// Why a statement failed: the cause, without the values of rows.
#[derive(Debug)]
pub(crate) struct Failure {
    pub cause: String,
    /// PostgreSQL stopped this transaction to end a deadlock; the detail names the processes,
    /// never values.
    pub deadlock: Option<String>,
    /// A constraint refused the write.
    pub violation: Option<Violation>,
}

impl Failure {
    fn new(cause: impl Into<String>) -> Failure {
        Failure {
            cause: cause.into(),
            deadlock: None,
            violation: None,
        }
    }
}

impl Connection {
    /// Connects, trying again for a few seconds before giving up with `DB0003`.
    pub async fn open(address: &Address, engine: Engine) -> Result<Connection, Event> {
        let mut waits = RETRIES.iter();
        loop {
            match Connection::try_open(address, engine).await {
                Ok(connection) => return Ok(connection),
                Err(OpenFailure::Fatal(event)) => return Err(event),
                Err(OpenFailure::Unreachable(cause)) => match waits.next() {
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
    async fn try_open(address: &Address, engine: Engine) -> Result<Connection, OpenFailure> {
        let no_driver = || {
            OpenFailure::Fatal(Event::coded(
                Level::Error,
                DB0015,
                &[("engine", engine.name())],
            ))
        };
        match address {
            #[cfg(feature = "postgres")]
            Address::Postgres(url) => {
                let fatal = |code, args: &[(&str, &str)]| {
                    OpenFailure::Fatal(Event::coded(Level::Error, code, args))
                };
                // Checked by the setting: an unknown mode never reaches here.
                let tls =
                    crate::tls::of(url).map_err(|cause| fatal(DB0046, &[("cause", &cause)]))?;
                let connector = crate::tls::Connector::new(&tls)
                    .map_err(|cause| fatal(DB0046, &[("cause", &cause)]))?;
                let (client, connection) = tokio_postgres::connect(&tls.url, connector)
                    .await
                    .map_err(|error| {
                        let shown = address.shown();
                        match crate::tls::refused(&error) {
                            Some(crate::tls::Refused::Certificate(cause)) => {
                                fatal(DB0044, &[("address", &shown), ("cause", &cause)])
                            }
                            Some(crate::tls::Refused::NoTls) => {
                                fatal(DB0045, &[("address", &shown)])
                            }
                            None => OpenFailure::Unreachable(connect_cause(&error)),
                        }
                    })?;
                tokio::spawn(async move {
                    if let Err(error) = connection.await {
                        Event::new(Level::Error, "The connection to the database closed")
                            .with_cause(postgres_cause(&error))
                            .emit();
                    }
                });
                let pid = client
                    .query_one("SELECT pg_backend_pid()", &[])
                    .await
                    .and_then(|row| row.try_get::<_, i32>(0))
                    .map_err(|error| OpenFailure::Unreachable(postgres_cause(&error)))?;
                Ok(Connection::Postgres(PgConnection {
                    client,
                    pid,
                    statements: Default::default(),
                }))
            }
            #[cfg(feature = "sqlite")]
            Address::Sqlite(path) => {
                if let Some(parent) = std::path::Path::new(path).parent()
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent)
                        .map_err(|error| OpenFailure::Unreachable(error.to_string()))?;
                }
                let connection = rusqlite::Connection::open(path)
                    .map_err(|error| OpenFailure::Unreachable(error.to_string()))?;
                connection.set_prepared_statement_cache_capacity(STATEMENTS);
                // SQLite checks foreign keys only when asked, on each connection.
                connection
                    // Readers do not wait for a writer, which waits for the others a while.
                    .execute_batch(
                        "PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL; PRAGMA busy_timeout = 5000;",
                    )
                    .map_err(|error| OpenFailure::Unreachable(error.to_string()))?;
                Ok(Connection::Sqlite(SqliteConnection(std::sync::Arc::new(
                    std::sync::Mutex::new(connection),
                ))))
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
        self.link()
            .batch(sql)
            .await
            .map_err(|failure| failure.cause)
    }

    pub(crate) fn link(&self) -> Link<'_> {
        match self {
            #[cfg(feature = "postgres")]
            Connection::Postgres(connection) => Link::Postgres(connection),
            #[cfg(feature = "sqlite")]
            Connection::Sqlite(connection) => Link::Sqlite(connection),
        }
    }

    /// The rows of a query, each column as text.
    pub async fn rows(&self, sql: &str) -> Result<Vec<Vec<Option<String>>>, String> {
        match self {
            #[cfg(feature = "postgres")]
            Connection::Postgres(connection) => {
                let messages = connection
                    .client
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
            Connection::Sqlite(SqliteConnection(connection)) => {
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

impl Link<'_> {
    /// The rows of a statement with its parameters, `$1`… on PostgreSQL, `?1`… on SQLite.
    pub async fn fetch(self, sql: &str, params: &[Stored]) -> Result<Rows, Failure> {
        match self {
            #[cfg(feature = "postgres")]
            Link::Postgres(connection) => postgres_fetch(connection, sql, params).await,
            #[cfg(feature = "sqlite")]
            Link::Sqlite(SqliteConnection(connection)) => {
                let (connection, sql, params) =
                    (connection.clone(), sql.to_string(), params.to_vec());
                blocking(move || {
                    let connection = connection.lock().unwrap_or_else(|e| e.into_inner());
                    sqlite_fetch(&connection, &sql, &params).map_err(sqlite_failure)
                })
                .await
            }
        }
    }

    /// Runs a statement that returns no rows; how many rows it changed.
    pub async fn execute(self, sql: &str, params: &[Stored]) -> Result<u64, Failure> {
        match self {
            #[cfg(feature = "postgres")]
            Link::Postgres(connection) => postgres_execute(connection, sql, params).await,
            #[cfg(feature = "sqlite")]
            Link::Sqlite(SqliteConnection(connection)) => {
                let (connection, sql, params) =
                    (connection.clone(), sql.to_string(), params.to_vec());
                blocking(move || {
                    let connection = connection.lock().unwrap_or_else(|e| e.into_inner());
                    let params: Vec<_> = params.iter().map(codec::sqlite::param).collect();
                    connection
                        .prepare_cached(&sql)
                        .and_then(|mut statement| {
                            statement.execute(rusqlite::params_from_iter(params))
                        })
                        .map(|n| n as u64)
                        .map_err(sqlite_failure)
                })
                .await
            }
        }
    }

    /// Runs statements without parameters, separated by `;`.
    pub async fn batch(self, sql: &str) -> Result<(), Failure> {
        match self {
            #[cfg(feature = "postgres")]
            Link::Postgres(connection) => connection
                .client
                .batch_execute(sql)
                .await
                .map_err(|error| postgres_failure(&error)),
            #[cfg(feature = "sqlite")]
            Link::Sqlite(connection) => {
                let sql = sql.to_string();
                connection
                    .run(move |connection| {
                        connection
                            .execute_batch(&sql)
                            .map_err(|error| error.to_string())
                    })
                    .await
                    .map_err(Failure::new)
            }
        }
    }

    pub fn engine(self) -> Engine {
        match self {
            #[cfg(feature = "postgres")]
            Link::Postgres(_) => Engine::Postgres,
            #[cfg(feature = "sqlite")]
            Link::Sqlite(_) => Engine::Sqlite,
        }
    }

    /// The id of the server process, on PostgreSQL.
    #[cfg(feature = "postgres")]
    pub fn pid(self) -> Option<i32> {
        match self {
            Link::Postgres(connection) => Some(connection.pid),
            #[cfg(feature = "sqlite")]
            Link::Sqlite(_) => None,
        }
    }
}

#[cfg(feature = "sqlite")]
impl SqliteConnection {
    /// Runs `work` on the connection, on the blocking pool.
    pub async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&rusqlite::Connection) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let connection = self.0.clone();
        blocking(move || {
            let connection = connection.lock().unwrap_or_else(|e| e.into_inner());
            work(&connection)
        })
        .await
    }

    /// Runs `sql` at once, without waiting: what ends a transaction that was dropped.
    pub fn now(&self, sql: &str) {
        let connection = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let _ = connection.execute_batch(sql);
    }
}

#[cfg(feature = "postgres")]
async fn postgres_fetch(
    connection: &PgConnection,
    sql: &str,
    params: &[Stored],
) -> Result<Rows, Failure> {
    use codec::postgres::{Column, Param};
    let params: Vec<Param> = params.iter().map(Param).collect();
    let refs: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> =
        params.iter().map(|p| p as _).collect();
    let (statement, rows) = connection
        .with_statement(sql, |statement| {
            let refs = &refs;
            async move { connection.client.query(&statement, refs).await }
        })
        .await?;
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
        .collect::<Result<Vec<_>, _>>()
        .map_err(Failure::new)?;
    Ok(Rows { names, rows })
}

#[cfg(feature = "postgres")]
async fn postgres_execute(
    connection: &PgConnection,
    sql: &str,
    params: &[Stored],
) -> Result<u64, Failure> {
    use codec::postgres::Param;
    let params: Vec<Param> = params.iter().map(Param).collect();
    let refs: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> =
        params.iter().map(|p| p as _).collect();
    let (_, count) = connection
        .with_statement(sql, |statement| {
            let refs = &refs;
            async move { connection.client.execute(&statement, refs).await }
        })
        .await?;
    Ok(count)
}

/// A failed statement on PostgreSQL; a deadlock keeps its detail, which names processes.
#[cfg(feature = "postgres")]
fn postgres_failure(error: &tokio_postgres::Error) -> Failure {
    let deadlock = error
        .as_db_error()
        .filter(|db| *db.code() == tokio_postgres::error::SqlState::T_R_DEADLOCK_DETECTED)
        .map(|db| db.detail().unwrap_or_default().to_string());
    Failure {
        cause: postgres_cause(error),
        deadlock,
        violation: error.as_db_error().and_then(crate::violation::postgres),
    }
}

#[cfg(feature = "sqlite")]
fn sqlite_fetch(
    connection: &rusqlite::Connection,
    sql: &str,
    params: &[Stored],
) -> Result<Rows, rusqlite::Error> {
    let mut statement = connection.prepare_cached(sql)?;
    let names: Vec<String> = statement.column_names().map(str::to_string).collect();
    let params: Vec<_> = params.iter().map(codec::sqlite::param).collect();
    let mut rows = statement.query(rusqlite::params_from_iter(params))?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let values = (0..names.len())
            .map(|i| row.get_ref(i).map(codec::sqlite::column))
            .collect::<Result<Vec<_>, _>>()?;
        out.push(values);
    }
    Ok(Rows { names, rows: out })
}

/// A failed statement on SQLite, with the constraint it broke.
#[cfg(feature = "sqlite")]
fn sqlite_failure(error: rusqlite::Error) -> Failure {
    let violation = match &error {
        rusqlite::Error::SqliteFailure(failure, message) => {
            crate::violation::sqlite(failure.extended_code, message.as_deref().unwrap_or(""))
        }
        _ => None,
    };
    Failure {
        cause: error.to_string(),
        deadlock: None,
        violation,
    }
}

/// Why a connection could not open.
#[allow(clippy::large_enum_variant)] // at startup only: the size costs nothing
enum OpenFailure {
    /// Worth trying again: the database may not be up yet.
    Unreachable(String),
    Fatal(Event),
}

/// SQLite's calls block: on the blocking pool, so that they never hold the event loop.
#[cfg(feature = "sqlite")]
async fn blocking<T: Send + 'static, E: From<String> + Send + 'static>(
    work: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Result<T, E> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|error| Err(E::from(error.to_string())))
}

impl From<String> for Failure {
    fn from(cause: String) -> Failure {
        Failure::new(cause)
    }
}

/// Why a connection could not open, as the system says it: `connection refused (os error
/// 111)`. A refusal of the server keeps its message and code.
#[cfg(feature = "postgres")]
fn connect_cause(error: &tokio_postgres::Error) -> String {
    if error.as_db_error().is_some() {
        return postgres_cause(error);
    }
    let mut source: &dyn std::error::Error = error;
    while let Some(deeper) = source.source() {
        source = deeper;
    }
    let text = source.to_string();
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => text,
    }
}

/// A PostgreSQL error as a cause: its code and message, never its detail, which can quote
/// the values of a row (`Key (email)=(…) already exists`). The message of a data exception
/// (SQLSTATE class 22) quotes the value itself (`invalid input syntax for type integer:
/// "abc"`), which is replaced.
#[cfg(feature = "postgres")]
pub(crate) fn postgres_cause(error: &tokio_postgres::Error) -> String {
    match error.as_db_error() {
        Some(db) => {
            let code = db.code().code();
            match code.starts_with("22") {
                true => format!("{} ({code})", unquote_values(db.message())),
                false => format!("{} ({code})", db.message()),
            }
        }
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

/// A message with each quoted text (`"abc"`) replaced by `"***"`, except a type's name
/// (`type "int4"`). An opening quote with no closing one, and a message with no quotes, stay
/// as they are.
#[cfg_attr(not(any(feature = "postgres", test)), allow(dead_code))]
fn unquote_values(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    let mut rest = message;
    while let Some(open) = rest.find('"') {
        let Some(close) = rest[open + 1..].find('"') else {
            break;
        };
        out.push_str(&rest[..open]);
        // A type's name (`for type "int4"`) is not a value.
        match rest[..open].ends_with("type ") {
            true => out.push_str(&rest[open..open + close + 2]),
            false => out.push_str("\"***\""),
        }
        rest = &rest[open + close + 2..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use balise_core::config::Environment;

    #[test]
    fn a_quoted_value_of_a_message_is_replaced() {
        assert_eq!(
            unquote_values("invalid input syntax for type integer: \"abc\""),
            "invalid input syntax for type integer: \"***\""
        );
        assert_eq!(
            unquote_values("value \"1e99\" is out of range for type \"int4\""),
            "value \"***\" is out of range for type \"int4\""
        );
        assert_eq!(unquote_values("no quotes here"), "no quotes here");
        assert_eq!(unquote_values("one \"open"), "one \"open");
        assert_eq!(unquote_values("\"a\" and \"b"), "\"***\" and \"b");
        assert_eq!(unquote_values(""), "");
    }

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
