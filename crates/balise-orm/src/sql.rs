//! The SQL of a migration, for its engine, from the changes of a diff.
//!
//! A migration has up to three parts: what is generated before the data steps, the data steps
//! written by hand, then what is generated after them: the constraints that need the data
//! (`SET NOT NULL`), and what drops columns and tables, which a data step may still read.
//! SQLite cannot alter a column: its table is rebuilt, with the columns copied.

use crate::diff::{Change, is_internal};
use crate::schema::{Engine, Index};
use crate::snapshot::{Snapshot, SnapshotColumn, SnapshotTable};

/// A part of a migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Statements Balise writes.
    Generated(Vec<String>),
    /// SQL to write by hand, filling a column on the existing rows: `orders.category`.
    Data(String),
    /// SQL that may be written by hand, moving what a column or a table holds before it is
    /// dropped: `orders.quantity`, `orders`.
    Moved(String),
}

/// The steps that bring a database from `old` to `new` through `changes`, as `diff` gives
/// them.
pub fn steps(changes: &[Change], old: &Snapshot, new: &Snapshot) -> Vec<Step> {
    let postgres = new.engine == Engine::Postgres;
    let mut before = Vec::new();
    let mut data = Vec::new();
    let mut after = Vec::new();
    let mut keys = Vec::new();
    let renamed = |name: &str| -> String {
        changes
            .iter()
            .find_map(|change| match change {
                Change::RenameTable { from, to } if to == name => Some(from.clone()),
                _ => None,
            })
            .unwrap_or_else(|| name.to_string())
    };

    // PostGIS holds the geographic types: created before the first table that needs it.
    if postgres && uses_postgis(new) && !uses_postgis(old) {
        before.push("CREATE EXTENSION IF NOT EXISTS postgis;".to_string());
    }

    // SQLite rebuilds a table to drop or alter a column, or to make one required.
    let mut rebuilt: Vec<&str> = Vec::new();
    if !postgres {
        for change in changes {
            let table = match change {
                Change::DropColumn { table, .. } | Change::AlterColumn { table, .. } => table,
                Change::AddColumn { table, column }
                    if !column.nullable && column.default.is_none() =>
                {
                    table
                }
                _ => continue,
            };
            if !rebuilt.contains(&table.as_str()) {
                rebuilt.push(table);
            }
        }
    }

    for change in changes {
        match change {
            Change::RenameTable { from, to } => {
                before.push(format!(
                    "ALTER TABLE {} RENAME TO {};",
                    ident(from),
                    ident(to)
                ));
                if postgres {
                    let old_table = old.table(from).expect("renamed from the old schema");
                    before.push(rename_constraint(
                        to,
                        &format!("{from}_pkey"),
                        &format!("{to}_pkey"),
                    ));
                    for column in &old_table.columns {
                        for (kind, present) in constraints(column) {
                            if present {
                                before.push(rename_constraint(
                                    to,
                                    &constraint(from, &column.name, kind),
                                    &constraint(to, &column.name, kind),
                                ));
                            }
                        }
                    }
                }
            }
            Change::RenameColumn { table, from, to } => {
                before.push(format!(
                    "ALTER TABLE {} RENAME COLUMN {} TO {};",
                    ident(table),
                    ident(from),
                    ident(to)
                ));
                if postgres
                    && let Some(column) = old
                        .table(&renamed(table))
                        .and_then(|t| t.columns.iter().find(|c| c.name == *from))
                {
                    for (kind, present) in constraints(column) {
                        if present {
                            before.push(rename_constraint(
                                table,
                                &constraint(table, from, kind),
                                &constraint(table, to, kind),
                            ));
                        }
                    }
                }
            }
            Change::CreateTable(table) => {
                before.push(create(table, &table.name, postgres));
                before.extend(
                    table
                        .indexes
                        .iter()
                        .map(|index| create_index(&table.name, index)),
                );
            }
            // With a default, a required column fills the rows it is added to.
            Change::AddColumn { table, column } if !column.nullable && column.default.is_some() => {
                if !rebuilt.contains(&table.as_str()) {
                    before.push(format!(
                        "ALTER TABLE {} ADD COLUMN {};",
                        ident(table),
                        definition(table, column, false, postgres)
                    ));
                }
            }
            Change::AddColumn { table, column } => {
                if !rebuilt.contains(&table.as_str()) || !column.nullable {
                    // A required column is added empty, filled, then made required.
                    let optional = SnapshotColumn {
                        nullable: true,
                        ..column.clone()
                    };
                    before.push(format!(
                        "ALTER TABLE {} ADD COLUMN {};",
                        ident(table),
                        definition(table, &optional, false, postgres)
                    ));
                }
                if !column.nullable {
                    data.push(Step::Data(format!("{table}.{}", column.name)));
                    if postgres {
                        after.push(format!(
                            "ALTER TABLE {} ALTER COLUMN {} SET NOT NULL;",
                            ident(table),
                            ident(&column.name)
                        ));
                    }
                }
            }
            Change::AlterColumn { table, from, to } => {
                if let Some(step) = change.data_step() {
                    data.push(Step::Data(step));
                }
                if postgres {
                    alter(table, from, to, &mut before, &mut after);
                }
            }
            Change::DropColumn { table, column } => {
                data.push(Step::Moved(format!("{table}.{column}")));
                if postgres {
                    after.push(format!(
                        "ALTER TABLE {} DROP COLUMN {};",
                        ident(table),
                        ident(column)
                    ));
                }
            }
            Change::DropTable(table) => {
                if is_internal(table) {
                    after.push(format!(
                        "{INTERNAL_DROP_NOTE}\nDROP TABLE {};",
                        ident(table)
                    ));
                } else {
                    data.push(Step::Moved(table.clone()));
                    after.push(format!("DROP TABLE {};", ident(table)));
                }
            }
            // A table rebuilt gets its keys again, from the new schema.
            Change::AddIndex { table, .. }
            | Change::DropIndex { table, .. }
            | Change::RenameIndex { table, .. }
                if rebuilt.contains(&table.as_str()) => {}
            // After the data steps: a unique key needs the rows filled.
            Change::AddIndex { table, index } => keys.push(create_index(table, index)),
            Change::DropIndex { index, .. } => {
                before.push(format!("DROP INDEX {};", ident(&index.name)))
            }
            Change::RenameIndex { table, from, to } => {
                if postgres {
                    before.push(format!(
                        "ALTER INDEX {} RENAME TO {};",
                        ident(&from.name),
                        ident(&to.name)
                    ));
                } else {
                    before.push(format!("DROP INDEX {};", ident(&from.name)));
                    before.push(create_index(table, to));
                }
            }
        }
    }

    // New keys first after the data steps, which fill what a unique key checks.
    after.splice(0..0, keys);

    // Rebuilt before the tables are dropped, which they may have referred to.
    let drops = after
        .iter()
        .position(|statement| {
            statement.starts_with("DROP TABLE") || statement.starts_with(INTERNAL_DROP_NOTE)
        })
        .unwrap_or(after.len());
    let mut rebuilds = Vec::new();
    for name in &rebuilt {
        let table = new.table(name).expect("rebuilt to the new schema");
        // The columns the table has at this point: the old ones under their new names, and
        // those added before the data steps.
        let old_table = old.table(&renamed(name));
        let exists = |column: &SnapshotColumn| {
            let added = changes.iter().any(|change| {
                matches!(change, Change::AddColumn { table, column: c } if table == name && c.name == column.name && !c.nullable && c.default.is_none())
            });
            let renamed_to = changes.iter().find_map(|change| match change {
                Change::RenameColumn { table, from, to } if table == name && *to == column.name => {
                    Some(from.as_str())
                }
                _ => None,
            });
            let kept = old_table.is_some_and(|t| {
                t.columns
                    .iter()
                    .any(|c| c.name == renamed_to.unwrap_or(&column.name))
            });
            added || kept
        };
        let copied: Vec<String> = table
            .columns
            .iter()
            .filter(|column| exists(column))
            .map(|column| ident(&column.name))
            .collect();
        let copied = copied.join(", ");
        let scratch = format!("{REBUILT}{name}");
        rebuilds.push(create(table, &scratch, false));
        rebuilds.push(format!(
            "INSERT INTO {} ({copied}) SELECT {copied} FROM {};",
            ident(&scratch),
            ident(name)
        ));
        rebuilds.push(format!("DROP TABLE {};", ident(name)));
        rebuilds.push(format!(
            "ALTER TABLE {} RENAME TO {};",
            ident(&scratch),
            ident(name)
        ));
        rebuilds.extend(table.indexes.iter().map(|index| create_index(name, index)));
    }
    after.splice(drops..drops, rebuilds);

    let mut steps = Vec::new();
    if data.is_empty() {
        before.extend(after);
        if !before.is_empty() {
            steps.push(Step::Generated(before));
        }
        return steps;
    }
    if !before.is_empty() {
        steps.push(Step::Generated(before));
    }
    steps.extend(data);
    if !after.is_empty() {
        steps.push(Step::Generated(after));
    }
    steps
}

/// How PostgreSQL changes a column from one type to another.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Conversion {
    /// `column::type` runs: the types have a cast (which may still refuse a value).
    Cast,
    /// A known conversion that is not a cast, with the line that says what it assumes.
    Using { note: String, expression: String },
    /// No cast and no conversion Balise knows: the type cannot change in place.
    None,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Family {
    Json,
    Uuid,
    /// `integer` is the only one with a cast to and from `boolean`.
    Int {
        four_bytes: bool,
    },
    Float,
    Bool,
    Time,
    Timestamp,
    Date,
    Geography,
    /// `text`, and every type Balise does not list: all have a cast.
    Other,
}

fn family(sql: &str) -> Family {
    let sql = sql.trim();
    match sql {
        "jsonb" | "json" => Family::Json,
        "uuid" => Family::Uuid,
        "smallint" | "bigint" => Family::Int { four_bytes: false },
        "integer" => Family::Int { four_bytes: true },
        "double precision" | "real" => Family::Float,
        "boolean" => Family::Bool,
        "time" => Family::Time,
        "timestamptz" => Family::Timestamp,
        "date" => Family::Date,
        _ if sql.starts_with("geography") => Family::Geography,
        _ => Family::Other,
    }
}

/// What PostgreSQL needs to turn `column`, of type `from`, into `to`. Only the pairs that
/// were checked on PostgreSQL 19 with PostGIS to have no cast are `None`: a pair that is not
/// listed is a `Cast`, so correct code is never refused.
pub(crate) fn conversion(from: &str, to: &str, column: &str) -> Conversion {
    let (a, b) = (family(from), family(to));
    match (a, b) {
        (Family::Json, Family::Geography) => {
            let geojson = format!(
                "ST_SetSRID(ST_GeomFromGeoJSON(NULLIF({column}, 'null'::jsonb)::text), 4326)"
            );
            let expression = if to.starts_with("geography(MultiPolygon") {
                format!("ST_Multi({geojson})::{to}")
            } else {
                format!("{geojson}::{to}")
            };
            return Conversion::Using {
                note: "jsonb to geography: the column is read as GeoJSON".into(),
                expression,
            };
        }
        (Family::Geography, Family::Json) => {
            return Conversion::Using {
                note: "geography to jsonb: the column is written as GeoJSON".into(),
                expression: format!("ST_AsGeoJSON({column})::jsonb"),
            };
        }
        _ => {}
    }
    let cast = match (a, b) {
        (Family::Int { .. }, Family::Int { .. }) => true,
        _ if a == b => true,
        (Family::Other, _) | (_, Family::Other) => true,
        (Family::Int { .. }, Family::Float) | (Family::Float, Family::Int { .. }) => true,
        (Family::Json, Family::Int { .. } | Family::Float | Family::Bool) => true,
        (Family::Int { four_bytes: true }, Family::Bool)
        | (Family::Bool, Family::Int { four_bytes: true }) => true,
        (Family::Date, Family::Timestamp) | (Family::Timestamp, Family::Date | Family::Time) => {
            true
        }
        _ => false,
    };
    if cast {
        Conversion::Cast
    } else {
        Conversion::None
    }
}

/// What PostgreSQL does to change a column in place.
fn alter(
    table: &str,
    from: &SnapshotColumn,
    to: &SnapshotColumn,
    before: &mut Vec<String>,
    after: &mut Vec<String>,
) {
    let prefix = format!("ALTER TABLE {}", ident(table));
    let column = ident(&to.name);
    let check_changed = from.check != to.check || from.constraint != to.constraint;
    let key_changed = from.references != to.references || from.on_delete != to.on_delete;
    if from.check.is_some() && check_changed {
        before.push(format!(
            "{prefix} DROP CONSTRAINT {};",
            ident(&check_name(table, from))
        ));
    }
    if from.references.is_some() && key_changed {
        before.push(format!(
            "{prefix} DROP CONSTRAINT {};",
            ident(&constraint(table, &to.name, "fkey"))
        ));
    }
    if from.sql != to.sql {
        let (note, using) = match conversion(&from.sql, &to.sql, &column) {
            Conversion::Using { note, expression } => (format!("-- {note}\n"), expression),
            // No cast: the diff refuses it before this runs.
            Conversion::Cast | Conversion::None => (String::new(), format!("{column}::{}", to.sql)),
        };
        before.push(format!(
            "{note}{prefix} ALTER COLUMN {column} TYPE {} USING {using};",
            to.sql
        ));
    }
    if from.nullable && !to.nullable {
        after.push(format!("{prefix} ALTER COLUMN {column} SET NOT NULL;"));
    } else if !from.nullable && to.nullable {
        before.push(format!("{prefix} ALTER COLUMN {column} DROP NOT NULL;"));
    }
    if from.default != to.default {
        before.push(match &to.default {
            Some(default) => format!("{prefix} ALTER COLUMN {column} SET DEFAULT {default};"),
            None => format!("{prefix} ALTER COLUMN {column} DROP DEFAULT;"),
        });
    }
    if let Some(check) = to.check.as_ref().filter(|_| check_changed) {
        before.push(format!(
            "{prefix} ADD CONSTRAINT {} CHECK ({check});",
            ident(&check_name(table, to))
        ));
    }
    if let Some(references) = to.references.as_ref().filter(|_| key_changed) {
        before.push(format!(
            "{prefix} ADD CONSTRAINT {} FOREIGN KEY ({column}) REFERENCES {}{};",
            ident(&constraint(table, &to.name, "fkey")),
            ident(references),
            on_delete(to)
        ));
    }
}

/// Whether a column of the schema is a place or an area, which PostGIS holds.
fn uses_postgis(snapshot: &Snapshot) -> bool {
    snapshot
        .tables
        .iter()
        .flat_map(|table| &table.columns)
        .any(|column| column.sql.starts_with("geography("))
}

/// `CREATE INDEX`, or `CREATE UNIQUE INDEX` for a unique key.
fn create_index(table: &str, index: &Index) -> String {
    let unique = if index.unique { "UNIQUE " } else { "" };
    let columns: Vec<String> = index.columns.iter().map(|c| ident(c)).collect();
    let using = if index.gist { " USING GIST" } else { "" };
    let when = index
        .when
        .as_ref()
        .map(|when| format!(" WHERE {when}"))
        .unwrap_or_default();
    format!(
        "CREATE {unique}INDEX {} ON {}{using} ({}){when};",
        ident(&index.name),
        ident(table),
        columns.join(", ")
    )
}

/// ` ON DELETE CASCADE`, or nothing for `restrict`.
fn on_delete(column: &SnapshotColumn) -> String {
    match &column.on_delete {
        Some(rule) => format!(" ON DELETE {}", rule.to_uppercase()),
        None => String::new(),
    }
}

/// The name of a column's `CHECK`: the model's, or `orders_quantity_check`.
pub fn check_name(table: &str, column: &SnapshotColumn) -> String {
    named_check(table, &column.name, column.constraint.as_deref())
}

/// The name of the `CHECK` of `column`, given by the model or derived.
pub fn named_check(table: &str, column: &str, given: Option<&str>) -> String {
    given.map_or_else(|| constraint(table, column, "check"), str::to_string)
}

/// `CREATE TABLE`, under `name`: the table's own, or the one it is rebuilt under.
fn create(table: &SnapshotTable, name: &str, postgres: bool) -> String {
    let columns: Vec<String> = table
        .columns
        .iter()
        .enumerate()
        .map(|(i, column)| format!("    {}", definition(&table.name, column, i == 0, postgres)))
        .collect();
    format!(
        "CREATE TABLE {} (\n{}\n);",
        ident(name),
        columns.join(",\n")
    )
}

/// A column as `CREATE TABLE` and `ADD COLUMN` declare it, its constraints named after
/// `table` so that a later migration can drop them.
fn definition(table: &str, column: &SnapshotColumn, primary: bool, postgres: bool) -> String {
    let mut out = format!("{} {}", ident(&column.name), column.sql);
    if primary {
        out.push_str(if postgres {
            " PRIMARY KEY"
        } else {
            " NOT NULL PRIMARY KEY"
        });
    } else if !column.nullable {
        out.push_str(" NOT NULL");
    }
    if let Some(default) = &column.default {
        out.push_str(&format!(" DEFAULT {default}"));
    }
    if let Some(check) = &column.check {
        out.push_str(&format!(
            " CONSTRAINT {} CHECK ({check})",
            ident(&check_name(table, column))
        ));
    }
    if let Some(references) = &column.references {
        out.push_str(&format!(
            " CONSTRAINT {} REFERENCES {}{}",
            ident(&constraint(table, &column.name, "fkey")),
            ident(references),
            on_delete(column)
        ));
    }
    out
}

/// The name of a column's constraint, as PostgreSQL would choose it: `orders_shop_id_fkey`.
pub fn constraint(table: &str, column: &str, kind: &str) -> String {
    format!("{table}_{column}_{kind}")
}

/// The constraints a column has, by kind.
fn constraints(column: &SnapshotColumn) -> [(&'static str, bool); 2] {
    [
        // A check named by the model keeps its name.
        (
            "check",
            column.check.is_some() && column.constraint.is_none(),
        ),
        ("fkey", column.references.is_some()),
    ]
}

fn rename_constraint(table: &str, from: &str, to: &str) -> String {
    format!(
        "ALTER TABLE {} RENAME CONSTRAINT {} TO {};",
        ident(table),
        ident(from),
        ident(to)
    )
}

/// Comment placed above `DROP TABLE` for Balise's own tables.
const INTERNAL_DROP_NOTE: &str =
    "-- internal table of Balise; any remaining rows (such as unsent mail) are dropped";

/// The prefix of the table SQLite fills when it rebuilds one: `_balise_new_orders`.
pub(crate) const REBUILT: &str = "_balise_new_";

/// A table or column name as SQL reads it: quoted only when it is a keyword of PostgreSQL or
/// SQLite, or not plain lowercase, so that migrations stay as readable as hand-written SQL.
pub fn ident(name: &str) -> String {
    let plain = name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if plain && KEYWORDS.binary_search(&name).is_err() {
        name.to_string()
    } else {
        format!("\"{}\"", name.replace('"', "\"\""))
    }
}

/// The reserved words of PostgreSQL and the keywords of SQLite, sorted.
const KEYWORDS: &[&str] = &[
    "abort",
    "action",
    "add",
    "after",
    "all",
    "alter",
    "analyse",
    "analyze",
    "and",
    "any",
    "array",
    "as",
    "asc",
    "asymmetric",
    "attach",
    "authorization",
    "autoincrement",
    "before",
    "begin",
    "between",
    "binary",
    "both",
    "by",
    "cascade",
    "case",
    "cast",
    "check",
    "collate",
    "column",
    "commit",
    "concurrently",
    "conflict",
    "constraint",
    "create",
    "cross",
    "current_catalog",
    "current_date",
    "current_role",
    "current_schema",
    "current_time",
    "current_timestamp",
    "current_user",
    "database",
    "default",
    "deferrable",
    "deferred",
    "delete",
    "desc",
    "detach",
    "distinct",
    "do",
    "drop",
    "each",
    "else",
    "end",
    "escape",
    "except",
    "exclusive",
    "exists",
    "explain",
    "fail",
    "false",
    "fetch",
    "for",
    "foreign",
    "freeze",
    "from",
    "full",
    "glob",
    "grant",
    "group",
    "having",
    "if",
    "ignore",
    "ilike",
    "immediate",
    "in",
    "index",
    "indexed",
    "initially",
    "inner",
    "insert",
    "instead",
    "intersect",
    "into",
    "is",
    "isnull",
    "join",
    "key",
    "lateral",
    "leading",
    "left",
    "like",
    "limit",
    "localtime",
    "localtimestamp",
    "match",
    "natural",
    "no",
    "not",
    "notnull",
    "null",
    "of",
    "offset",
    "on",
    "only",
    "or",
    "order",
    "outer",
    "overlaps",
    "placing",
    "plan",
    "pragma",
    "primary",
    "query",
    "raise",
    "recursive",
    "references",
    "regexp",
    "reindex",
    "release",
    "rename",
    "replace",
    "restrict",
    "returning",
    "right",
    "rollback",
    "row",
    "savepoint",
    "select",
    "session_user",
    "set",
    "similar",
    "some",
    "symmetric",
    "table",
    "tablesample",
    "temp",
    "temporary",
    "then",
    "to",
    "trailing",
    "transaction",
    "trigger",
    "true",
    "union",
    "unique",
    "update",
    "user",
    "using",
    "vacuum",
    "values",
    "variadic",
    "verbose",
    "view",
    "virtual",
    "when",
    "where",
    "window",
    "with",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keywords_are_sorted() {
        assert!(KEYWORDS.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn only_keywords_and_unusual_names_are_quoted() {
        assert_eq!(ident("orders"), "orders");
        assert_eq!(ident("shop_id"), "shop_id");
        assert_eq!(ident("order"), "\"order\"");
        assert_eq!(ident("user"), "\"user\"");
        assert_eq!(ident("Mixed"), "\"Mixed\"");
        assert_eq!(ident("2fa"), "\"2fa\"");
    }
}

#[cfg(test)]
mod migration_tests {
    use super::*;
    use crate::diff::{Decision, diff};

    fn column(name: &str, sql: &str) -> SnapshotColumn {
        SnapshotColumn {
            name: name.into(),
            sql: sql.into(),
            nullable: false,
            check: None,
            constraint: None,
            default: None,
            references: None,
            on_delete: None,
        }
    }

    fn table(name: &str, columns: Vec<SnapshotColumn>) -> SnapshotTable {
        SnapshotTable {
            name: name.into(),
            columns,
            indexes: Vec::new(),
        }
    }

    fn render(steps: &[Step]) -> String {
        steps
            .iter()
            .map(|step| match step {
                Step::Generated(statements) => statements.join("\n"),
                Step::Data(column) => format!("-- data: {column}"),
                Step::Moved(name) => format!("-- before drop: {name}"),
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// The SQL from `before` to `after`, with `decisions`, for `before`'s engine.
    fn migrate(before: &Snapshot, after: &Snapshot, decisions: &[&str]) -> String {
        let decisions: Vec<Decision> = decisions
            .iter()
            .map(|d| match d.split_once(' ') {
                Some(("drop", name)) => Decision::Drop(name.into()),
                _ => Decision::parse("--rename", d).unwrap(),
            })
            .collect();
        let diff = diff(before, after, &decisions).unwrap();
        assert!(diff.unused.is_empty(), "{:?}", diff.unused);
        render(&steps(&diff.changes, before, after))
    }

    fn retyped(from: &str, to: &str) -> String {
        let before = Snapshot {
            engine: Engine::Postgres,
            tables: vec![table("properties", vec![column("outline", from)])],
        };
        let after = Snapshot {
            engine: Engine::Postgres,
            tables: vec![table("properties", vec![column("outline", to)])],
        };
        migrate(&before, &after, &[])
    }

    #[test]
    fn jsonb_becomes_geography_as_geojson() {
        let polygon = retyped("jsonb", "geography(MultiPolygon,4326)");
        assert!(
            polygon.ends_with(
                "-- jsonb to geography: the column is read as GeoJSON\n\
             ALTER TABLE properties ALTER COLUMN outline TYPE geography(MultiPolygon,4326) USING ST_Multi(ST_SetSRID(ST_GeomFromGeoJSON(NULLIF(outline, 'null'::jsonb)::text), 4326))::geography(MultiPolygon,4326);"
            ),
            "{polygon}"
        );
        let point = retyped("jsonb", "geography(Point,4326)");
        assert!(
            point.contains("USING ST_SetSRID(ST_GeomFromGeoJSON("),
            "{point}"
        );
        assert!(!point.contains("ST_Multi"), "{point}");
        let back = retyped("geography(Point,4326)", "jsonb");
        assert!(back.contains("-- geography to jsonb"), "{back}");
        assert!(
            back.ends_with("USING ST_AsGeoJSON(outline)::jsonb;"),
            "{back}"
        );
    }

    #[test]
    fn a_type_with_a_cast_keeps_the_plain_cast() {
        assert_eq!(
            retyped("integer", "bigint"),
            "ALTER TABLE properties ALTER COLUMN outline TYPE bigint USING outline::bigint;"
        );
        assert!(retyped("text", "geography(Point,4326)").ends_with(
            "ALTER TABLE properties ALTER COLUMN outline TYPE geography(Point,4326) USING outline::geography(Point,4326);"
        ));
        assert_eq!(conversion("uuid", "integer", "c"), Conversion::None);
        assert_eq!(conversion("smallint", "bigint", "c"), Conversion::Cast);
        assert_eq!(conversion("bigint", "boolean", "c"), Conversion::None);
        assert_eq!(conversion("integer", "boolean", "c"), Conversion::Cast);
    }

    #[test]
    fn the_draft_of_a_conversion_is_stable_across_rewrites() {
        let first = retyped("jsonb", "geography(MultiPolygon,4326)");
        assert_eq!(first, retyped("jsonb", "geography(MultiPolygon,4326)"));
    }

    /// `orders` gains a unique key, an index renamed with its table, a required column with a
    /// default, and a foreign key that cascades.
    fn keys_change(engine: Engine) -> String {
        let (id, text) = match engine {
            Engine::Postgres => ("uuid", "text"),
            Engine::Sqlite => ("BLOB", "TEXT"),
        };
        let shop = SnapshotColumn {
            references: Some("shops".into()),
            ..column("shop_id", id)
        };
        let before = Snapshot {
            engine,
            tables: vec![
                table("shops", vec![column("id", id)]),
                SnapshotTable {
                    indexes: vec![Index::new("orders", vec!["shop_id".into()], false)],
                    ..table(
                        "orders",
                        vec![column("id", id), shop.clone(), column("reference", text)],
                    )
                },
            ],
        };
        let after = Snapshot {
            engine,
            tables: vec![
                table("shops", vec![column("id", id)]),
                SnapshotTable {
                    indexes: vec![
                        Index::new("purchases", vec!["reference".into()], true),
                        Index::new("purchases", vec!["shop_id".into()], false),
                    ],
                    ..table(
                        "purchases",
                        vec![
                            column("id", id),
                            SnapshotColumn {
                                on_delete: Some("cascade".into()),
                                ..shop
                            },
                            column("reference", text),
                            SnapshotColumn {
                                default: Some("'pending'".into()),
                                ..column("status", text)
                            },
                        ],
                    )
                },
            ],
        };
        migrate(&before, &after, &["orders=purchases"])
    }

    #[test]
    fn keys_follow_their_table_on_postgres() {
        assert_eq!(
            keys_change(Engine::Postgres),
            "ALTER TABLE orders RENAME TO purchases;
ALTER TABLE purchases RENAME CONSTRAINT orders_pkey TO purchases_pkey;
ALTER TABLE purchases RENAME CONSTRAINT orders_shop_id_fkey TO purchases_shop_id_fkey;
ALTER TABLE purchases ADD COLUMN status text NOT NULL DEFAULT 'pending';
ALTER TABLE purchases DROP CONSTRAINT purchases_shop_id_fkey;
ALTER TABLE purchases ADD CONSTRAINT purchases_shop_id_fkey FOREIGN KEY (shop_id) REFERENCES shops ON DELETE CASCADE;
ALTER INDEX orders_shop_id_idx RENAME TO purchases_shop_id_idx;
CREATE UNIQUE INDEX purchases_reference_key ON purchases (reference);"
        );
    }

    #[test]
    fn sqlite_rebuilds_a_table_with_its_keys() {
        assert_eq!(
            keys_change(Engine::Sqlite),
            "ALTER TABLE orders RENAME TO purchases;
CREATE TABLE _balise_new_purchases (
    id BLOB NOT NULL PRIMARY KEY,
    shop_id BLOB NOT NULL CONSTRAINT purchases_shop_id_fkey REFERENCES shops ON DELETE CASCADE,
    reference TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending'
);
INSERT INTO _balise_new_purchases (id, shop_id, reference) SELECT id, shop_id, reference FROM purchases;
DROP TABLE purchases;
ALTER TABLE _balise_new_purchases RENAME TO purchases;
CREATE UNIQUE INDEX purchases_reference_key ON purchases (reference);
CREATE INDEX purchases_shop_id_idx ON purchases (shop_id);"
        );
    }

    /// `shops` and `orders`; then `orders` gains a required `status`, loses `note`, and its
    /// `quantity` becomes an optional `count`.
    fn columns_change(engine: Engine) -> [String; 2] {
        let (uuid, text, int) = match engine {
            Engine::Postgres => ("uuid", "text", "bigint"),
            Engine::Sqlite => ("BLOB", "TEXT", "INTEGER"),
        };
        let shop = SnapshotColumn {
            references: Some("shops".into()),
            ..column("shop_id", uuid)
        };
        let shops = table("shops", vec![column("id", uuid), column("name", text)]);
        let before = Snapshot {
            engine,
            tables: vec![
                table(
                    "orders",
                    vec![
                        column("id", uuid),
                        shop.clone(),
                        SnapshotColumn {
                            check: Some("quantity >= 0".into()),
                            ..column("quantity", int)
                        },
                        SnapshotColumn {
                            nullable: true,
                            ..column("note", text)
                        },
                    ],
                ),
                shops.clone(),
            ],
        };
        let after = Snapshot {
            engine,
            tables: vec![
                table(
                    "orders",
                    vec![
                        column("id", uuid),
                        shop,
                        SnapshotColumn {
                            nullable: true,
                            check: Some("count >= 0".into()),
                            ..column("count", int)
                        },
                        SnapshotColumn {
                            check: Some("status IN ('pending', 'paid')".into()),
                            ..column("status", text)
                        },
                    ],
                ),
                shops,
            ],
        };
        [
            migrate(&Snapshot::empty(engine), &before, &[]),
            migrate(
                &before,
                &after,
                &["orders.quantity=count", "drop orders.note"],
            ),
        ]
    }

    /// `orders` becomes `purchases`, without its shop, with a narrower `status` and `total`;
    /// `shops` goes.
    fn tables_change(engine: Engine) -> String {
        let (uuid, text, int, small) = match engine {
            Engine::Postgres => ("uuid", "text", "bigint", "integer"),
            Engine::Sqlite => ("BLOB", "TEXT", "INTEGER", "INTEGER"),
        };
        let status = |values: &str| SnapshotColumn {
            check: Some(format!("status IN ({values})")),
            ..column("status", text)
        };
        let before = Snapshot {
            engine,
            tables: vec![
                table(
                    "orders",
                    vec![
                        column("id", uuid),
                        SnapshotColumn {
                            references: Some("shops".into()),
                            ..column("shop_id", uuid)
                        },
                        status("'a', 'b'"),
                        column("total", int),
                    ],
                ),
                table("shops", vec![column("id", uuid)]),
            ],
        };
        let after = Snapshot {
            engine,
            tables: vec![table(
                "purchases",
                vec![column("id", uuid), status("'a'"), column("total", small)],
            )],
        };
        migrate(&before, &after, &["orders=purchases"])
    }

    // Both checked on PostgreSQL 18 and SQLite 3, with rows kept.

    #[test]
    fn postgres_alters_in_place() {
        let [created, changed] = columns_change(Engine::Postgres);
        assert_eq!(
            created,
            "\
CREATE TABLE shops (
    id uuid PRIMARY KEY,
    name text NOT NULL
);
CREATE TABLE orders (
    id uuid PRIMARY KEY,
    shop_id uuid NOT NULL CONSTRAINT orders_shop_id_fkey REFERENCES shops,
    quantity bigint NOT NULL CONSTRAINT orders_quantity_check CHECK (quantity >= 0),
    note text
);"
        );
        assert_eq!(
            changed,
            "\
ALTER TABLE orders RENAME COLUMN quantity TO count;
ALTER TABLE orders RENAME CONSTRAINT orders_quantity_check TO orders_count_check;
ALTER TABLE orders ADD COLUMN status text CONSTRAINT orders_status_check CHECK (status IN ('pending', 'paid'));
ALTER TABLE orders ALTER COLUMN count DROP NOT NULL;

-- data: orders.status

-- before drop: orders.note

ALTER TABLE orders ALTER COLUMN status SET NOT NULL;
ALTER TABLE orders DROP COLUMN note;"
        );
        assert_eq!(
            tables_change(Engine::Postgres),
            "\
ALTER TABLE orders RENAME TO purchases;
ALTER TABLE purchases RENAME CONSTRAINT orders_pkey TO purchases_pkey;
ALTER TABLE purchases RENAME CONSTRAINT orders_shop_id_fkey TO purchases_shop_id_fkey;
ALTER TABLE purchases RENAME CONSTRAINT orders_status_check TO purchases_status_check;
ALTER TABLE purchases DROP CONSTRAINT purchases_status_check;
ALTER TABLE purchases ADD CONSTRAINT purchases_status_check CHECK (status IN ('a'));
ALTER TABLE purchases ALTER COLUMN total TYPE integer USING total::integer;

-- before drop: purchases.shop_id

-- before drop: shops

ALTER TABLE purchases DROP COLUMN shop_id;
DROP TABLE shops;"
        );
    }

    #[test]
    fn sqlite_rebuilds_the_table() {
        let [created, changed] = columns_change(Engine::Sqlite);
        assert!(
            created.contains("    id BLOB NOT NULL PRIMARY KEY,\n"),
            "{created}"
        );
        assert_eq!(
            changed,
            "\
ALTER TABLE orders RENAME COLUMN quantity TO count;
ALTER TABLE orders ADD COLUMN status TEXT CONSTRAINT orders_status_check CHECK (status IN ('pending', 'paid'));

-- data: orders.status

-- before drop: orders.note

CREATE TABLE _balise_new_orders (
    id BLOB NOT NULL PRIMARY KEY,
    shop_id BLOB NOT NULL CONSTRAINT orders_shop_id_fkey REFERENCES shops,
    count INTEGER CONSTRAINT orders_count_check CHECK (count >= 0),
    status TEXT NOT NULL CONSTRAINT orders_status_check CHECK (status IN ('pending', 'paid'))
);
INSERT INTO _balise_new_orders (id, shop_id, count, status) SELECT id, shop_id, count, status FROM orders;
DROP TABLE orders;
ALTER TABLE _balise_new_orders RENAME TO orders;"
        );
        assert_eq!(
            tables_change(Engine::Sqlite),
            "\
ALTER TABLE orders RENAME TO purchases;

-- before drop: purchases.shop_id

-- before drop: shops

CREATE TABLE _balise_new_purchases (
    id BLOB NOT NULL PRIMARY KEY,
    status TEXT NOT NULL CONSTRAINT purchases_status_check CHECK (status IN ('a')),
    total INTEGER NOT NULL
);
INSERT INTO _balise_new_purchases (id, status, total) SELECT id, status, total FROM purchases;
DROP TABLE purchases;
ALTER TABLE _balise_new_purchases RENAME TO purchases;
DROP TABLE shops;"
        );
    }

    #[test]
    fn dropping_a_balise_table_has_a_comment_and_no_moved_step() {
        for engine in [Engine::Postgres, Engine::Sqlite] {
            let id = match engine {
                Engine::Postgres => "uuid",
                Engine::Sqlite => "BLOB",
            };
            let before = Snapshot {
                engine,
                tables: vec![table("balise_outbox", vec![column("id", id)])],
            };
            let after = Snapshot::empty(engine);
            let internal = diff(&before, &after, &[]).unwrap();
            let generated = steps(&internal.changes, &before, &after);
            assert!(
                !generated.iter().any(|step| matches!(step, Step::Moved(_))),
                "{generated:?}"
            );
            assert_eq!(
                render(&generated),
                "-- internal table of Balise; any remaining rows (such as unsent mail) are dropped\nDROP TABLE balise_outbox;"
            );

            // An application table still gets its `-- before drop:` step and no internal note.
            let app_before = Snapshot {
                engine,
                tables: vec![table("shops", vec![column("id", id)])],
            };
            let app_diff = diff(&app_before, &after, &[]).unwrap();
            let app_steps = steps(&app_diff.changes, &app_before, &after);
            assert!(
                app_steps
                    .iter()
                    .any(|step| matches!(step, Step::Moved(name) if name == "shops")),
                "{app_steps:?}"
            );
            assert_eq!(
                render(&app_steps),
                "-- before drop: shops\n\nDROP TABLE shops;"
            );
        }

        // On SQLite, a table rebuild stays before the internal drop and its comment.
        let before = Snapshot {
            engine: Engine::Sqlite,
            tables: vec![
                table("shops", vec![column("id", "BLOB"), column("note", "TEXT")]),
                table("balise_outbox", vec![column("id", "BLOB")]),
            ],
        };
        let after = Snapshot {
            engine: Engine::Sqlite,
            tables: vec![table("shops", vec![column("id", "BLOB")])],
        };
        let sql = migrate(&before, &after, &[]);
        let rename = sql
            .find("ALTER TABLE _balise_new_shops RENAME TO shops;")
            .unwrap();
        let comment = sql
            .find("-- internal table of Balise; any remaining rows (such as unsent mail) are dropped\nDROP TABLE balise_outbox;")
            .unwrap();
        assert!(rename < comment, "{sql}");
    }

    #[test]
    fn a_partial_key_is_created_with_its_condition_on_both_engines() {
        for (engine, id, boolean, when) in [
            (Engine::Postgres, "uuid", "boolean", "is_cover = true"),
            (Engine::Sqlite, "BLOB", "INTEGER", "is_cover = 1"),
        ] {
            let after = Snapshot {
                engine,
                tables: vec![SnapshotTable {
                    indexes: vec![Index::keyed(
                        "photos",
                        vec!["property_id".into()],
                        true,
                        Some(when.into()),
                    )],
                    ..table(
                        "photos",
                        vec![
                            column("id", id),
                            column("property_id", id),
                            column("is_cover", boolean),
                        ],
                    )
                }],
            };
            let before = Snapshot::empty(engine);
            let text = migrate(&before, &after, &[]);
            assert!(
                text.contains(&format!(
                    "CREATE UNIQUE INDEX photos_property_id_when_is_cover_{}_key ON photos (property_id) WHERE {when};",
                    if engine == Engine::Postgres { "true" } else { "1" }
                )),
                "{text}"
            );
        }
    }
}
