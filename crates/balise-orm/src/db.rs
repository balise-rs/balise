//! `Db`, the database as a handler's parameter, and what every query goes through: one
//! connection for the time of a statement, an error with a code and the line of the call.

use std::future::Future;
use std::panic::Location;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
use std::sync::{Arc, RwLock};

use balise_core::error::Error;
use balise_core::error_codes::{DB0020, DB0021};
use balise_core::handler::{FromRequest, Request};
use balise_core::shape::{Shaped, Stored};

#[cfg(any(feature = "postgres", feature = "sqlite"))]
use balise_core::error_codes::DB0018;
#[cfg(feature = "postgres")]
use balise_core::error_codes::{DB0003, DB0019};

#[cfg(any(feature = "postgres", feature = "sqlite"))]
pub use crate::codec::Rows;
use crate::schema::Engine;

/// The app's database, as a handler reads it: `db: Db`. Every method that reads or writes
/// takes it, so a query is seen where it runs: `Shop::get(db, id)`. It is `Copy`: pass it
/// as many times as needed. With the driver of the project's engine (feature `postgres` or
/// `sqlite`).
///
/// ```ignore
/// #[get("/shops/{id}")]
/// async fn get(id: Path<ShopId>, db: Db) -> Result<ShopView> {
///     Ok(Shop::get(db, id).await?.into())
/// }
/// ```
#[doc(alias(
    "database",
    "connection",
    "pool",
    "repository",
    "session",
    "transaction"
))]
#[derive(Debug, Clone, Copy)]
pub struct Db {
    _private: (),
}

#[cfg(not(any(feature = "postgres", feature = "sqlite")))]
pub struct Rows {
    pub names: Vec<String>,
    pub rows: Vec<Vec<Stored>>,
}

/// The connections of the app, set once the migrations are applied.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
pub(crate) enum Database {
    #[cfg(feature = "postgres")]
    Postgres(crate::pool::Pool),
    #[cfg(feature = "sqlite")]
    Sqlite(crate::database::Connection),
}

#[cfg(any(feature = "postgres", feature = "sqlite"))]
static DATABASE: RwLock<Option<Arc<Database>>> = RwLock::new(None);

/// Sets the app's database: at startup, and by tests.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
pub(crate) fn set(database: Database) {
    *DATABASE.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(database));
}

#[cfg(any(feature = "postgres", feature = "sqlite"))]
fn current() -> Option<Arc<Database>> {
    DATABASE.read().unwrap_or_else(|e| e.into_inner()).clone()
}

impl FromRequest for Db {
    async fn from_request(_: &mut Request) -> Result<Db, Error> {
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        if current().is_some() {
            return Ok(Db::new());
        }
        Err(Error::coded(500, DB0021, &[]))
    }
}

impl Db {
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    pub(crate) fn new() -> Db {
        Db { _private: () }
    }

    /// The engine of the app's database, which SQL is written for.
    pub(crate) fn engine(self) -> Engine {
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        if let Some(database) = current() {
            return match database.as_ref() {
                #[cfg(feature = "postgres")]
                Database::Postgres(_) => Engine::Postgres,
                #[cfg(feature = "sqlite")]
                Database::Sqlite(_) => Engine::Sqlite,
            };
        }
        Engine::Postgres
    }

    /// The rows of a statement, or the error of the call at `at`.
    pub(crate) async fn fetch(
        self,
        sql: &str,
        params: &[Stored],
        at: &'static Location<'static>,
    ) -> Result<Rows, Error> {
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        {
            let database = current().ok_or_else(|| no_database(at))?;
            let result = match database.as_ref() {
                #[cfg(feature = "postgres")]
                Database::Postgres(pool) => {
                    let lease = pool.get().await.map_err(|why| unavailable(why, at))?;
                    crate::database::postgres_fetch(&lease, sql, params).await
                }
                #[cfg(feature = "sqlite")]
                Database::Sqlite(connection) => connection.fetch(sql, params).await,
            };
            result.map_err(|cause| failed(&cause, at))
        }
        #[cfg(not(any(feature = "postgres", feature = "sqlite")))]
        {
            let _ = (sql, params);
            Err(no_database(at))
        }
    }

    /// Runs a statement without rows; how many rows it changed.
    pub(crate) async fn run(
        self,
        sql: &str,
        params: &[Stored],
        at: &'static Location<'static>,
    ) -> Result<u64, Error> {
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        {
            let database = current().ok_or_else(|| no_database(at))?;
            let result = match database.as_ref() {
                #[cfg(feature = "postgres")]
                Database::Postgres(pool) => {
                    let lease = pool.get().await.map_err(|why| unavailable(why, at))?;
                    crate::database::postgres_execute(&lease, sql, params).await
                }
                #[cfg(feature = "sqlite")]
                Database::Sqlite(connection) => connection.execute(sql, params).await,
            };
            result.map_err(|cause| failed(&cause, at))
        }
        #[cfg(not(any(feature = "postgres", feature = "sqlite")))]
        {
            let _ = (sql, params);
            Err(no_database(at))
        }
    }

    /// Rows of raw SQL, each read into `T` by column name: for what a query cannot say.
    /// Parameters are `$1`, `$2`… in the SQL, and a tuple of values: `(since,)`, `()`.
    ///
    /// ```ignore
    /// #[derive(Row)]
    /// struct ShopStats { shop_id: ShopId, revenue: i64 }
    ///
    /// let stats: Vec<ShopStats> = db
    ///     .sql("SELECT shop_id, SUM(total)::bigint AS revenue FROM orders WHERE created_at > $1 GROUP BY shop_id", (since,))
    ///     .await?;
    /// ```
    #[doc(alias("raw", "query_as", "sql_query", "execute_raw", "query!"))]
    #[track_caller]
    pub fn sql<T: Row>(
        self,
        sql: &'static str,
        params: impl Params,
    ) -> impl Future<Output = Result<Vec<T>, Error>> + Send {
        let at = Location::caller();
        let params = params.values();
        async move {
            let sql = placeholders(sql, self.engine());
            let rows = self.fetch(&sql, &params, at).await?;
            rows.rows
                .into_iter()
                .map(|values| {
                    T::from_row(&rows.names, values).map_err(|reason| {
                        let row = std::any::type_name::<T>()
                            .rsplit("::")
                            .next()
                            .unwrap_or_default();
                        located(
                            Error::coded(500, DB0020, &[("row", row), ("reason", &reason)]),
                            at,
                        )
                    })
                })
                .collect()
        }
    }

    /// Raw SQL that returns no rows, such as an `UPDATE`: how many rows it changed.
    /// Parameters as for [`Db::sql`].
    #[track_caller]
    pub fn execute(
        self,
        sql: &'static str,
        params: impl Params,
    ) -> impl Future<Output = Result<u64, Error>> + Send {
        let at = Location::caller();
        let params = params.values();
        async move {
            let sql = placeholders(sql, self.engine());
            self.run(&sql, &params, at).await
        }
    }
}

/// `$1` as SQLite writes it, `?1`, outside quoted text.
fn placeholders(sql: &str, engine: Engine) -> String {
    if engine == Engine::Postgres {
        return sql.to_string();
    }
    let mut out = String::with_capacity(sql.len());
    let mut quoted = false;
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\'' {
            quoted = !quoted;
        }
        if c == '$' && !quoted && chars.peek().is_some_and(char::is_ascii_digit) {
            out.push('?');
        } else {
            out.push(c);
        }
    }
    out
}

/// A struct that `db.sql` reads rows into: `#[derive(Row)]`, one field per column.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a row of raw SQL",
    label = "it does not derive `Row`",
    note = "fix: Add `#[derive(Row)]` to it, with one field per column of the `SELECT`."
)]
pub trait Row: Sized {
    /// Reads a row: `names` are the columns of the statement, `values` this row's.
    fn from_row(names: &[String], values: Vec<Stored>) -> Result<Self, String>;
}

/// The value of the column `name`, for a field of a `Row`. Used by `#[derive(Row)]`.
#[doc(hidden)]
pub fn row_column<T: Shaped>(
    names: &[String],
    values: &mut [Stored],
    name: &str,
) -> Result<T, String> {
    let index = names
        .iter()
        .position(|column| column == name)
        .ok_or_else(|| format!("no column `{name}`; the columns are {}", names.join(", ")))?;
    let value = std::mem::replace(&mut values[index], Stored::Null);
    T::load(value).map_err(|reason| format!("the column `{name}` is {reason}"))
}

/// The parameters of raw SQL: a tuple of values, `()` for none.
pub trait Params {
    fn values(self) -> Vec<Stored>;
}

impl Params for () {
    fn values(self) -> Vec<Stored> {
        Vec::new()
    }
}

macro_rules! params {
    ($($name:ident),+) => {
        impl<$($name: Shaped),+> Params for ($($name,)+) {
            #[allow(non_snake_case)]
            fn values(self) -> Vec<Stored> {
                let ($($name,)+) = self;
                vec![$($name.store()),+]
            }
        }
    };
}

params!(A);
params!(A, B);
params!(A, B, C);
params!(A, B, C, D);
params!(A, B, C, D, E);
params!(A, B, C, D, E, F);
params!(A, B, C, D, E, F, G);
params!(A, B, C, D, E, F, G, H);

/// An error raised at the line of the application's call.
pub(crate) fn located(error: Error, at: &'static Location<'static>) -> Error {
    error.at(at.file(), at.line())
}

fn no_database(at: &'static Location<'static>) -> Error {
    located(Error::coded(500, DB0021, &[]), at)
}

#[cfg(any(feature = "postgres", feature = "sqlite"))]
fn failed(cause: &str, at: &'static Location<'static>) -> Error {
    let fix = "Read the cause: the database names what it could not run.";
    located(
        Error::coded(500, DB0018, &[("cause", cause), ("fix", fix)]),
        at,
    )
    .with_cause(cause)
}

#[cfg(feature = "postgres")]
fn unavailable(why: crate::pool::Unavailable, at: &'static Location<'static>) -> Error {
    match why {
        crate::pool::Unavailable::Busy(wait) => {
            let wait = balise_core::text::format_duration(wait);
            located(Error::coded(503, DB0019, &[("wait", &wait)]), at)
        }
        crate::pool::Unavailable::Unreachable(event) => {
            let address = event
                .message
                .rsplit_once(" at ")
                .map(|(_, address)| address.to_string())
                .unwrap_or_default();
            let mut error = located(Error::coded(500, DB0003, &[("address", &address)]), at);
            if let Some(cause) = event.cause {
                error = error.with_cause(cause);
            }
            error
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_numbers_its_parameters_with_a_question_mark() {
        assert_eq!(
            placeholders("SELECT $1, '$2' FROM t WHERE a = $2", Engine::Sqlite),
            "SELECT ?1, '$2' FROM t WHERE a = ?2"
        );
    }
}
