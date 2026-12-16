//! The database of each test: a copy of a template, which the project's migrations build once
//! per run, so that a test starts from the schema production has, with no rows, whatever the
//! tests running beside it write.
//!
//! On PostgreSQL, the template and the copies are databases of the server of `DATABASE_URL`,
//! named `balise_test_…`: the tests never touch the database the URL names. The server makes
//! one copy of a template at a time, so a copy is kept when its test ends: emptied back to
//! the template, it waits, named `…_idle_…`, for the next test of this run or of a later one,
//! which claims it by renaming it. A test that changed the tables, or left a connection open,
//! has its copy dropped instead, as has each test when the template holds rows. On SQLite,
//! the copies are files of the temporary folder, dropped when their test ends. What a run
//! that was stopped left is dropped by a later one.

// At the start of a test only: the size of an `Event` costs nothing there.
#![allow(clippy::result_large_err)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use balise_core::config::Config;
use balise_core::config::load::Files;
use balise_core::error_codes::{DB0014, DB0034};
use balise_core::event::{Event, Level};

use crate::apply::{self, Migrations};
use crate::database::{Address, Connection};
pub use crate::db::on_database;
use crate::db::{self, Db};
pub use crate::rehearse::{Rehearsal, rehearse};
use crate::schema::{Engine, tables};
use crate::settings::URL;
use crate::snapshot::Snapshot;

/// Removes the files of the rows a test's requests deleted, which the worker would remove
/// after their commit: a test reads the disk at once, without waiting for it.
pub async fn remove_deleted_files(db: Db) {
    if crate::files::woken(db.database()) {
        crate::files::remove_waiting(db).await;
    }
}

/// What a run leaves behind is dropped by a later run after this long: a test that runs
/// longer keeps its database.
const LEFT_COPY: Duration = Duration::from_secs(3600);
/// A template of other migrations, after this long.
const LEFT_TEMPLATE: Duration = Duration::from_secs(86_400);
/// The connections of one test's database.
const POOL_SIZE: u32 = 4;
const POOL_WAIT: Duration = Duration::from_secs(5);

/// The database of a test, dropped by [`TestDatabase::close`].
pub struct TestDatabase {
    db: Db,
    copy: Copy,
}

enum Copy {
    Postgres {
        server: String,
        name: String,
        template: String,
        reset: Option<Reset>,
    },
    Sqlite {
        path: String,
    },
}

/// The template of a run.
#[derive(Clone)]
enum Template {
    Postgres {
        server: String,
        name: String,
        reset: Option<Reset>,
    },
    Sqlite {
        path: String,
    },
}

/// How a used copy is brought back to its template, which holds no rows: what its tables
/// must be, and the statements that empty them.
#[derive(Clone)]
struct Reset {
    shape: String,
    sql: String,
}

/// The template of each engine, built once per run.
static TEMPLATES: [tokio::sync::OnceCell<Template>; 2] = [
    tokio::sync::OnceCell::const_new(),
    tokio::sync::OnceCell::const_new(),
];
static COPIES: AtomicU64 = AtomicU64::new(0);

impl TestDatabase {
    /// A database of its own for a test, with the schema of the project's migrations.
    pub async fn open(config: &Config, files: &Files) -> Result<TestDatabase, Event> {
        let engine = Engine::of(config)?;
        // Asked of each test: the template, built once, would hide a configuration without it.
        if engine == Engine::Postgres && config.module(URL).is_none() {
            return Err(Event::coded(Level::Error, DB0034, &[]));
        }
        crate::bridge::install();
        let template = TEMPLATES[engine as usize]
            .get_or_try_init(|| template(config, files, engine))
            .await?
            .clone();
        let number = COPIES.fetch_add(1, Ordering::Relaxed);
        let (address, copy) = match template {
            Template::Postgres {
                server,
                name,
                reset,
            } => {
                let copy = format!("{name}_{}_{number}", std::process::id());
                let admin = Connection::open(&Address::Postgres(server.clone()), engine).await?;
                let claimed = reset.is_some() && claim(&admin, &name, &copy, number).await;
                let create = format!(
                    "CREATE DATABASE {} TEMPLATE {}",
                    quoted(&copy),
                    quoted(&name)
                );
                // The template is busy for a moment while another copy is made.
                let mut tries = 0;
                if !claimed {
                    loop {
                        match admin.batch(&create).await {
                            Ok(()) => break,
                            Err(_) if tries < 50 => {
                                tries += 1;
                                tokio::time::sleep(Duration::from_millis(20)).await;
                            }
                            Err(cause) => return Err(failed("the copy of the template", cause)),
                        }
                    }
                }
                let _ = admin
                    .batch(&format!(
                        "COMMENT ON DATABASE {} IS {}",
                        quoted(&copy),
                        literal(&format!("balise test copy {}", now()))
                    ))
                    .await;
                (
                    Address::Postgres(with_database(&server, &copy)),
                    Copy::Postgres {
                        server,
                        name: copy,
                        template: name,
                        reset,
                    },
                )
            }
            Template::Sqlite { path } => {
                let copy = format!("{}/{}-{number}.sqlite3", parent(&path), std::process::id());
                std::fs::copy(&path, &copy)
                    .map_err(|e| failed("the copy of the template", e.to_string()))?;
                (Address::Sqlite(copy.clone()), Copy::Sqlite { path: copy })
            }
        };
        let first = Connection::open(&address, engine).await?;
        let db = db::add(crate::connections(address, first, POOL_SIZE, POOL_WAIT));
        Ok(TestDatabase { db, copy })
    }

    pub fn db(&self) -> Db {
        self.db
    }

    /// Closes its connections, then keeps the database for another test, emptied, or drops
    /// it.
    pub async fn close(self) {
        drop(db::remove(self.db));
        if let Copy::Postgres {
            server,
            name,
            template,
            reset: Some(reset),
        } = &self.copy
            && kept(server, name, template, reset).await
        {
            return;
        }
        self.copy.drop().await;
    }
}

/// Claims, as `copy`, a database a test before emptied: renaming it is what claims it, for
/// one test only, whatever the processes beside. Each test starts from another one, so
/// that tests starting together rarely try the same.
async fn claim(admin: &Connection, template: &str, copy: &str, number: u64) -> bool {
    let idle = format!("{template}_idle_");
    let Ok(rows) = admin
        .rows(&format!(
            "SELECT datname FROM pg_database WHERE starts_with(datname, {})",
            literal(&idle)
        ))
        .await
    else {
        return false;
    };
    let names: Vec<String> = rows
        .into_iter()
        .filter_map(|row| row.into_iter().next().flatten())
        .collect();
    let start = number as usize % names.len().max(1);
    for name in names[start..].iter().chain(&names[..start]) {
        let rename = format!("ALTER DATABASE {} RENAME TO {}", quoted(name), quoted(copy));
        if admin.batch(&rename).await.is_ok() {
            return true;
        }
    }
    false
}

/// Empties the copy `name` back to its template and renames it `…_idle_…`, for the next
/// test; false when a connection of the test still uses it or the test changed its tables.
async fn kept(server: &str, name: &str, template: &str, reset: &Reset) -> bool {
    let address = Address::Postgres(with_database(server, name));
    let Ok(db) = Connection::open(&address, Engine::Postgres).await else {
        return false;
    };
    // Its connections close as their tasks end.
    let mut alone = false;
    for _ in 0..25 {
        match db.rows(OTHER_SESSIONS).await {
            Ok(rows) if rows.is_empty() => {
                alone = true;
                break;
            }
            Ok(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            Err(_) => return false,
        }
    }
    if !alone || shape(&db).await.as_deref() != Some(reset.shape.as_str()) {
        return false;
    }
    if db.batch(&reset.sql).await.is_err() {
        return false;
    }
    drop(db);
    let Ok(admin) =
        Connection::open(&Address::Postgres(server.to_string()), Engine::Postgres).await
    else {
        return false;
    };
    let number = COPIES.fetch_add(1, Ordering::Relaxed);
    let idle = format!("{template}_idle_{}_{number}", std::process::id());
    let rename = format!(
        "COMMENT ON DATABASE {} IS {}; ALTER DATABASE {} RENAME TO {}",
        quoted(name),
        literal(&format!("balise test idle {}", now())),
        quoted(name),
        quoted(&idle)
    );
    // Renamed once its last connection, the one that emptied it, is gone.
    for _ in 0..25 {
        if admin.batch(&rename).await.is_ok() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

/// The sessions of a copy other than the one asking: the test's, still closing.
const OTHER_SESSIONS: &str = "SELECT 1 FROM pg_stat_activity WHERE datname = current_database() \
     AND pid <> pg_backend_pid() AND backend_type = 'client backend'";

/// The schemas the tables of a project are in: all but PostgreSQL's own.
const USER_SCHEMAS: &str = "NOT IN ('pg_catalog', 'information_schema', 'pg_toast')";

/// What the tables of the database are: their relations and columns, hashed.
async fn shape(db: &Connection) -> Option<String> {
    let rows = db
        .rows(&format!(
            "SELECT md5(coalesce(string_agg(concat_ws(':', n.nspname, c.relname, c.relkind, \
             a.attname, a.atttypid, a.atttypmod, a.attnotnull), ',' ORDER BY n.nspname, \
             c.relname, a.attnum), '')) FROM pg_class c JOIN pg_namespace n ON n.oid = \
             c.relnamespace LEFT JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 \
             AND NOT a.attisdropped WHERE n.nspname {USER_SCHEMAS}"
        ))
        .await
        .ok()?;
    rows.into_iter().next()?.into_iter().next()?
}

/// How a copy of the template at `address` is emptied, or `None` when the template holds
/// rows: what a migration inserts. The tables of migrations, which a copy keeps, aside.
async fn reset_of(address: &Address) -> Result<Option<Reset>, Event> {
    let db = Connection::open(address, Engine::Postgres).await?;
    let failed = |cause| failed("the tables of the template", cause);
    let first = |rows: Vec<Vec<Option<String>>>| -> Vec<String> {
        rows.into_iter()
            .filter_map(|row| row.into_iter().next().flatten())
            .collect()
    };
    let tables = first(
        db.rows(&format!(
            "SELECT format('%I.%I', schemaname, tablename) FROM pg_tables WHERE schemaname \
             {USER_SCHEMAS} AND tablename NOT IN ('balise_migrations', 'balise_schema', 'spatial_ref_sys') \
             ORDER BY 1"
        ))
        .await
        .map_err(failed)?,
    );
    let mut sql = String::from("BEGIN; SET LOCAL lock_timeout = '1s';");
    if !tables.is_empty() {
        let any: Vec<String> = tables
            .iter()
            .map(|table| format!("(SELECT 1 FROM {table} LIMIT 1)"))
            .collect();
        let rows = db.rows(&any.join(" UNION ALL ")).await.map_err(failed)?;
        if !rows.is_empty() {
            return Ok(None);
        }
        sql.push_str(&format!(" TRUNCATE {};", tables.join(", ")));
    }
    // A sequence of SQL written by hand goes back to where the template has it.
    let sequences = db
        .rows(&format!(
            "SELECT format('%I.%I', schemaname, sequencename), last_value::text FROM \
             pg_sequences WHERE schemaname {USER_SCHEMAS} ORDER BY 1"
        ))
        .await
        .map_err(failed)?;
    for row in sequences {
        match (
            row.first().cloned().flatten(),
            row.get(1).cloned().flatten(),
        ) {
            (Some(sequence), Some(last)) => {
                sql.push_str(&format!(" SELECT setval({}, {last});", literal(&sequence)))
            }
            (Some(sequence), None) => sql.push_str(&format!(" ALTER SEQUENCE {sequence} RESTART;")),
            _ => {}
        }
    }
    sql.push_str(" COMMIT;");
    let Some(shape) = shape(&db).await else {
        return Err(failed("the shape of its tables".into()));
    };
    Ok(Some(Reset { shape, sql }))
}

impl Copy {
    async fn drop(self) {
        match self {
            Copy::Postgres { server, name, .. } => {
                let Ok(admin) =
                    Connection::open(&Address::Postgres(server), Engine::Postgres).await
                else {
                    return;
                };
                // Its connections close as their tasks end: a few tries before closing them.
                let drop = format!("DROP DATABASE IF EXISTS {}", quoted(&name));
                for _ in 0..25 {
                    if admin.batch(&drop).await.is_ok() {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                let _ = admin.batch(&format!("{drop} WITH (FORCE)")).await;
            }
            Copy::Sqlite { path } => {
                for suffix in ["", "-wal", "-shm"] {
                    let _ = std::fs::remove_file(format!("{path}{suffix}"));
                }
            }
        }
    }
}

/// Runs statements on the database of `config`, outside the app's connections: what a test
/// prepares or reads beside them.
pub async fn batch(config: &Config, sql: &str) -> Result<(), Event> {
    let engine = Engine::of(config)?;
    let db = Connection::open(&Address::of(config, engine)?, engine).await?;
    db.batch(sql)
        .await
        .map_err(|cause| Event::new(Level::Error, "The statements failed").with_cause(cause))
}

/// Runs the draft migration on a database of the frozen ones, without rows, then rolls it
/// back: what its data steps and its SQL written by hand name is checked as the engine reads
/// it. A part that fails is `DB0014`, at its line of `migrations/draft/up.sql`.
pub async fn check_draft(config: &Config, files: &Files) -> Result<(), Event> {
    let engine = Engine::of(config)?;
    let migrations = Migrations::read(files.migrations)?;
    let Some(draft) = &migrations.draft else {
        return Ok(());
    };
    let (address, copy) = scratch(config, engine, "draft").await?;
    let checked = async {
        let db = Connection::open(&address, engine).await?;
        for frozen in &migrations.frozen {
            apply::run(&db, frozen.name, frozen.sql).await?;
        }
        check_parts(&db, draft.sql).await
    }
    .await;
    copy.drop().await;
    checked
}

/// A database of its own for `label`, without tables, dropped by [`Scratch::drop`]: on
/// PostgreSQL, one of the server of `DATABASE_URL`; on SQLite, a file of the temporary folder.
pub(crate) async fn scratch(
    config: &Config,
    engine: Engine,
    label: &str,
) -> Result<(Address, Scratch), Event> {
    let number = COPIES.fetch_add(1, Ordering::Relaxed);
    let name = format!("balise_test_{label}_{}_{number}", std::process::id());
    let (address, copy) = match engine {
        Engine::Postgres => {
            let Some(server) = config.module(URL).map(str::to_string) else {
                return Err(Event::coded(Level::Error, DB0034, &[]));
            };
            let admin = Connection::open(&Address::Postgres(server.clone()), engine).await?;
            admin
                .batch(&format!("CREATE DATABASE {}", quoted(&name)))
                .await
                .map_err(|cause| failed(&format!("the database of the {label}"), cause))?;
            let _ = admin
                .batch(&format!(
                    "COMMENT ON DATABASE {} IS {}",
                    quoted(&name),
                    literal(&format!("balise test copy {}", now()))
                ))
                .await;
            (
                Address::Postgres(with_database(&server, &name)),
                Copy::Postgres {
                    server,
                    name,
                    template: String::new(),
                    reset: None,
                },
            )
        }
        Engine::Sqlite => {
            let folder = std::env::temp_dir().join("balise-test");
            std::fs::create_dir_all(&folder)
                .map_err(|e| failed("the test folder", e.to_string()))?;
            let path = folder.join(format!("{name}.sqlite3")).display().to_string();
            (Address::Sqlite(path.clone()), Copy::Sqlite { path })
        }
    };
    Ok((address, Scratch(copy)))
}

/// A database of [`scratch`].
pub(crate) struct Scratch(Copy);

impl Scratch {
    pub(crate) async fn drop(self) {
        self.0.drop().await;
    }
}

/// `check-draft`, a command of a dev build for `balise check`: [`check_draft`], on a runtime
/// of its own.
pub fn check_draft_command(
    config: &Config,
    files: &Files,
    _: &[String],
) -> Result<balise_core::json::Value, Event> {
    crate::bridge::install();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| Event::new(Level::Error, "The runtime cannot start").with_cause(error))?;
    runtime.block_on(check_draft(config, files))?;
    Ok(balise_core::json::Value::Object(vec![(
        "checked".into(),
        balise_core::json::Value::Bool(true),
    )]))
}

/// Runs each part of the draft in one transaction, rolled back.
async fn check_parts(db: &Connection, sql: &str) -> Result<(), Event> {
    let sqlite = db.engine() == Engine::Sqlite;
    let setup = match sqlite {
        true => "PRAGMA foreign_keys = OFF; BEGIN;",
        false => "BEGIN;",
    };
    db.batch(setup)
        .await
        .map_err(|cause| failed("the transaction of the draft", cause))?;
    let mut result = Ok(());
    for (line, part) in parts(sql) {
        if let Err(cause) = db.batch(&part).await {
            let (cause, line) = located(&cause, &part, line);
            let mut event = Event::coded(
                Level::Error,
                DB0014,
                &[("name", apply::DRAFT), ("cause", &cause)],
            );
            event.location = Some(format!("migrations/{}/up.sql:{line}", apply::DRAFT));
            result = Err(event);
            break;
        }
    }
    let _ = db.batch("ROLLBACK;").await;
    result
}

/// The cause without the SQL SQLite repeats in it, `… in <sql> at offset 44`, and the line
/// that offset is on.
pub(crate) fn located(cause: &str, part: &str, line: usize) -> (String, usize) {
    let Some((message, rest)) = cause.split_once(&format!(" in {part}")) else {
        return (cause.to_string(), line);
    };
    let offset = rest
        .trim()
        .strip_prefix("at offset ")
        .and_then(|offset| offset.parse::<usize>().ok())
        .filter(|offset| *offset <= part.len());
    let below = offset.map_or(0, |offset| part[..offset].matches('\n').count());
    (message.to_string(), line + below)
}

/// The parts of a migration's SQL, each with the line of its header: `-- generated`, a data
/// step, the SQL written by hand. What comes before the first is its header's comments.
pub(crate) fn parts(sql: &str) -> Vec<(usize, String)> {
    let mut parts: Vec<(usize, String)> = Vec::new();
    for (i, line) in sql.lines().enumerate() {
        let header = ["-- generated", "-- data: ", "-- sql: "]
            .iter()
            .any(|start| line.starts_with(start));
        if header {
            parts.push((i + 1, String::new()));
        }
        if let Some((_, part)) = parts.last_mut() {
            part.push_str(line);
            part.push('\n');
        }
    }
    parts
}

/// Builds the template of the project's migrations, unless a run before this one did; drops
/// what stopped runs left.
async fn template(config: &Config, files: &Files, engine: Engine) -> Result<Template, Event> {
    let migrations = Migrations::read(files.migrations)?;
    let models = Snapshot::of(engine, &tables(engine)?);
    apply::check_drift(&migrations, &models)?;
    let scale = scale();
    let name = match scale {
        Some(rows) => format!("balise_test_{}_{rows}", fingerprint(&migrations, engine)),
        None => format!("balise_test_{}", fingerprint(&migrations, engine)),
    };
    match engine {
        Engine::Postgres => {
            let server = match config.module(URL) {
                Some(url) => url.to_string(),
                None => return Err(Event::coded(Level::Error, DB0034, &[])),
            };
            Address::of(config, engine)?;
            let admin = Connection::open(&Address::Postgres(server.clone()), engine).await?;
            // One process builds it; the others wait, then use it.
            admin
                .batch(&format!("SELECT pg_advisory_lock({TEMPLATE_LOCK})"))
                .await
                .map_err(|cause| failed("the lock of the template", cause))?;
            let built = postgres_template(&admin, &server, &name, &migrations, scale).await;
            let _ = admin
                .batch(&format!("SELECT pg_advisory_unlock({TEMPLATE_LOCK})"))
                .await;
            let reset = built?;
            Ok(Template::Postgres {
                server,
                name,
                reset,
            })
        }
        Engine::Sqlite => {
            let folder = std::env::temp_dir().join("balise-test");
            let dir = folder.join(&name);
            std::fs::create_dir_all(&dir).map_err(|e| failed("the test folder", e.to_string()))?;
            clean_folder(&folder, &name);
            let path = dir.join("template.sqlite3").display().to_string();
            if let Some(rows) = scale
                && std::path::Path::new(&path).is_file()
            {
                filled(Address::Sqlite(path.clone()), engine, rows, false).await?;
            }
            if !std::path::Path::new(&path).is_file() {
                // Built aside, then renamed: another run never sees it half done.
                let building = format!("{}/building-{}.sqlite3", dir.display(), std::process::id());
                let address = Address::Sqlite(building.clone());
                let db = Connection::open(&address, engine).await?;
                let result = apply::apply_all(&db, &migrations).await;
                // Closed, so that its journal is written into the file.
                drop(db);
                result?;
                if let Some(rows) = scale {
                    filled(address, engine, rows, true).await?;
                }
                std::fs::rename(&building, &path)
                    .map_err(|e| failed("the template", e.to_string()))?;
                for suffix in ["-wal", "-shm"] {
                    let _ = std::fs::remove_file(format!("{building}{suffix}"));
                }
            }
            Ok(Template::Sqlite { path })
        }
    }
}

/// The rows of each table of the template that declares no size, for `balise audit --scale`.
fn scale() -> Option<u64> {
    std::env::var(balise_core::journal::AUDIT_SCALE)
        .ok()?
        .parse()
        .ok()
}

/// Fills the template at `address` for an audit at scale, or counts what a run before put
/// in it, and records what each table holds.
async fn filled(address: Address, engine: Engine, rows: u64, fill: bool) -> Result<(), Event> {
    let first = Connection::open(&address, engine).await?;
    let db = db::add(crate::connections(address, first, POOL_SIZE, POOL_WAIT));
    let filled = match fill {
        true => crate::fill::fill(db, rows).await,
        false => crate::fill::counted(db, rows).await,
    };
    // Its connections closed, so that the template can be copied.
    drop(db::remove(db));
    for record in filled? {
        #[cfg(feature = "dev")]
        balise_core::journal::record(&record);
        #[cfg(not(feature = "dev"))]
        let _ = record;
    }
    Ok(())
}

/// The key of the lock that one process holds while it builds a template.
const TEMPLATE_LOCK: i64 = 0x6261_6c69_7365_7401;

async fn postgres_template(
    admin: &Connection,
    server: &str,
    name: &str,
    migrations: &Migrations,
    scale: Option<u64>,
) -> Result<Option<Reset>, Event> {
    let rows = admin
        .rows(
            "SELECT datname, shobj_description(oid, 'pg_database') FROM pg_database WHERE datname LIKE 'balise\\_test\\_%'",
        )
        .await
        .map_err(|cause| failed("the test databases", cause))?;
    let mut ready = false;
    for row in rows {
        let (Some(Some(database)), comment) = (row.first().cloned(), row.get(1).cloned().flatten())
        else {
            continue;
        };
        let comment = comment.unwrap_or_default();
        let age = |kind: &str| {
            comment
                .strip_prefix(&format!("balise test {kind} "))
                .and_then(|time| time.parse::<u64>().ok())
                .map(|time| Duration::from_secs(now().saturating_sub(time)))
        };
        if database == name {
            // A template another run did not finish is built again.
            ready = age("template").is_some();
            if !ready {
                let _ = admin
                    .batch(&format!("DROP DATABASE IF EXISTS {}", quoted(name)))
                    .await;
            }
            continue;
        }
        // The emptied copies of this template wait for the next tests.
        let left = match (age("copy"), age("idle")) {
            (Some(age), _) => age > LEFT_COPY,
            (None, Some(age)) => !database.starts_with(&format!("{name}_idle_")) && age > LEFT_COPY,
            (None, None) => age("template").is_some_and(|age| age > LEFT_TEMPLATE),
        };
        if left {
            let _ = admin
                .batch(&format!("DROP DATABASE IF EXISTS {}", quoted(&database)))
                .await;
        }
    }
    let address = Address::Postgres(with_database(server, name));
    if ready {
        return match scale {
            Some(rows) => filled(address, Engine::Postgres, rows, false)
                .await
                .map(|()| None),
            None => reset_of(&address).await,
        };
    }
    admin
        .batch(&format!("CREATE DATABASE {}", quoted(name)))
        .await
        .map_err(|cause| failed("the template", cause))?;
    let migrated = async {
        let db = Connection::open(&address, Engine::Postgres).await?;
        apply::apply_all(&db, migrations).await?;
        drop(db);
        match scale {
            Some(rows) => filled(address.clone(), Engine::Postgres, rows, true)
                .await
                .map(|()| None),
            None => reset_of(&address).await,
        }
    }
    .await;
    let reset = match migrated {
        Ok(reset) => reset,
        Err(event) => {
            let _ = admin
                .batch(&format!(
                    "DROP DATABASE IF EXISTS {} WITH (FORCE)",
                    quoted(name)
                ))
                .await;
            return Err(event);
        }
    };
    // Its connection is gone once no session uses it: then it can be copied.
    admin
        .batch(&format!(
            "COMMENT ON DATABASE {} IS {}",
            quoted(name),
            literal(&format!("balise test template {}", now()))
        ))
        .await
        .map_err(|cause| failed("the template", cause))?;
    Ok(reset)
}

/// Drops the copies of stopped runs, and the templates of other migrations, from the folder
/// of SQLite's test databases.
fn clean_folder(folder: &std::path::Path, current: &str) {
    let old = |path: &std::path::Path, after: Duration| {
        std::fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > after)
    };
    let Ok(templates) = std::fs::read_dir(folder) else {
        return;
    };
    for template in templates.filter_map(Result::ok) {
        let path = template.path();
        if template.file_name() != current {
            if old(&path, LEFT_TEMPLATE) {
                let _ = std::fs::remove_dir_all(&path);
            }
            continue;
        }
        let Ok(files) = std::fs::read_dir(&path) else {
            continue;
        };
        for file in files.filter_map(Result::ok) {
            if file.file_name() != "template.sqlite3" && old(&file.path(), LEFT_COPY) {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }
}

/// What the template depends on: the engine and the migrations, in 12 hexadecimal digits.
fn fingerprint(migrations: &Migrations, engine: Engine) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let parts = migrations
        .frozen
        .iter()
        .chain(migrations.draft.as_ref())
        .flat_map(|m| [m.name, m.checksum.as_str()]);
    for part in std::iter::once(engine.name()).chain(parts) {
        for byte in part.bytes().chain([0]) {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{:012x}", hash >> 16)
}

/// `url` with another database: `postgres://u:p@db:5432/app?x=1` to `…/name?x=1`.
fn with_database(url: &str, name: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("postgres", url));
    let (rest, query) = match rest.split_once('?') {
        Some((rest, query)) => (rest, Some(query)),
        None => (rest, None),
    };
    let host = rest.split_once('/').map_or(rest, |(host, _)| host);
    match query {
        Some(query) => format!("{scheme}://{host}/{name}?{query}"),
        None => format!("{scheme}://{host}/{name}"),
    }
}

fn parent(path: &str) -> String {
    std::path::Path::new(path)
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_default()
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

fn failed(what: &str, cause: String) -> Event {
    Event::new(
        Level::Error,
        format!("The test database could not be prepared: {what}"),
    )
    .with_cause(cause)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_migration_is_read_by_its_parts() {
        let sql = "-- Draft migration.\n\n-- generated\nALTER TABLE a ADD b text;\n\n-- data: fill `a.b`\nUPDATE a SET b = 'x';\n";
        assert_eq!(
            parts(sql),
            [
                (3, "-- generated\nALTER TABLE a ADD b text;\n\n".to_string()),
                (
                    6,
                    "-- data: fill `a.b`\nUPDATE a SET b = 'x';\n".to_string()
                )
            ]
        );
    }

    #[test]
    fn a_cause_of_sqlite_says_its_line() {
        let part = "-- data: a.b\nUPDATE a SET b = c;\n\n";
        let cause = format!("no such column: c in {part} at offset 30");
        assert_eq!(
            located(&cause, part, 7),
            ("no such column: c".to_string(), 8)
        );
        assert_eq!(
            located("syntax error", part, 7),
            ("syntax error".to_string(), 7)
        );
    }

    #[test]
    fn a_copy_is_on_the_server_of_the_url() {
        assert_eq!(
            with_database("postgres://u:p@db:5432/app?sslmode=disable", "copy"),
            "postgres://u:p@db:5432/copy?sslmode=disable"
        );
        assert_eq!(
            with_database("postgresql://db", "copy"),
            "postgresql://db/copy"
        );
    }
}
