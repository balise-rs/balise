//! A constraint that refused a write, turned into an error that names the field: a unique key
//! taken (`409`), a reference to no row (`422`), a row still referenced (`409`), a rule of
//! the column broken (`422`).
//!
//! PostgreSQL names the constraint, and Balise names every constraint after its table and
//! columns, so the field follows. SQLite names the columns of a unique key and the `CHECK`,
//! not the foreign key: Balise finds which one by reading, on the connection of the write.

use std::panic::Location;

use balise_core::error::Error;
use balise_core::error_codes::{DB0027, DB0028, DB0029, DB0030};
use balise_core::extract::{FieldError, Params};
use balise_core::input::Broken;
#[cfg(feature = "sqlite")]
use balise_core::shape::Stored;

#[cfg(feature = "sqlite")]
use crate::database::Link;
use crate::db::located;
use crate::model::Ownership;
use crate::schema::{Engine, Table, tables};
use crate::sql::named_check;
#[cfg(feature = "sqlite")]
use crate::sql::{constraint, ident};

/// What a database said about the constraint a write broke.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Violation {
    /// By the key's name on PostgreSQL, by its table and columns on SQLite.
    Unique {
        constraint: Option<String>,
        table: Option<String>,
        columns: Vec<String>,
    },
    Check {
        constraint: String,
    },
    /// The foreign key `constraint`, broken by a reference to no row, or by deleting a row
    /// still referenced. SQLite names none; Balise finds it.
    ForeignKey {
        constraint: Option<String>,
        deleting: bool,
    },
}

/// The violation of a PostgreSQL error, from its code.
#[cfg(feature = "postgres")]
pub(crate) fn postgres(error: &tokio_postgres::error::DbError) -> Option<Violation> {
    use tokio_postgres::error::SqlState;
    let constraint = error.constraint().map(str::to_string);
    let code = error.code();
    if *code == SqlState::UNIQUE_VIOLATION {
        Some(Violation::Unique {
            constraint,
            table: error.table().map(str::to_string),
            columns: Vec::new(),
        })
    } else if *code == SqlState::CHECK_VIOLATION {
        constraint.map(|constraint| Violation::Check { constraint })
    } else if *code == SqlState::FOREIGN_KEY_VIOLATION {
        Some(Violation::ForeignKey {
            constraint,
            deleting: error.message().starts_with("update or delete"),
        })
    } else {
        None
    }
}

/// The violation of a SQLite error, from its extended code and message:
/// `UNIQUE constraint failed: orders.user_id, orders.reference`.
#[cfg(feature = "sqlite")]
pub(crate) fn sqlite(code: i32, message: &str) -> Option<Violation> {
    const UNIQUE: i32 = 2067;
    const CHECK: i32 = 275;
    const FOREIGN_KEY: i32 = 787;
    let detail = message.split_once(": ").map(|(_, detail)| detail.trim());
    match code {
        UNIQUE => {
            let mut table = None;
            let columns = detail?
                .split(", ")
                .filter_map(|column| {
                    let (t, column) = column.split_once('.')?;
                    table = Some(t.to_string());
                    Some(column.to_string())
                })
                .collect();
            Some(Violation::Unique {
                constraint: None,
                table,
                columns,
            })
        }
        CHECK => Some(Violation::Check {
            constraint: detail?.to_string(),
        }),
        FOREIGN_KEY => Some(Violation::ForeignKey {
            constraint: None,
            deleting: false,
        }),
        _ => None,
    }
}

/// The table a statement writes: `INSERT INTO orders …`, `UPDATE orders …`, `DELETE FROM
/// orders …`.
#[cfg(feature = "sqlite")]
fn written_table(sql: &str) -> Option<(&'static str, String)> {
    let sql = sql.trim_start();
    let (kind, rest) = ["INSERT INTO ", "UPDATE ", "DELETE FROM "]
        .iter()
        .find_map(|kind| sql.strip_prefix(kind).map(|rest| (*kind, rest)))?;
    let table = rest
        .split(|c: char| c.is_whitespace() || c == '(')
        .next()?
        .trim_matches('"')
        .to_string();
    Some((kind.trim(), table))
}

/// On SQLite, which foreign key a statement broke, found by reading on its connection: a
/// value of the row that refers to no row, or a row of another table that still refers to
/// the rows deleted.
#[cfg(feature = "sqlite")]
pub(crate) async fn find_foreign_key(
    link: Link<'_>,
    sql: &str,
    params: &[Stored],
) -> Option<Violation> {
    let (kind, table) = written_table(sql)?;
    let schema = tables(Engine::Sqlite).ok()?;
    let exists = |sql: String, params: Vec<Stored>| async move {
        link.fetch(&sql, &params)
            .await
            .is_ok_and(|rows| !rows.rows.is_empty())
    };
    let broken = |column: &str| Violation::ForeignKey {
        constraint: Some(constraint(&table, column, "fkey")),
        deleting: false,
    };
    match kind {
        "INSERT INTO" => {
            // The columns, then one row of parameters after another, in their order.
            let open = sql.find('(')?;
            let close = open + sql[open..].find(')')?;
            let columns: Vec<String> = sql[open + 1..close]
                .split(',')
                .map(|c| c.trim().trim_matches('"').to_string())
                .collect();
            let own = schema.iter().find(|t| t.name == table)?;
            for row in params.chunks(columns.len()) {
                for (column, value) in columns.iter().zip(row) {
                    let reference = own
                        .columns
                        .iter()
                        .find(|c| c.name == column)
                        .and_then(|c| c.references);
                    if let Some(parent) = reference
                        && *value != Stored::Null
                    {
                        let probe = format!("SELECT 1 FROM {} WHERE id = ?1", ident(parent));
                        if !exists(probe, vec![value.clone()]).await {
                            return Some(broken(column));
                        }
                    }
                }
            }
            None
        }
        "UPDATE" => {
            // `SET column = ?3, …`: the value of each column set.
            let set = sql.split_once(" SET ")?.1;
            let set = set.split(" WHERE ").next()?;
            let own = schema.iter().find(|t| t.name == table)?;
            for assignment in set.split(", ") {
                let Some((column, value)) = assignment.split_once(" = ") else {
                    continue;
                };
                let column = column.trim_matches('"');
                let Some(index) = value
                    .strip_prefix('?')
                    .and_then(|n| n.parse::<usize>().ok())
                else {
                    continue;
                };
                let reference = own
                    .columns
                    .iter()
                    .find(|c| c.name == column)
                    .and_then(|c| c.references);
                if let (Some(parent), Some(value)) = (reference, params.get(index - 1))
                    && *value != Stored::Null
                {
                    let probe = format!("SELECT 1 FROM {} WHERE id = ?1", ident(parent));
                    if !exists(probe, vec![value.clone()]).await {
                        return Some(broken(column));
                    }
                }
            }
            None
        }
        _ => {
            // The rows deleted are those the statement's filter matches.
            let filter = sql.split_once(&format!("FROM {}", ident(&table)))?.1;
            for child in &schema {
                for column in child
                    .columns
                    .iter()
                    .filter(|c| c.references == Some(&table))
                {
                    let probe = format!(
                        "SELECT 1 FROM {} WHERE {} IN (SELECT id FROM {}{filter}) LIMIT 1",
                        ident(child.name),
                        ident(column.name),
                        ident(&table)
                    );
                    if exists(probe, params.to_vec()).await {
                        return Some(Violation::ForeignKey {
                            constraint: Some(constraint(child.name, column.name, "fkey")),
                            deleting: true,
                        });
                    }
                }
            }
            None
        }
    }
}

/// The error of a violation, naming the model and the field; `None` when the constraint is
/// none of the models'.
pub(crate) fn error(
    violation: &Violation,
    engine: Engine,
    at: &'static Location<'static>,
) -> Option<Error> {
    let schema = tables(engine).ok()?;
    let error = match violation {
        Violation::Unique {
            constraint,
            table,
            columns,
        } => {
            let (owner, index) = schema.iter().find_map(|t| {
                t.indexes
                    .iter()
                    .find(|index| {
                        index.unique
                            && match constraint {
                                Some(name) => index.name == *name,
                                None => {
                                    table.as_deref() == Some(t.name) && index.columns == *columns
                                }
                            }
                    })
                    .map(|index| (t, index))
            })?;
            // The owner is set by the application, and no form carries it: the error names
            // the fields the client sends, unless the key is the owner alone.
            let owner_field = match owner.ownership {
                Ownership::OwnedBy { field, .. } => Some(field),
                _ => None,
            };
            let mut shown: Vec<&str> = index
                .columns
                .iter()
                .map(|column| field_of(owner, column))
                .filter(|field| Some(*field) != owner_field)
                .collect();
            if shown.is_empty() {
                shown = index
                    .columns
                    .iter()
                    .map(|column| field_of(owner, column))
                    .collect();
            }
            let fields: Vec<String> = shown.iter().map(|field| format!("`{field}`")).collect();
            let args = [("model", owner.model), ("fields", &fields.join(" and "))];
            // Each field of the key, as a form shows it next to its input.
            let params = Params::new()
                .text("model", owner.model)
                .texts("fields", &shown);
            let errors = shown
                .iter()
                .map(|field| FieldError::coded(field, DB0027, "unique", params.clone(), &args))
                .collect();
            Error::coded(409, DB0027, &args)
                .with_fields(errors)
                .with_model(owner.model)
        }
        Violation::Check { constraint } => {
            let (owner, column) = schema.iter().find_map(|t| {
                t.columns
                    .iter()
                    .find(|c| {
                        c.check.is_some()
                            && named_check(t.name, c.name, c.constraint) == *constraint
                    })
                    .map(|c| (t, c))
            })?;
            let check = column.check.clone().unwrap_or_default();
            let rule = format!("must meet `{check}`");
            Error::coded(
                422,
                DB0030,
                &[
                    ("field", column.field),
                    ("model", owner.model),
                    ("check", &check),
                ],
            )
            .with_fields(vec![FieldError::rule(
                column.field,
                Broken::new("check", Params::new().text("check", &check), rule),
            )])
            .with_model(owner.model)
        }
        Violation::ForeignKey {
            constraint: Some(constraint),
            deleting,
        } => {
            let (child, column) = schema.iter().find_map(|t| {
                t.columns
                    .iter()
                    .find(|c| {
                        c.references.is_some()
                            && crate::sql::constraint(t.name, c.name, "fkey") == *constraint
                    })
                    .map(|c| (t, c))
            })?;
            let parent = schema.iter().find(|t| Some(t.name) == column.references)?;
            if !deleting {
                let rule = format!("must be the id of an existing `{}`", parent.model);
                Error::coded(
                    422,
                    DB0028,
                    &[
                        ("field", column.field),
                        ("model", child.model),
                        ("parent", parent.model),
                    ],
                )
                .with_fields(vec![FieldError::rule(
                    column.field,
                    Broken::new(
                        "references",
                        Params::new().text("parent", parent.model),
                        rule,
                    ),
                )])
                .with_model(child.model)
            } else {
                Error::coded(
                    409,
                    DB0029,
                    &[
                        ("model", parent.model),
                        ("table", child.name),
                        ("child", child.model),
                        ("field", column.field),
                    ],
                )
            }
        }
        Violation::ForeignKey { .. } => return None,
    };
    Some(located(error, at))
}

/// The field of a column: `shop` for `shop_id`.
fn field_of<'a>(table: &'a Table, column: &'a str) -> &'a str {
    table
        .columns
        .iter()
        .find(|c| c.name == column)
        .map_or(column, |c| c.field)
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;

    #[test]
    fn sqlite_names_the_columns_of_a_unique_key_and_the_check() {
        assert_eq!(
            sqlite(
                2067,
                "UNIQUE constraint failed: orders.user_id, orders.reference"
            ),
            Some(Violation::Unique {
                constraint: None,
                table: Some("orders".into()),
                columns: vec!["user_id".into(), "reference".into()],
            })
        );
        assert_eq!(
            sqlite(275, "CHECK constraint failed: orders_quantity_check"),
            Some(Violation::Check {
                constraint: "orders_quantity_check".into()
            })
        );
        assert_eq!(sqlite(1, "no such table: x"), None);
    }

    #[test]
    fn the_table_of_a_write_is_read_from_its_statement() {
        assert_eq!(
            written_table("INSERT INTO orders (id, shop_id) VALUES (?1, ?2)"),
            Some(("INSERT INTO", "orders".to_string()))
        );
        assert_eq!(
            written_table("DELETE FROM \"order\" WHERE id = ?1"),
            Some(("DELETE FROM", "order".to_string()))
        );
        assert_eq!(written_table("SELECT 1"), None);
    }
}
