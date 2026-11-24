//! What the ORM adds to production findings and to `./app report`: the table where every
//! instance adds the findings it counted, `balise_findings`, and what the report says of the
//! database: its tables' real sizes beside those declared, its indexes, and its most
//! expensive queries when PostgreSQL keeps them.

// Once a minute, and once per report: the size of an `Event` costs nothing there.
#![allow(clippy::result_large_err)]

use std::future::Future;
use std::pin::Pin;

use balise_core::config::{Config, Files};
use balise_core::event::{Event, Level};
use balise_core::findings::{Finding, MAX};
use balise_core::json::{Number, Value};
use balise_core::registry::ReportParts;

use crate::apply::literal;
use crate::database::{Address, Connection};
use crate::model::{LARGE_TABLE, models};
use crate::schema::Engine;
use crate::sql::ident;

const CREATE: &str = "CREATE TABLE IF NOT EXISTS balise_findings (code text NOT NULL, place text NOT NULL, query text NOT NULL, count bigint NOT NULL, first_ms bigint NOT NULL, last_ms bigint NOT NULL, example text NOT NULL, PRIMARY KEY (code, place, query));\n";

/// The store of findings: what an instance counted, added to what the table holds, in
/// [`MAX`] fingerprints. The table is created by the first write: the app's own, apart from
/// the migrations.
pub(crate) fn store(
    findings: Vec<Finding>,
) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send>> {
    Box::pin(async move { crate::db::write_batch(|engine| added(&findings, engine)).await })
}

/// The SQL that adds `findings` to the table.
fn added(findings: &[Finding], engine: Engine) -> String {
    let (least, greatest) = match engine {
        Engine::Postgres => ("LEAST", "GREATEST"),
        Engine::Sqlite => ("min", "max"),
    };
    let mut sql = CREATE.to_string();
    for f in findings {
        sql.push_str(&format!(
            "INSERT INTO balise_findings (code, place, query, count, first_ms, last_ms, example) \
             VALUES ({}, {}, {}, {}, {}, {}, {}) ON CONFLICT (code, place, query) DO UPDATE SET \
             count = balise_findings.count + excluded.count, \
             first_ms = {least}(balise_findings.first_ms, excluded.first_ms), \
             last_ms = {greatest}(balise_findings.last_ms, excluded.last_ms), \
             example = CASE WHEN excluded.last_ms >= balise_findings.last_ms \
             THEN excluded.example ELSE balise_findings.example END;\n",
            literal(&f.code),
            literal(&f.place),
            literal(&f.query),
            f.count,
            f.first_ms,
            f.last_ms,
            literal(&f.example),
        ));
    }
    sql.push_str(&format!(
        "DELETE FROM balise_findings WHERE (code, place, query) NOT IN \
         (SELECT code, place, query FROM balise_findings ORDER BY count DESC, last_ms DESC LIMIT {MAX});\n"
    ));
    sql
}

/// The parts of the report: `findings`, those of every instance, and `database`.
pub(crate) fn section<'a>(config: &'a Config, _: &'a Files) -> ReportParts<'a> {
    Box::pin(async move {
        let engine = Engine::of(config)?;
        let address = Address::of(config, engine)?;
        let db = Connection::open(&address, engine).await?;
        Ok(vec![
            ("findings".to_string(), findings(&db).await?),
            ("database".to_string(), database(&db, engine).await),
        ])
    })
}

/// The findings the table holds, the most frequent first; none before the first write.
async fn findings(db: &Connection) -> Result<Value, Event> {
    let failed =
        |cause: String| Event::new(Level::Error, "The findings cannot be read").with_cause(cause);
    if !exists(db, "balise_findings").await.map_err(failed)? {
        return Ok(Value::Array(Vec::new()));
    }
    let rows = db
        .rows(
            "SELECT code, place, query, count, first_ms, last_ms, example FROM balise_findings \
             ORDER BY count DESC, last_ms DESC",
        )
        .await
        .map_err(failed)?;
    let text = |row: &[Option<String>], i: usize| row[i].clone().unwrap_or_default();
    let number = |row: &[Option<String>], i: usize| text(row, i).parse().unwrap_or(0);
    Ok(Value::Array(
        rows.iter()
            .map(|row| {
                Finding {
                    code: text(row, 0),
                    place: text(row, 1),
                    query: text(row, 2),
                    count: number(row, 3),
                    first_ms: number(row, 4),
                    last_ms: number(row, 5),
                    example: text(row, 6),
                }
                .to_value()
            })
            .collect(),
    ))
}

async fn exists(db: &Connection, table: &str) -> Result<bool, String> {
    let sql = match db.engine() {
        Engine::Postgres => format!("SELECT 1 WHERE to_regclass({}) IS NOT NULL", literal(table)),
        Engine::Sqlite => format!(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = {}",
            literal(table)
        ),
    };
    Ok(!db.rows(&sql).await?.is_empty())
}

fn text(text: &str) -> Value {
    Value::String(text.to_string())
}

fn number(n: u64) -> Value {
    Value::Number(Number::Unsigned(n))
}

/// A part the database refused to give, permissions for instance: said, the others kept.
fn refused(cause: String) -> Value {
    Value::Object(vec![("error".to_string(), text(&cause))])
}

/// The engine, its version, and what it knows of its tables, indexes and queries.
async fn database(db: &Connection, engine: Engine) -> Value {
    let version = match engine {
        Engine::Postgres => "SHOW server_version",
        Engine::Sqlite => "SELECT sqlite_version()",
    };
    let version = db
        .rows(version)
        .await
        .ok()
        .and_then(|rows| rows.first()?.first().cloned().flatten())
        .unwrap_or_default();
    let mut fields = vec![
        ("engine".to_string(), text(engine.name())),
        ("version".to_string(), text(&version)),
    ];
    match engine {
        Engine::Postgres => fields.extend(postgres(db).await),
        Engine::Sqlite => fields.extend(sqlite(db).await),
    }
    Value::Object(fields)
}

/// A table of the models, with the rows it was declared to hold.
fn table(name: &str, rows: u64, extra: Vec<(String, Value)>) -> Value {
    let declared = models()
        .iter()
        .find(|model| model.table == name)
        .and_then(|model| model.expected_rows);
    let mut fields = vec![
        ("name".to_string(), text(name)),
        ("rows".to_string(), number(rows)),
        (
            "expected_rows".to_string(),
            declared.map_or(Value::Null, number),
        ),
    ];
    fields.extend(extra);
    Value::Object(fields)
}

fn is_model(table: &str) -> bool {
    models().iter().any(|model| model.table == table)
}

async fn sqlite(db: &Connection) -> Vec<(String, Value)> {
    let mut tables = Vec::new();
    for model in models() {
        let count = db
            .rows(&format!("SELECT count(*) FROM {}", ident(model.table)))
            .await;
        tables.push(match count {
            Ok(rows) => {
                let rows = rows[0][0].as_deref().unwrap_or("0").parse().unwrap_or(0);
                table(model.table, rows, Vec::new())
            }
            Err(cause) => refused(cause),
        });
    }
    let size = db
        .rows("SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()")
        .await
        .ok()
        .and_then(|rows| rows.first()?.first().cloned().flatten()?.parse().ok());
    let none = "SQLite keeps no statistics of index use or of queries";
    vec![
        ("size_bytes".to_string(), size.map_or(Value::Null, number)),
        ("tables".to_string(), Value::Array(tables)),
        (
            "indexes".to_string(),
            Value::Object(vec![("note".to_string(), text(none))]),
        ),
        (
            "queries".to_string(),
            Value::Object(vec![("note".to_string(), text(none))]),
        ),
    ]
}

async fn postgres(db: &Connection) -> Vec<(String, Value)> {
    let cell = |row: &[Option<String>], i: usize| row[i].clone().unwrap_or_default();
    let count = |row: &[Option<String>], i: usize| cell(row, i).parse::<u64>().unwrap_or(0);
    let tables = db
        .rows(
            "SELECT relname, n_live_tup, seq_scan, coalesce(idx_scan, 0), seq_tup_read, \
             pg_total_relation_size(relid) FROM pg_stat_user_tables ORDER BY relname",
        )
        .await;
    let mut missing = Vec::new();
    let tables = match tables {
        Ok(rows) => Value::Array(
            rows.iter()
                .filter(|row| is_model(&cell(row, 0)))
                .map(|row| {
                    let (rows, seq, idx) = (count(row, 1), count(row, 2), count(row, 3));
                    // Read mostly by scanning the whole of a large table.
                    if rows >= LARGE_TABLE && seq > idx {
                        missing.push(Value::Object(vec![
                            ("table".to_string(), text(&cell(row, 0))),
                            ("rows".to_string(), number(rows)),
                            ("full_scans".to_string(), number(seq)),
                            ("index_scans".to_string(), number(idx)),
                            ("rows_read_by_scans".to_string(), number(count(row, 4))),
                        ]));
                    }
                    table(
                        &cell(row, 0),
                        rows,
                        vec![
                            ("size_bytes".to_string(), number(count(row, 5))),
                            ("full_scans".to_string(), number(seq)),
                            ("index_scans".to_string(), number(idx)),
                        ],
                    )
                })
                .collect(),
        ),
        Err(cause) => refused(cause),
    };
    let since = db
        .rows(
            "SELECT coalesce(stats_reset, pg_postmaster_start_time())::text FROM pg_stat_database \
             WHERE datname = current_database()",
        )
        .await
        .ok()
        .and_then(|rows| rows.first()?.first().cloned().flatten())
        .unwrap_or_default();
    let unused = db
        .rows(
            "SELECT s.relname, s.indexrelname, pg_relation_size(s.indexrelid) \
             FROM pg_stat_user_indexes s JOIN pg_index i ON i.indexrelid = s.indexrelid \
             WHERE s.idx_scan = 0 AND NOT i.indisunique AND NOT i.indisprimary \
             ORDER BY s.relname, s.indexrelname",
        )
        .await;
    let unused = match unused {
        Ok(rows) => Value::Array(
            rows.iter()
                .filter(|row| is_model(&cell(row, 0)))
                .map(|row| {
                    Value::Object(vec![
                        ("table".to_string(), text(&cell(row, 0))),
                        ("index".to_string(), text(&cell(row, 1))),
                        ("size_bytes".to_string(), number(count(row, 2))),
                    ])
                })
                .collect(),
        ),
        Err(cause) => refused(cause),
    };
    vec![
        ("tables".to_string(), tables),
        (
            "indexes".to_string(),
            Value::Object(vec![
                ("statistics_since".to_string(), text(&since)),
                ("unused".to_string(), unused),
                ("likely_missing".to_string(), Value::Array(missing)),
            ]),
        ),
        ("queries".to_string(), statements(db).await),
    ]
}

/// The most expensive queries, by their total time, when `pg_stat_statements` keeps them:
/// their text as it keeps it, values replaced by `$1`.
async fn statements(db: &Connection) -> Value {
    let enabled = db
        .rows("SELECT 1 FROM pg_extension WHERE extname = 'pg_stat_statements'")
        .await
        .is_ok_and(|rows| !rows.is_empty());
    if !enabled {
        return Value::Object(vec![(
            "note".to_string(),
            text(
                "`pg_stat_statements` is not enabled: add it to `shared_preload_libraries` in postgresql.conf, restart, then run `CREATE EXTENSION pg_stat_statements` to see the most expensive queries",
            ),
        )]);
    }
    let rows = db
        .rows(
            "SELECT calls, round(total_exec_time::numeric, 1)::text, \
             round(mean_exec_time::numeric, 2)::text, rows, query FROM pg_stat_statements \
             WHERE dbid = (SELECT oid FROM pg_database WHERE datname = current_database()) \
             ORDER BY total_exec_time DESC LIMIT 10",
        )
        .await;
    match rows {
        Ok(rows) => Value::Object(vec![(
            "most_expensive".to_string(),
            Value::Array(
                rows.iter()
                    .map(|row| {
                        let cell = |i: usize| row[i].clone().unwrap_or_default();
                        let ms = |i: usize| match cell(i).parse::<f64>() {
                            Ok(ms) => Value::Number(Number::Float(ms)),
                            Err(_) => Value::Null,
                        };
                        Value::Object(vec![
                            ("calls".to_string(), number(cell(0).parse().unwrap_or(0))),
                            ("total_ms".to_string(), ms(1)),
                            ("mean_ms".to_string(), ms(2)),
                            ("rows".to_string(), number(cell(3).parse().unwrap_or(0))),
                            ("query".to_string(), text(&cell(4))),
                        ])
                    })
                    .collect(),
            ),
        )]),
        Err(cause) => refused(cause),
    }
}
