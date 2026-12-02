//! Raw SQL read against the schema of the models, without a database: the tables and the
//! columns it names, and how many parameters it takes. SQL the parser cannot read, or that
//! names what only the query defines (a `WITH`, a subquery in `FROM`), is checked as far as
//! it can be, never guessed at.

use std::ops::ControlFlow;

use sqlparser::ast::{
    AssignmentTarget, Expr, InTarget, ObjectName, Query, Select, SelectItem, Statement,
    TableFactor, TableObject, Visit, Visitor,
};
use sqlparser::dialect::{Dialect, PostgreSqlDialect, SQLiteDialect};
use sqlparser::parser::Parser;
use sqlparser::tokenizer::{Token, Tokenizer};

use super::queries::{Schema, Table};

/// What raw SQL names, once read.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Read {
    /// The tables of the schema it names.
    pub tables: Vec<String>,
    /// What it names that the schema does not have: `no table \`ordres\``.
    pub unknown: Vec<Unknown>,
    /// The highest `$n`.
    pub parameters: usize,
    /// For a statement on one table, the columns its condition compares.
    pub filtered: Option<(String, Vec<String>)>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Unknown {
    Table(String),
    Column {
        table: Option<String>,
        column: String,
    },
}

/// Reads `sql`, or `None` when the parser cannot.
pub fn read(sql: &str, schema: &Schema) -> Option<Read> {
    let dialect: &dyn Dialect = match schema.postgres {
        true => &PostgreSqlDialect {},
        false => &SQLiteDialect {},
    };
    let tokens = Tokenizer::new(dialect, sql).tokenize().ok()?;
    let parameters = tokens
        .iter()
        .filter_map(|token| match token {
            Token::Placeholder(text) => text.trim_start_matches(['$', '?']).parse::<usize>().ok(),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    let statements = Parser::parse_sql(dialect, sql).ok()?;
    let mut names = Names::default();
    let _ = statements.visit(&mut names);
    let mut read = Read {
        parameters,
        ..Read::default()
    };
    for relation in &names.relations {
        if names.defined.contains(relation) || system(relation) {
            continue;
        }
        match schema.table(relation) {
            Some(table) => {
                if !read.tables.contains(&table.name) {
                    read.tables.push(table.name.clone());
                }
            }
            None => read.unknown.push(Unknown::Table(relation.clone())),
        }
    }
    let tables: Vec<&Table> = read.tables.iter().filter_map(|t| schema.table(t)).collect();
    // A column of one of its tables, or a name the query gives.
    let known = |column: &str| {
        tables.iter().any(|table| table.has_column(column))
            || names.aliases.iter().any(|alias| alias == column)
    };
    // Unqualified names are checked only when every source of the query is a table of the
    // schema.
    let checked = names.derived == 0
        && names.defined.is_empty()
        && names
            .relations
            .iter()
            .all(|relation| schema.table(relation).is_some());
    for (qualifier, column) in &names.columns {
        match qualifier {
            None if checked && !known(column) && !KEYWORDS.contains(&column.as_str()) => {
                read.unknown.push(Unknown::Column {
                    table: None,
                    column: column.clone(),
                });
            }
            Some(qualifier) => {
                let table = names
                    .table_aliases
                    .iter()
                    .find(|(alias, _)| alias == qualifier)
                    .map(|(_, table)| table.as_str())
                    .or_else(|| {
                        tables
                            .iter()
                            .any(|t| &t.name == qualifier)
                            .then_some(qualifier)
                    });
                if let Some(table) = table.and_then(|table| schema.table(table))
                    && !table.has_column(column)
                {
                    read.unknown.push(Unknown::Column {
                        table: Some(table.name.clone()),
                        column: column.clone(),
                    });
                }
            }
            None => {}
        }
    }
    for (table, column) in &names.written {
        if let Some(table) = schema.table(table)
            && !table.has_column(column)
        {
            read.unknown.push(Unknown::Column {
                table: Some(table.name.clone()),
                column: column.clone(),
            });
        }
    }
    read.unknown.dedup();
    if read.tables.len() == 1 && names.relations.len() == 1 && !names.condition.is_empty() {
        let table = read.tables[0].clone();
        let columns = names
            .condition
            .iter()
            .filter(|column| tables[0].has_column(column))
            .cloned()
            .collect();
        read.filtered = Some((table, columns));
    }
    Some(read)
}

/// Words that read as a column and are not one.
const KEYWORDS: &[&str] = &[
    "current_date",
    "current_time",
    "current_timestamp",
    "localtime",
    "localtimestamp",
    "excluded",
];

/// The catalogs of the engines, which the schema of the models does not hold.
fn system(table: &str) -> bool {
    table.starts_with("pg_") || table.starts_with("sqlite_") || table == "information_schema"
}

/// What a statement names, gathered by visiting it.
#[derive(Default)]
struct Names {
    relations: Vec<String>,
    /// The names of `WITH`.
    defined: Vec<String>,
    /// Subqueries in `FROM`, whose columns only the query knows.
    derived: usize,
    /// `FROM orders o`: `("o", "orders")`.
    table_aliases: Vec<(String, String)>,
    /// `AS revenue`, and the aliases of tables.
    aliases: Vec<String>,
    /// Each column read, with its qualifier: `o.total` is `(Some("o"), "total")`.
    columns: Vec<(Option<String>, String)>,
    /// The columns an `INSERT` or an `UPDATE` writes, with their table.
    written: Vec<(String, String)>,
    /// The columns of the conditions, `WHERE` of a `SELECT`, an `UPDATE` or a `DELETE`.
    condition: Vec<String>,
}

impl Visitor for Names {
    type Break = ();

    fn pre_visit_relation(&mut self, relation: &ObjectName) -> ControlFlow<()> {
        self.relations.push(last(relation));
        ControlFlow::Continue(())
    }

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<()> {
        if let Some(with) = &query.with {
            for cte in &with.cte_tables {
                self.defined.push(cte.alias.name.value.to_lowercase());
            }
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_select(&mut self, select: &Select) -> ControlFlow<()> {
        for item in &select.projection {
            if let SelectItem::ExprWithAlias { alias, .. } = item {
                self.aliases.push(alias.value.to_lowercase());
            }
        }
        if let Some(selection) = &select.selection {
            columns_of(selection, &mut self.condition);
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_table_factor(&mut self, factor: &TableFactor) -> ControlFlow<()> {
        match factor {
            TableFactor::Table { name, alias, .. } => {
                if let Some(alias) = alias {
                    let alias = alias.name.value.to_lowercase();
                    self.table_aliases.push((alias.clone(), last(name)));
                    self.aliases.push(alias);
                }
            }
            TableFactor::Derived { alias, .. } => {
                self.derived += 1;
                if let Some(alias) = alias {
                    self.aliases.push(alias.name.value.to_lowercase());
                }
            }
            _ => self.derived += 1,
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_statement(&mut self, statement: &Statement) -> ControlFlow<()> {
        match statement {
            Statement::Insert(insert) => {
                if let TableObject::TableName(table) = &insert.table {
                    let table = last(table);
                    for column in &insert.columns {
                        self.written.push((table.clone(), last(column)));
                    }
                }
            }
            Statement::Update(update) => {
                if let TableFactor::Table { name, .. } = &update.table.relation {
                    let table = last(name);
                    for assignment in &update.assignments {
                        let targets = match &assignment.target {
                            AssignmentTarget::ColumnName(name) => vec![name],
                            AssignmentTarget::Tuple(names) => names.iter().collect(),
                        };
                        for target in targets {
                            self.written.push((table.clone(), last(target)));
                        }
                    }
                }
                if let Some(selection) = &update.selection {
                    columns_of(selection, &mut self.condition);
                }
            }
            Statement::Delete(delete) => {
                if let Some(selection) = &delete.selection {
                    columns_of(selection, &mut self.condition);
                }
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
        match expr {
            Expr::Identifier(ident) if ident.quote_style != Some('\'') => {
                self.columns.push((None, ident.value.to_lowercase()));
            }
            Expr::CompoundIdentifier(parts) if parts.len() == 2 => {
                self.columns.push((
                    Some(parts[0].value.to_lowercase()),
                    parts[1].value.to_lowercase(),
                ));
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }
}

/// The columns an expression compares, unqualified or not.
fn columns_of(expr: &Expr, out: &mut Vec<String>) {
    let mut found = Columns(Vec::new());
    let _ = expr.visit(&mut found);
    for column in found.0 {
        if !out.contains(&column) {
            out.push(column);
        }
    }
}

struct Columns(Vec<String>);

impl Visitor for Columns {
    type Break = ();

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
        match expr {
            Expr::Identifier(ident) => self.0.push(ident.value.to_lowercase()),
            Expr::CompoundIdentifier(parts) => {
                if let Some(last) = parts.last() {
                    self.0.push(last.value.to_lowercase());
                }
            }
            // A subquery's columns are its own.
            Expr::Subquery(_)
            | Expr::In {
                target: InTarget::Subquery(_) | InTarget::Table { .. },
                ..
            }
            | Expr::Exists { .. } => {
                return ControlFlow::Break(());
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }
}

/// `public.orders` is `orders`.
fn last(name: &ObjectName) -> String {
    name.to_string()
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .trim_matches('"')
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema(postgres: bool) -> Schema {
        Schema::for_tests(
            postgres,
            &[
                (
                    "orders",
                    &["id", "user_id", "total", "status", "created_at"],
                ),
                ("users", &["id", "email"]),
            ],
        )
    }

    #[test]
    fn tables_and_columns_are_those_of_the_schema() {
        let read = super::read(
            "SELECT o.user_id, SUM(o.total)::bigint AS revenue FROM orders o JOIN users u ON u.id = o.user_id WHERE o.created_at > $1 GROUP BY o.user_id ORDER BY revenue DESC",
            &schema(true),
        )
        .unwrap();
        assert_eq!(read.tables, ["orders", "users"]);
        assert!(read.unknown.is_empty(), "{:?}", read.unknown);
        assert_eq!(read.parameters, 1);

        let read = super::read(
            "SELECT totl FROM ordres WHERE id = $1 AND x = $2",
            &schema(true),
        )
        .unwrap();
        assert_eq!(read.unknown, [Unknown::Table("ordres".into())]);
        assert_eq!(read.parameters, 2);

        let read = super::read("SELECT totl FROM orders WHERE o.id = 1", &schema(true)).unwrap();
        assert_eq!(
            read.unknown,
            [Unknown::Column {
                table: None,
                column: "totl".into()
            }]
        );

        let read = super::read(
            "UPDATE orders SET statut = ?1 WHERE id = ?2",
            &schema(false),
        )
        .unwrap();
        assert_eq!(
            read.unknown,
            [Unknown::Column {
                table: Some("orders".into()),
                column: "statut".into()
            }]
        );
        assert_eq!(read.parameters, 2);
    }

    #[test]
    fn what_the_query_defines_is_not_guessed_at() {
        let read = super::read(
            "WITH recent AS (SELECT user_id FROM orders) SELECT whatever FROM recent",
            &schema(true),
        )
        .unwrap();
        assert!(read.unknown.is_empty(), "{:?}", read.unknown);
        let read = super::read("SELECT relname FROM pg_class", &schema(true)).unwrap();
        assert!(read.unknown.is_empty());
        assert!(super::read("SELEC nonsense", &schema(true)).is_none());
    }

    #[test]
    fn a_condition_on_one_table_gives_its_columns() {
        let read = super::read(
            "SELECT id FROM orders WHERE status = $1 AND total > $2",
            &schema(true),
        )
        .unwrap();
        assert_eq!(
            read.filtered,
            Some(("orders".into(), vec!["status".into(), "total".into()]))
        );
        // The reading of a condition stops at a subquery, whose columns are its own.
        let read = super::read(
            "SELECT id FROM orders WHERE status = $1 AND total IN (SELECT $2::bigint)",
            &schema(true),
        )
        .unwrap();
        assert_eq!(
            read.filtered,
            Some(("orders".into(), vec!["status".into()]))
        );
    }
}
