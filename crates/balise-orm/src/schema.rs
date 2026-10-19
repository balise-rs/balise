//! The schema: each model's table, with the exact SQL type of each column for the project's
//! engine. `balise schema` shows it; it is also the form of the snapshot each migration keeps,
//! which migrations compare the models with.

// At startup and in dev commands only: the size of an `Event` costs nothing there.
#![allow(clippy::result_large_err)]

use balise_core::config::Config;
use balise_core::error_codes::{DB0001, RUN0009, RUN0010};
use balise_core::event::{Event, Level};
use balise_core::json::Value;
use balise_core::shape::Shape;

use crate::model::{FieldInfo, ModelInfo, Ownership, models};
use crate::sql::ident;

/// The project's database engine: `engine` in the `[database]` table of `balise.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Postgres,
    Sqlite,
}

impl Engine {
    pub const NAMES: [&'static str; 2] = ["postgres", "sqlite"];

    pub fn parse(name: &str) -> Option<Engine> {
        match name {
            "postgres" => Some(Engine::Postgres),
            "sqlite" => Some(Engine::Sqlite),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Engine::Postgres => "postgres",
            Engine::Sqlite => "sqlite",
        }
    }

    /// The engine of `config`, or `DB0001` when `database.engine` is not set.
    pub fn of(config: &Config) -> Result<Engine, Event> {
        config
            .module(crate::settings::ENGINE)
            .and_then(Engine::parse)
            .ok_or_else(|| Event::coded(Level::Error, DB0001, &[]))
    }
}

/// A model's table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub model: &'static str,
    pub name: &'static str,
    pub prefix: &'static str,
    pub ownership: Ownership,
    /// Its columns in declaration order, `id` first.
    pub columns: Vec<Column>,
    pub file: &'static str,
    pub line: u32,
}

/// A column, as the engine declares it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: &'static str,
    /// The field it comes from, when its name differs: `shop` for `shop_id`.
    pub field: &'static str,
    /// `bigint`, `timestamptz`, `TEXT`…
    pub sql: &'static str,
    pub nullable: bool,
    /// A `CHECK` the type needs: `quantity >= 0`, `status IN ('pending', 'paid')`.
    pub check: Option<String>,
    /// The table a foreign key refers to.
    pub references: Option<&'static str>,
}

/// The tables of every model, sorted by name, for `engine`.
pub fn tables(engine: Engine) -> Result<Vec<Table>, Event> {
    let mut tables = Vec::new();
    for model in models() {
        tables.push(table(model, engine)?);
    }
    tables.sort_by_key(|table| table.name);
    Ok(tables)
}

fn table(model: &ModelInfo, engine: Engine) -> Result<Table, Event> {
    let columns = (model.fields)()
        .iter()
        .map(|field| column(field, engine).map_err(|reason| unstorable(model, field, &reason)))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Table {
        model: model.name,
        name: model.table,
        prefix: model.prefix,
        ownership: model.ownership,
        columns,
        file: model.file,
        line: model.line,
    })
}

/// The column of a field for `engine`, or why its type cannot be stored.
pub fn column(field: &FieldInfo, engine: Engine) -> Result<Column, String> {
    let (shape, nullable) = match &field.shape {
        Shape::Optional(inner) => (inner.as_ref(), true),
        shape => (shape, false),
    };
    let postgres = engine == Engine::Postgres;
    let pick = |pg: &'static str, lite: &'static str| if postgres { pg } else { lite };
    let name = ident(field.column);
    let non_negative = Some(format!("{name} >= 0"));
    let mut references = None;
    let (sql, check) = match shape {
        Shape::Text => (pick("text", "TEXT"), None),
        Shape::Bool => (pick("boolean", "INTEGER"), None),
        Shape::Integer { bits, signed: true } => match bits {
            8 | 16 => (pick("smallint", "INTEGER"), None),
            32 => (pick("integer", "INTEGER"), None),
            64 => (pick("bigint", "INTEGER"), None),
            _ => return Err(too_large(shape)),
        },
        // PostgreSQL has no unsigned integers: the next size up, with a constraint.
        Shape::Integer {
            bits,
            signed: false,
        } => match bits {
            8 => (pick("smallint", "INTEGER"), non_negative),
            16 => (pick("integer", "INTEGER"), non_negative),
            32 => (pick("bigint", "INTEGER"), non_negative),
            _ => return Err(too_large(shape)),
        },
        Shape::Float => (pick("double precision", "REAL"), None),
        Shape::DateTime => (pick("timestamptz", "TEXT"), None),
        Shape::Date => (pick("date", "TEXT"), None),
        Shape::OneOf(values) => {
            let listed: Vec<String> = values.iter().map(|v| format!("'{v}'")).collect();
            let check = format!("{name} IN ({})", listed.join(", "));
            (pick("text", "TEXT"), Some(check))
        }
        Shape::Id { .. } => (pick("uuid", "BLOB"), None),
        Shape::Reference { table, .. } => {
            references = Some(*table);
            (pick("uuid", "BLOB"), None)
        }
        Shape::List(item)
            if **item
                == (Shape::Integer {
                    bits: 8,
                    signed: false,
                }) =>
        {
            (pick("bytea", "BLOB"), None)
        }
        Shape::List(_) => {
            return Err(
                "a list is stored in a table of its own, with a field that refers to this model"
                    .into(),
            );
        }
        Shape::Optional(_) => {
            return Err("`Option<Option<T>>` cannot be told from `Option<T>` in a column".into());
        }
    };
    Ok(Column {
        name: field.column,
        field: field.name,
        sql,
        nullable,
        check,
        references,
    })
}

fn too_large(shape: &Shape) -> String {
    format!(
        "`{}` does not fit in a database integer, which is at most an `i64`: use `i64`",
        shape.rust()
    )
}

fn unstorable(model: &ModelInfo, field: &FieldInfo, reason: &str) -> Event {
    let mut event = Event::coded(
        Level::Error,
        RUN0010,
        &[
            ("field", &format!("{}.{}", model.name, field.name)),
            ("reason", reason),
        ],
    );
    event.location = Some(format!("{}:{}", model.file, model.line));
    event
}

/// What stops the startup: two models with the same id prefix or the same table, a field
/// whose type cannot be stored.
pub fn check() -> Result<(), Event> {
    // By name: the linker gives them in any order, and messages stay the same.
    let mut models: Vec<&ModelInfo> = models().iter().collect();
    models.sort_by_key(|model| model.name);
    for (i, first) in models.iter().enumerate() {
        for second in &models[i + 1..] {
            let clash = match (first.prefix == second.prefix, first.table == second.table) {
                (true, _) => Some(("id prefix", first.prefix)),
                (_, true) => Some(("table", first.table)),
                _ => None,
            };
            if let Some((what, name)) = clash {
                return Err(Event::coded(
                    Level::Error,
                    RUN0009,
                    &[
                        ("first", first.name),
                        ("second", second.name),
                        ("what", what),
                        ("name", name),
                    ],
                ));
            }
        }
    }
    // The types are the same problem on every engine.
    tables(Engine::Postgres).map(|_| ())
}

/// The schema as JSON: the form of a migration's snapshot, and what `balise schema` renders.
pub fn to_value(engine: Engine, tables: &[Table]) -> Value {
    let text = |text: &str| Value::String(text.to_string());
    let tables = tables
        .iter()
        .map(|table| {
            let columns = table
                .columns
                .iter()
                .map(|column| {
                    let mut fields = vec![
                        ("name".into(), text(column.name)),
                        ("type".into(), text(column.sql)),
                        ("nullable".into(), Value::Bool(column.nullable)),
                    ];
                    if let Some(check) = &column.check {
                        fields.push(("check".into(), text(check)));
                    }
                    if let Some(references) = column.references {
                        fields.push(("references".into(), text(references)));
                    }
                    Value::Object(fields)
                })
                .collect();
            Value::Object(vec![
                ("name".into(), text(table.name)),
                ("model".into(), text(table.model)),
                ("prefix".into(), text(table.prefix)),
                ("owner".into(), owner(table.ownership)),
                (
                    "location".into(),
                    text(&format!("{}:{}", table.file, table.line)),
                ),
                ("columns".into(), Value::Array(columns)),
            ])
        })
        .collect();
    Value::Object(vec![
        ("engine".into(), text(engine.name())),
        ("tables".into(), Value::Array(tables)),
    ])
}

fn owner(ownership: Ownership) -> Value {
    match ownership {
        Ownership::Public => Value::String("public".into()),
        Ownership::OwnedBy { owner, field } => {
            Value::String(format!("owned by {owner}, through `{field}`"))
        }
        Ownership::OwnedThrough { field } => Value::String(format!("owned through `{field}`")),
    }
}

/// `schema`, a command of a dev build: the tables for the project's engine.
pub fn command(config: &Config) -> Result<Value, Event> {
    check()?;
    let engine = Engine::of(config)?;
    Ok(to_value(engine, &tables(engine)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(name: &'static str, shape: Shape) -> FieldInfo {
        FieldInfo {
            name,
            column: name,
            shape,
        }
    }

    fn sql(shape: Shape, engine: Engine) -> (String, Option<String>) {
        let column = column(&field("x", shape), engine).unwrap();
        let null = if column.nullable { " NULL" } else { "" };
        (format!("{}{null}", column.sql), column.check)
    }

    #[test]
    fn each_shape_has_one_type_per_engine() {
        let unsigned = Shape::Integer {
            bits: 32,
            signed: false,
        };
        assert_eq!(
            sql(unsigned.clone(), Engine::Postgres),
            ("bigint".into(), Some("x >= 0".into()))
        );
        assert_eq!(
            sql(unsigned, Engine::Sqlite),
            ("INTEGER".into(), Some("x >= 0".into()))
        );
        assert_eq!(
            sql(Shape::Optional(Box::new(Shape::DateTime)), Engine::Postgres).0,
            "timestamptz NULL"
        );
        assert_eq!(
            sql(Shape::OneOf(&["pending", "paid"]), Engine::Sqlite),
            ("TEXT".into(), Some("x IN ('pending', 'paid')".into()))
        );
        let shop = Shape::Reference {
            table: "shops",
            prefix: "shop",
        };
        let column = column(&field("shop", shop), Engine::Postgres).unwrap();
        assert_eq!((column.sql, column.references), ("uuid", Some("shops")));
    }

    #[test]
    fn integers_larger_than_a_database_integer_are_refused() {
        let u64 = Shape::Integer {
            bits: 64,
            signed: false,
        };
        let reason = column(&field("x", u64), Engine::Postgres).unwrap_err();
        assert!(reason.starts_with("`u64` does not fit"), "{reason}");
        assert!(
            column(
                &field("x", Shape::List(Box::new(Shape::Text))),
                Engine::Sqlite
            )
            .is_err()
        );
    }
}
