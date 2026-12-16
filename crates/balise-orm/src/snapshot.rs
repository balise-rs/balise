//! The schema as a database holds it: the tables, their columns and constraints, for one
//! engine. Each migration keeps the snapshot after it, in its `schema.json`; the models give
//! the one they want, and the difference is the next migration.
//!
//! Only what the database holds: not the models' names or where they are declared, so that
//! moving code changes nothing.

use balise_core::json::{self, Value};

use crate::schema::{Engine, Index, Table};

/// The schema of a database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub engine: Engine,
    /// Sorted by name.
    pub tables: Vec<SnapshotTable>,
}

/// A table. Its first column is its primary key, the id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotTable {
    pub name: String,
    pub columns: Vec<SnapshotColumn>,
    /// Sorted by name.
    pub indexes: Vec<Index>,
}

/// A column, with the SQL of its engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotColumn {
    pub name: String,
    pub sql: String,
    pub nullable: bool,
    pub check: Option<String>,
    /// The name of its `CHECK`, when it is not `{table}_{column}_check`.
    pub constraint: Option<String>,
    /// Its `DEFAULT`, as SQL writes it.
    pub default: Option<String>,
    /// The table its foreign key refers to.
    pub references: Option<String>,
    /// `cascade` or `set null`; none is `restrict`.
    pub on_delete: Option<String>,
}

impl Snapshot {
    /// The schema of a database with no table yet.
    pub fn empty(engine: Engine) -> Snapshot {
        Snapshot {
            engine,
            tables: Vec::new(),
        }
    }

    /// The schema the models declare.
    pub fn of(engine: Engine, tables: &[Table]) -> Snapshot {
        let mut tables: Vec<SnapshotTable> = tables
            .iter()
            .map(|table| SnapshotTable {
                name: table.name.to_string(),
                columns: table
                    .columns
                    .iter()
                    .map(|column| SnapshotColumn {
                        name: column.name.to_string(),
                        sql: column.sql.clone(),
                        nullable: column.nullable,
                        check: column.check.clone(),
                        constraint: column.constraint.map(str::to_string),
                        default: column.default.clone(),
                        references: column.references.map(str::to_string),
                        on_delete: column.on_delete.map(str::to_string),
                    })
                    .collect(),
                indexes: sorted(table.indexes.clone()),
            })
            .collect();
        tables.sort_by(|a, b| a.name.cmp(&b.name));
        Snapshot { engine, tables }
    }

    pub fn table(&self, name: &str) -> Option<&SnapshotTable> {
        self.tables.iter().find(|table| table.name == name)
    }

    /// The schema with the column `from` of `table` named `to`, as the models will declare it
    /// once its field is renamed: in its `CHECK`, and in its keys and their names.
    pub fn with_column_renamed(&self, table: &str, from: &str, to: &str) -> Snapshot {
        let mut renamed = self.clone();
        let Some(found) = renamed.tables.iter_mut().find(|t| t.name == table) else {
            return renamed;
        };
        for column in found.columns.iter_mut().filter(|c| c.name == from) {
            column.name = to.to_string();
            column.check = column.check.as_ref().map(|check| {
                crate::diff::replace_word(check, &crate::sql::ident(from), &crate::sql::ident(to))
            });
        }
        let indexes = std::mem::take(&mut found.indexes);
        found.indexes = sorted(
            indexes
                .into_iter()
                .map(|index| {
                    let named = index.name
                        == Index::keyed(
                            table,
                            index.columns.clone(),
                            index.unique,
                            index.when.clone(),
                        )
                        .name;
                    // The condition follows a column renamed.
                    let when = index.when.as_ref().map(|when| {
                        crate::diff::replace_word(
                            when,
                            &crate::sql::ident(from),
                            &crate::sql::ident(to),
                        )
                    });
                    let columns: Vec<String> = index
                        .columns
                        .iter()
                        .map(|c| if c == from { to.to_string() } else { c.clone() })
                        .collect();
                    match named {
                        true => Index::keyed(table, columns, index.unique, when),
                        false => Index {
                            columns,
                            when,
                            ..index
                        },
                    }
                })
                .collect(),
        );
        renamed
    }

    /// Reads a `schema.json`, or what `./app schema` answers: the keys it has besides these
    /// are left aside.
    pub fn from_value(value: &Value) -> Result<Snapshot, String> {
        let engine = text(value, "engine").ok_or("no `engine`")?.to_string();
        let engine = Engine::parse(&engine).ok_or(format!("unknown engine `{engine}`"))?;
        let mut tables = Vec::new();
        for table in array(value, "tables")? {
            let name = text(table, "name").ok_or("a table without `name`")?;
            let mut columns = Vec::new();
            for column in array(table, "columns")? {
                let field = |key| text(column, key).map(str::to_string);
                columns.push(SnapshotColumn {
                    name: field("name")
                        .ok_or_else(|| format!("a column of `{name}` without `name`"))?,
                    sql: field("type")
                        .ok_or_else(|| format!("a column of `{name}` without `type`"))?,
                    nullable: matches!(get(column, "nullable"), Some(Value::Bool(true))),
                    check: field("check"),
                    constraint: field("constraint"),
                    default: field("default"),
                    references: field("references"),
                    on_delete: field("on_delete"),
                });
            }
            if columns.is_empty() {
                return Err(format!("the table `{name}` has no column"));
            }
            // Snapshots written before indexes have none.
            let mut indexes = Vec::new();
            if get(table, "indexes").is_some() {
                for index in array(table, "indexes")? {
                    let index_name = text(index, "name")
                        .ok_or_else(|| format!("an index of `{name}` without `name`"))?;
                    let columns = array(index, "columns")?
                        .iter()
                        .filter_map(|c| match c {
                            Value::String(c) => Some(c.clone()),
                            _ => None,
                        })
                        .collect();
                    indexes.push(Index {
                        name: index_name.to_string(),
                        columns,
                        unique: matches!(get(index, "unique"), Some(Value::Bool(true))),
                        when: text(index, "when").map(str::to_string),
                        gist: matches!(get(index, "gist"), Some(Value::Bool(true))),
                    });
                }
            }
            tables.push(SnapshotTable {
                name: name.to_string(),
                columns,
                indexes: sorted(indexes),
            });
        }
        tables.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Snapshot { engine, tables })
    }

    /// The text of a `schema.json`: one column per line, so that a change of the schema is a
    /// change of a few lines in a review.
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\n  \"engine\": ");
        json::write_string(&mut out, self.engine.name());
        out.push_str(",\n  \"tables\": [");
        for (i, table) in self.tables.iter().enumerate() {
            out.push_str(if i == 0 { "\n" } else { ",\n" });
            out.push_str("    {\n      \"name\": ");
            json::write_string(&mut out, &table.name);
            out.push_str(",\n      \"columns\": [\n");
            for (j, column) in table.columns.iter().enumerate() {
                if j > 0 {
                    out.push_str(",\n");
                }
                out.push_str("        ");
                json::write_value(&mut out, &column.to_value());
            }
            out.push_str("\n      ]");
            if !table.indexes.is_empty() {
                out.push_str(",\n      \"indexes\": [\n");
                for (j, index) in table.indexes.iter().enumerate() {
                    if j > 0 {
                        out.push_str(",\n");
                    }
                    out.push_str("        ");
                    let columns = index.columns.iter().map(|c| Value::String(c.clone()));
                    json::write_value(
                        &mut out,
                        &Value::Object(
                            vec![
                                ("name".into(), Value::String(index.name.clone())),
                                ("columns".into(), Value::Array(columns.collect())),
                                ("unique".into(), Value::Bool(index.unique)),
                            ]
                            .into_iter()
                            .chain(
                                index
                                    .when
                                    .as_ref()
                                    .map(|when| ("when".to_string(), Value::String(when.clone()))),
                            )
                            .chain(index.gist.then(|| ("gist".to_string(), Value::Bool(true))))
                            .collect(),
                        ),
                    );
                }
                out.push_str("\n      ]");
            }
            out.push_str("\n    }");
        }
        if !self.tables.is_empty() {
            out.push_str("\n  ");
        }
        out.push_str("]\n}\n");
        out
    }
}

impl SnapshotColumn {
    fn to_value(&self) -> Value {
        let text = |text: &str| Value::String(text.to_string());
        let mut fields = vec![
            ("name".into(), text(&self.name)),
            ("type".into(), text(&self.sql)),
            ("nullable".into(), Value::Bool(self.nullable)),
        ];
        if let Some(default) = &self.default {
            fields.push(("default".into(), text(default)));
        }
        if let Some(check) = &self.check {
            fields.push(("check".into(), text(check)));
        }
        if let Some(constraint) = &self.constraint {
            fields.push(("constraint".into(), text(constraint)));
        }
        if let Some(references) = &self.references {
            fields.push(("references".into(), text(references)));
        }
        if let Some(on_delete) = &self.on_delete {
            fields.push(("on_delete".into(), text(on_delete)));
        }
        Value::Object(fields)
    }
}

fn sorted(mut indexes: Vec<Index>) -> Vec<Index> {
    indexes.sort_by(|a, b| a.name.cmp(&b.name));
    indexes
}

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    match get(value, key) {
        Some(Value::String(text)) => Some(text),
        _ => None,
    }
}

fn array<'a>(value: &'a Value, key: &str) -> Result<&'a [Value], String> {
    match get(value, key) {
        Some(Value::Array(items)) => Ok(items),
        _ => Err(format!("no list `{key}`")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn column(name: &str, sql: &str) -> SnapshotColumn {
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

    #[test]
    fn a_snapshot_is_read_back_as_written() {
        let snapshot = Snapshot {
            engine: Engine::Postgres,
            tables: vec![SnapshotTable {
                name: "orders".into(),
                columns: vec![
                    column("id", "uuid"),
                    SnapshotColumn {
                        nullable: true,
                        check: Some("quantity >= 0".into()),
                        ..column("quantity", "bigint")
                    },
                    SnapshotColumn {
                        references: Some("shops".into()),
                        on_delete: Some("cascade".into()),
                        default: Some("'x'".into()),
                        ..column("shop_id", "uuid")
                    },
                ],
                indexes: vec![Index::new("orders", vec!["shop_id".into()], false)],
            }],
        };
        let text = snapshot.to_json();
        assert!(
            text.contains("\n        {\"name\":\"id\",\"type\":\"uuid\",\"nullable\":false},\n"),
            "{text}"
        );
        let value = json::parse(text.as_bytes()).unwrap();
        assert_eq!(Snapshot::from_value(&value).unwrap(), snapshot);

        let empty = Snapshot::empty(Engine::Sqlite).to_json();
        assert_eq!(empty, "{\n  \"engine\": \"sqlite\",\n  \"tables\": []\n}\n");
        let value = json::parse(empty.as_bytes()).unwrap();
        assert_eq!(
            Snapshot::from_value(&value).unwrap(),
            Snapshot::empty(Engine::Sqlite)
        );
    }

    fn photos(when: Option<&str>) -> Snapshot {
        Snapshot {
            engine: Engine::Postgres,
            tables: vec![SnapshotTable {
                name: "photos".into(),
                columns: vec![
                    column("id", "uuid"),
                    column("property_id", "uuid"),
                    column("is_cover", "boolean"),
                ],
                indexes: vec![Index::keyed(
                    "photos",
                    vec!["property_id".into()],
                    true,
                    when.map(str::to_string),
                )],
            }],
        }
    }

    #[test]
    fn the_condition_of_a_partial_key_is_written_and_read_back() {
        let snapshot = photos(Some("is_cover = true"));
        let text = snapshot.to_json();
        assert!(text.contains(r#""when":"is_cover = true""#), "{text}");
        let back = Snapshot::from_value(&json::parse(text.as_bytes()).unwrap()).unwrap();
        assert_eq!(back, snapshot);
        // A snapshot written before partial keys has none.
        let old = photos(None).to_json();
        assert!(!old.contains("when"));
        let back = Snapshot::from_value(&json::parse(old.as_bytes()).unwrap()).unwrap();
        assert_eq!(back.tables[0].indexes[0].when, None);
    }

    #[test]
    fn a_column_renamed_changes_the_condition_and_the_name_of_the_key() {
        let renamed =
            photos(Some("is_cover = true")).with_column_renamed("photos", "is_cover", "cover");
        let index = &renamed.tables[0].indexes[0];
        assert_eq!(index.when.as_deref(), Some("cover = true"));
        assert_eq!(index.name, "photos_property_id_when_cover_true_key");
    }
}
