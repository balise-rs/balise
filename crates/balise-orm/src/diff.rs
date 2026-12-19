//! What changed between two schemas: the last migration's and the models'. A diff never
//! guesses a rename: a name that disappears while another of the same type appears is a
//! question, answered by a decision (`--rename`, `--drop`), never by a prompt.

// In dev commands only: the size of an `Event` costs nothing there.
#![allow(clippy::result_large_err)]

use balise_core::error_codes::{DB0005, DB0010, DB0057};
use balise_core::event::{Event, Level};

use crate::schema::Engine;
use crate::schema::Index;
use crate::snapshot::{Snapshot, SnapshotColumn, SnapshotTable};
use crate::sql::{Conversion, conversion, ident};

/// Whether a table is one of Balise's own (`balise_*`), not an application model.
pub fn is_internal(table: &str) -> bool {
    table.starts_with("balise_")
}

/// A decision about a name that the last migration has and the models no longer have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// `orders.contact=email`, or `contacts=customers` for a table.
    Rename { from: String, to: String },
    /// `orders.contact`, or `contacts` for a table.
    Drop(String),
}

impl Decision {
    /// Reads the value of `--rename` or `--drop`.
    pub fn parse(option: &str, value: &str) -> Option<Decision> {
        let name = |text: &str| {
            !text.is_empty() && !text.contains(['=', ' ']) && text.split('.').count() <= 2
        };
        match option {
            "--rename" => {
                let (from, to) = value.split_once('=')?;
                (name(from) && name(to) && !to.contains('.')).then(|| Decision::Rename {
                    from: from.to_string(),
                    to: to.to_string(),
                })
            }
            "--drop" => name(value).then(|| Decision::Drop(value.to_string())),
            _ => None,
        }
    }

    /// As it is given: `--rename orders.contact=email`.
    pub fn option(&self) -> String {
        match self {
            Decision::Rename { from, to } => format!("--rename {from}={to}"),
            Decision::Drop(name) => format!("--drop {name}"),
        }
    }
}

/// A change of the schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    CreateTable(SnapshotTable),
    DropTable(String),
    RenameTable {
        from: String,
        to: String,
    },
    /// A column of a table that exists.
    AddColumn {
        table: String,
        column: SnapshotColumn,
    },
    DropColumn {
        table: String,
        column: String,
    },
    /// `table` is the new name of the table.
    RenameColumn {
        table: String,
        from: String,
        to: String,
    },
    /// The column under its new name, before and after.
    AlterColumn {
        table: String,
        from: SnapshotColumn,
        to: SnapshotColumn,
    },
    /// A unique key or an index of a table that exists.
    AddIndex {
        table: String,
        index: Index,
    },
    DropIndex {
        table: String,
        index: Index,
    },
    /// The same key, named after a table or a column renamed.
    RenameIndex {
        table: String,
        from: Index,
        to: Index,
    },
}

impl Change {
    /// One line: ``add column `orders.note` ``.
    pub fn summary(&self) -> String {
        match self {
            Change::CreateTable(table) => format!("create table `{}`", table.name),
            Change::DropTable(table) => format!("drop table `{table}`"),
            Change::RenameTable { from, to } => format!("rename table `{from}` to `{to}`"),
            Change::AddColumn { table, column } => {
                let required = if column.nullable { "" } else { ", required" };
                format!("add column `{table}.{}`{required}", column.name)
            }
            Change::DropColumn { table, column } => format!("drop column `{table}.{column}`"),
            Change::RenameColumn { table, from, to } => {
                format!("rename column `{table}.{from}` to `{to}`")
            }
            Change::AlterColumn { table, from, to } => {
                let mut what = Vec::new();
                if from.sql != to.sql {
                    what.push(format!("type `{}` to `{}`", from.sql, to.sql));
                }
                if from.nullable != to.nullable {
                    what.push(
                        if to.nullable {
                            "now optional"
                        } else {
                            "now required"
                        }
                        .into(),
                    );
                }
                if from.check != to.check {
                    what.push(match &to.check {
                        Some(check) => format!("CHECK ({check})"),
                        None => "no CHECK".into(),
                    });
                }
                if from.references != to.references {
                    what.push(match &to.references {
                        Some(table) => format!("refers to `{table}`"),
                        None => "refers to no table".into(),
                    });
                }
                if from.on_delete != to.on_delete {
                    let rule = to.on_delete.as_deref().unwrap_or("restrict");
                    what.push(format!("on delete {rule}"));
                }
                if from.default != to.default {
                    what.push(match &to.default {
                        Some(default) => format!("DEFAULT {default}"),
                        None => "no DEFAULT".into(),
                    });
                }
                if from.constraint != to.constraint && from.check == to.check {
                    what.push("CHECK renamed".into());
                }
                format!("change column `{table}.{}`: {}", to.name, what.join(", "))
            }
            Change::AddIndex { index, .. } => {
                let when = index
                    .when
                    .as_ref()
                    .map(|when| format!(" where {when}"))
                    .unwrap_or_default();
                format!(
                    "add {} `{}` ({}){when}",
                    kind(index),
                    index.name,
                    index.columns.join(", ")
                )
            }
            Change::DropIndex { index, .. } => format!("drop {} `{}`", kind(index), index.name),
            Change::RenameIndex { from, to, .. } => {
                format!("rename {} `{}` to `{}`", kind(to), from.name, to.name)
            }
        }
    }

    /// Whether the version running during a deploy fails once it is applied: it no longer
    /// finds a name, writes a row without a required value, or a value the type refuses.
    /// Dropping one of Balise's own tables (`balise_*`) is not breaking: it leaves with the
    /// module or feature that owned it.
    pub fn breaking(&self) -> bool {
        match self {
            Change::CreateTable(_) => false,
            // The running version inserts rows without it: the default fills it.
            Change::AddColumn { column, .. } => !column.nullable && column.default.is_none(),
            // The running version may write a row that the key refuses.
            Change::AddIndex { index, .. } => index.unique,
            Change::DropIndex { .. } | Change::RenameIndex { .. } => false,
            Change::AlterColumn { from, to, .. } => {
                (from.sql != to.sql && !wider(&from.sql, &to.sql))
                    || (from.nullable && !to.nullable)
                    || (from.check != to.check
                        && !looser(from.check.as_deref(), to.check.as_deref()))
                    || (from.references != to.references && to.references.is_some())
            }
            Change::DropTable(table) => !is_internal(table),
            Change::RenameTable { .. }
            | Change::DropColumn { .. }
            | Change::RenameColumn { .. } => true,
        }
    }

    /// The column whose existing rows need a value written by hand: `orders.category`.
    pub fn data_step(&self) -> Option<String> {
        match self {
            Change::AddColumn { table, column } if !column.nullable && column.default.is_none() => {
                Some(format!("{table}.{}", column.name))
            }
            Change::AlterColumn { table, from, to } if from.nullable && !to.nullable => {
                Some(format!("{table}.{}", to.name))
            }
            _ => None,
        }
    }

    /// A name for a migration that starts with this change: `add_orders_note`.
    pub fn slug(&self) -> String {
        match self {
            Change::CreateTable(table) => format!("create_{}", table.name),
            Change::DropTable(table) => format!("drop_{table}"),
            Change::RenameTable { from, .. } => format!("rename_{from}"),
            Change::AddColumn { table, column } => format!("add_{table}_{}", column.name),
            Change::DropColumn { table, column } => format!("drop_{table}_{column}"),
            Change::RenameColumn { table, from, .. } => format!("rename_{table}_{from}"),
            Change::AlterColumn { table, to, .. } => format!("change_{table}_{}", to.name),
            Change::AddIndex { index, .. } => format!("add_{}", index.name),
            Change::DropIndex { index, .. } => format!("drop_{}", index.name),
            Change::RenameIndex { from, .. } => format!("rename_{}", from.name),
        }
    }
}

fn kind(index: &Index) -> &'static str {
    match (index.unique, index.when.is_some()) {
        (true, true) => "partial unique key",
        (true, false) => "unique key",
        (false, true) => "partial index",
        (false, false) => "index",
    }
}

/// `text` with the whole word `from` replaced by `to`: a column renamed in a `CHECK`.
pub(crate) fn replace_word(text: &str, from: &str, to: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    while let Some(at) = rest.find(from) {
        let before = rest[..at].chars().last().or_else(|| out.chars().last());
        let after = rest[at + from.len()..].chars().next();
        out.push_str(&rest[..at]);
        if before.is_some_and(word) || after.is_some_and(word) {
            out.push_str(from);
        } else {
            out.push_str(to);
        }
        rest = &rest[at + from.len()..];
    }
    out.push_str(rest);
    out
}

/// An integer type for a larger one: every value still fits.
fn wider(from: &str, to: &str) -> bool {
    const INTEGERS: [&str; 3] = ["smallint", "integer", "bigint"];
    let rank = |sql| INTEGERS.iter().position(|i| *i == sql);
    matches!((rank(from), rank(to)), (Some(a), Some(b)) if a < b)
}

/// A `CHECK` that accepts every value the previous one did: none, or more enum values.
fn looser(from: Option<&str>, to: Option<&str>) -> bool {
    let values = |check: &str| -> Option<Vec<String>> {
        let (column, list) = check.split_once(" IN (")?;
        let list = list.strip_suffix(')')?;
        let mut values: Vec<String> = list.split(", ").map(str::to_string).collect();
        values.push(column.to_string());
        Some(values)
    };
    match (from, to) {
        (_, None) => true,
        (None, Some(_)) => false,
        (Some(from), Some(to)) => match (values(from), values(to)) {
            (Some(from), Some(to)) => from.iter().all(|value| to.contains(value)),
            _ => false,
        },
    }
}

/// The changes from `old` to `new`, and the decisions that matched none.
#[derive(Debug)]
pub struct Diff {
    pub changes: Vec<Change>,
    pub unused: Vec<Decision>,
}

/// Why there is no diff, and the decisions that matched nothing, which may be why.
#[derive(Debug)]
pub struct Refused {
    pub event: Event,
    pub unused: Vec<Decision>,
}

/// What changes from `old`, the last migration's schema, to `new`, the models', with the
/// `decisions` given for names that disappear.
pub fn diff(old: &Snapshot, new: &Snapshot, decisions: &[Decision]) -> Result<Diff, Refused> {
    if old.engine != new.engine {
        return Err(Refused {
            event: Event::coded(
                Level::Error,
                DB0010,
                &[("old", old.engine.name()), ("new", new.engine.name())],
            ),
            unused: Vec::new(),
        });
    }
    let mut used = vec![false; decisions.len()];
    // The first question, asked once every decision is matched.
    let mut ambiguous: Option<Event> = None;

    // Tables renamed, then those that disappear or appear.
    let mut renamed: Vec<(&str, &str)> = Vec::new();
    for (i, decision) in decisions.iter().enumerate() {
        if let Decision::Rename { from, to } = decision
            && !from.contains('.')
            && old.table(from).is_some()
            && new.table(from).is_none()
            && new.table(to).is_some()
            && old.table(to).is_none()
        {
            renamed.push((from, to));
            used[i] = true;
        }
    }
    let new_name = |name: &str| -> Option<String> {
        match renamed.iter().find(|(from, _)| *from == name) {
            Some((_, to)) => Some(to.to_string()),
            None => new.table(name).map(|_| name.to_string()),
        }
    };
    let removed: Vec<&SnapshotTable> = old
        .tables
        .iter()
        .filter(|table| new_name(&table.name).is_none())
        .collect();
    let added: Vec<&SnapshotTable> = new
        .tables
        .iter()
        .filter(|table| {
            old.table(&table.name).is_none() && !renamed.iter().any(|(_, to)| *to == table.name)
        })
        .collect();
    let mut dropped_tables = Vec::new();
    for table in &removed {
        match position(decisions, |d| *d == Decision::Drop(table.name.clone())) {
            Some(i) => used[i] = true,
            // Balise's own tables never rename to or from an application table.
            None if !is_internal(&table.name) => {
                if let Some(other) = added.iter().find(|other| !is_internal(&other.name)) {
                    let other = &other.name;
                    ambiguous.get_or_insert_with(|| {
                        ambiguity(
                            &format!("the table `{}`", table.name),
                            &format!("the table `{other}`"),
                            &format!("{}={other}", table.name),
                            &table.name,
                        )
                    });
                }
            }
            None => {}
        }
        dropped_tables.push(table.name.clone());
    }

    let mut changes = Vec::new();
    for (from, to) in &renamed {
        changes.push(Change::RenameTable {
            from: from.to_string(),
            to: to.to_string(),
        });
    }

    // The columns of each table kept.
    let mut column_renames = Vec::new();
    let mut adds = Vec::new();
    let mut alters = Vec::new();
    let mut drops = Vec::new();
    let mut index_changes = Vec::new();
    for old_table in &old.tables {
        let Some(name) = new_name(&old_table.name) else {
            continue;
        };
        let new_table = new.table(&name).expect("kept");
        // A column is named with the table's old name or its new one.
        let path = |table: &str| table == old_table.name || table == name;
        let mut renamed_columns: Vec<(&str, &str)> = Vec::new();
        for (i, decision) in decisions.iter().enumerate() {
            if let Decision::Rename { from, to } = decision
                && let Some((table, column)) = from.split_once('.')
                && path(table)
                && column_of(old_table, column).is_some()
                && column_of(new_table, column).is_none()
                && column_of(new_table, to).is_some()
                && column_of(old_table, to).is_none()
            {
                renamed_columns.push((column, to));
                used[i] = true;
            }
        }
        let new_column = |column: &str| -> Option<&str> {
            match renamed_columns.iter().find(|(from, _)| *from == column) {
                Some((_, to)) => Some(to),
                None => column_of(new_table, column).map(|c| c.name.as_str()),
            }
        };
        let gone: Vec<&SnapshotColumn> = old_table
            .columns
            .iter()
            .filter(|column| new_column(&column.name).is_none())
            .collect();
        let appeared: Vec<&SnapshotColumn> = new_table
            .columns
            .iter()
            .filter(|column| {
                column_of(old_table, &column.name).is_none()
                    && !renamed_columns.iter().any(|(_, to)| *to == column.name)
            })
            .collect();
        for column in &gone {
            let decided = position(decisions, |d| match d {
                Decision::Drop(path_) => path_
                    .split_once('.')
                    .is_some_and(|(table, c)| path(table) && c == column.name),
                _ => false,
            });
            match decided {
                Some(i) => used[i] = true,
                None => {
                    if let Some(other) = appeared.iter().find(|other| other.sql == column.sql) {
                        ambiguous.get_or_insert_with(|| {
                            ambiguity(
                                &format!("`{name}.{}`", column.name),
                                &format!("`{name}.{}`", other.name),
                                &format!("{name}.{}={}", column.name, other.name),
                                &format!("{name}.{}", column.name),
                            )
                        });
                    }
                }
            }
            drops.push(Change::DropColumn {
                table: name.clone(),
                column: column.name.clone(),
            });
        }
        for (from, to) in &renamed_columns {
            column_renames.push(Change::RenameColumn {
                table: name.clone(),
                from: from.to_string(),
                to: to.to_string(),
            });
        }
        for column in appeared {
            adds.push(Change::AddColumn {
                table: name.clone(),
                column: column.clone(),
            });
        }
        // The columns kept, compared under their new names.
        for column in &old_table.columns {
            let Some(to_name) = new_column(&column.name) else {
                continue;
            };
            let to = column_of(new_table, to_name).expect("kept");
            let mut from = column.clone();
            if from.name != to.name {
                let (old_ident, new_ident) = (ident(&from.name), ident(&to.name));
                from.check = from
                    .check
                    .map(|check| replace_word(&check, &old_ident, &new_ident));
                from.name = to.name.clone();
            }
            from.references = from
                .references
                .map(|table| new_name(&table).unwrap_or(table));
            if from != *to {
                if new.engine == Engine::Postgres
                    && from.sql != to.sql
                    && conversion(&from.sql, &to.sql, &ident(&to.name)) == Conversion::None
                {
                    ambiguous.get_or_insert_with(|| {
                        Event::coded(
                            Level::Error,
                            DB0057,
                            &[
                                ("table", name.as_str()),
                                ("column", to.name.as_str()),
                                ("from", from.sql.as_str()),
                                ("to", to.sql.as_str()),
                                ("new_column", &replacement_name(&to.name, &to.sql)),
                            ],
                        )
                    });
                }
                alters.push(Change::AlterColumn {
                    table: name.clone(),
                    from,
                    to: to.clone(),
                });
            }
        }

        // Keys, compared by their columns under their new names: a key named after a table
        // or a column renamed is renamed with it.
        let renamed_columns_of = |columns: &[String]| -> Vec<String> {
            columns
                .iter()
                .map(|c| {
                    new_column(c)
                        .map(str::to_string)
                        .unwrap_or_else(|| c.clone())
                })
                .collect()
        };
        // The condition of a partial key, under the new names of the columns.
        let renamed_when = |when: &Option<String>| {
            when.as_ref().map(|when| {
                old_table.columns.iter().fold(when.clone(), |when, column| {
                    match new_column(&column.name) {
                        Some(to) if to != column.name => replace_word(
                            &when,
                            &crate::sql::ident(&column.name),
                            &crate::sql::ident(to),
                        ),
                        _ => when,
                    }
                })
            })
        };
        let mut matched = vec![false; new_table.indexes.len()];
        for old_index in &old_table.indexes {
            let columns = renamed_columns_of(&old_index.columns);
            let when = renamed_when(&old_index.when);
            let same = new_table.indexes.iter().position(|i| {
                i.columns == columns && i.unique == old_index.unique && i.when == when
            });
            match same {
                Some(i) => {
                    matched[i] = true;
                    if new_table.indexes[i].name != old_index.name {
                        index_changes.push(Change::RenameIndex {
                            table: name.clone(),
                            from: old_index.clone(),
                            to: new_table.indexes[i].clone(),
                        });
                    }
                }
                // A key on a column dropped goes with it.
                None if columns.iter().all(|c| column_of(new_table, c).is_some()) => {
                    index_changes.push(Change::DropIndex {
                        table: name.clone(),
                        index: old_index.clone(),
                    });
                }
                None => {}
            }
        }
        for (index, matched) in new_table.indexes.iter().zip(matched) {
            if !matched {
                index_changes.push(Change::AddIndex {
                    table: name.clone(),
                    index: index.clone(),
                });
            }
        }
    }
    changes.extend(column_renames);
    changes.extend(created(&added));
    changes.extend(adds);
    changes.extend(alters);
    changes.extend(index_changes);
    changes.extend(drops);
    changes.extend(
        dropped(old, &dropped_tables)
            .into_iter()
            .map(Change::DropTable),
    );

    let unused = decisions
        .iter()
        .zip(used)
        .filter(|(_, used)| !used)
        .map(|(decision, _)| decision.clone())
        .collect();
    match ambiguous {
        Some(event) => Err(Refused { event, unused }),
        None => Ok(Diff { changes, unused }),
    }
}

/// A name for the column that replaces `column` when its type cannot change in place.
fn replacement_name(column: &str, sql: &str) -> String {
    let suffix = match sql {
        _ if sql.starts_with("geography") => "geo",
        "jsonb" | "json" => "json",
        "uuid" => "uuid",
        "boolean" => "flag",
        "smallint" | "integer" | "bigint" => "int",
        "double precision" | "real" => "float",
        "timestamptz" | "date" | "time" => "date",
        _ => "new",
    };
    format!("{column}_{suffix}")
}

fn column_of<'a>(table: &'a SnapshotTable, name: &str) -> Option<&'a SnapshotColumn> {
    table.columns.iter().find(|column| column.name == name)
}

fn position(decisions: &[Decision], matches: impl Fn(&Decision) -> bool) -> Option<usize> {
    decisions.iter().position(matches)
}

fn ambiguity(old: &str, new: &str, rename: &str, drop: &str) -> Event {
    Event::coded(
        Level::Error,
        DB0005,
        &[
            ("old", old),
            ("new", new),
            ("rename", rename),
            ("drop", drop),
        ],
    )
}

/// New tables, each after the tables it refers to.
fn created(tables: &[&SnapshotTable]) -> Vec<Change> {
    let mut left: Vec<&SnapshotTable> = tables.to_vec();
    let mut ordered: Vec<&SnapshotTable> = Vec::new();
    while !left.is_empty() {
        let ready = left.iter().position(|table| {
            table.columns.iter().all(|column| match &column.references {
                Some(other) => *other == table.name || !left.iter().any(|t| t.name == *other),
                None => true,
            })
        });
        // Tables that refer to each other: in name order.
        ordered.push(left.remove(ready.unwrap_or(0)));
    }
    ordered
        .into_iter()
        .map(|table| Change::CreateTable(table.clone()))
        .collect()
}

/// Dropped tables, each before the tables it refers to.
fn dropped(old: &Snapshot, names: &[String]) -> Vec<String> {
    let mut left: Vec<&SnapshotTable> = names.iter().filter_map(|name| old.table(name)).collect();
    let mut ordered = Vec::new();
    while !left.is_empty() {
        let ready = left.iter().position(|table| {
            !left.iter().any(|other| {
                other.name != table.name
                    && other
                        .columns
                        .iter()
                        .any(|c| c.references.as_deref() == Some(&table.name))
            })
        });
        ordered.push(left.remove(ready.unwrap_or(0)).name.clone());
    }
    ordered
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::Engine;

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
        let mut all = vec![column("id", "uuid")];
        all.extend(columns);
        SnapshotTable {
            name: name.into(),
            columns: all,
            indexes: Vec::new(),
        }
    }

    fn schema(tables: Vec<SnapshotTable>) -> Snapshot {
        Snapshot {
            engine: Engine::Postgres,
            tables,
        }
    }

    fn summaries(old: &Snapshot, new: &Snapshot, decisions: &[Decision]) -> Vec<String> {
        diff(old, new, decisions)
            .unwrap()
            .changes
            .iter()
            .map(Change::summary)
            .collect()
    }

    fn rename(value: &str) -> Decision {
        Decision::parse("--rename", value).unwrap()
    }

    #[test]
    fn new_tables_come_after_the_tables_they_refer_to() {
        let orders = table(
            "orders",
            vec![SnapshotColumn {
                references: Some("shops".into()),
                ..column("shop_id", "uuid")
            }],
        );
        let new = schema(vec![orders, table("shops", vec![])]);
        let changes = summaries(&Snapshot::empty(Engine::Postgres), &new, &[]);
        assert_eq!(changes, ["create table `shops`", "create table `orders`"]);
    }

    #[test]
    fn a_name_that_disappears_while_another_appears_is_a_question() {
        let old = schema(vec![table("orders", vec![column("contact", "text")])]);
        let new = schema(vec![table("orders", vec![column("email", "text")])]);
        let error = diff(&old, &new, &[]).unwrap_err().event;
        assert_eq!(error.code, Some(DB0005));
        assert_eq!(
            error.message,
            "`orders.contact` disappears and `orders.email` appears: renamed, or dropped?"
        );
        assert!(
            error
                .fix
                .as_deref()
                .unwrap()
                .contains("--rename orders.contact=email"),
            "{:?}",
            error.fix
        );

        let renamed = summaries(&old, &new, &[rename("orders.contact=email")]);
        assert_eq!(renamed, ["rename column `orders.contact` to `email`"]);
        let dropped = summaries(&old, &new, &[Decision::Drop("orders.contact".into())]);
        assert_eq!(
            dropped,
            [
                "add column `orders.email`, required",
                "drop column `orders.contact`"
            ]
        );

        // Of another type, it cannot be the same column.
        let other = schema(vec![table("orders", vec![column("count", "bigint")])]);
        assert_eq!(
            summaries(&old, &other, &[]),
            [
                "add column `orders.count`, required",
                "drop column `orders.contact`"
            ]
        );
    }

    #[test]
    fn tables_are_renamed_with_their_columns() {
        let old = schema(vec![table(
            "contacts",
            vec![SnapshotColumn {
                check: Some("age >= 0".into()),
                ..column("age", "bigint")
            }],
        )]);
        let new = schema(vec![table(
            "customers",
            vec![SnapshotColumn {
                check: Some("years >= 0".into()),
                ..column("years", "bigint")
            }],
        )]);
        assert_eq!(diff(&old, &new, &[]).unwrap_err().event.code, Some(DB0005));
        let changes = summaries(
            &old,
            &new,
            &[rename("contacts=customers"), rename("contacts.age=years")],
        );
        assert_eq!(
            changes,
            [
                "rename table `contacts` to `customers`",
                "rename column `customers.age` to `years`"
            ]
        );
    }

    #[test]
    fn a_type_without_a_cast_is_refused_before_anything_runs() {
        let change = |from, to| {
            let old = schema(vec![table("properties", vec![column("outline", from)])]);
            let new = schema(vec![table("properties", vec![column("outline", to)])]);
            (old, new)
        };
        for (from, to) in [
            ("uuid", "integer"),
            ("jsonb", "timestamptz"),
            ("bigint", "boolean"),
            ("geography(Point,4326)", "double precision"),
        ] {
            let (old, new) = change(from, to);
            let refused = diff(&old, &new, &[]).unwrap_err();
            assert_eq!(refused.event.code, Some(DB0057), "{from} to {to}");
            assert!(refused.event.message.contains("`properties.outline`"));
        }
        let (old, new) = change("jsonb", "uuid");
        let refused = diff(&old, &new, &[]).unwrap_err();
        assert!(
            refused
                .event
                .fix
                .as_deref()
                .unwrap()
                .contains("outline_uuid"),
            "{:?}",
            refused.event.fix
        );
        let (old, new) = change("geography(Point,4326)", "bigint");
        let refused = diff(&old, &new, &[]).unwrap_err();
        assert!(
            refused
                .event
                .fix
                .as_deref()
                .unwrap()
                .contains("outline_int")
        );
    }

    #[test]
    fn a_type_with_a_cast_or_a_known_conversion_is_not_refused() {
        for (from, to) in [
            ("jsonb", "geography(MultiPolygon,4326)"),
            ("geography(MultiPolygon,4326)", "jsonb"),
            ("text", "geography(Point,4326)"),
            ("integer", "bigint"),
            ("text", "integer"),
            ("jsonb", "bigint"),
            ("bigint", "double precision"),
            ("date", "timestamptz"),
        ] {
            let old = schema(vec![table("properties", vec![column("outline", from)])]);
            let new = schema(vec![table("properties", vec![column("outline", to)])]);
            let diff = diff(&old, &new, &[]).unwrap_or_else(|r| panic!("{from} to {to}: {r:?}"));
            assert_eq!(diff.changes.len(), 1);
        }
        let old = schema(vec![table("properties", vec![column("outline", "jsonb")])]);
        let new = schema(vec![table(
            "properties",
            vec![column("outline", "geography(MultiPolygon,4326)")],
        )]);
        assert!(diff(&old, &new, &[]).unwrap().changes[0].breaking());
    }

    #[test]
    fn sqlite_rebuilds_the_table_so_no_type_is_refused() {
        let lite = |sql| Snapshot {
            engine: Engine::Sqlite,
            tables: vec![table("properties", vec![column("outline", sql)])],
        };
        assert!(diff(&lite("BLOB"), &lite("INTEGER"), &[]).is_ok());
    }

    #[test]
    fn decisions_that_match_nothing_are_returned() {
        let old = schema(vec![table("orders", vec![])]);
        let unused = diff(&old, &old, &[rename("orders.note=memo")])
            .unwrap()
            .unused;
        assert_eq!(unused, [rename("orders.note=memo")]);
    }

    #[test]
    fn changes_say_whether_they_break_the_running_version() {
        let status = |values: &str| SnapshotColumn {
            check: Some(format!("status IN ({values})")),
            ..column("status", "text")
        };
        let alter = |from, to| Change::AlterColumn {
            table: "orders".into(),
            from,
            to,
        };
        assert!(!alter(status("'a'"), status("'a', 'b'")).breaking());
        assert!(alter(status("'a', 'b'"), status("'a'")).breaking());
        assert!(!alter(column("n", "integer"), column("n", "bigint")).breaking());
        assert!(alter(column("n", "bigint"), column("n", "integer")).breaking());
        let optional = SnapshotColumn {
            nullable: true,
            ..column("n", "text")
        };
        assert!(!alter(column("n", "text"), optional.clone()).breaking());
        let required = alter(optional, column("n", "text"));
        assert!(required.breaking());
        assert_eq!(required.data_step().as_deref(), Some("orders.n"));
        assert!(!Change::DropTable("balise_outbox".into()).breaking());
        assert!(!Change::DropTable("balise_sessions".into()).breaking());
        assert!(Change::DropTable("orders".into()).breaking());
    }

    #[test]
    fn balise_tables_are_never_rename_candidates() {
        let outbox = table("balise_outbox", vec![]);
        let trash = table("balise_file_trash", vec![]);
        let orders = table("orders", vec![]);

        // Dropped internal table + added app table.
        assert_eq!(
            summaries(
                &schema(vec![outbox.clone()]),
                &schema(vec![orders.clone()]),
                &[]
            ),
            ["create table `orders`", "drop table `balise_outbox`"]
        );
        // Dropped app table + added internal table.
        assert_eq!(
            summaries(
                &schema(vec![orders.clone()]),
                &schema(vec![outbox.clone()]),
                &[]
            ),
            ["create table `balise_outbox`", "drop table `orders`"]
        );
        // Dropped internal table + added internal table.
        assert_eq!(
            summaries(&schema(vec![outbox.clone()]), &schema(vec![trash]), &[]),
            [
                "create table `balise_file_trash`",
                "drop table `balise_outbox`"
            ]
        );
        // Dropped app table + both internal and app tables added: ambiguity names the app table.
        let error = diff(
            &schema(vec![table("contacts", vec![])]),
            &schema(vec![outbox, table("customers", vec![])]),
            &[],
        )
        .unwrap_err()
        .event;
        assert_eq!(error.code, Some(DB0005));
        assert!(error.message.contains("`customers`"), "{}", error.message);
    }

    fn photos(columns: &[&str], when: Option<&str>) -> Snapshot {
        schema(vec![SnapshotTable {
            indexes: vec![Index::keyed(
                "photos",
                columns.iter().map(|c| c.to_string()).collect(),
                true,
                when.map(str::to_string),
            )],
            ..table(
                "photos",
                vec![
                    column("property_id", "uuid"),
                    column("is_cover", "boolean"),
                    column("pinned", "boolean"),
                ],
            )
        }])
    }

    #[test]
    fn a_partial_key_is_another_key_than_the_full_one() {
        let full = photos(&["property_id"], None);
        let partial = photos(&["property_id"], Some("is_cover = true"));
        assert_eq!(
            summaries(&full, &partial, &[]),
            [
                "drop unique key `photos_property_id_key`",
                "add partial unique key `photos_property_id_when_is_cover_true_key` (property_id) where is_cover = true"
            ]
        );
        assert!(
            diff(&full, &partial, &[])
                .unwrap()
                .changes
                .iter()
                .any(Change::breaking)
        );
    }

    #[test]
    fn a_changed_condition_replaces_the_key() {
        let old = photos(&["property_id"], Some("is_cover = true"));
        let new = photos(&["property_id"], Some("pinned = true"));
        let changes = summaries(&old, &new, &[]);
        assert_eq!(changes.len(), 2, "{changes:?}");
        assert!(
            changes[0].starts_with("drop partial unique key"),
            "{changes:?}"
        );
        assert!(
            changes[1].starts_with("add partial unique key"),
            "{changes:?}"
        );
        assert!(summaries(&old, &old, &[]).is_empty());
    }

    #[test]
    fn a_long_index_name_of_before_is_renamed_without_breaking() {
        let new = photos(&["property_id", "is_cover"], None);
        let mut old = new.clone();
        let short = old.tables[0].indexes[0].name.clone();
        let long = "photos_property_id_is_cover_key_with_a_name_that_was_once_kept_whole";
        assert!(long.len() > 63 && short.len() <= 63);
        old.tables[0].indexes[0].name = long.into();
        let changes = diff(&old, &new, &[]).unwrap().changes;
        assert_eq!(
            changes.iter().map(Change::summary).collect::<Vec<_>>(),
            [format!("rename unique key `{long}` to `{short}`")]
        );
        assert!(!changes.iter().any(Change::breaking));
    }

    #[test]
    fn a_condition_follows_a_column_renamed() {
        let old = photos(&["property_id"], Some("is_cover = true"));
        let mut new = photos(&["property_id"], Some("cover = true"));
        new.tables[0].columns.iter_mut().for_each(|c| {
            if c.name == "is_cover" {
                c.name = "cover".into();
            }
        });
        let changes = summaries(&old, &new, &[rename("photos.is_cover=cover")]);
        assert_eq!(
            changes,
            [
                "rename column `photos.is_cover` to `cover`",
                "rename partial unique key `photos_property_id_when_is_cover_true_key` to `photos_property_id_when_cover_true_key`"
            ]
        );
    }
}
