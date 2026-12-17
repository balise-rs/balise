//! The files of the rows deleted. A row deleted leaves its `StoredFile`s on the disk, and so
//! does a cascade, which the database does where Rust cannot see it. So a delete first
//! writes the paths of the files it will remove, those of the rows themselves and of the
//! rows its `on_delete = cascade` takes with them, to `balise_file_trash`, in the same
//! transaction. A rollback keeps the rows and the paths with them; once the commit is done, a
//! worker removes the files and the paths. A crash after the commit leaves the paths, and the
//! next worker removes the files: at least once, as the mail outbox. `StoredFile::delete`
//! writes its path there too.
//!
//! Only what Balise deletes is covered: a `DELETE` in raw SQL is not.

use std::collections::{HashMap, HashSet};
use std::panic::Location;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use balise_core::error::Error;
use balise_core::error_codes::FILE0011;
use balise_core::event::{Event, Level};
use balise_core::shape::{Shape, Stored};
use balise_core::time::DateTime;
use tokio::sync::Notify;

use crate::db::{Access, Db, Row, placeholders, row_column};
use crate::model::{FieldInfo, IndexInfo, ModelInfo, Ownership, models};
use crate::sql::ident;

/// How many files a worker claims at once.
const BATCH: u32 = 50;
/// How long a claim holds its files: longer than removing them takes.
const LEASE: Duration = Duration::from_secs(10 * 60);
/// How often the worker looks for files due, when nothing woke it.
const POLL: Duration = Duration::from_secs(5);
/// The wait before the first attempt again, doubled at each one.
const FIRST_WAIT: Duration = Duration::from_secs(60);
/// The longest wait between two attempts.
const LONGEST_WAIT: Duration = Duration::from_secs(6 * 3600);
/// How many attempts before a path is left in the table with its error.
const MAX_ATTEMPTS: u32 = 10;
/// How many paths one statement writes.
const CHUNK: usize = 1000;

crate::__register_model!(
    TRASH,
    ModelInfo {
        name: "BaliseFileTrash",
        table: "balise_file_trash",
        prefix: "file",
        ownership: Ownership::Public,
        fields,
        indexes: &[
            IndexInfo {
                columns: &["path"],
                unique: true,
                when: &[],
            },
            IndexInfo {
                columns: &["next_attempt_at"],
                unique: false,
                when: &[],
            },
        ],
        file: "balise-orm",
        line: 0,
        expected_rows: None,
    }
);

fn fields() -> Vec<FieldInfo> {
    let field = |name: &'static str, shape: Shape| FieldInfo {
        name,
        column: name,
        shape,
        rules: &[],
        default: None,
        on_delete: None,
        check: None,
        constraint: None,
        sql_type: None,
    };
    let optional = |shape| Shape::Optional(Box::new(shape));
    vec![
        field("id", Shape::Id { prefix: "file" }),
        field("path", Shape::Text),
        field(
            "attempts",
            Shape::Integer {
                bits: 32,
                signed: false,
            },
        ),
        field("next_attempt_at", Shape::DateTime),
        // Who holds it, and until when: a worker removing it.
        field("claim", optional(Shape::Text)),
        field("claimed_until", optional(Shape::DateTime)),
        // Given up: when, and why.
        field("failed_at", optional(Shape::DateTime)),
        field("error", optional(Shape::Text)),
        field("created_at", Shape::DateTime),
    ]
}

balise_core::__register_file_trash!(KEEP_FILE, |path| Box::pin(keep(path)));

/// One table of the cascade, from the table deleted down.
struct Hop {
    table: &'static str,
    /// Its key, which the next hop's foreign key refers to.
    key: &'static str,
    /// The column that refers to the table before it; empty for the table deleted.
    reference: &'static str,
}

/// A column of files, and the tables that lead from the table deleted to it.
struct Source {
    path: Vec<Hop>,
    column: &'static str,
}

/// The sources of each table deleted, worked out once.
type Cache = HashMap<&'static str, Arc<Vec<Source>>>;

static SOURCES: Mutex<Option<Cache>> = Mutex::new(None);

/// The columns of files a delete of `root` removes the files of: its own, and those of the
/// tables its cascades reach.
fn sources(root: &'static str) -> Arc<Vec<Source>> {
    let mut cache = SOURCES.lock().unwrap_or_else(|e| e.into_inner());
    cache
        .get_or_insert_with(HashMap::new)
        .entry(root)
        .or_insert_with(|| {
            let mut found = Vec::new();
            if let Some(model) = models().iter().find(|m| m.table == root) {
                let mut path = vec![Hop {
                    table: root,
                    key: key_of(model),
                    reference: "",
                }];
                walk(model, &mut path, &mut found);
            }
            Arc::new(found)
        })
        .clone()
}

fn key_of(model: &ModelInfo) -> &'static str {
    (model.fields)().first().map_or("id", |field| field.column)
}

/// Adds the file columns of `model`, which `path` ends with, then those of the models whose
/// foreign key to it cascades.
fn walk(model: &'static ModelInfo, path: &mut Vec<Hop>, found: &mut Vec<Source>) {
    for field in (model.fields)() {
        let shape = match &field.shape {
            Shape::Optional(inner) => inner.as_ref(),
            shape => shape,
        };
        if matches!(shape, Shape::File) {
            let hops = path
                .iter()
                .map(|hop| Hop {
                    table: hop.table,
                    key: hop.key,
                    reference: hop.reference,
                })
                .collect();
            found.push(Source {
                path: hops,
                column: field.column,
            });
        }
    }
    for child in models() {
        if path.iter().any(|hop| hop.table == child.table) {
            continue;
        }
        for field in (child.fields)() {
            let refers = matches!(&field.shape, Shape::Reference { table, .. } if *table == model.table)
                || matches!(&field.shape, Shape::Optional(inner)
                    if matches!(inner.as_ref(), Shape::Reference { table, .. } if *table == model.table));
            if refers && field.on_delete == Some("cascade") {
                path.push(Hop {
                    table: child.table,
                    key: key_of(child),
                    reference: field.column,
                });
                walk(child, path, found);
                path.pop();
            }
        }
    }
}

/// The query for the paths of the files a delete of `root` with `filter` (` WHERE …`, or
/// nothing) will remove; none when no file goes with it.
fn collect_sql(root: &'static str, filter: &str) -> Option<String> {
    let sources = sources(root);
    if sources.is_empty() {
        return None;
    }
    let queries: Vec<String> = sources
        .iter()
        .map(|source| {
            let (last, before) = source.path.split_last().expect("a source has its table");
            let Some(first) = before.first() else {
                return format!(
                    "SELECT {} FROM {}{filter}",
                    ident(source.column),
                    ident(last.table)
                );
            };
            // The keys of each table of the chain, from the table deleted.
            let mut keys = format!(
                "SELECT {} FROM {}{filter}",
                ident(first.key),
                ident(first.table)
            );
            for hop in &before[1..] {
                keys = format!(
                    "SELECT {} FROM {} WHERE {} IN ({keys})",
                    ident(hop.key),
                    ident(hop.table),
                    ident(hop.reference)
                );
            }
            format!(
                "SELECT {} FROM {} WHERE {} IN ({keys})",
                ident(source.column),
                ident(last.table),
                ident(last.reference)
            )
        })
        .collect();
    Some(queries.join(" UNION ALL "))
}

/// Deletes the rows of `table` that `filter` keeps (` WHERE …`, or nothing), with the
/// files that go with them, and the files of the rows its cascades delete: how many rows of
/// `table` were deleted.
pub(crate) async fn delete_rows(
    db: Db,
    table: &'static str,
    filter: String,
    params: Vec<Stored>,
    at: &'static Location<'static>,
) -> Result<u64, Error> {
    let delete = format!("DELETE FROM {}{filter}", ident(table));
    let Some(select) = collect_sql(table, &filter) else {
        return db.run(&delete, &params, at).await;
    };
    if !db.in_request() {
        // Outside a request or a task, in a transaction of its own, and its files go at
        // once: no commit later makes them wait.
        let deleted = db
            .transaction(async move |db| deleting(db, &select, &delete, &params, at).await)
            .await?;
        if deleted.1 {
            remove_waiting(db).await;
        }
        return Ok(deleted.0);
    }
    let (count, kept) = deleting(db, &select, &delete, &params, at).await?;
    if kept {
        wake_after_commit(db);
    }
    Ok(count)
}

/// Writes the paths of the files to remove, then deletes: how many rows, and whether a path
/// was written.
async fn deleting(
    db: Db,
    select: &str,
    delete: &str,
    params: &[Stored],
    at: &'static Location<'static>,
) -> Result<(u64, bool), Error> {
    let rows = db.fetch(Access::Write, select, params, at).await?;
    let paths: Vec<String> = rows
        .rows
        .into_iter()
        .filter_map(|mut row| match row.pop() {
            Some(Stored::Text(path)) => Some(path),
            _ => None,
        })
        .collect();
    write_paths(db, &paths, at).await?;
    let count = db.run(delete, params, at).await?;
    Ok((count, !paths.is_empty()))
}

/// The columns of `table` that hold a `StoredFile`, optional or not; none for most models.
pub(crate) fn file_columns(table: &'static str) -> Arc<Vec<&'static str>> {
    type Columns = HashMap<&'static str, Arc<Vec<&'static str>>>;
    static COLUMNS: Mutex<Option<Columns>> = Mutex::new(None);
    let mut cache = COLUMNS.lock().unwrap_or_else(|e| e.into_inner());
    cache
        .get_or_insert_with(HashMap::new)
        .entry(table)
        .or_insert_with(|| {
            let found = models()
                .iter()
                .find(|m| m.table == table)
                .map(|model| {
                    (model.fields)()
                        .into_iter()
                        .filter(|field| {
                            let shape = match &field.shape {
                                Shape::Optional(inner) => inner.as_ref(),
                                shape => shape,
                            };
                            matches!(shape, Shape::File)
                        })
                        .map(|field| field.column)
                        .collect()
                })
                .unwrap_or_default();
            Arc::new(found)
        })
        .clone()
}

/// Runs a write that replaces or clears files, then trashes the paths it replaced, those of
/// the `Vec` the work returns, in the same transaction: a rollback keeps the files with the
/// rows. A path still held by a row after the write stays on the disk. Outside a request or
/// a task, as `delete_rows`: a transaction of its own, and the files go at once.
///
/// `adopted` are the paths the write puts in a column: one already in the trash from an earlier
/// write of the same transaction (a swap of two files) is taken out of it.
///
/// `tracked` is false when no file column is written: the work then runs as it is.
pub(crate) async fn replacing<T, F, Fut>(
    db: Db,
    tracked: bool,
    adopted: Vec<String>,
    work: F,
) -> Result<T, Error>
where
    F: FnOnce(Db) -> Fut + Send,
    Fut: std::future::Future<Output = Result<(T, Vec<String>), Error>> + Send,
    T: Send,
{
    if !tracked {
        return work(db).await.map(|(value, _)| value);
    }
    if !db.in_request() {
        let done = db
            .transaction(move |db| async move {
                let (value, paths) = work(db).await?;
                adopt(db, &adopted).await?;
                let kept = trash_unreferenced(db, paths).await?;
                Ok((value, kept))
            })
            .await?;
        if done.1 {
            remove_waiting(db).await;
        }
        return Ok(done.0);
    }
    let (value, paths) = work(db).await?;
    adopt(db, &adopted).await?;
    if trash_unreferenced(db, paths).await? {
        wake_after_commit(db);
    }
    Ok(value)
}

/// Takes `paths` out of the trash: a row holds them again.
async fn adopt(db: Db, paths: &[String]) -> Result<(), Error> {
    let at = Location::caller();
    for chunk in paths.chunks(CHUNK) {
        let params: Vec<Stored> = chunk.iter().cloned().map(Stored::Text).collect();
        let list: Vec<String> = (1..=params.len()).map(|i| format!("${i}")).collect();
        let sql = format!(
            "DELETE FROM balise_file_trash WHERE path IN ({}) AND claim IS NULL",
            list.join(", ")
        );
        db.run(&placeholders(&sql, db.engine()), &params, at)
            .await?;
    }
    Ok(())
}

/// Writes the `paths` no row holds any more to the trash: whether one was written. The
/// queries are Balise's own, located in this crate, so that the dev instrumentation does not
/// take them for the application's.
async fn trash_unreferenced(db: Db, paths: Vec<String>) -> Result<bool, Error> {
    let at = Location::caller();
    let mut remaining: Vec<String> = Vec::new();
    for chunk in paths.chunks(CHUNK / 2) {
        let mut params: Vec<Stored> = Vec::new();
        let list: Vec<String> = chunk
            .iter()
            .map(|path| {
                params.push(Stored::Text(path.clone()));
                format!("${}", params.len())
            })
            .collect();
        let list = list.join(", ");
        let mut queries: Vec<String> = Vec::new();
        for model in models() {
            for column in file_columns(model.table).iter() {
                queries.push(format!(
                    "SELECT {0} FROM {1} WHERE {0} IN ({list})",
                    ident(column),
                    ident(model.table)
                ));
            }
        }
        if queries.is_empty() {
            remaining.extend(chunk.iter().cloned());
            continue;
        }
        let sql = placeholders(&queries.join(" UNION "), db.engine());
        let rows = db.fetch(Access::Read, &sql, &params, at).await?;
        let held: HashSet<String> = rows
            .rows
            .into_iter()
            .filter_map(|mut row| match row.pop() {
                Some(Stored::Text(path)) => Some(path),
                _ => None,
            })
            .collect();
        remaining.extend(chunk.iter().filter(|p| !held.contains(*p)).cloned());
    }
    write_paths(db, &remaining, at).await?;
    Ok(!remaining.is_empty())
}

/// The paths a bulk update of `table` with `filter` (` WHERE …`) is about to replace in the
/// file column `column`: the rows that hold one, other than `new` when it is set.
pub(crate) async fn replaced_by(
    db: Db,
    table: &'static str,
    column: &'static str,
    filter: &str,
    mut params: Vec<Stored>,
    new: Option<&Stored>,
) -> Result<Vec<String>, Error> {
    let at = Location::caller();
    let col = ident(column);
    let mut conditions = format!("{col} IS NOT NULL");
    if let Some(new) = new {
        params.push(new.clone());
        conditions.push_str(&format!(" AND {col} <> ${}", params.len()));
    }
    let filter = match filter.is_empty() {
        true => format!(" WHERE {conditions}"),
        false => format!("{filter} AND {conditions}"),
    };
    let lock = match db.engine() {
        crate::schema::Engine::Postgres => " FOR UPDATE",
        crate::schema::Engine::Sqlite => "",
    };
    let sql = placeholders(
        &format!("SELECT {col} FROM {}{filter}{lock}", ident(table)),
        db.engine(),
    );
    let rows = db.fetch(Access::Write, &sql, &params, at).await?;
    Ok(rows
        .rows
        .into_iter()
        .filter_map(|mut row| match row.pop() {
            Some(Stored::Text(path)) => Some(path),
            _ => None,
        })
        .collect())
}

/// Writes `paths` to the trash, in the transaction of `db`; one already there stays.
async fn write_paths(
    db: Db,
    paths: &[String],
    at: &'static Location<'static>,
) -> Result<(), Error> {
    let now = DateTime::now();
    for chunk in paths.chunks(CHUNK) {
        let mut params = vec![Stored::DateTime(now)];
        let mut values = Vec::new();
        for path in chunk {
            params.push(Stored::Uuid(uuid::Uuid::now_v7().as_u128()));
            params.push(Stored::Text(path.clone()));
            values.push(format!(
                "(${}, ${}, 0, $1, $1)",
                params.len() - 1,
                params.len()
            ));
        }
        let sql = format!(
            "INSERT INTO balise_file_trash (id, path, attempts, next_attempt_at, created_at) VALUES {} ON CONFLICT (path) DO NOTHING",
            values.join(", ")
        );
        db.run(&placeholders(&sql, db.engine()), &params, at)
            .await?;
    }
    Ok(())
}

/// What `StoredFile::delete` asks of the core's hook: keeps `path` for removal after the
/// commit of the request or task running; `None` when there is none.
async fn keep(path: String) -> Option<Result<(), Error>> {
    // No model holds a file: no trash table, and the core removes it from memory.
    if crate::scope::current() == 0 || !crate::model::holds_files() {
        return None;
    }
    let db = <Db as balise_core::task::FromTask>::from_task()
        .await
        .ok()?;
    let at = Location::caller();
    if let Err(error) = write_paths(db, &[path], at).await {
        return Some(Err(error));
    }
    wake_after_commit(db);
    Some(Ok(()))
}

/// Wakes the worker once the transaction of `db` commits; never if it rolls back.
#[track_caller]
fn wake_after_commit(db: Db) {
    let database = db.database();
    db.after_commit(async move {
        wake(database);
        Ok(())
    });
}

static WAKE: Notify = Notify::const_new();
static WOKEN: Mutex<Option<HashSet<u32>>> = Mutex::new(None);

/// Tells the worker that paths were committed in `database`: it removes the files now, not
/// at its next look.
fn wake(database: u32) {
    WOKEN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashSet::new)
        .insert(database);
    WAKE.notify_one();
}

/// Whether paths were committed in `database` since the last time this was asked: a test
/// removes the files then, without the worker, and reads no table when nothing was deleted.
pub(crate) fn woken(database: u32) -> bool {
    WOKEN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .is_some_and(|woken| woken.remove(&database))
}

/// Starts the worker of the app's database: it removes what is due when woken, and every few
/// seconds. Once, whatever the number of times the app starts.
pub(crate) fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    // The table exists only where a model holds a `StoredFile`.
    if !crate::model::holds_files() || STARTED.set(()).is_err() {
        return;
    }
    tokio::spawn(async {
        loop {
            let _ = tokio::time::timeout(POLL, WAKE.notified()).await;
            // The app's database, outside any request.
            if let Ok(db) = <Db as balise_core::task::FromTask>::from_task().await {
                woken(db.database());
                remove_waiting(db).await;
            }
        }
    });
}

/// A path claimed by this worker.
struct Claimed {
    path: String,
    attempts: u32,
}

impl Row for Claimed {
    fn from_row(names: &[String], mut values: Vec<Stored>) -> Result<Claimed, String> {
        Ok(Claimed {
            path: row_column(names, &mut values, "path")?,
            attempts: row_column(names, &mut values, "attempts")?,
        })
    }
}

/// Removes the files due, until none is left.
pub(crate) async fn remove_waiting(db: Db) {
    loop {
        let claimed = match claim(db).await {
            Ok(claimed) => claimed,
            Err(error) => {
                let mut event = error.event();
                event.level = Level::Warn;
                event.emit();
                return;
            }
        };
        if claimed.is_empty() {
            return;
        }
        for file in claimed {
            if let Err(error) = remove(db, file).await {
                error.event().emit();
            }
        }
    }
}

/// Claims the paths due that no worker holds, a few at a time.
async fn claim(db: Db) -> Result<Vec<Claimed>, Error> {
    let claim = uuid::Uuid::now_v7().simple().to_string();
    let now = DateTime::now();
    let sql = match db.engine() {
        crate::schema::Engine::Postgres => {
            "UPDATE balise_file_trash SET claim = $1, claimed_until = $2 WHERE id IN (SELECT id FROM balise_file_trash WHERE failed_at IS NULL AND next_attempt_at <= $3 AND (claimed_until IS NULL OR claimed_until < $3) ORDER BY created_at LIMIT $4 FOR UPDATE SKIP LOCKED)"
        }
        crate::schema::Engine::Sqlite => {
            "UPDATE balise_file_trash SET claim = $1, claimed_until = $2 WHERE id IN (SELECT id FROM balise_file_trash WHERE failed_at IS NULL AND next_attempt_at <= $3 AND (claimed_until IS NULL OR claimed_until < $3) ORDER BY created_at LIMIT $4)"
        }
    };
    let held = db
        .execute(sql, (claim.clone(), now + LEASE, now, i64::from(BATCH)))
        .await?;
    if held == 0 {
        return Ok(Vec::new());
    }
    db.sql(
        "SELECT path, attempts FROM balise_file_trash WHERE claim = $1 ORDER BY created_at",
        (claim,),
    )
    .await
}

/// Removes one file claimed: its path is deleted once it is gone, kept for a later attempt,
/// or given up.
async fn remove(db: Db, claimed: Claimed) -> Result<(), Error> {
    let Claimed { path, attempts } = claimed;
    let file = path.clone();
    let result =
        tokio::task::spawn_blocking(move || balise_core::file::StoredFile::remove_stored(&file))
            .await
            .unwrap_or_else(|error| Err(std::io::Error::other(error.to_string())));
    let cause = match result {
        Ok(()) => {
            db.execute("DELETE FROM balise_file_trash WHERE path = $1", (path,))
                .await?;
            return Ok(());
        }
        Err(cause) => cause,
    };
    let attempts = attempts + 1;
    let again = attempts < MAX_ATTEMPTS && cause.kind() != std::io::ErrorKind::InvalidInput;
    let wait = wait_after(attempts);
    let next = match again {
        true => format!(
            "it stays in the trash and is tried again in {}",
            balise_core::text::format_duration(wait)
        ),
        false => {
            "it stays in `balise_file_trash` with its error, and is not tried again".to_string()
        }
    };
    let cause_text = cause.to_string();
    let args = [
        ("path", path.as_str()),
        ("cause", cause_text.as_str()),
        ("next", next.as_str()),
    ];
    let now = DateTime::now();
    if again {
        Event::coded(Level::Warn, FILE0011, &args).emit();
        db.execute(
            "UPDATE balise_file_trash SET attempts = $1, next_attempt_at = $2, claim = NULL, claimed_until = NULL, error = $3 WHERE path = $4",
            (attempts, now + wait, cause_text.clone(), path.clone()),
        )
        .await?;
    } else {
        Event::coded(Level::Error, FILE0011, &args).emit();
        db.execute(
            "UPDATE balise_file_trash SET attempts = $1, failed_at = $2, claim = NULL, claimed_until = NULL, error = $3 WHERE path = $4",
            (attempts, now, cause_text.clone(), path.clone()),
        )
        .await?;
    }
    Ok(())
}

/// The wait after `attempts` attempts: a minute after the first, twice as long after each
/// one, six hours at most.
fn wait_after(attempts: u32) -> Duration {
    let doubled = FIRST_WAIT.saturating_mul(1 << attempts.saturating_sub(1).min(16));
    doubled.min(LONGEST_WAIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_doubles_up_to_six_hours() {
        assert_eq!(wait_after(1), Duration::from_secs(60));
        assert_eq!(wait_after(2), Duration::from_secs(120));
        assert_eq!(wait_after(10), LONGEST_WAIT);
    }
}
