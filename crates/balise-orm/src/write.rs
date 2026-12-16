//! Writes: `Order::create(db, NewOrder { … })`, `update` and `delete` on a row locked by
//! `.for_update()`, and bulk writes through a query, whose closures work on columns.
//!
//! ```ignore
//! let order = Order::create(db, NewOrder { user, quantity: 2, note: None }).await?;
//! let order = Order::owned_by(&user).get(db, id).for_update().await?;
//! let order = order.update(db, |o| o.quantity = 3).await?;
//! Product::query().filter(|p| p.id.eq(id)).update(db, |p| p.stock.decrement(1)).await?;
//! ```

use std::future::Future;
use std::marker::PhantomData;
use std::ops::Deref;
use std::panic::Location;

use balise_core::error::Error;
use balise_core::error_codes::{DB0042, DB0049};
use balise_core::shape::{Shaped, Stored};
use balise_core::time::DateTime;

use crate::db::{Access, Db, located};
use crate::model::Model;
use crate::query::{Column, Sql, read_row};
use crate::schema::Engine;
use crate::sql::ident;

/// The fields of a new row of a model: `NewOrder`, which `#[derive(Model)]` writes with every
/// field but the id and the timestamps, which Balise fills in.
pub trait NewRow: Send + 'static {
    type Model: Model;
    /// The row it makes: a new id, the timestamps of now.
    fn into_model(self) -> Self::Model;
}

/// A row read with `.for_update()`, locked until the end of the request's transaction: the
/// only rows `update` and `delete` write. It reads like the row: `order.status`.
#[doc(alias("for_update", "lock", "select_for_update"))]
pub struct Locked<M> {
    row: M,
}

impl<M> Locked<M> {
    pub(crate) fn new(row: M) -> Locked<M> {
        Locked { row }
    }
}

impl<M> Deref for Locked<M> {
    type Target = M;

    fn deref(&self) -> &M {
        &self.row
    }
}

impl<M: std::fmt::Debug> std::fmt::Debug for Locked<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.row.fmt(f)
    }
}

impl<M: Model> Locked<M> {
    /// Changes fields of the row, with plain assignments: `|o| o.status = Status::Paid`.
    /// Only what changed is written, `updated_at` with it; the row as written is returned.
    #[doc(alias("save", "set", "modify", "patch", "update_attributes"))]
    #[track_caller]
    pub fn update(
        self,
        db: Db,
        change: impl FnOnce(&mut M),
    ) -> impl Future<Output = Result<M, Error>> + Send {
        let at = Location::caller();
        let mut row = self.row;
        let before = row.to_row();
        change(&mut row);
        let mut after = row.to_row();
        async move {
            let mut changed: Vec<usize> = (1..M::COLUMNS.len())
                .filter(|&i| before[i] != after[i])
                .collect();
            if changed.is_empty() {
                return Ok(row);
            }
            if let Some(i) = M::UPDATED_AT
                && !changed.contains(&i)
            {
                after[i] = DateTime::now().store();
                changed.push(i);
            }
            let mut sql = Sql::of::<M>(db.engine());
            let sets: Vec<String> = changed
                .iter()
                .map(|&i| {
                    let value = sql.param_for(M::COLUMNS[i], after[i].clone());
                    format!("{} = {value}", ident(M::COLUMNS[i]))
                })
                .collect();
            let id = sql.param(before[0].clone());
            sql.text = format!(
                "UPDATE {} SET {} WHERE {} = {id} RETURNING {}",
                ident(M::TABLE),
                sets.join(", "),
                ident(M::COLUMNS[0]),
                columns::<M>(db.engine())
            );
            // The files this update replaces or clears: their old paths go to the trash.
            let files = crate::files::file_columns(M::TABLE);
            let old: Vec<String> = changed
                .iter()
                .filter(|&&i| files.contains(&M::COLUMNS[i]))
                .filter_map(|&i| match &before[i] {
                    Stored::Text(path) => Some(path.clone()),
                    _ => None,
                })
                .collect();
            let adopted: Vec<String> = changed
                .iter()
                .filter(|&&i| files.contains(&M::COLUMNS[i]))
                .filter_map(|&i| match &after[i] {
                    Stored::Text(path) => Some(path.clone()),
                    _ => None,
                })
                .collect();
            let tracked = !old.is_empty() || !adopted.is_empty();
            let id_value = before[0].clone();
            let mut written = crate::files::replacing(db, tracked, adopted, move |db| async move {
                let rows = db.fetch(Access::Write, &sql.text, &sql.params, at).await?;
                match rows.rows.into_iter().next() {
                    Some(values) => Ok((read_row::<M>(values, at)?, old)),
                    None => Err(gone::<M>(&id_value, at)),
                }
            })
            .await?;
            // The relations loaded stay, unless the update changed where they lead.
            written.keep_loaded(row);
            Ok(written)
        }
    }

    /// Refuses to write a row that changed since a page read it: two people editing the same
    /// row, the second from an older copy. `read` is the `updated_at` the page was given and
    /// sends back; another time is `DB0049`, a 409. The lock keeps the row as checked until the
    /// write: `row.unchanged_since(input.updated_at)?;` then `row.update(db, …)`.
    #[doc(alias(
        "optimistic",
        "optimistic_lock",
        "optimistic_locking",
        "concurrent",
        "concurrency",
        "overwrite",
        "version",
        "versioned",
        "stale",
        "conflict",
        "lost_update",
        "concurrent_edit",
        "if_match",
        "etag",
        "lock_version"
    ))]
    #[track_caller]
    pub fn unchanged_since(&self, read: DateTime) -> Result<(), Error>
    where
        M: crate::model::Stamped,
    {
        let at = Location::caller();
        let i = M::UPDATED_AT.expect("a stamped model has `updated_at`");
        let now = self.row.to_row().swap_remove(i);
        if now == read.store() {
            return Ok(());
        }
        let written = match now {
            Stored::DateTime(time) => time.to_string(),
            other => format!("{other:?}"),
        };
        Err(located(
            Error::coded(
                409,
                DB0049,
                &[
                    ("model", M::NAME),
                    ("read", &read.to_string()),
                    ("written", &written),
                ],
            ),
            at,
        ))
    }

    /// Deletes the row. A row still referenced by others is refused, `409` (`DB0029`), unless
    /// their `#[field(on_delete = …)]` is `cascade` or `set_null`. Their files go after the commit.
    #[doc(alias("destroy", "remove", "delete_one"))]
    #[track_caller]
    pub fn delete(self, db: Db) -> impl Future<Output = Result<(), Error>> + Send {
        let at = Location::caller();
        let id = self.row.to_row().swap_remove(0);
        async move {
            let mut sql = Sql::of::<M>(db.engine());
            let param = sql.param(id);
            let filter = format!(" WHERE {} = {param}", ident(M::COLUMNS[0]));
            crate::files::delete_rows(db, M::TABLE, filter, sql.params, at)
                .await
                .map(|_| ())
        }
    }
}

/// A row that can be written: a `Locked<…>`, which `.for_update()` gives. Implemented by no
/// model, so that writing one that is not locked says how to lock it.
#[diagnostic::on_unimplemented(
    message = "CMP0035: `{Self}` is read-only here: lock the row before writing it",
    label = "not locked",
    note = "fix: Read it with `.for_update()`, then write: `let row = ….get(db, id).for_update().await?;` and `row.update(db, |r| …)` or `row.delete(db)`.",
    note = "more: balise explain CMP0035"
)]
pub trait Writable {}

/// How a model writes its rows: `Order::create(db, NewOrder { … })`. For every model,
/// written by no one: `use balise::prelude::*` brings it.
pub trait Write: Model {
    /// Inserts a row, and returns it as written: `Order::create(db, NewOrder { … })`.
    #[doc(alias("insert", "new", "save", "add", "insert_into", "create!"))]
    #[track_caller]
    fn create(
        db: Db,
        new: impl NewRow<Model = Self>,
    ) -> impl Future<Output = Result<Self, Error>> + Send {
        let at = Location::caller();
        let row = new.into_model().to_row();
        async move {
            let mut rows = insert::<Self>(db, vec![row], at).await?;
            Ok(rows.pop().expect("one row inserted, one returned"))
        }
    }

    /// Inserts rows in one query per few thousand, and returns them as written, in order.
    #[doc(alias("insert_many", "insert_all", "bulk_create", "bulk_insert"))]
    #[track_caller]
    fn create_many<N: NewRow<Model = Self>>(
        db: Db,
        new: impl IntoIterator<Item = N>,
    ) -> impl Future<Output = Result<Vec<Self>, Error>> + Send {
        let at = Location::caller();
        // Only the models are collected here, a move each: their rows are built in the
        // future, a few hundred between two yields, so that no step of a large batch holds
        // the thread.
        let models: Vec<Self> = new.into_iter().map(|new| new.into_model()).collect();
        async move {
            let mut written = Vec::with_capacity(models.len());
            let mut models = models.into_iter().peekable();
            while models.peek().is_some() {
                let rows: Vec<Vec<Stored>> = models
                    .by_ref()
                    .take(ROWS_PER_STATEMENT)
                    .map(|model| model.to_row())
                    .collect();
                written.extend(insert::<Self>(db, rows, at).await?);
            }
            Ok(written)
        }
    }

    /// Inserts a row, or updates the row with the same values in a unique key the model
    /// declares: `Order::upsert(db, new_order, |o| o.reference)`, `|o| (o.shop, o.day)` for
    /// several columns. On a model owned by its users, the key includes the field to the
    /// owner, so that another owner's row is never touched. The row as written is returned.
    #[doc(alias("insert_or_update", "on_conflict", "create_or_update", "merge"))]
    #[track_caller]
    fn upsert<K: Key<Self>>(
        db: Db,
        new: impl NewRow<Model = Self>,
        key: impl FnOnce(&Self::Columns) -> K,
    ) -> impl Future<Output = Result<Self, Error>> + Send {
        let at = Location::caller();
        let row = new.into_model().to_row();
        let key = key(&Self::columns()).columns();
        async move {
            let key = unique_key::<Self>(db, key, at)?;
            let mut sql = insert_sql::<Self>(db.engine(), std::slice::from_ref(&row), false);
            let updated: Vec<String> = Self::COLUMNS
                .iter()
                .enumerate()
                .filter(|(i, column)| *i != 0 && **column != "created_at" && !key.contains(column))
                .map(|(_, column)| format!("{0} = excluded.{0}", ident(column)))
                .collect();
            // With nothing else to change, the row is still returned.
            let updated = match updated.is_empty() {
                true => format!("{0} = excluded.{0}", ident(key[0])),
                false => updated.join(", "),
            };
            let key_columns = key.clone();
            let key: Vec<String> = key.iter().map(|c| ident(c)).collect();
            sql.text.push_str(&format!(
                " ON CONFLICT ({}) DO UPDATE SET {updated} RETURNING {}",
                key.join(", "),
                columns::<Self>(db.engine())
            ));
            let files = crate::files::file_columns(Self::TABLE);
            let adopted: Vec<String> = files
                .iter()
                .filter_map(|file| Self::COLUMNS.iter().position(|c| c == file))
                .filter_map(|i| match &row[i] {
                    Stored::Text(path) => Some(path.clone()),
                    _ => None,
                })
                .collect();
            let written =
                crate::files::replacing(db, !files.is_empty(), adopted, move |db| async move {
                    let old = match files.is_empty() {
                        true => Vec::new(),
                        false => old_files::<Self>(db, &files, &key_columns, &row).await?,
                    };
                    let rows = db.fetch(Access::Write, &sql.text, &sql.params, at).await?;
                    let values = rows
                        .rows
                        .into_iter()
                        .next()
                        .expect("an upsert returns its row");
                    // The paths the row held and no longer holds.
                    let replaced = old
                        .into_iter()
                        .filter(|(i, path)| row[*i] != Stored::Text(path.clone()))
                        .map(|(_, path)| path)
                        .collect();
                    Ok((read_row::<Self>(values, at)?, replaced))
                })
                .await?;
            Ok(written)
        }
    }

    /// Writes a locked row only: see [`Locked::update`].
    #[track_caller]
    fn update(self, db: Db, change: impl FnOnce(&mut Self)) -> NotLocked<Self>
    where
        Self: Writable,
    {
        let _ = (db, change);
        NotLocked(PhantomData)
    }

    /// Deletes a locked row only: see [`Locked::delete`].
    #[track_caller]
    fn delete(self, db: Db) -> NotLocked<()>
    where
        Self: Writable,
    {
        let _ = db;
        NotLocked(PhantomData)
    }
}

/// What a write on a row that is not locked would give: it does not compile (`CMP0035`), and
/// this type keeps the error to that one line.
#[doc(hidden)]
pub struct NotLocked<T>(PhantomData<fn() -> T>);

impl<T: Send + 'static> std::future::IntoFuture for NotLocked<T> {
    type Output = Result<T, Error>;
    type IntoFuture = std::future::Pending<Result<T, Error>>;

    fn into_future(self) -> Self::IntoFuture {
        std::future::pending()
    }
}

impl<M: Model> Write for M {}

/// The paths the row of `row`'s key holds now in the file columns `files`, with the index of
/// their column: what an upsert is about to replace. None if the row does not exist yet.
async fn old_files<M: Model>(
    db: Db,
    files: &[&'static str],
    key: &[&'static str],
    row: &[Stored],
) -> Result<Vec<(usize, String)>, Error> {
    let at = Location::caller();
    let mut sql = Sql::of::<M>(db.engine());
    let conditions: Vec<String> = key
        .iter()
        .map(|column| {
            let i = M::COLUMNS
                .iter()
                .position(|c| c == column)
                .expect("a key column");
            format!(
                "{} = {}",
                ident(column),
                sql.param_for(column, row[i].clone())
            )
        })
        .collect();
    let wanted: Vec<usize> = files
        .iter()
        .filter_map(|file| M::COLUMNS.iter().position(|c| c == file))
        .collect();
    let selected: Vec<String> = wanted.iter().map(|&i| ident(M::COLUMNS[i])).collect();
    sql.text = format!(
        "SELECT {} FROM {} WHERE {}",
        selected.join(", "),
        ident(M::TABLE),
        conditions.join(" AND ")
    );
    let rows = db.fetch(Access::Read, &sql.text, &sql.params, at).await?;
    let mut found = Vec::new();
    if let Some(values) = rows.rows.into_iter().next() {
        for (&i, value) in wanted.iter().zip(values) {
            if let Stored::Text(path) = value {
                found.push((i, path));
            }
        }
    }
    Ok(found)
}

/// The columns of an upsert's key: `|o| o.reference`, or a tuple of them.
pub trait Key<M> {
    #[doc(hidden)]
    fn columns(self) -> Vec<&'static str>;
}

impl<M, V> Key<M> for Column<M, V> {
    fn columns(self) -> Vec<&'static str> {
        vec![self.name]
    }
}

macro_rules! keys {
    ($(($($name:ident: $value:ident),+)),*) => {$(
        impl<M, $($value),+> Key<M> for ($(Column<M, $value>,)+) {
            #[allow(non_snake_case)]
            fn columns(self) -> Vec<&'static str> {
                let ($($name,)+) = self;
                vec![$($name.name),+]
            }
        }
    )*};
}

keys!((a: A, b: B), (a: A, b: B, c: C), (a: A, b: B, c: C, d: D));

/// The unique key of `M` with these columns, and the column to the owner of an owned model:
/// its columns in the key's order, or `DB0031`.
fn unique_key<M: Model>(
    db: Db,
    mut columns: Vec<&'static str>,
    at: &'static Location<'static>,
) -> Result<Vec<&'static str>, Error> {
    let tables = crate::schema::tables(db.engine()).map_err(|event| {
        located(
            Error::coded(
                500,
                balise_core::error_codes::DB0018,
                &[("cause", &event.message), ("fix", "Read the cause.")],
            ),
            at,
        )
    })?;
    let table = tables
        .iter()
        .find(|table| table.name == M::TABLE)
        .expect("every model has its table");
    let to_owner = match table.ownership {
        crate::model::Ownership::OwnedBy { field, .. }
        | crate::model::Ownership::OwnedThrough { field } => table
            .columns
            .iter()
            .find(|c| c.field == field)
            .map(|c| c.name),
        crate::model::Ownership::Public => None,
    };
    if let Some(owner) = to_owner
        && !columns.contains(&owner)
    {
        columns.insert(0, owner);
    }
    // A partial key holds for some rows only: the conflict target cannot name it.
    let found = table.indexes.iter().find(|index| {
        index.unique
            && index.when.is_none()
            && index.columns.len() == columns.len()
            && columns.iter().all(|c| index.columns.iter().any(|i| i == c))
    });
    match found {
        Some(index) => Ok(index
            .columns
            .iter()
            .filter_map(|c| columns.iter().find(|k| *k == c).copied())
            .collect()),
        None => {
            let fields: Vec<&str> = columns
                .iter()
                .map(|c| {
                    table
                        .columns
                        .iter()
                        .find(|column| column.name == *c)
                        .map_or(*c, |column| column.field)
                })
                .collect();
            let shown: Vec<String> = fields.iter().map(|f| format!("`{f}`")).collect();
            Err(located(
                Error::coded(
                    500,
                    balise_core::error_codes::DB0031,
                    &[
                        ("model", M::RUST_NAME),
                        ("columns", &shown.join(" and ")),
                        ("fields", &fields.join(", ")),
                    ],
                ),
                at,
            ))
        }
    }
}

/// The columns of `M`, for a `SELECT` or a `RETURNING`: on PostgreSQL, those with
/// `sql_type` as text, which their `String` reads.
pub(crate) fn columns<M: Model>(engine: Engine) -> String {
    let columns: Vec<String> = M::COLUMNS
        .iter()
        .map(|c| {
            let cast = M::CASTS.iter().any(|(column, _)| column == c);
            match (engine, cast) {
                (Engine::Postgres, true) => format!("{0}::text AS {0}", ident(c)),
                _ => ident(c),
            }
        })
        .collect();
    columns.join(", ")
}

/// How many values one statement holds at most: SQLite allows 32766.
pub(crate) const VALUES_PER_STATEMENT: usize = 32_000;

/// How many rows one statement holds at most, so that building it and reading its rows back
/// stays a short step, whatever the size of the batch.
pub(crate) const ROWS_PER_STATEMENT: usize = 500;

/// Rows read back between two yields.
const ROWS_PER_YIELD: usize = 256;

/// Inserts rows, a statement per few hundred rows, and reads them back.
pub(crate) async fn insert<M: Model>(
    db: Db,
    rows: Vec<Vec<Stored>>,
    at: &'static Location<'static>,
) -> Result<Vec<M>, Error> {
    let per_statement = (VALUES_PER_STATEMENT / M::COLUMNS.len()).clamp(1, ROWS_PER_STATEMENT);
    let mut written = Vec::with_capacity(rows.len());
    for chunk in rows.chunks(per_statement) {
        let sql = insert_sql::<M>(db.engine(), chunk, true);
        let rows = db.fetch(Access::Write, &sql.text, &sql.params, at).await?;
        for (index, values) in rows.rows.into_iter().enumerate() {
            if index > 0 && index % ROWS_PER_YIELD == 0 {
                yield_now().await;
            }
            written.push(read_row(values, at)?);
        }
        yield_now().await;
    }
    Ok(written)
}

/// `INSERT INTO … VALUES (…), (…)`, with `RETURNING` the columns when `returning`.
pub(crate) fn insert_sql<M: Model>(engine: Engine, rows: &[Vec<Stored>], returning: bool) -> Sql {
    let mut sql = Sql::of::<M>(engine);
    let values: Vec<String> = rows
        .iter()
        .map(|row| {
            let params: Vec<String> = row
                .iter()
                .zip(M::COLUMNS)
                .map(|(v, column)| sql.param_for(column, v.clone()))
                .collect();
            format!("({})", params.join(", "))
        })
        .collect();
    let returning = match returning {
        true => format!(" RETURNING {}", columns::<M>(engine)),
        false => String::new(),
    };
    sql.text = format!(
        "INSERT INTO {} ({}) VALUES {}{returning}",
        ident(M::TABLE),
        M::COLUMNS
            .iter()
            .map(|c| ident(c))
            .collect::<Vec<_>>()
            .join(", "),
        values.join(", ")
    );
    sql
}

/// A locked row that is no longer there: deleted in the same transaction.
fn gone<M: Model>(id: &Stored, at: &'static Location<'static>) -> Error {
    let which = match id {
        Stored::Text(id) => format!("with id {id}"),
        _ => "with this id".to_string(),
    };
    located(
        Error::coded(404, DB0042, &[("model", M::RUST_NAME), ("which", &which)]),
        at,
    )
}

/// A `db` whose inserts are kept even if the request fails: `db.independent()`.
#[derive(Debug, Clone, Copy)]
pub struct Independent {
    db: Db,
}

impl Independent {
    pub(crate) fn new(db: Db) -> Independent {
        Independent { db }
    }

    /// Inserts a row outside the request's transaction, and returns it as written.
    #[track_caller]
    pub fn create<N: NewRow>(self, new: N) -> impl Future<Output = Result<N::Model, Error>> + Send {
        let at = Location::caller();
        let model = new.into_model();
        async move {
            let db = self.db.unscoped();
            #[cfg(any(feature = "postgres", feature = "sqlite"))]
            if let Some(scope) = self.db.must_queue().await {
                let sql = insert_sql::<N::Model>(db.engine(), &[model.to_row()], false);
                scope.queue(crate::scope::Queued {
                    sql: sql.text,
                    params: sql.params,
                    at,
                    database: db.database(),
                });
                return Ok(model);
            }
            let mut rows = insert::<N::Model>(db, vec![model.to_row()], at).await?;
            Ok(rows.pop().expect("one row inserted, one returned"))
        }
    }

    /// Raw SQL that inserts a row outside the request's transaction: for the tables of
    /// Balise's modules, which have no model of the app's.
    #[doc(hidden)]
    #[track_caller]
    pub fn insert(
        self,
        sql: &'static str,
        params: impl crate::db::Params,
    ) -> impl Future<Output = Result<(), Error>> + Send {
        let at = Location::caller();
        let params = params.values();
        async move {
            let db = self.db.unscoped();
            let sql = crate::db::placeholders(sql, db.engine());
            #[cfg(any(feature = "postgres", feature = "sqlite"))]
            if let Some(scope) = self.db.must_queue().await {
                scope.queue(crate::scope::Queued {
                    sql,
                    params,
                    at,
                    database: db.database(),
                });
                return Ok(());
            }
            db.run(&sql, &params, at).await.map(|_| ())
        }
    }
}

/// A change of a column in a bulk update: `p.stock.decrement(1)`, `p.status.set(…)`.
#[must_use = "a change is given to `.update(db, |p| …)`"]
pub struct Set<M> {
    pub(crate) column: &'static str,
    nullable: bool,
    change: Change,
    model: PhantomData<fn() -> M>,
}

enum Change {
    To(Stored),
    Add(Stored),
    Subtract(Stored),
    Clear,
}

impl<M> Set<M> {
    /// The column and the value it is set to (`None` when cleared), for a plain `set` or
    /// `clear`; an increment never applies to a file.
    pub(crate) fn file_target(&self) -> Option<(&'static str, Option<Stored>)> {
        match &self.change {
            Change::To(value) => Some((self.column, Some(value.clone()))),
            Change::Clear => Some((self.column, None)),
            _ => None,
        }
    }

    /// Clears a column that is not an `Option`: refused before any SQL is sent (`DB0054`).
    pub(crate) fn clears_required(&self) -> bool {
        matches!(self.change, Change::Clear) && !self.nullable
    }
}

impl<M, V: Shaped> Column<M, V> {
    fn change(&self, change: Change) -> Set<M> {
        Set {
            column: self.name,
            nullable: self.nullable,
            change,
            model: PhantomData,
        }
    }

    /// Sets the column to `value` in every row a bulk update writes.
    pub fn set(&self, value: impl crate::query::Comparable<V>) -> Set<M> {
        self.change(Change::To(value.stored()))
    }

    /// Empties an `Option` field in a bulk update: `m.read_at.clear()`.
    #[doc(alias("null", "unset", "none", "empty", "reset"))]
    pub fn clear(&self) -> Set<M> {
        self.change(Change::Clear)
    }
}

/// A number a column can be incremented by.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a number: only a column of numbers is incremented",
    label = "not a number",
    note = "fix: Set the column instead: `.set(value)`."
)]
pub trait Number: Shaped {}

macro_rules! numbers {
    ($($t:ty),*) => {$(impl Number for $t {})*};
}

numbers!(i8, i16, i32, i64, u8, u16, u32, f64);

impl<M, V: Number> Column<M, V> {
    /// Adds `n`, computed by the database, so that concurrent requests add up:
    /// `SET stock = stock + 1`.
    #[doc(alias("increase", "add", "atomic", "counter", "+="))]
    pub fn increment(&self, n: V) -> Set<M> {
        self.change(Change::Add(n.store()))
    }

    /// Subtracts `n`, computed by the database: `SET stock = stock - 1`. A `check` keeps it
    /// from going below zero.
    #[doc(alias("decrease", "subtract", "atomic", "counter", "-="))]
    pub fn decrement(&self, n: V) -> Set<M> {
        self.change(Change::Subtract(n.store()))
    }
}

/// What a bulk update changes: one change, or a tuple of them.
pub trait Assignments<M> {
    #[doc(hidden)]
    fn changes(self) -> Vec<Set<M>>;
}

impl<M> Assignments<M> for Set<M> {
    fn changes(self) -> Vec<Set<M>> {
        vec![self]
    }
}

macro_rules! assignments {
    ($($name:ident),+) => {
        impl<M> Assignments<M> for ($(assignments!(@set $name M),)+) {
            #[allow(non_snake_case)]
            fn changes(self) -> Vec<Set<M>> {
                let ($($name,)+) = self;
                vec![$($name),+]
            }
        }
    };
    (@set $name:ident $model:ident) => { Set<$model> };
}

assignments!(A);
assignments!(A, B);
assignments!(A, B, C);
assignments!(A, B, C, D);
assignments!(A, B, C, D, E);

/// The `SET` of a bulk update, `updated_at` with it.
pub(crate) fn assignments<M: Model>(sql: &mut Sql, changes: Vec<Set<M>>) -> String {
    let mut sets: Vec<String> = changes
        .iter()
        .map(|set| {
            let column = ident(set.column);
            match &set.change {
                Change::To(value) => {
                    format!("{column} = {}", sql.param_for(set.column, value.clone()))
                }
                Change::Clear => format!("{column} = NULL"),
                Change::Add(value) => format!("{column} = {column} + {}", sql.param(value.clone())),
                Change::Subtract(value) => {
                    format!("{column} = {column} - {}", sql.param(value.clone()))
                }
            }
        })
        .collect();
    if let Some(i) = M::UPDATED_AT
        && !changes.iter().any(|set| set.column == M::COLUMNS[i])
    {
        let now = sql.param(DateTime::now().store());
        sets.push(format!("{} = {now}", ident(M::COLUMNS[i])));
    }
    sets.join(", ")
}

/// Gives the thread back to the runtime once.
async fn yield_now() {
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    tokio::task::yield_now().await;
}
