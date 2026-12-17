//! The schema: each model's table, with the exact SQL type of each column for the project's
//! engine. `balise schema` shows it; it is also the form of the snapshot each migration keeps,
//! which migrations compare the models with.

// At startup and in dev commands only: the size of an `Event` costs nothing there.
#![allow(clippy::result_large_err)]

use balise_core::config::Config;
use balise_core::error_codes::{DB0001, RUN0009, RUN0010};
use balise_core::event::{Event, Level};
use balise_core::input::{Match, Rule};
use balise_core::json::Value;
use balise_core::shape::{Shape, Stored};

use crate::model::{FieldInfo, IndexInfo, KeyValue, ModelInfo, Ownership, models};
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
    /// Its unique keys and indexes, an index on each foreign key included.
    pub indexes: Vec<Index>,
    pub file: &'static str,
    pub line: u32,
    /// The rows it will hold, as the model declares it.
    pub expected_rows: Option<u64>,
}

/// A column, as the engine declares it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: &'static str,
    /// The field it comes from, when its name differs: `shop` for `shop_id`.
    pub field: &'static str,
    /// `bigint`, `timestamptz`, `varchar(120)`, `TEXT`…
    pub sql: String,
    pub nullable: bool,
    /// What the type and the rules need, `quantity >= 1 AND quantity <= 100`, with the
    /// field's own `check`.
    pub check: Option<String>,
    /// The name of the `CHECK`, when the model sets it.
    pub constraint: Option<&'static str>,
    /// The value of a new row that does not set it, as SQL writes it: `'pending'`.
    pub default: Option<String>,
    /// The table a foreign key refers to.
    pub references: Option<&'static str>,
    /// `cascade` or `set null`; none is `restrict`.
    pub on_delete: Option<&'static str>,
}

/// A unique key or an index, on columns of its table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    /// `orders_reference_key`, `orders_shop_id_idx`.
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
    /// The SQL condition of a partial key, in the engine's dialect: `is_cover = true`. The
    /// key holds only for the rows that meet it.
    pub when: Option<String>,
    /// A `GIST` index, which spatial queries use: on a `Point` or a `Polygon`.
    pub gist: bool,
}

/// The longest name PostgreSQL keeps; it cuts a longer one, and then a violation names an
/// index that the schema does not know. Every index name is held to it.
const NAME_LIMIT: usize = 63;

impl Index {
    /// An index named as PostgreSQL would: `orders_user_id_reference_key` for a unique key,
    /// `orders_shop_id_idx` otherwise.
    pub fn new(table: &str, columns: Vec<String>, unique: bool) -> Index {
        Index::keyed(table, columns, unique, None)
    }

    /// An index that may be partial, `orders_user_id_when_is_cover_true_key`: named after its
    /// condition too, so that two keys on the same columns are two names. A name beyond what
    /// PostgreSQL keeps is cut and ends with a hash of the whole, so that it stays one name: for
    /// any index, full keys and plain indexes included.
    pub fn keyed(table: &str, columns: Vec<String>, unique: bool, when: Option<String>) -> Index {
        let kind = if unique { "key" } else { "idx" };
        let condition = when
            .as_deref()
            .map(|when| format!("_when_{}", words(when)))
            .unwrap_or_default();
        let mut name = format!("{table}_{}{condition}_{kind}", columns.join("_"));
        if name.len() > NAME_LIMIT {
            let hash = &checksum(&name)[..8];
            let mut end = NAME_LIMIT - hash.len() - 1;
            while !name.is_char_boundary(end) {
                end -= 1;
            }
            name = format!("{}_{hash}", &name[..end]);
        }
        Index {
            name,
            columns,
            unique,
            when,
            gist: false,
        }
    }

    /// The `GIST` index of a geographic column, named as PostgreSQL would: `houses_location_idx`.
    pub fn spatial(table: &str, column: &str) -> Index {
        Index {
            gist: true,
            ..Index::new(table, vec![column.to_string()], false)
        }
    }
}

/// A checksum of a migration's text: whether it changed, not a protection against tampering.
pub(crate) fn checksum(text: &str) -> String {
    // FNV-1a, 64 bits.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The words of a condition, for a name: `is_cover = true` is `is_cover_true`.
fn words(when: &str) -> String {
    when.replace("!=", " not ")
        .replace(" IS DISTINCT FROM ", " not ")
        .replace(" IS NOT NULL", " not null")
        .replace(" IS NOT ", " not ")
        .replace(" IS NULL", " null")
        .to_lowercase()
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("_")
}

/// The condition of a partial key as `engine` writes it: `is_cover = true` on PostgreSQL,
/// `is_cover = 1` on SQLite. A `!=` on a column that may be empty keeps the rows where it is.
pub(crate) fn condition_sql(
    columns: &[Column],
    index: &IndexInfo,
    engine: Engine,
) -> Option<String> {
    let postgres = engine == Engine::Postgres;
    let parts: Vec<String> = index
        .when
        .iter()
        .map(|condition| {
            let column = crate::sql::ident(condition.column);
            let nullable = columns
                .iter()
                .any(|c| c.name == condition.column && c.nullable);
            let value = match condition.value {
                KeyValue::Null => {
                    return format!(
                        "{column} IS {}NULL",
                        if condition.not { "NOT " } else { "" }
                    );
                }
                KeyValue::Bool(b) if postgres => b.to_string(),
                KeyValue::Bool(b) => i64::from(b).to_string(),
                KeyValue::Text(text) => format!("'{}'", text.replace('\'', "''")),
            };
            let operator = match (condition.not, nullable, postgres) {
                (false, _, _) => "=",
                (true, false, _) => "!=",
                (true, true, true) => "IS DISTINCT FROM",
                (true, true, false) => "IS NOT",
            };
            format!("{column} {operator} {value}")
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join(" AND "))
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
    let mut indexes: Vec<Index> = model
        .indexes
        .iter()
        .map(|index| {
            let key = index.columns.iter().map(|c| c.to_string()).collect();
            let when = condition_sql(&columns, index, engine);
            Index::keyed(model.table, key, index.unique, when)
        })
        .collect();
    // A foreign key is followed both ways: to find a row's children, and to check, when a
    // row is deleted, that none is left. A key that starts with it serves as its index.
    for column in columns.iter().filter(|column| column.references.is_some()) {
        if !indexes
            .iter()
            .any(|index| index.columns[0] == column.name && index.when.is_none())
        {
            indexes.push(Index::new(model.table, vec![column.name.into()], false));
        }
    }
    // A place or an area is searched by its position: its `GIST` index.
    for (column, field) in columns.iter().zip((model.fields)()) {
        let shape = match &field.shape {
            Shape::Optional(inner) => inner.as_ref(),
            shape => shape,
        };
        if matches!(shape, Shape::Point | Shape::Polygon) {
            indexes.push(Index::spatial(model.table, column.name));
        }
    }
    Ok(Table {
        model: model.name,
        name: model.table,
        prefix: model.prefix,
        ownership: model.ownership,
        columns,
        indexes,
        file: model.file,
        line: model.line,
        expected_rows: model.expected_rows,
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
    // A `min` of zero or more says the rest: `quantity >= 1` needs no `quantity >= 0`.
    let at_least_zero = field
        .rules
        .iter()
        .any(|rule| matches!(rule, Rule::Min { value, .. } if *value >= 0.0));
    let mut references = None;
    let (sql, check) = match (field.sql_type, shape) {
        // A type the model names: PostgreSQL's, held in a `String` read and written as text.
        (Some(sql_type), Shape::Text) if postgres => (sql_type.to_string(), None),
        (Some(_), Shape::Text) => {
            return Err(
                "`sql_type` names a type of PostgreSQL, and SQLite has none of its own: remove it, the field is text"
                    .into(),
            );
        }
        (Some(_), _) => {
            return Err(
                "a field with `sql_type` is a `String`, read and written as text, which the database converts"
                    .into(),
            );
        }
        (None, Shape::Reference { table, .. }) => {
            references = Some(*table);
            (pick("uuid", "BLOB").to_string(), None)
        }
        (None, Shape::List(item))
            if **item
                == (Shape::Integer {
                    bits: 8,
                    signed: false,
                }) =>
        {
            (pick("bytea", "BLOB").to_string(), None)
        }
        (None, Shape::List(item)) => {
            if !postgres {
                return Err(
                    "SQLite has no arrays: store the list as a document, `Json<Vec<T>>`, or in a table of its own, with a field that refers to this model"
                        .into(),
                );
            }
            // An array of one of the types a column holds, its check on every item.
            let (item_sql, item_check) = scalar(item, "x", engine, false)
                .map_err(|reason| format!("an array where {reason}"))?;
            let check = match (item.as_ref(), item_check) {
                (Shape::OneOf(values), Some(_)) => {
                    let listed: Vec<String> = values.iter().map(|v| format!("'{v}'")).collect();
                    Some(format!("{name} <@ ARRAY[{}]::text[]", listed.join(", ")))
                }
                (_, Some(_)) => Some(format!("0 <= ALL({name})")),
                (_, None) => None,
            };
            (format!("{item_sql}[]"), check)
        }
        (None, Shape::Optional(_)) => {
            return Err("`Option<Option<T>>` cannot be told from `Option<T>` in a column".into());
        }
        (None, shape) => {
            let (sql, check) = scalar(shape, &name, engine, at_least_zero)?;
            (sql.to_string(), check)
        }
    };
    // The rules a column holds, besides its type's: `length(max)` sizes PostgreSQL's text,
    // and counts the items of an array.
    let mut sql = sql;
    let length = match shape {
        Shape::List(_) if postgres => "cardinality",
        _ => "length",
    };
    let mut checks: Vec<String> = check.into_iter().collect();
    for rule in field.rules {
        match rule {
            Rule::Min { shown, .. } => checks.push(format!("{name} >= {shown}")),
            Rule::Max { shown, .. } => checks.push(format!("{name} <= {shown}")),
            Rule::Length { min, max } => {
                if let Some(min) = min {
                    checks.push(format!("{length}({name}) >= {min}"));
                }
                match max {
                    Some(max) if postgres && *shape == Shape::Text && field.sql_type.is_none() => {
                        sql = format!("varchar({max})")
                    }
                    Some(max) => checks.push(format!("{length}({name}) <= {max}")),
                    None => {}
                }
            }
            Rule::Email | Rule::Url => {}
            Rule::Refuse { by, values, .. } => {
                checks.extend(values.iter().map(|value| refusal(&name, *by, value)))
            }
        }
    }
    checks.extend(field.check.map(|check| format!("({check})")));
    let check = match checks.len() {
        0 => None,
        _ => Some(checks.join(" AND ")),
    };
    let default = field.default.map(|value| literal(&value(), engine));
    Ok(Column {
        name: field.column,
        field: field.name,
        sql,
        nullable,
        check,
        constraint: field.constraint,
        default,
        references,
        on_delete: field.on_delete,
    })
}

/// The type of a column that holds one value of `shape`, and its check on `name`; a
/// non-negative integer needs none when `at_least_zero` says a rule already holds it.
fn scalar(
    shape: &Shape,
    name: &str,
    engine: Engine,
    at_least_zero: bool,
) -> Result<(&'static str, Option<String>), String> {
    let postgres = engine == Engine::Postgres;
    let pick = |pg: &'static str, lite: &'static str| if postgres { pg } else { lite };
    let non_negative = (!at_least_zero).then(|| format!("{name} >= 0"));
    Ok(match shape {
        Shape::Text | Shape::File => (pick("text", "TEXT"), None),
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
        Shape::Time => (pick("time", "TEXT"), None),
        Shape::Point | Shape::Polygon if !postgres => {
            return Err(
                "`Point` and `Polygon` need PostgreSQL with PostGIS, which SQLite has no equivalent of: use PostgreSQL, or keep the latitude and longitude as two `f64` fields"
                    .into(),
            );
        }
        Shape::Point => ("geography(Point,4326)", None),
        Shape::Polygon => ("geography(MultiPolygon,4326)", None),
        Shape::Json => match postgres {
            true => ("jsonb", None),
            false => ("TEXT", Some(format!("json_valid({name})"))),
        },
        Shape::OneOf(values) => {
            let listed: Vec<String> = values.iter().map(|v| format!("'{v}'")).collect();
            (
                pick("text", "TEXT"),
                Some(format!("{name} IN ({})", listed.join(", "))),
            )
        }
        Shape::Id { .. } | Shape::Reference { .. } => (pick("uuid", "BLOB"), None),
        Shape::List(_) | Shape::Optional(_) => {
            return Err(format!("`{}` is not one value", shape.rust()));
        }
    })
}

/// The `CHECK` of a value a `refuse` rule matches, the same on both engines: `lower()` folds
/// ASCII letters, `!` escapes the wildcards of `LIKE`. A null column passes, as in the input.
fn refusal(column: &str, by: Match, value: &str) -> String {
    let lower = value.to_ascii_lowercase().replace('\'', "''");
    if by == Match::Equals {
        return format!("lower({column}) <> '{lower}'");
    }
    let escaped = lower
        .replace('!', "!!")
        .replace('%', "!%")
        .replace('_', "!_");
    let pattern = match by {
        Match::StartsWith => format!("{escaped}%"),
        Match::EndsWith => format!("%{escaped}"),
        _ => format!("%{escaped}%"),
    };
    format!("lower({column}) NOT LIKE '{pattern}' ESCAPE '!'")
}

/// A value as SQL writes it in a `DEFAULT`.
fn literal(value: &Stored, engine: Engine) -> String {
    let postgres = engine == Engine::Postgres;
    let text = |text: &str| format!("'{}'", text.replace('\'', "''"));
    match value {
        Stored::Null => "NULL".into(),
        Stored::Bool(b) if postgres => b.to_string().to_uppercase(),
        Stored::Bool(b) => i64::from(*b).to_string(),
        Stored::Integer(n) => n.to_string(),
        Stored::Float(n) => format!("{n:?}"),
        Stored::Text(t) => text(t),
        Stored::Bytes(bytes) => {
            let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            match postgres {
                true => format!("'\\x{hex}'"),
                false => format!("X'{hex}'"),
            }
        }
        Stored::Uuid(bits) => {
            let hex = format!("{bits:032x}");
            match postgres {
                true => text(&hex),
                false => format!("X'{hex}'"),
            }
        }
        Stored::DateTime(at) if postgres => text(&at.to_string()),
        Stored::DateTime(at) => text(&at.sortable_text()),
        Stored::Date(date) => text(&date.to_string()),
        Stored::Time(time) if postgres => text(&time.to_string()),
        Stored::Time(time) => text(&time.sortable_text()),
        Stored::List(items) => {
            let items: Vec<String> = items.iter().map(|item| literal(item, engine)).collect();
            format!("ARRAY[{}]", items.join(", "))
        }
    }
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
    let mut models: Vec<&ModelInfo> = models().to_vec();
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
                        ("type".into(), text(&column.sql)),
                        ("nullable".into(), Value::Bool(column.nullable)),
                    ];
                    // The field it comes from, when its name differs: what `balise rename`
                    // names.
                    if column.field != column.name {
                        fields.push(("field".into(), text(column.field)));
                    }
                    if let Some(default) = &column.default {
                        fields.push(("default".into(), text(default)));
                    }
                    if let Some(check) = &column.check {
                        fields.push(("check".into(), text(check)));
                    }
                    if let Some(constraint) = column.constraint {
                        fields.push(("constraint".into(), text(constraint)));
                    }
                    if let Some(references) = column.references {
                        fields.push(("references".into(), text(references)));
                    }
                    if let Some(on_delete) = column.on_delete {
                        fields.push(("on_delete".into(), text(on_delete)));
                    }
                    Value::Object(fields)
                })
                .collect();
            let indexes = table
                .indexes
                .iter()
                .map(|index| {
                    Value::Object(
                        vec![
                            ("name".into(), text(&index.name)),
                            (
                                "columns".into(),
                                Value::Array(index.columns.iter().map(|c| text(c)).collect()),
                            ),
                            ("unique".into(), Value::Bool(index.unique)),
                        ]
                        .into_iter()
                        .chain(
                            index
                                .when
                                .as_ref()
                                .map(|when| ("when".to_string(), text(when))),
                        )
                        .chain(index.gist.then(|| ("gist".to_string(), Value::Bool(true))))
                        .collect(),
                    )
                })
                .collect();
            let mut fields = vec![
                ("name".into(), text(table.name)),
                ("model".into(), text(table.model)),
                ("prefix".into(), text(table.prefix)),
                ("owner".into(), owner(table.ownership)),
                (
                    "location".into(),
                    text(&format!("{}:{}", table.file, table.line)),
                ),
                ("columns".into(), Value::Array(columns)),
                ("indexes".into(), Value::Array(indexes)),
            ];
            // What `balise check` reads to rank the findings about its queries.
            if let Some(rows) = table.expected_rows {
                fields.push((
                    "expected_rows".into(),
                    Value::Number(balise_core::json::Number::Unsigned(rows)),
                ));
            }
            if let Ownership::OwnedBy { field, .. } | Ownership::OwnedThrough { field } =
                table.ownership
            {
                fields.push(("owner_field".into(), text(field)));
            }
            Value::Object(fields)
        })
        .collect();
    Value::Object(vec![
        ("engine".into(), text(engine.name())),
        ("tables".into(), Value::Array(tables)),
    ])
}

pub(crate) fn owner(ownership: Ownership) -> Value {
    match ownership {
        Ownership::Public => Value::String("public".into()),
        Ownership::OwnedBy { owner, field } => {
            Value::String(format!("owned by {owner}, through `{field}`"))
        }
        Ownership::OwnedThrough { field } => Value::String(format!("owned through `{field}`")),
    }
}

/// `schema`, a command of a dev build: the tables for the project's engine.
pub fn command(
    config: &Config,
    _: &balise_core::config::load::Files,
    _: &[String],
) -> Result<Value, Event> {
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
            rules: &[],
            default: None,
            on_delete: None,
            check: None,
            constraint: None,
            sql_type: None,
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
        assert_eq!(
            (column.sql.as_str(), column.references),
            ("uuid", Some("shops"))
        );
    }

    #[test]
    fn rules_and_checks_are_constraints_of_the_column() {
        let quantity = FieldInfo {
            rules: &[
                Rule::Min {
                    value: 1.0,
                    shown: "1",
                },
                Rule::Max {
                    value: 100.0,
                    shown: "100",
                },
            ],
            check: Some("quantity % 2 = 0"),
            ..field(
                "quantity",
                Shape::Integer {
                    bits: 32,
                    signed: false,
                },
            )
        };
        let checked = column(&quantity, Engine::Postgres).unwrap();
        assert_eq!(
            checked.check.as_deref(),
            Some("quantity >= 1 AND quantity <= 100 AND (quantity % 2 = 0)")
        );
        let note = FieldInfo {
            rules: &[Rule::Length {
                min: None,
                max: Some(500),
            }],
            default: Some(|| Stored::Text("it's".into())),
            ..field("note", Shape::Text)
        };
        let postgres = column(&note, Engine::Postgres).unwrap();
        assert_eq!(
            (postgres.sql.as_str(), postgres.check),
            ("varchar(500)", None)
        );
        assert_eq!(postgres.default.as_deref(), Some("'it''s'"));
        let sqlite = column(&note, Engine::Sqlite).unwrap();
        assert_eq!(sqlite.check.as_deref(), Some("length(note) <= 500"));
    }

    #[test]
    fn a_refused_text_is_a_check_the_same_on_both_engines() {
        let contact = FieldInfo {
            rules: &[
                Rule::Refuse {
                    by: Match::EndsWith,
                    values: &["@Gmail.com", "@a_b%.fr"],
                    message: "must be a work address",
                },
                Rule::Refuse {
                    by: Match::Equals,
                    values: &["it's"],
                    message: "is reserved",
                },
            ],
            ..field("contact", Shape::Text)
        };
        for engine in [Engine::Postgres, Engine::Sqlite] {
            let check = column(&contact, engine).unwrap().check.unwrap();
            assert_eq!(
                check,
                "lower(contact) NOT LIKE '%@gmail.com' ESCAPE '!' AND lower(contact) NOT LIKE '%@a!_b!%.fr' ESCAPE '!' AND lower(contact) <> 'it''s'"
            );
        }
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

    #[test]
    fn an_index_name_beyond_the_limit_of_postgres_is_cut_with_a_hash() {
        let columns = vec![
            "a_very_long_column_name".to_string(),
            "another_long_name".into(),
        ];
        let long = Index::keyed(
            "a_table_with_a_rather_long_name",
            columns.clone(),
            true,
            Some("is_cover = true".into()),
        );
        assert_eq!(long.name.len(), NAME_LIMIT, "{}", long.name);
        // Stable, and told apart from a name that differs after the cut.
        let again = Index::keyed(
            "a_table_with_a_rather_long_name",
            columns.clone(),
            true,
            Some("is_cover = true".into()),
        );
        let other = Index::keyed(
            "a_table_with_a_rather_long_name",
            columns,
            true,
            Some("is_cover = false".into()),
        );
        assert_eq!(long.name, again.name);
        assert_ne!(long.name, other.name);
        assert_eq!(
            Index::new("orders", vec!["shop_id".into()], false).name,
            "orders_shop_id_idx"
        );
        // A full key beyond the limit is cut the same way; a short one is unchanged.
        let full = Index::new(
            "a_table_with_a_rather_long_name",
            vec!["a_very_long_column_name".into(), "another_long_name".into()],
            true,
        );
        assert_eq!(full.name.len(), NAME_LIMIT, "{}", full.name);
        assert_eq!(
            full.name,
            Index::new(
                "a_table_with_a_rather_long_name",
                vec!["a_very_long_column_name".into(), "another_long_name".into()],
                true,
            )
            .name
        );
        assert_eq!(
            Index::new("orders", vec!["user_id".into(), "reference".into()], true).name,
            "orders_user_id_reference_key"
        );
    }

    #[test]
    fn a_condition_is_named_by_its_words() {
        let named = |when: &str| Index::keyed("t", vec!["a".into()], true, Some(when.into())).name;
        assert_eq!(named("deleted_at IS NULL"), "t_a_when_deleted_at_null_key");
        assert_eq!(
            named("deleted_at IS NOT NULL"),
            "t_a_when_deleted_at_not_null_key"
        );
        assert_eq!(named("status != 'draft'"), "t_a_when_status_not_draft_key");
        assert_eq!(
            named("status IS DISTINCT FROM 'draft' AND flag = true"),
            "t_a_when_status_not_draft_and_flag_true_key"
        );
    }
}
