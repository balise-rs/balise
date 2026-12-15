//! The rehearsal of the draft migration, before `balise migrate freeze`: a database of its
//! own at the last frozen migration, filled with rows made from its `schema.json`, then the
//! draft applied in a transaction, rolled back. A database that keeps rows refuses what an
//! empty one lets through: a data step that leaves a row out of a `SET NOT NULL`, a unique
//! key on values that repeat. A constraint that fails is `DB0047`; anything else that fails on
//! rows made up from the types is said, and does not stop the freeze.
//!
//! Each table gets two rows: the first with `NULL` in every column that allows it, the case a
//! data step forgets; the second filled. Their values differ from one row to the other, and
//! hold the `CHECK`s Balise writes: a list of values, a minimum and a maximum, a length. A
//! reference points to a row of its table, filled first; a `CHECK` written by hand that the
//! made-up values break leaves its table with fewer rows, as the answer says.

// Once per freeze: the size of an `Event` costs nothing there.
#![allow(clippy::result_large_err)]

use balise_core::config::Config;
use balise_core::config::load::Files;
use balise_core::error_codes::DB0047;
use balise_core::event::{Event, Level};
use balise_core::json::{Number, Value};

use crate::apply::{self, Migrations};
use crate::database::Connection;
use crate::schema::Engine;
use crate::snapshot::{Snapshot, SnapshotColumn, SnapshotTable};
use crate::sql::ident;
use crate::testing::{located, parts, scratch};

/// The rows of each table.
const ROWS: usize = 2;

/// What the rehearsal saw, when no constraint failed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Rehearsal {
    /// Whether it ran: there is a draft, and a frozen migration whose database keeps rows.
    pub ran: bool,
    /// The rows written, every table together.
    pub rows: usize,
    /// The tables that hold fewer rows than the others, with why: `products`, a `CHECK`.
    pub fewer: Vec<(String, String)>,
    /// What stopped the draft on the made-up rows, at its line of `up.sql`, other than a
    /// constraint: a cast of a value.
    pub stopped: Option<(usize, String)>,
}

impl Rehearsal {
    fn to_value(&self) -> Value {
        let mut fields = vec![
            ("rehearsed".into(), Value::Bool(self.ran)),
            (
                "rows".into(),
                Value::Number(Number::Unsigned(self.rows as u64)),
            ),
            (
                "fewer".into(),
                Value::Array(
                    self.fewer
                        .iter()
                        .map(|(table, cause)| {
                            Value::Object(vec![
                                ("table".into(), Value::String(table.clone())),
                                ("cause".into(), Value::String(cause.clone())),
                            ])
                        })
                        .collect(),
                ),
            ),
        ];
        if let Some((line, cause)) = &self.stopped {
            fields.push((
                "stopped".into(),
                Value::Object(vec![
                    ("line".into(), Value::Number(Number::Unsigned(*line as u64))),
                    ("cause".into(), Value::String(cause.clone())),
                ]),
            ));
        }
        Value::Object(fields)
    }
}

/// Rehearses the draft of the project's migrations on rows: `DB0047` when a constraint
/// fails.
pub async fn rehearse(config: &Config, files: &Files) -> Result<Rehearsal, Event> {
    let engine = Engine::of(config)?;
    let migrations = Migrations::read(files.migrations)?;
    let (Some(draft), Some(last)) = (&migrations.draft, migrations.frozen.last()) else {
        return Ok(Rehearsal::default());
    };
    let (address, copy) = scratch(config, engine, "rehearsal").await?;
    let rehearsed = async {
        let db = Connection::open(&address, engine).await?;
        for frozen in &migrations.frozen {
            apply::run(&db, frozen.name, frozen.sql).await?;
        }
        let mut rehearsal = fill(&db, &last.schema).await;
        rehearsal.ran = true;
        rehearsal.stopped = run_draft(&db, draft.sql).await?;
        Ok(rehearsal)
    }
    .await;
    copy.drop().await;
    rehearsed
}

/// `rehearse-draft`, a command of a dev build for `balise migrate freeze`: [`rehearse`], on a
/// runtime of its own.
pub fn command(config: &Config, files: &Files, _: &[String]) -> Result<Value, Event> {
    crate::bridge::install();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| Event::new(Level::Error, "The runtime cannot start").with_cause(error))?;
    Ok(runtime.block_on(rehearse(config, files))?.to_value())
}

/// Writes the rows of every table of `schema`, its parents first: what was written.
async fn fill(db: &Connection, schema: &Snapshot) -> Rehearsal {
    let engine = schema.engine;
    let mut rehearsal = Rehearsal::default();
    // The ids of the rows written, by table.
    let mut written: Vec<(String, Vec<usize>)> = Vec::new();
    for table in parents_first(&schema.tables) {
        let mut rows = Vec::new();
        let mut why = None;
        for row in 0..ROWS {
            let sql = insert(table, row, engine, &written);
            match sql {
                Ok(sql) => match db.batch(&sql).await {
                    Ok(()) => rows.push(row),
                    Err(cause) => why = Some(cause),
                },
                Err(cause) => why = Some(cause),
            }
        }
        if let Some(why) = why {
            rehearsal.fewer.push((table.name.clone(), why));
        }
        rehearsal.rows += rows.len();
        written.push((table.name.clone(), rows));
    }
    rehearsal
}

/// The tables, each after those its required references point to; a cycle, in their order.
fn parents_first(tables: &[SnapshotTable]) -> Vec<&SnapshotTable> {
    let mut ordered: Vec<&SnapshotTable> = Vec::new();
    let mut left: Vec<&SnapshotTable> = tables.iter().collect();
    while !left.is_empty() {
        let ready = left.iter().position(|table| {
            table.columns.iter().all(|column| match &column.references {
                Some(parent) if !column.nullable && *parent != table.name => {
                    ordered.iter().any(|done| done.name == *parent)
                        || !left.iter().any(|other| other.name == *parent)
                }
                _ => true,
            })
        });
        ordered.push(left.remove(ready.unwrap_or(0)));
    }
    ordered
}

/// The `INSERT` of row `row` of `table`, or why it cannot be written.
fn insert(
    table: &SnapshotTable,
    row: usize,
    engine: Engine,
    written: &[(String, Vec<usize>)],
) -> Result<String, String> {
    let mut names = Vec::new();
    let mut values = Vec::new();
    for (i, column) in table.columns.iter().enumerate() {
        let value = match &column.references {
            _ if i == 0 => id(&table.name, row, engine),
            _ if column.nullable && row == 0 => "NULL".to_string(),
            Some(parent) if *parent == table.name => id(parent, row, engine),
            Some(parent) => {
                let rows = written
                    .iter()
                    .find(|(name, _)| name == parent)
                    .map(|(_, rows)| rows.as_slice())
                    .unwrap_or_default();
                match rows {
                    [] if column.nullable => "NULL".to_string(),
                    [] => {
                        return Err(format!(
                            "`{parent}`, which `{}` refers to, holds no row",
                            column.name
                        ));
                    }
                    rows => id(parent, rows[row % rows.len()], engine),
                }
            }
            None => value(column, row, engine),
        };
        names.push(ident(&column.name));
        values.push(value);
    }
    Ok(format!(
        "INSERT INTO {} ({}) VALUES ({});",
        ident(&table.name),
        names.join(", "),
        values.join(", ")
    ))
}

/// The id of row `row` of `table`, the same wherever it is referred to.
fn id(table: &str, row: usize, engine: Engine) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in table.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    let hex = format!("{:016x}{:012x}{:04x}", hash, 0x4000_8000_0000u64, row);
    match engine {
        Engine::Postgres => format!(
            "'{}-{}-{}-{}-{}'",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..32]
        ),
        Engine::Sqlite => format!("X'{hex}'"),
    }
}

/// A value of `column` for row `row`, which holds the checks Balise writes.
fn value(column: &SnapshotColumn, row: usize, engine: Engine) -> String {
    let rules = Rules::of(column);
    let sql = column.sql.to_ascii_lowercase();
    if let Some(listed) = rules.listed.first().map(|_| &rules.listed) {
        return quote(&listed[row % listed.len()]);
    }
    if sql.ends_with("[]") {
        return "'{}'".to_string();
    }
    let number = |rules: &Rules| {
        let low = rules.min.unwrap_or(0.0);
        let value = low + row as f64;
        match rules.max {
            Some(max) if value > max => max,
            _ => value,
        }
    };
    match sql.as_str() {
        "boolean" => match row {
            0 => "FALSE".to_string(),
            _ => "TRUE".to_string(),
        },
        // SQLite's `INTEGER` holds integers and booleans: 0 and 1 are both.
        "smallint" | "integer" | "bigint" => format!("{}", number(&rules).ceil() as i64),
        "double precision" | "real" => format!("{:?}", number(&rules)),
        "timestamptz" => quote(&format!("2026-01-0{}T10:00:00Z", row + 1)),
        "date" => quote(&format!("2026-01-0{}", row + 1)),
        "time" => quote(&format!("10:00:0{row}")),
        "jsonb" => quote(&format!("{{\"row\": {row}}}")),
        "bytea" => format!("'\\x0{row}'"),
        "uuid" => id(&column.name, row, engine),
        "blob" => format!("X'0{row}'"),
        _ if rules.json => quote(&format!("{{\"row\": {row}}}")),
        _ => quote(&text(row, &rules, &sql)),
    }
}

/// A text of row `row`: a date and a time, which SQLite's dates are, within the lengths.
fn text(row: usize, rules: &Rules, sql: &str) -> String {
    let max = sql
        .strip_prefix("varchar(")
        .and_then(|rest| rest.strip_suffix(')'))
        .and_then(|n| n.parse::<usize>().ok())
        .into_iter()
        .chain(rules.max_length)
        .min();
    let mut text = format!("2026-01-0{}T10:00:00Z", row + 1);
    if let Some(max) = max.filter(|max| *max < text.len()) {
        text = format!("r{row}");
        text.truncate(max.max(1));
    }
    while text.len() < rules.min_length.unwrap_or(0) {
        text.push('x');
    }
    text
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// What the `CHECK`s Balise writes say of a column's values.
#[derive(Debug, Default)]
struct Rules {
    listed: Vec<String>,
    min: Option<f64>,
    max: Option<f64>,
    min_length: Option<usize>,
    max_length: Option<usize>,
    json: bool,
}

impl Rules {
    fn of(column: &SnapshotColumn) -> Rules {
        let mut rules = Rules::default();
        let Some(check) = &column.check else {
            return rules;
        };
        let name = ident(&column.name);
        for part in check.split(" AND ") {
            let part = part.trim();
            if let Some(list) = part
                .strip_prefix(&format!("{name} IN ("))
                .and_then(|rest| rest.strip_suffix(')'))
            {
                rules.listed = list
                    .split(", ")
                    .map(|value| value.trim_matches('\'').replace("''", "'"))
                    .collect();
            } else if let Some(n) = number(part, &format!("{name} >= ")) {
                rules.min = Some(rules.min.map_or(n, |min| min.max(n)));
            } else if let Some(n) = number(part, &format!("{name} <= ")) {
                rules.max = Some(rules.max.map_or(n, |max| max.min(n)));
            } else if let Some(n) = number(part, &format!("length({name}) >= ")) {
                rules.min_length = Some(n as usize);
            } else if let Some(n) = number(part, &format!("length({name}) <= ")) {
                rules.max_length = Some(n as usize);
            } else if part == format!("json_valid({name})") {
                rules.json = true;
            }
        }
        rules
    }
}

fn number(part: &str, prefix: &str) -> Option<f64> {
    part.strip_prefix(prefix)?.trim().parse().ok()
}

/// Runs each part of the draft in one transaction, rolled back: `DB0047` when a constraint
/// fails; anything else that fails, with its line.
async fn run_draft(db: &Connection, sql: &str) -> Result<Option<(usize, String)>, Event> {
    let sqlite = db.engine() == Engine::Sqlite;
    let setup = match sqlite {
        true => "PRAGMA foreign_keys = OFF; BEGIN;",
        false => "BEGIN;",
    };
    db.batch(setup).await.map_err(|cause| {
        Event::new(Level::Error, "The rehearsal cannot start").with_cause(cause)
    })?;
    let mut result = Ok(None);
    for (line, part) in parts(sql) {
        if let Err(cause) = db.batch(&part).await {
            let (cause, line) = located(&cause, &part, line);
            result = match constraint(&cause) {
                Some(kind) => Err(refused(kind, &cause, line)),
                None => Ok(Some((line, cause))),
            };
            break;
        }
    }
    // SQLite checks the references once the tables are rebuilt.
    if sqlite && matches!(result, Ok(None)) {
        let lines = sql.lines().count();
        match db.rows("PRAGMA foreign_key_check;").await {
            Ok(broken) => {
                if let Some(row) = broken.first() {
                    let table = row.first().cloned().flatten().unwrap_or_default();
                    let cause = format!("rows of `{table}` refer to rows that no longer exist");
                    result = Err(refused("foreign key", &cause, lines));
                }
            }
            Err(cause) => result = Ok(Some((lines, cause))),
        }
    }
    let _ = db.batch("ROLLBACK;").await;
    if sqlite {
        let _ = db.batch("PRAGMA foreign_keys = ON;").await;
    }
    result
}

/// The constraint a failure broke: `not null`, `unique`, `foreign key`, `check`.
fn constraint(cause: &str) -> Option<&'static str> {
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

/// `DB0047`: the constraint `kind` refused the rows, at `line` of the draft.
fn refused(kind: &str, cause: &str, line: usize) -> Event {
    let fix = match kind {
        "not null" => {
            "A row is left with `NULL` in a column that becomes required: the data step of that column fills every row, `UPDATE … SET … WHERE … IS NULL` last for what the others leave."
        }
        "unique" => {
            "Rows hold the same value where a unique key now needs one each: the data step makes them distinct before the key, or the key goes."
        }
        "foreign key" => {
            "A row refers to a row that does not exist: the data step points it to one that does, or sets it to `NULL` where the column allows it."
        }
        _ => {
            "A row breaks a rule of its column: the data step brings every row within it before the rule applies."
        }
    };
    let location = format!("migrations/{}/up.sql:{line}", apply::DRAFT);
    // SQLite names the table it rebuilds, not the model's.
    let cause = cause.replace(crate::sql::REBUILT, "");
    let mut event = Event::coded(
        Level::Error,
        DB0047,
        &[
            ("location", &location),
            ("constraint", kind),
            ("cause", &cause),
            ("fix", fix),
        ],
    );
    event.location = Some(location);
    event
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, sql: &str, nullable: bool, check: Option<&str>) -> SnapshotColumn {
        SnapshotColumn {
            name: name.into(),
            sql: sql.into(),
            nullable,
            check: check.map(str::to_string),
            constraint: None,
            default: None,
            references: None,
            on_delete: None,
        }
    }

    #[test]
    fn the_values_hold_the_checks_balise_writes() {
        let status = column("status", "text", false, Some("status IN ('paid', 'sent')"));
        assert_eq!(value(&status, 1, Engine::Postgres), "'sent'");
        let quantity = column(
            "quantity",
            "integer",
            false,
            Some("quantity >= 1 AND quantity <= 1"),
        );
        assert_eq!(value(&quantity, 0, Engine::Postgres), "1");
        assert_eq!(value(&quantity, 1, Engine::Postgres), "1");
        let code = column("code", "varchar(3)", false, None);
        assert_eq!(value(&code, 1, Engine::Postgres), "'r1'");
        let name = column("name", "TEXT", false, Some("length(name) >= 30"));
        let named = value(&name, 0, Engine::Sqlite);
        assert_eq!(named.len(), 32, "{named}");
        let data = column("data", "TEXT", false, Some("json_valid(data)"));
        assert_eq!(value(&data, 1, Engine::Sqlite), "'{\"row\": 1}'");
    }

    #[test]
    fn a_constraint_is_told_from_its_cause() {
        assert_eq!(
            constraint("column \"note\" of relation \"orders\" contains null values (23502)"),
            Some("not null")
        );
        assert_eq!(
            constraint("NOT NULL constraint failed: orders.note"),
            Some("not null")
        );
        assert_eq!(
            constraint("UNIQUE constraint failed: users.email"),
            Some("unique")
        );
        assert_eq!(
            constraint("invalid input syntax for type integer: \"r1\" (22P02)"),
            None
        );
    }

    #[test]
    fn parents_are_filled_first() {
        let mut order = SnapshotTable {
            name: "orders".into(),
            columns: vec![
                column("id", "uuid", false, None),
                column("shop_id", "uuid", false, None),
            ],
            indexes: Vec::new(),
        };
        order.columns[1].references = Some("shops".into());
        let shop = SnapshotTable {
            name: "shops".into(),
            columns: vec![column("id", "uuid", false, None)],
            indexes: Vec::new(),
        };
        let tables = [order, shop];
        let names: Vec<&str> = parents_first(&tables)
            .iter()
            .map(|table| table.name.as_str())
            .collect();
        assert_eq!(names, ["shops", "orders"]);
    }
}
