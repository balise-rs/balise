//! The template of `balise audit --scale`: each table filled, through its model's factory,
//! to the rows the model declares (`expected_rows`), or to the number the audit gives. Each
//! row refers to rows of its parent tables drawn unevenly, as real data is: a few shops
//! hold most of the orders, many hold a few. Rows go in by statements of many rows, then
//! the database reads its statistics again, so that its plans are those of the volume.

// Once per run of the tests: the size of an `Event` costs nothing there.
#![allow(clippy::result_large_err)]

use std::future::Future;
use std::panic::Location;
use std::pin::Pin;

use balise_core::error::Error;
use balise_core::event::Event;
use balise_core::fake;
use balise_core::json::{Number, Value};
use balise_core::shape::Stored;

use crate::db::{Access, Db};
use crate::factory::FakeModel;
use crate::schema::{Table, tables};
use crate::sql::ident;
use crate::write::{VALUES_PER_STATEMENT, insert_sql};

/// A table's rows past this are not written: copying the template for each test would take
/// longer than the audit is worth.
pub const MAX_ROWS: u64 = 1_000_000;

/// Writes `count` rows of a model: the ids written.
pub type Rows = for<'a> fn(
    Db,
    &'a Table,
    usize,
    &'a Picker,
)
    -> Pin<Box<dyn Future<Output = Result<Vec<Stored>, Error>> + Send + 'a>>;

/// The factory of a model, for the template of an audit at scale.
pub struct Filler {
    pub table: &'static str,
    pub rows: Rows,
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static FILLERS: [Filler];

/// The ids of the tables filled so far, which the rows of the next ones refer to.
#[derive(Default)]
pub struct Picker {
    ids: Vec<(&'static str, Vec<Stored>)>,
}

impl Picker {
    /// An id of `table`, drawn unevenly: half of the draws fall in its first eighth.
    fn pick(&self, table: &str) -> Option<Stored> {
        let (_, ids) = self.ids.iter().find(|(name, _)| *name == table)?;
        if ids.is_empty() {
            return None;
        }
        let draw = fake::with(|faker| faker.draw()) as f64 / u64::MAX as f64;
        let index = (ids.len() as f64 * draw.powi(3)) as usize;
        Some(ids[index.min(ids.len() - 1)].clone())
    }

    fn has(&self, table: &str) -> bool {
        self.ids
            .iter()
            .any(|(name, ids)| *name == table && !ids.is_empty())
    }
}

/// Writes `count` rows of fake values of `M`, each reference drawn from the rows of its
/// table: a statement per many rows, a row whose unique key is taken left out.
#[doc(hidden)]
pub fn fill_rows<'a, M: FakeModel>(
    db: Db,
    table: &'a Table,
    count: usize,
    picker: &'a Picker,
) -> Pin<Box<dyn Future<Output = Result<Vec<Stored>, Error>> + Send + 'a>> {
    let at = Location::caller();
    Box::pin(async move {
        let references: Vec<(usize, &'static str)> = table
            .columns
            .iter()
            .filter_map(|column| {
                let parent = column.references?;
                let index = M::COLUMNS.iter().position(|name| *name == column.name)?;
                Some((index, parent))
            })
            .collect();
        let per_statement = (VALUES_PER_STATEMENT / M::COLUMNS.len()).clamp(1, 1000);
        let mut ids = Vec::with_capacity(count);
        let mut left = count;
        while left > 0 {
            let batch = left.min(per_statement);
            left -= batch;
            let rows: Vec<Vec<Stored>> = (0..batch)
                .map(|_| {
                    let mut values = fake::with(M::fake_row).to_row();
                    for (index, parent) in &references {
                        // A reference to a table not filled, its own included, stays empty.
                        values[*index] = picker.pick(parent).unwrap_or(Stored::Null);
                    }
                    values
                })
                .collect();
            let mut sql = insert_sql::<M>(db.engine(), &rows, false);
            sql.text.push_str(&format!(
                " ON CONFLICT DO NOTHING RETURNING {}",
                ident(M::COLUMNS[0])
            ));
            let written = db.fetch(Access::Write, &sql.text, &sql.params, at).await?;
            ids.extend(
                written
                    .rows
                    .into_iter()
                    .filter_map(|row| row.into_iter().next()),
            );
        }
        Ok(ids)
    })
}

/// Fills the tables of the database of `db`, parents first: each to the rows its model
/// declares, or to `rows`, at most [`MAX_ROWS`]. What each table got, or why it got none.
pub async fn fill(db: Db, rows: u64) -> Result<Vec<Value>, Event> {
    let engine = db.engine();
    let mut left = tables(engine)?;
    let mut picker = Picker::default();
    let mut filled = Vec::new();
    while !left.is_empty() {
        // A table whose required parents are done; any, when they refer to each other.
        let ready = |table: &Table| {
            table.columns.iter().all(|column| match column.references {
                Some(parent) if !column.nullable && parent != table.name => {
                    !left.iter().any(|other| other.name == parent)
                }
                _ => true,
            })
        };
        let next = left.iter().position(ready).unwrap_or(0);
        let table = left.remove(next);
        let declared = table.expected_rows;
        let target = declared.unwrap_or(rows).min(MAX_ROWS);
        let missing = table
            .columns
            .iter()
            .find_map(|column| match column.references {
                Some(parent) if !column.nullable && !picker.has(parent) => Some(parent),
                _ => None,
            });
        // The tables of Balise's modules have no factory: they stay empty.
        let Some(filler) = FILLERS.iter().find(|filler| filler.table == table.name) else {
            continue;
        };
        let outcome = match missing {
            Some(parent) => Err(format!("its rows refer to `{parent}`, which has none")),
            None => (filler.rows)(db, &table, target as usize, &picker)
                .await
                .map_err(|error| error.event().message),
        };
        let outcome = outcome.map(|ids| {
            let rows = ids.len() as u64;
            picker.ids.push((table.name, ids));
            rows
        });
        filled.push(record(&table, target, outcome));
    }
    db.run("ANALYZE", &[], Location::caller())
        .await
        .map_err(|error| error.event())?;
    Ok(filled)
}

/// What the tables of a template filled before hold: what [`fill`] said then.
pub async fn counted(db: Db, rows: u64) -> Result<Vec<Value>, Event> {
    let mut counted = Vec::new();
    for table in tables(db.engine())? {
        if !FILLERS.iter().any(|filler| filler.table == table.name) {
            continue;
        }
        let target = table.expected_rows.unwrap_or(rows).min(MAX_ROWS);
        let sql = format!("SELECT COUNT(*) FROM {}", ident(table.name));
        let found = db
            .fetch(Access::Read, &sql, &[], Location::caller())
            .await
            .map_err(|error| error.event())?;
        let count = match found.rows.first().and_then(|row| row.first()) {
            Some(Stored::Integer(count)) => *count as u64,
            _ => 0,
        };
        counted.push(record(&table, target, Ok(count)));
    }
    Ok(counted)
}

/// `{"kind":"fill","table":…,"target":…,"declared":…,"rows":…,"error":…}`.
fn record(table: &Table, target: u64, outcome: Result<u64, String>) -> Value {
    let count = |n: u64| Value::Number(Number::Unsigned(n));
    let mut record = vec![
        ("kind".to_string(), Value::String("fill".into())),
        ("table".to_string(), Value::String(table.name.into())),
        ("target".to_string(), count(target)),
    ];
    if let Some(declared) = table.expected_rows {
        record.push(("declared".to_string(), count(declared)));
    }
    match outcome {
        Ok(rows) => record.push(("rows".to_string(), count(rows))),
        Err(cause) => {
            record.push(("rows".to_string(), count(0)));
            record.push(("error".to_string(), Value::String(cause)));
        }
    }
    Value::Object(record)
}
