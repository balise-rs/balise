//! At startup: the database brought to the migrations embedded in the binary.
//!
//! Each database records what it applied, in `balise_migrations` (the name and checksum of
//! each frozen migration) and `balise_schema` (the schema it is at, and the draft applied in
//! dev). In production, the pending frozen migrations run as written, each in its own
//! transaction, under a lock on PostgreSQL. In dev, the database moves forward to the draft
//! by the diff from the schema it records, so that its rows stay; it is rebuilt only when
//! its history is not the project's.

// At startup only: the size of an `Event` costs nothing there.
#![allow(clippy::result_large_err)]

use balise_core::config::Migration;
use balise_core::error_codes::{
    DB0004, DB0007, DB0009, DB0011, DB0012, DB0013, DB0014, DB0043, DB0051,
};
use balise_core::event::{Event, Level};
use balise_core::json;

use crate::database::Connection;
use crate::diff::{Change, Decision, diff};
use crate::migration;
use crate::schema::Engine;
use crate::snapshot::Snapshot;
use crate::sql::{self, Step, ident};

/// The draft's name among the embedded migrations.
pub(crate) const DRAFT: &str = "draft";

/// The key of the lock that keeps two instances from migrating at once.
const LOCK: i64 = 0x6261_6c69_7365;

/// A migration embedded in the binary, read.
pub struct Embedded {
    pub name: &'static str,
    pub sql: &'static str,
    /// The schema after it.
    pub schema: Snapshot,
    pub checksum: String,
}

/// The project's migrations, as embedded.
pub struct Migrations {
    pub frozen: Vec<Embedded>,
    pub draft: Option<Embedded>,
}

impl Migrations {
    pub fn read(migrations: &'static [Migration]) -> Result<Migrations, Event> {
        let mut read = Migrations {
            frozen: Vec::new(),
            draft: None,
        };
        for migration in migrations {
            let schema = json::parse(migration.schema.as_bytes())
                .and_then(|value| Snapshot::from_value(&value))
                .map_err(|reason| {
                    let path = format!("migrations/{}/schema.json", migration.name);
                    Event::coded(
                        Level::Error,
                        DB0009,
                        &[
                            ("path", &path),
                            ("reason", &reason),
                            ("fix", "Restore it from version control: Balise writes it, with the migration."),
                        ],
                    )
                })?;
            let embedded = Embedded {
                name: migration.name,
                sql: migration.sql,
                checksum: checksum(migration.sql),
                schema,
            };
            match migration.name == DRAFT {
                true => read.draft = Some(embedded),
                false => read.frozen.push(embedded),
            }
        }
        Ok(read)
    }

    /// The schema of the last migration, the draft's when there is one.
    pub fn last(&self, engine: Engine) -> Snapshot {
        self.draft
            .as_ref()
            .or(self.frozen.last())
            .map(|m| m.schema.clone())
            .unwrap_or_else(|| Snapshot::empty(engine))
    }

    /// The schema before the frozen migration at `index`.
    fn before(&self, index: usize, engine: Engine) -> Snapshot {
        match index {
            0 => Snapshot::empty(engine),
            i => self.frozen[i - 1].schema.clone(),
        }
    }
}

/// `DB0004` when the models are not the last migration's schema.
pub fn check_drift(migrations: &Migrations, models: &Snapshot) -> Result<(), Event> {
    let last = migrations.last(models.engine);
    let decisions = migrations
        .draft
        .as_ref()
        .map(|draft| migration::parse(draft.sql).decisions)
        .unwrap_or_default();
    let changes = match diff(&last, models, &decisions) {
        Ok(diff) => diff.changes.iter().map(Change::summary).collect::<Vec<_>>(),
        Err(refused) => vec![refused.event.message],
    };
    match changes.is_empty() {
        true => Ok(()),
        false => Err(Event::coded(
            Level::Error,
            DB0004,
            &[("changes", &changes.join("; "))],
        )),
    }
}

/// What the database records.
struct Recorded {
    /// Name and checksum of each frozen migration applied, in order.
    applied: Vec<(String, String)>,
    schema: Snapshot,
    /// The checksum of the draft applied, in dev.
    draft: Option<String>,
}

/// Brings the database of `db` to `migrations`. `dev`: a dev build, which applies the draft.
pub async fn migrate(db: &Connection, migrations: &Migrations, dev: bool) -> Result<(), Event> {
    let engine = db.engine();
    if migrations.draft.is_some() && !dev {
        return Err(Event::coded(
            Level::Error,
            DB0011,
            &[("changes", "it is embedded in a build without `dev`")],
        ));
    }
    let postgres = engine == Engine::Postgres;
    if postgres {
        db.batch(&format!("SELECT pg_advisory_lock({LOCK});"))
            .await
            .map_err(|cause| {
                Event::coded(
                    Level::Error,
                    DB0014,
                    &[("name", "the lock"), ("cause", &cause)],
                )
            })?;
    }
    let result = migrate_locked(db, migrations, dev).await;
    if postgres {
        let _ = db
            .batch(&format!("SELECT pg_advisory_unlock({LOCK});"))
            .await;
    }
    result
}

async fn migrate_locked(db: &Connection, migrations: &Migrations, dev: bool) -> Result<(), Event> {
    let engine = db.engine();
    run(
        db,
        "balise_migrations",
        "CREATE TABLE IF NOT EXISTS balise_migrations (name text PRIMARY KEY, checksum text NOT NULL, applied_at text NOT NULL);\n\
         CREATE TABLE IF NOT EXISTS balise_schema (id integer PRIMARY KEY, schema text NOT NULL, draft text);",
    )
    .await?;
    let mut recorded = recorded(db, engine).await?;
    if recorded.applied.is_empty() && recorded.schema.tables.is_empty() {
        balise_core::registry::mark_new_database();
    }

    // The history the database applied is the start of the project's.
    let diverged = match history(&recorded.applied, migrations) {
        History::Start => None,
        History::Diverged(event) => Some(event),
        History::Ahead(name) if dev => Some(Event::new(
            Level::Info,
            format!("the database applied `{name}`, which the project does not have"),
        )),
        History::Ahead(_) => {
            ahead(&recorded.applied, migrations).emit();
            return Ok(());
        }
    };
    if let Some(event) = diverged {
        if !dev {
            return Err(event);
        }
        rebuild(db, migrations, &recorded.schema, &event.message).await?;
        return Ok(());
    }

    for (i, frozen) in migrations
        .frozen
        .iter()
        .enumerate()
        .skip(recorded.applied.len())
    {
        let record = record(Some(frozen), &frozen.schema, None);
        if dev && recorded.schema == frozen.schema {
            // The draft it was made from is already applied.
            run(db, frozen.name, &record).await?;
        } else if recorded.schema == migrations.before(i, engine) {
            apply_as_written(db, frozen, &record).await?;
        } else if dev {
            let decisions = migration::parse(frozen.sql).decisions;
            match forward(db, frozen, &recorded.schema, &decisions, &record).await {
                Ok(None) => {}
                Ok(Some(reason)) => {
                    return rebuild(db, migrations, &recorded.schema, &reason).await;
                }
                // The migration is frozen, so its step cannot be fixed: the rows that
                // break a constraint of it were written under the draft, and are dev-only.
                Err(event) if event.code == Some(DB0014) => {
                    let Some(kind) = constraint(&event.message) else {
                        return Err(event);
                    };
                    let reason = format!(
                        "{} is frozen, and the rows written under the draft break its {kind} constraint ({})",
                        shown(frozen.name),
                        event.message
                    );
                    return rebuild(db, migrations, &recorded.schema, &reason).await;
                }
                Err(event) => return Err(event),
            }
        } else {
            return Err(Event::coded(
                Level::Error,
                DB0013,
                &[
                    ("applied", "a schema of its own"),
                    ("expected", frozen.name),
                ],
            ));
        }
        recorded.schema = frozen.schema.clone();
        recorded.draft = None;
    }

    let Some(draft) = &migrations.draft else {
        return Ok(());
    };
    let record = record(None, &draft.schema, Some(&draft.checksum));
    let parsed = migration::parse(draft.sql);
    let base = migrations.before(migrations.frozen.len(), engine);
    if recorded.schema == draft.schema {
        if recorded.draft.as_deref() != Some(&draft.checksum) {
            run(db, DRAFT, &record).await?;
        }
        return Ok(());
    }
    if recorded.schema == base && recorded.draft.is_none() {
        return apply_as_written(db, draft, &record).await;
    }
    // SQL written by hand cannot be brought forward by a diff.
    if parsed.sql.is_some() {
        return rebuild(
            db,
            migrations,
            &recorded.schema,
            "the draft has SQL written by hand",
        )
        .await;
    }
    match forward(db, draft, &recorded.schema, &parsed.decisions, &record).await? {
        Some(reason) => rebuild(db, migrations, &recorded.schema, &reason).await,
        None => Ok(()),
    }
}

/// How the history a database applied stands to the project's migrations.
#[allow(clippy::large_enum_variant)] // at startup only, as above
enum History {
    /// It is their start: those left are pending.
    Start,
    /// A migration changed after it was applied (`DB0012`), or another one (`DB0013`).
    Diverged(Event),
    /// It applied one more: a newer version migrated it. The first the project lacks.
    Ahead(String),
}

fn history(applied: &[(String, String)], migrations: &Migrations) -> History {
    for (i, (name, sum)) in applied.iter().enumerate() {
        match migrations.frozen.get(i) {
            Some(m) if m.name == name && m.checksum == *sum => {}
            Some(m) if m.name == name => {
                return History::Diverged(Event::coded(Level::Error, DB0012, &[("name", name)]));
            }
            Some(m) => {
                return History::Diverged(Event::coded(
                    Level::Error,
                    DB0013,
                    &[("applied", name), ("expected", m.name)],
                ));
            }
            None => return History::Ahead(name.clone()),
        }
    }
    History::Start
}

/// A newer version migrated the database, and this one still runs during the deploy.
fn ahead(applied: &[(String, String)], migrations: &Migrations) -> Event {
    let known = migrations.frozen.len();
    Event::new(
        Level::Info,
        format!(
            "The database is ahead of this version: it applied `{}` and {} more",
            applied[known].0,
            applied.len() - known - 1
        ),
    )
}

/// With `database.migrations = "separate"`: checks, without writing, that the database
/// applied every frozen migration, as `./app migrate` leaves it (`DB0043` otherwise).
pub async fn check_applied(db: &Connection, migrations: &Migrations) -> Result<(), Event> {
    let engine = db.engine();
    let exists = match engine {
        Engine::Postgres => "SELECT 1 WHERE to_regclass('balise_migrations') IS NOT NULL",
        Engine::Sqlite => {
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'balise_migrations'"
        }
    };
    let found = db.rows(exists).await.map_err(|cause| {
        Event::coded(
            Level::Error,
            DB0014,
            &[("name", "balise_migrations"), ("cause", &cause)],
        )
    })?;
    let applied = match found.is_empty() {
        true => Vec::new(),
        false => recorded(db, engine).await?.applied,
    };
    match history(&applied, migrations) {
        History::Start => {}
        History::Diverged(event) => return Err(event),
        History::Ahead(_) => {
            ahead(&applied, migrations).emit();
            return Ok(());
        }
    }
    let pending: Vec<String> = migrations.frozen[applied.len()..]
        .iter()
        .map(|m| format!("`{}`", m.name))
        .collect();
    match pending.as_slice() {
        [] => Ok(()),
        [one] => Err(Event::coded(
            Level::Error,
            DB0043,
            &[("pending", &format!("the migration {one}"))],
        )),
        many => Err(Event::coded(
            Level::Error,
            DB0043,
            &[("pending", &format!("the migrations {}", many.join(", ")))],
        )),
    }
}

/// Applies every migration as written, the draft last, without recording them: the template
/// of the tests' databases, created empty.
#[cfg(feature = "fake")]
pub async fn apply_all(db: &Connection, migrations: &Migrations) -> Result<(), Event> {
    for migration in migrations.frozen.iter().chain(&migrations.draft) {
        run(db, migration.name, migration.sql).await?;
    }
    Ok(())
}

/// Runs a migration's `up.sql` as written, with its record, in one transaction.
async fn apply_as_written(
    db: &Connection,
    migration: &Embedded,
    record: &str,
) -> Result<(), Event> {
    let parsed = migration::parse(migration.sql);
    let left: Vec<&str> = parsed
        .data
        .iter()
        .filter(|(_, body)| migration::has_write(body))
        .map(|(column, _)| column.as_str())
        .collect();
    check_written(db, migration.name, &left).await?;
    announce(db, migration.name, migration.sql).await;
    run(db, migration.name, &format!("{}\n{record}", migration.sql)).await
}

/// `DB0007` when a data step left to write would meet rows: on empty tables it has nothing
/// to fill.
async fn check_written(db: &Connection, name: &str, columns: &[&str]) -> Result<(), Event> {
    let tables: Vec<String> = columns
        .iter()
        .filter_map(|column| column.split_once('.').map(|(table, _)| table.to_string()))
        .collect();
    if columns.is_empty() || !has_rows(db, &tables).await {
        return Ok(());
    }
    let left: Vec<String> = columns
        .iter()
        .map(|column| format!("the data step of `{column}`"))
        .collect();
    Err(unwritten(name, &left))
}

/// Brings the database from `from` to the migration's schema by their diff, with its data
/// steps. Why it cannot, when the database is to be rebuilt instead: the diff is a question
/// its decisions do not answer, or rows need a value the migration has no step for.
async fn forward(
    db: &Connection,
    migration: &Embedded,
    from: &Snapshot,
    decisions: &[Decision],
    record: &str,
) -> Result<Option<String>, Event> {
    let Ok(diff) = diff(from, &migration.schema, decisions) else {
        return Ok(Some(format!(
            "a rename that {} does not record",
            shown(migration.name)
        )));
    };
    let parsed = migration::parse(migration.sql);
    let steps = sql::steps(&diff.changes, from, &migration.schema);
    let mut out = String::new();
    let mut left = Vec::new();
    let mut missing = Vec::new();
    for step in &steps {
        match step {
            Step::Generated(statements) => {
                for statement in statements {
                    out.push_str(statement);
                    out.push('\n');
                }
            }
            // Optional: a migration frozen before these steps existed has none.
            Step::Moved(name) => {
                if let Some((_, body)) = parsed.moved.iter().find(|(n, _)| n == name) {
                    out.push_str(body);
                    out.push('\n');
                }
            }
            Step::Data(column) => match parsed.data.iter().find(|(c, _)| c == column) {
                Some((_, body)) if !migration::has_write(body) => {
                    out.push_str(body);
                    out.push('\n');
                }
                Some(_) => left.push(column.as_str()),
                // The migration creates the table with this column: the rows the dev
                // database holds were never in a frozen migration, and have no step.
                None => missing.push(column.as_str()),
            },
        }
    }
    let tables = |columns: &[&str]| -> Vec<String> {
        columns
            .iter()
            .filter_map(|column| column.split_once('.').map(|(table, _)| table.to_string()))
            .collect()
    };
    if has_rows(db, &tables(&missing)).await {
        return Ok(Some(format!(
            "`{}` is required, and {} creates its table, with no step to fill its rows",
            missing.join("`, `"),
            shown(migration.name)
        )));
    }
    check_written(db, migration.name, &left).await?;
    if out.is_empty() {
        run(db, migration.name, record).await?;
        return Ok(None);
    }
    let summary: Vec<String> = diff.changes.iter().map(Change::summary).collect();
    Event::new(
        Level::Info,
        format!(
            "Bringing the database to {}: {}",
            shown(migration.name),
            summary.join(", ")
        ),
    )
    .emit();
    out.push_str(record);
    run(db, migration.name, &out).await?;
    Ok(None)
}

/// In dev: drops the tables of the schema the database records, then applies every
/// migration as written. Its rows are lost, which the message says.
async fn rebuild(
    db: &Connection,
    migrations: &Migrations,
    schema: &Snapshot,
    reason: &str,
) -> Result<(), Event> {
    let engine = db.engine();
    Event::new(
        Level::Warn,
        format!("The dev database is rebuilt, and its rows are lost: {reason}"),
    )
    .emit();
    balise_core::registry::mark_new_database();
    let cascade = if engine == Engine::Postgres {
        " CASCADE"
    } else {
        ""
    };
    let mut sql = String::new();
    for table in &schema.tables {
        sql.push_str(&format!(
            "DROP TABLE IF EXISTS {}{cascade};\n",
            ident(&table.name)
        ));
    }
    sql.push_str("DELETE FROM balise_migrations;\nDELETE FROM balise_schema;\n");
    run(db, "rebuild", &sql).await?;
    for frozen in &migrations.frozen {
        let record = record(Some(frozen), &frozen.schema, None);
        run(db, frozen.name, &format!("{}\n{record}", frozen.sql)).await?;
    }
    if let Some(draft) = &migrations.draft {
        let record = record(None, &draft.schema, Some(&draft.checksum));
        run(db, DRAFT, &format!("{}\n{record}", draft.sql)).await?;
    }
    Ok(())
}

/// Says what a migration changes before it runs, with the rows of the tables it alters.
async fn announce(db: &Connection, name: &str, sql: &str) {
    let mut rows_in = Vec::new();
    for table in touched(sql) {
        if let Ok(count) = count(db, &table).await
            && count > 0
        {
            let rows = if count == 1 { "row" } else { "rows" };
            rows_in.push(format!("{count} {rows} in `{table}`"));
        }
    }
    let rows = match rows_in.is_empty() {
        true => String::new(),
        false => format!(" ({})", rows_in.join(", ")),
    };
    Event::new(Level::Info, format!("Applying {}{rows}", shown(name))).emit();
}

/// A migration as messages name it.
fn shown(name: &str) -> String {
    match name {
        DRAFT => "the draft migration".to_string(),
        name => format!("the migration `{name}`"),
    }
}

/// The tables a migration alters: those its `ALTER TABLE` and `DROP TABLE` name.
fn touched(sql: &str) -> Vec<String> {
    let mut tables: Vec<String> = Vec::new();
    for line in sql.lines() {
        let rest = line
            .strip_prefix("ALTER TABLE ")
            .or_else(|| line.strip_prefix("DROP TABLE "));
        if let Some(rest) = rest {
            let name = rest
                .split([' ', ';'])
                .next()
                .unwrap_or_default()
                .trim_matches('"')
                .to_string();
            if !name.starts_with("_balise_") && !tables.contains(&name) {
                tables.push(name);
            }
        }
    }
    tables
}

async fn count(db: &Connection, table: &str) -> Result<u64, String> {
    let rows = db
        .rows(&format!("SELECT count(*) FROM {}", ident(table)))
        .await?;
    Ok(rows
        .first()
        .and_then(|row| row.first().cloned().flatten())
        .and_then(|count| count.parse().ok())
        .unwrap_or(0))
}

/// Whether one of `tables` has rows; a table that does not exist yet has none.
async fn has_rows(db: &Connection, tables: &[String]) -> bool {
    for table in tables {
        if count(db, table).await.unwrap_or(0) > 0 {
            return true;
        }
    }
    false
}

fn unwritten(name: &str, left: &[String]) -> Event {
    let count = match left.len() {
        1 => "1 step".to_string(),
        n => format!("{n} steps"),
    };
    let mut migration = shown(name);
    migration[..1].make_ascii_uppercase();
    let file = format!("migrations/{name}/up.sql");
    let mut event = Event::coded(
        Level::Error,
        DB0007,
        &[
            ("migration", &migration),
            ("count", &count),
            ("steps", &left.join(", ")),
            ("file", &file),
        ],
    );
    event.location = Some(file);
    event
}

/// What the database records.
async fn recorded(db: &Connection, engine: Engine) -> Result<Recorded, Event> {
    let failed = |cause: String| {
        Event::coded(
            Level::Error,
            DB0014,
            &[("name", "balise_migrations"), ("cause", &cause)],
        )
    };
    let applied = db
        .rows("SELECT name, checksum FROM balise_migrations ORDER BY name")
        .await
        .map_err(failed)?
        .into_iter()
        .map(|row| {
            let text = |i: usize| row.get(i).cloned().flatten().unwrap_or_default();
            (text(0), text(1))
        })
        .collect();
    let row = db
        .rows("SELECT schema, draft FROM balise_schema WHERE id = 1")
        .await
        .map_err(failed)?;
    let (schema, draft) = match row.first() {
        Some(row) => {
            let schema = row.first().cloned().flatten().unwrap_or_default();
            let schema = json::parse(schema.as_bytes())
                .and_then(|value| Snapshot::from_value(&value))
                .map_err(|reason| {
                    failed(format!("its recorded schema cannot be read: {reason}"))
                })?;
            (schema, row.get(1).cloned().flatten())
        }
        None => (Snapshot::empty(engine), None),
    };
    Ok(Recorded {
        applied,
        schema,
        draft,
    })
}

/// The SQL that records a migration applied: the frozen one, and the schema it leaves.
fn record(frozen: Option<&Embedded>, schema: &Snapshot, draft: Option<&str>) -> String {
    let mut sql = String::new();
    if let Some(frozen) = frozen {
        let now = balise_core::time::DateTime::now().to_string();
        sql.push_str(&format!(
            "INSERT INTO balise_migrations (name, checksum, applied_at) VALUES ({}, {}, {});\n",
            literal(frozen.name),
            literal(&frozen.checksum),
            literal(&now)
        ));
    }
    let draft = draft.map_or("NULL".to_string(), literal);
    sql.push_str("DELETE FROM balise_schema;\n");
    sql.push_str(&format!(
        "INSERT INTO balise_schema (id, schema, draft) VALUES (1, {}, {draft});\n",
        literal(&schema.to_json())
    ));
    sql
}

/// Runs `sql` in one transaction; on a failure, rolls it back and says which migration
/// failed. SQLite checks foreign keys at the end of it, rather than at each statement: a table
/// is rebuilt by dropping it while others refer to it.
pub(crate) async fn run(db: &Connection, name: &str, sql: &str) -> Result<(), Event> {
    let sqlite = db.engine() == Engine::Sqlite;
    let result = async {
        if sqlite {
            db.batch("PRAGMA foreign_keys = OFF;").await?;
        }
        db.batch(&format!("BEGIN;\n{sql}")).await?;
        if sqlite {
            let broken = db.rows("PRAGMA foreign_key_check;").await?;
            if let Some(row) = broken.first() {
                let table = row.first().cloned().flatten().unwrap_or_default();
                return Err(format!(
                    "rows of `{table}` refer to rows that no longer exist"
                ));
            }
        }
        db.batch("COMMIT;").await
    }
    .await;
    if let Err(cause) = result {
        let _ = db.batch("ROLLBACK;").await;
        if sqlite {
            let _ = db.batch("PRAGMA foreign_keys = ON;").await;
        }
        let missing_postgis = sql.contains("CREATE EXTENSION IF NOT EXISTS postgis;")
            && (cause.contains("(0A000)") || cause.contains("(42501)"));
        let mut event = match missing_postgis {
            true => Event::coded(Level::Error, DB0051, &[("cause", &cause)]),
            false => Event::coded(Level::Error, DB0014, &[("name", name), ("cause", &cause)]),
        };
        event.location = Some(format!("migrations/{name}/up.sql"));
        return Err(event);
    }
    if sqlite {
        let _ = db.batch("PRAGMA foreign_keys = ON;").await;
    }
    Ok(())
}

/// The constraint a failure broke: `not null`, `unique`, `foreign key`, `check`.
pub(crate) fn constraint(cause: &str) -> Option<&'static str> {
    let kinds = [
        ("not null", "(23502)", "NOT NULL constraint failed"),
        ("unique", "(23505)", "UNIQUE constraint failed"),
        ("foreign key", "(23503)", "FOREIGN KEY constraint failed"),
        ("check", "(23514)", "CHECK constraint failed"),
    ];
    kinds
        .iter()
        .find(|(_, postgres, sqlite)| cause.ends_with(postgres) || cause.contains(sqlite))
        .map(|(kind, _, _)| *kind)
}

/// A text as an SQL literal.
pub(crate) fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// A checksum of a migration's text: whether it changed, not a protection against tampering.
fn checksum(text: &str) -> String {
    // FNV-1a, 64 bits.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
#[path = "apply_tests.rs"]
mod tests;
