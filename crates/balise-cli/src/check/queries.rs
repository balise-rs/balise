//! What `balise check` reads in the project's queries, without a database, against the
//! schema of the models the app gives: the builder's chains, `Order::query().filter(…)`,
//! for the indexes they need (`PERF0007`) and how they count and number pages on a large
//! table (`PERF0008`, `PERF0009`); raw SQL, for the names it uses, its parameters and the
//! owners of its rows (`DB0035`, `DB0036`, `DB0037`); and a task that captures the request's
//! `db` (`CMP0051`).
//!
//! A query whose table declares no size is a candidate: counted on the last line, listed in
//! the JSON. A chain kept in a variable of the function, `let mut orders = …;`, then `orders
//! = orders.filter(…)` and `orders.page(…)`, is followed; a filter added in an `if`, a `match`
//! or a loop may not run, so the query is judged without it. A chain passed to another
//! function or returned is not followed: what is not read is not reported.

use std::path::Path;

use balise_core::error_codes::{
    CMP0051, DB0035, DB0036, DB0037, ErrorCode, PERF0007, PERF0008, PERF0009,
};
use balise_core::event::Level;
use balise_core::json::{Number, Value};
use balise_orm::ranked;
use proc_macro2::Span;
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::{Expr, ExprMethodCall, FnArg, Lit, Member, Pat, Type};

use super::diagnostic::{Diagnostic, Edit, Line, Severity};
use super::raw_sql::{self, Unknown};
use super::source;
use crate::value::{array, get};

/// The tables of the models, as `balise schema` gives them.
pub struct Schema {
    pub postgres: bool,
    pub tables: Vec<Table>,
}

pub struct Table {
    pub name: String,
    pub model: String,
    /// Each field with its column: `("shop", "shop_id")`.
    pub columns: Vec<(String, String)>,
    /// The columns of each index, the primary key's first.
    pub indexes: Vec<Vec<String>>,
    /// The field to the owner, for a model `owned_by` its owner.
    pub owned_by: Option<String>,
    /// Whether its rows have an owner, `owned_by` or `owned_through`.
    pub owned: bool,
    /// The columns of a few values only, a boolean or an enum: an index on them alone does
    /// not narrow a read enough to be worth its cost.
    pub few_values: Vec<String>,
    pub expected_rows: Option<u64>,
    /// `src/orders/model.rs:12`.
    pub location: String,
}

impl Schema {
    /// Reads what the app's `schema` command answers.
    pub fn read(value: &Value) -> Schema {
        let text = |value: &Value, key| {
            get(value, key)
                .and_then(crate::commands::routes::as_text)
                .unwrap_or_default()
                .to_string()
        };
        let tables = array(value, "tables")
            .iter()
            .map(|table| {
                let few_values = array(table, "columns")
                    .iter()
                    .filter(|column| {
                        let name = text(column, "name");
                        text(column, "type").eq_ignore_ascii_case("boolean")
                            || text(column, "check").starts_with(&format!("{name} IN ("))
                    })
                    .map(|column| text(column, "name"))
                    .collect();
                let columns = array(table, "columns")
                    .iter()
                    .map(|column| {
                        let name = text(column, "name");
                        let field = get(column, "field")
                            .and_then(crate::commands::routes::as_text)
                            .map_or_else(|| name.clone(), str::to_string);
                        (field, name)
                    })
                    .collect();
                let mut indexes = vec![vec!["id".to_string()]];
                indexes.extend(array(table, "indexes").iter().map(|index| {
                    array(index, "columns")
                        .iter()
                        .filter_map(crate::commands::routes::as_text)
                        .map(str::to_string)
                        .collect()
                }));
                let owner = text(table, "owner");
                let owner_field = get(table, "owner_field")
                    .and_then(crate::commands::routes::as_text)
                    .map(str::to_string);
                Table {
                    name: text(table, "name"),
                    model: text(table, "model"),
                    columns,
                    indexes,
                    owned_by: owner_field.filter(|_| owner.starts_with("owned by")),
                    owned: owner != "public",
                    few_values,
                    expected_rows: match get(table, "expected_rows") {
                        Some(Value::Number(Number::Unsigned(rows))) => Some(*rows),
                        Some(Value::Number(Number::Integer(rows))) => u64::try_from(*rows).ok(),
                        _ => None,
                    },
                    location: text(table, "location"),
                }
            })
            .collect();
        Schema {
            postgres: text(value, "engine") == "postgres",
            tables,
        }
    }

    pub fn table(&self, name: &str) -> Option<&Table> {
        self.tables.iter().find(|table| table.name == name)
    }

    fn model(&self, model: &str) -> Option<&Table> {
        self.tables.iter().find(|table| table.model == model)
    }

    #[cfg(test)]
    pub fn for_tests(postgres: bool, tables: &[(&str, &[&str])]) -> Schema {
        Schema {
            postgres,
            tables: tables
                .iter()
                .map(|(name, columns)| Table {
                    name: name.to_string(),
                    model: name.to_string(),
                    columns: columns
                        .iter()
                        .map(|c| (c.to_string(), c.to_string()))
                        .collect(),
                    indexes: vec![vec!["id".into()]],
                    owned_by: None,
                    owned: false,
                    few_values: Vec::new(),
                    expected_rows: None,
                    location: String::new(),
                })
                .collect(),
        }
    }
}

impl Table {
    pub fn has_column(&self, column: &str) -> bool {
        self.columns.iter().any(|(_, c)| c == column)
    }

    fn column_of(&self, field: &str) -> Option<&str> {
        self.columns
            .iter()
            .find(|(f, _)| f == field)
            .map(|(_, c)| c.as_str())
    }

    fn field_of<'a>(&'a self, column: &'a str) -> &'a str {
        self.columns
            .iter()
            .find(|(_, c)| c == column)
            .map_or(column, |(f, _)| f.as_str())
    }
}

/// What the queries of the project's code tell: its findings, its candidates, and the
/// findings it accepts.
#[derive(Default)]
pub struct Found {
    pub diagnostics: Vec<Diagnostic>,
    pub candidates: Vec<Diagnostic>,
    pub accepted: Vec<Accepted>,
}

/// A finding a query accepts: `.accept(PERF0007, "reason")`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accepted {
    pub code: String,
    pub reason: String,
    /// `src/orders/mod.rs:12`.
    pub location: String,
    /// `orders::search`.
    pub function: String,
    /// The table of the query, when the schema says it.
    pub table: Option<String>,
    /// The rows its model declares.
    pub rows: Option<u64>,
}

/// Reads every Rust file of `src/`. Without a schema, only what needs none: the tasks.
pub fn check(root: &Path, schema: Option<&Schema>) -> Found {
    let mut files = Vec::new();
    source::collect(&root.join("src"), &mut files);
    files.sort();
    let mut found = Found::default();
    for path in files {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(file) = syn::parse_file(&text) else {
            continue;
        };
        let name = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let mut reader = Reader {
            root,
            file: &name,
            lines: text.lines().collect(),
            schema,
            dbs: Vec::new(),
            chains: Vec::new(),
            locals: Vec::new(),
            optional: 0,
            found: &mut found,
        };
        reader.visit_file(&file);
    }
    found
}

struct Reader<'a> {
    root: &'a Path,
    file: &'a str,
    lines: Vec<&'a str>,
    schema: Option<&'a Schema>,
    /// The parameters of type `Db` of the function being read.
    dbs: Vec<String>,
    /// Where the chains read so far start: `.page(…)` inside `.page(…).with_total()` is the
    /// same chain.
    chains: Vec<(usize, usize)>,
    /// The variables of the function being read that hold a chain not run yet, `let mut
    /// orders = Order::owned_by(&user).query()`, as built so far.
    locals: Vec<(String, Chain)>,
    /// How many branches that may not run enclose what is read: an `if`, a `match`, a loop.
    optional: usize,
    found: &'a mut Found,
}

impl<'ast> Visit<'ast> for Reader<'_> {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        let outer = std::mem::replace(&mut self.dbs, db_parameters(item.sig.inputs.iter()));
        let locals = std::mem::take(&mut self.locals);
        syn::visit::visit_item_fn(self, item);
        self.dbs = outer;
        self.locals = locals;
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        let outer = std::mem::replace(&mut self.dbs, db_parameters(item.sig.inputs.iter()));
        let locals = std::mem::take(&mut self.locals);
        syn::visit::visit_impl_item_fn(self, item);
        self.dbs = outer;
        self.locals = locals;
    }

    /// `let mut orders = Order::owned_by(&user).query()…;`: the chain the variable holds.
    fn visit_local(&mut self, local: &'ast syn::Local) {
        let name = match &local.pat {
            Pat::Ident(ident) => Some(ident.ident.to_string()),
            Pat::Type(typed) => match typed.pat.as_ref() {
                Pat::Ident(ident) => Some(ident.ident.to_string()),
                _ => None,
            },
            _ => None,
        };
        let kept = match (&name, &local.init) {
            (Some(_), Some(init)) if self.schema.is_some() => {
                Chain::kept(&init.expr, &self.locals, false)
            }
            _ => None,
        };
        syn::visit::visit_local(self, local);
        if let Some(name) = name {
            self.keep(name, kept);
        }
    }

    /// `orders = orders.filter(…);`: the chain the variable holds from then on.
    fn visit_expr_assign(&mut self, assign: &'ast syn::ExprAssign) {
        let name = match assign.left.as_ref() {
            Expr::Path(path) => path.path.get_ident().map(|ident| ident.to_string()),
            _ => None,
        };
        let kept = match &name {
            Some(_) if self.schema.is_some() => {
                Chain::kept(&assign.right, &self.locals, self.optional > 0)
            }
            _ => None,
        };
        syn::visit::visit_expr_assign(self, assign);
        if let Some(name) = name {
            self.keep(name, kept);
        }
    }

    fn visit_expr_if(&mut self, expr: &'ast syn::ExprIf) {
        self.visit_expr(&expr.cond);
        self.optional += 1;
        self.visit_block(&expr.then_branch);
        if let Some((_, other)) = &expr.else_branch {
            self.visit_expr(other);
        }
        self.optional -= 1;
    }

    fn visit_expr_match(&mut self, expr: &'ast syn::ExprMatch) {
        self.visit_expr(&expr.expr);
        self.optional += 1;
        for arm in &expr.arms {
            self.visit_arm(arm);
        }
        self.optional -= 1;
    }

    fn visit_expr_for_loop(&mut self, expr: &'ast syn::ExprForLoop) {
        self.visit_expr(&expr.expr);
        self.optional += 1;
        self.visit_block(&expr.body);
        self.optional -= 1;
    }

    fn visit_expr_while(&mut self, expr: &'ast syn::ExprWhile) {
        self.visit_expr(&expr.cond);
        self.optional += 1;
        self.visit_block(&expr.body);
        self.optional -= 1;
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if is_spawn(&call.func)
            && let Some(Expr::Closure(closure)) = call.args.first()
        {
            self.captured(closure);
        }
        syn::visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        if let Some(schema) = self.schema {
            if let Some(chain) = Chain::read(call, &self.locals) {
                let start = chain.span.start();
                if !self.chains.contains(&(start.line, start.column)) {
                    self.chains.push((start.line, start.column));
                    self.chain(schema, &chain);
                }
            }
            if let Some(raw) = Raw::read(call) {
                self.raw(schema, &raw);
            }
        }
        if call.method == "accept"
            && let Some(code) = call.args.first().and_then(accepted_code)
        {
            self.accepted(call, code);
        }
        syn::visit::visit_expr_method_call(self, call);
    }
}

/// The names of a function's parameters of type `Db`.
fn db_parameters<'a>(inputs: impl Iterator<Item = &'a FnArg>) -> Vec<String> {
    inputs
        .filter_map(|input| match input {
            FnArg::Typed(typed) if last_segment(&typed.ty).as_deref() == Some("Db") => {
                match typed.pat.as_ref() {
                    Pat::Ident(ident) => Some(ident.ident.to_string()),
                    _ => None,
                }
            }
            _ => None,
        })
        .collect()
}

fn last_segment(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(path) => path.path.segments.last().map(|s| s.ident.to_string()),
        _ => None,
    }
}

/// `balise::spawn(…)`, or `spawn(…)` imported from it: not `tokio::spawn`.
fn is_spawn(func: &Expr) -> bool {
    let Expr::Path(path) = func else {
        return false;
    };
    let segments: Vec<String> = path
        .path
        .segments
        .iter()
        .map(|s| s.ident.to_string())
        .collect();
    matches!(
        segments.iter().map(String::as_str).collect::<Vec<_>>()[..],
        ["spawn"] | ["balise", "spawn"]
    )
}

impl Reader<'_> {
    /// `CMP0051`: the closure given to `spawn` uses a `db` of the function around it.
    fn captured(&mut self, closure: &syn::ExprClosure) {
        if self.dbs.is_empty() {
            return;
        }
        let own: Vec<String> = closure
            .inputs
            .iter()
            .filter_map(|input| match input {
                Pat::Ident(ident) => Some(ident.ident.to_string()),
                Pat::Type(typed) => match typed.pat.as_ref() {
                    Pat::Ident(ident) => Some(ident.ident.to_string()),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        let names: Vec<String> = self
            .dbs
            .iter()
            .filter(|name| !own.contains(name))
            .cloned()
            .collect();
        let mut uses = Uses {
            names: &names,
            found: None,
        };
        uses.visit_expr(&closure.body);
        if let Some((name, span)) = uses.found {
            let diagnostic = Diagnostic::coded(Severity::Error, CMP0051, &[("name", &name)], &[]);
            let diagnostic = self.located(diagnostic, span, name.len());
            self.found.diagnostics.push(diagnostic);
        }
    }

    /// The chain `name` holds from now on, if it holds one.
    fn keep(&mut self, name: String, chain: Option<Chain>) {
        self.locals.retain(|(local, _)| *local != name);
        if let Some(chain) = chain {
            self.locals.push((name, chain));
        }
    }

    /// A finding accepted on a query, or on a relation `.with(|s| s.orders.accept(…))`, with
    /// the table of its rows.
    fn accepted(&mut self, call: &ExprMethodCall, code: String) {
        let reason = match call.args.iter().nth(1) {
            Some(Expr::Lit(literal)) => match &literal.lit {
                Lit::Str(text) => text.value(),
                _ => String::new(),
            },
            _ => String::new(),
        };
        let mut receiver = call.receiver.as_ref();
        while let Expr::MethodCall(inner) = receiver {
            receiver = inner.receiver.as_ref();
        }
        let table = self.schema.and_then(|schema| match receiver {
            // `Order::query()`, `Order::owned_by(…)`: the table of the model.
            Expr::Call(root) => match root.func.as_ref() {
                Expr::Path(path) => {
                    let segments: Vec<String> = path
                        .path
                        .segments
                        .iter()
                        .map(|s| s.ident.to_string())
                        .collect();
                    let [.., model, _] = &segments[..] else {
                        return None;
                    };
                    schema.model(model)
                }
                _ => None,
            },
            // `s.orders`: the table of the relation, named as its field.
            Expr::Field(field) => match &field.member {
                Member::Named(name) => schema.table(&name.to_string()),
                _ => None,
            },
            _ => None,
        });
        let line = call.method.span().start().line;
        self.found.accepted.push(Accepted {
            code,
            reason,
            location: format!("{}:{line}", self.file),
            function: source::function_at(self.root, self.file, line)
                .unwrap_or_else(|| source::module_path(self.file)),
            table: table.map(|t| t.name.clone()),
            rows: table.and_then(|t| t.expected_rows),
        });
    }

    /// `PERF0007`, `PERF0008`, `PERF0009` for a chain of the builder, but those it accepts.
    fn chain(&mut self, schema: &Schema, chain: &Chain) {
        let Some(table) = schema.model(&chain.model) else {
            return;
        };
        let large = |code: &'static ErrorCode| {
            let rows = table.expected_rows?;
            (rows >= balise_orm::LARGE_TABLE).then(|| {
                Diagnostic::coded(
                    Severity::Warning,
                    code,
                    &[("table", &table.name), ("rows", &rows_text(rows))],
                    &[],
                )
            })
        };
        let accepts = |code: &ErrorCode| chain.accepted.iter().any(|c| c == code.code());
        if chain.with_total
            && schema.postgres
            && !accepts(PERF0008)
            && let Some(diagnostic) = large(PERF0008)
        {
            let mut diagnostic = self.located(diagnostic, chain.span, chain.width);
            diagnostic.edit = Some(Edit::Rename {
                location: format!("{}:{}", self.file, chain.with_total_line),
                from: "with_total".into(),
                to: "with_estimated_total".into(),
            });
            self.found.diagnostics.push(diagnostic);
        }
        if chain.numbered
            && !accepts(PERF0009)
            && let Some(diagnostic) = large(PERF0009)
        {
            let diagnostic = self.located(diagnostic, chain.span, chain.width);
            self.found.diagnostics.push(diagnostic);
        }
        let column = |field: &String| table.column_of(field).map(str::to_string);
        let mut equal: Vec<String> = chain.equal.iter().filter_map(column).collect();
        if chain.owned
            && let Some(owner) = table.owned_by.as_deref().and_then(|f| table.column_of(f))
        {
            equal.insert(0, owner.to_string());
        }
        let compared: Vec<String> = chain.compared.iter().filter_map(column).collect();
        let searched: Vec<String> = chain.searched.iter().filter_map(column).collect();
        let sorted: Vec<String> = match chain.limited {
            true => chain.sorted.iter().filter_map(column).collect(),
            false => Vec::new(),
        };
        if !accepts(PERF0007)
            && let Some(missing) = missing_index(table, &equal, &compared, &searched, &sorted)
        {
            self.index(table, missing, chain.span, chain.width);
        }
    }

    /// `DB0035`, `DB0036`, `DB0037`, then the index of a condition on one table.
    fn raw(&mut self, schema: &Schema, raw: &Raw) {
        let Some(read) = raw_sql::read(&raw.sql, schema) else {
            return;
        };
        let width = raw.method.len();
        for unknown in &read.unknown {
            let (what, fix) = match unknown {
                Unknown::Table(table) => (
                    format!("The SQL names a table `{table}` that no model has"),
                    format!(
                        "Name a table of the schema: {}. `balise schema` shows their columns.",
                        listed(schema.tables.iter().map(|t| t.name.as_str()))
                    ),
                ),
                Unknown::Column {
                    table: Some(table),
                    column,
                } => (
                    format!("The SQL names a column `{column}` that `{table}` does not have"),
                    match schema.table(table) {
                        Some(table) => format!(
                            "Name a column of `{}`: {}.",
                            table.name,
                            listed(table.columns.iter().map(|(_, c)| c.as_str()))
                        ),
                        None => "Name a column of the table: `balise schema` lists them.".into(),
                    },
                ),
                Unknown::Column {
                    table: None,
                    column,
                } => (
                    format!("The SQL names a column `{column}` that none of its tables has"),
                    format!(
                        "Name a column of {}: `balise schema` lists them, or give the value an alias with `AS`.",
                        listed(read.tables.iter().map(|t| t.as_str()))
                    ),
                ),
            };
            let diagnostic = Diagnostic::coded(
                Severity::Error,
                DB0035,
                &[("what", &what)],
                &[("fix", &fix)],
            );
            let diagnostic = self.located(diagnostic, raw.span, width);
            self.found.diagnostics.push(diagnostic);
        }
        if let Some(given) = raw.given
            && given != read.parameters
        {
            let expected = match read.parameters {
                0 => "no parameter".to_string(),
                1 => "`$1`".to_string(),
                n => format!("`$1` to `${n}`"),
            };
            let given = match given {
                0 => "none".to_string(),
                1 => "one value".to_string(),
                n => format!("{n} values"),
            };
            let diagnostic = Diagnostic::coded(
                Severity::Error,
                DB0036,
                &[("expected", &expected), ("given", &given)],
                &[],
            );
            let diagnostic = self.located(diagnostic, raw.span, width);
            self.found.diagnostics.push(diagnostic);
        }
        if !raw.unscoped
            && let Some(table) = read
                .tables
                .iter()
                .filter_map(|t| schema.table(t))
                .find(|t| t.owned)
        {
            let diagnostic = Diagnostic::coded(
                Severity::Error,
                DB0037,
                &[("table", &table.name), ("method", &raw.method)],
                &[("model", &table.model), ("method", &raw.method)],
            );
            let diagnostic = self.located(diagnostic, raw.span, width);
            self.found.diagnostics.push(diagnostic);
        }
        if let Some((table, columns)) = &read.filtered
            && let Some(table) = schema.table(table)
            && let Some(missing) = missing_index(table, &[], columns, &[], &[])
        {
            self.index(table, missing, raw.span, width);
        }
    }

    /// `PERF0007` for `table`, as its declared size ranks it.
    fn index(&mut self, table: &Table, missing: Missing, span: Span, width: usize) {
        let Some(level) = ranked(table.expected_rows) else {
            return;
        };
        let field = |column: &String| table.field_of(column).to_string();
        let edit = match &missing {
            Missing::Filter(columns) | Missing::Sort { index: columns, .. } => Some(Edit::Index {
                model: table.model.clone(),
                location: table.location.clone(),
                fields: columns.iter().map(field).collect(),
            }),
            Missing::Search(_) => None,
        };
        let (reason, mut fix) = match &missing {
            Missing::Filter(columns) => (
                format!("for a filter on {}", quoted(columns)),
                format!(
                    "Add `#[index({})]` to `{}` ({}): the draft migration creates it.",
                    columns.iter().map(field).collect::<Vec<_>>().join(", "),
                    table.model,
                    table.location
                ),
            ),
            Missing::Search(columns) => (
                format!("for a search inside the text of {}", quoted(columns)),
                "An index cannot serve a search inside text: add a filter on an indexed column first, such as the owner of the rows.".to_string(),
            ),
            Missing::Sort { sorted, index } => (
                format!("to sort on {}", quoted(sorted)),
                format!(
                    "Add `#[index({})]` to `{}` ({}): rows with the same values are sorted by id, so the index ends with it.",
                    index.iter().map(field).collect::<Vec<_>>().join(", "),
                    table.model,
                    table.location
                ),
            ),
        };
        if table.expected_rows.is_none() {
            fix.push_str(&format!(
                " If the table stays small, declare its size instead, `#[model(expected_rows = \"5k\")]` on `{}`: a small table is not reported.",
                table.model
            ));
        }
        let diagnostic = Diagnostic::coded(
            Severity::Warning,
            PERF0007,
            &[("table", &table.name), ("reason", &reason)],
            &[("fix", &fix)],
        );
        let mut diagnostic = self.located(diagnostic, span, width);
        diagnostic.edit = edit;
        match level {
            Level::Warn => self.found.diagnostics.push(diagnostic),
            _ => self.found.candidates.push(diagnostic),
        }
    }

    /// At `span`, underlined over `width` characters.
    fn located(&self, mut diagnostic: Diagnostic, span: Span, width: usize) -> Diagnostic {
        let start = span.start();
        let (line, column) = (start.line, start.column + 1);
        diagnostic.file = Some(self.file.to_string());
        diagnostic.line = line;
        diagnostic.column = column;
        diagnostic.function = source::function_at(self.root, self.file, line);
        if let Some(text) = self.lines.get(line.wrapping_sub(1)) {
            diagnostic.snippet = vec![Line {
                number: line,
                text: text.to_string(),
                start: column,
                end: column + width,
            }];
        }
        diagnostic
    }
}

/// Where a closure uses one of `names`.
struct Uses<'a> {
    names: &'a [String],
    found: Option<(String, Span)>,
}

impl<'ast> Visit<'ast> for Uses<'_> {
    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        if self.found.is_none()
            && let Some(ident) = path.path.get_ident()
            && self.names.iter().any(|name| ident == name)
        {
            self.found = Some((ident.to_string(), ident.span()));
        }
        syn::visit::visit_expr_path(self, path);
    }
}

/// A chain of the query builder, read from its last call to its model.
#[derive(Debug, Clone)]
struct Chain {
    model: String,
    /// Read with `owned_by(…)`: one owner's rows.
    owned: bool,
    /// The fields compared for equality, then with other comparisons.
    equal: Vec<String>,
    compared: Vec<String>,
    /// The fields searched inside: `contains`, `starts_with`.
    searched: Vec<String>,
    /// The fields of `order_by`, in order.
    sorted: Vec<String>,
    /// Whether it reads some rows only: a limit, a page, `first`.
    limited: bool,
    with_total: bool,
    /// The line of `.with_total()`.
    with_total_line: usize,
    numbered: bool,
    /// The codes of its `.accept(…)`.
    accepted: Vec<String>,
    span: Span,
    width: usize,
}

/// What ends a chain: the methods that run the query.
const TERMINALS: &[&str] = &[
    "all",
    "page",
    "page_numbered",
    "first",
    "one",
    "count",
    "exists",
    "update",
    "delete",
    "with_total",
    "with_estimated_total",
];

impl Chain {
    /// The chain that `call` ends, when it is one of the builder: from its model, or from a
    /// variable that holds one.
    fn read(call: &ExprMethodCall, locals: &[(String, Chain)]) -> Option<Chain> {
        if !TERMINALS.contains(&call.method.to_string().as_str()) {
            return None;
        }
        let (calls, root) = calls_of(call);
        let mut chain = Chain::root(root, &calls, locals)?;
        for call in calls {
            chain.apply(call, false);
        }
        Some(chain)
    }

    /// The chain a `let` or an assignment keeps in a variable, not run yet. In a branch that
    /// may not run, `optional`, its filters are left out: the query is judged on the rows it
    /// reads without them; its sort and limit count.
    fn kept(expr: &Expr, locals: &[(String, Chain)], optional: bool) -> Option<Chain> {
        let (calls, root) = match expr {
            Expr::MethodCall(call) if TERMINALS.contains(&call.method.to_string().as_str()) => {
                return None;
            }
            Expr::MethodCall(call) => calls_of(call),
            other => (Vec::new(), other),
        };
        let mut chain = Chain::root(root, &calls, locals)?;
        for call in calls {
            chain.apply(call, optional);
        }
        Some(chain)
    }

    /// What a chain starts from: `Order::query()`, `Order::owned_by(…).query()` or
    /// `Order::all_owners(…).query()`, or a variable holding one.
    fn root(root: &Expr, calls: &[&ExprMethodCall], locals: &[(String, Chain)]) -> Option<Chain> {
        if let Expr::Path(path) = root
            && let Some(ident) = path.path.get_ident()
        {
            return locals
                .iter()
                .rev()
                .find(|(name, _)| ident == name)
                .map(|(_, chain)| chain.clone());
        }
        let Expr::Call(root) = root else {
            return None;
        };
        let Expr::Path(path) = root.func.as_ref() else {
            return None;
        };
        let segments: Vec<String> = path
            .path
            .segments
            .iter()
            .map(|s| s.ident.to_string())
            .collect();
        let [.., model, function] = &segments[..] else {
            return None;
        };
        if !model.starts_with(|c: char| c.is_ascii_uppercase())
            || !matches!(function.as_str(), "query" | "owned_by" | "all_owners")
        {
            return None;
        }
        let queried =
            function == "query" || calls.first().is_some_and(|first| first.method == "query");
        if !queried {
            return None;
        }
        Some(Chain {
            model: model.clone(),
            owned: function == "owned_by",
            equal: Vec::new(),
            compared: Vec::new(),
            searched: Vec::new(),
            sorted: Vec::new(),
            limited: false,
            with_total: false,
            with_total_line: 0,
            numbered: false,
            accepted: Vec::new(),
            span: root.span(),
            width: model.len() + 2 + function.len(),
        })
    }

    /// What `call` adds to the chain; a filter `optional` adds nothing.
    fn apply(&mut self, call: &ExprMethodCall, optional: bool) {
        let method = call.method.to_string();
        match method.as_str() {
            "filter" if !optional => {
                if let Some(Expr::Closure(closure)) = call.args.first() {
                    let mut fields = Fields::of(closure);
                    fields.visit_expr(&closure.body);
                    self.equal.extend(fields.equal);
                    self.compared.extend(fields.compared);
                    self.searched.extend(fields.searched);
                }
            }
            "order_by" => {
                if let Some(Expr::Closure(closure)) = call.args.first() {
                    let mut fields = Fields::of(closure);
                    fields.visit_expr(&closure.body);
                    self.sorted.extend(fields.sorted);
                }
            }
            "limit" | "page" | "page_numbered" | "first" | "one" | "exists" => {
                self.limited = true;
                self.numbered |= method == "page_numbered";
            }
            "with_total" => {
                self.with_total = true;
                self.with_total_line = call.method.span().start().line;
            }
            "accept" => self
                .accepted
                .extend(call.args.first().and_then(accepted_code)),
            _ => {}
        }
    }
}

/// The calls of a chain that `call` ends, first to last, and what the first is called on.
fn calls_of(call: &ExprMethodCall) -> (Vec<&ExprMethodCall>, &Expr) {
    let mut calls = vec![call];
    let mut receiver = call.receiver.as_ref();
    while let Expr::MethodCall(inner) = receiver {
        calls.push(inner);
        receiver = inner.receiver.as_ref();
    }
    calls.reverse();
    (calls, receiver)
}

/// `PERF0007` in `.accept(PERF0007, …)`, or `balise::PERF0007`.
fn accepted_code(expr: &Expr) -> Option<String> {
    let Expr::Path(path) = expr else {
        return None;
    };
    let name = path.path.segments.last()?.ident.to_string();
    name.starts_with("PERF").then_some(name)
}

/// The fields a closure of the builder reads, `|o| o.status.eq(…)`, by what it does with them.
#[derive(Default)]
struct Fields {
    parameter: String,
    equal: Vec<String>,
    compared: Vec<String>,
    searched: Vec<String>,
    sorted: Vec<String>,
}

impl Fields {
    fn of(closure: &syn::ExprClosure) -> Fields {
        let parameter = match closure.inputs.first() {
            Some(Pat::Ident(ident)) => ident.ident.to_string(),
            _ => String::new(),
        };
        Fields {
            parameter,
            ..Fields::default()
        }
    }
}

impl<'ast> Visit<'ast> for Fields {
    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        // `o.status.eq(…)`: a method on a field of the closure's parameter.
        if let Expr::Field(field) = call.receiver.as_ref()
            && let Expr::Path(base) = field.base.as_ref()
            && base.path.is_ident(&self.parameter)
            && let Member::Named(name) = &field.member
        {
            let name = name.to_string();
            let list = match call.method.to_string().as_str() {
                "eq" => Some(&mut self.equal),
                "ne" | "gt" | "ge" | "lt" | "le" | "is_in" | "between" | "is_null"
                | "is_not_null" => Some(&mut self.compared),
                "contains" | "starts_with" => Some(&mut self.searched),
                "desc" | "asc" => Some(&mut self.sorted),
                _ => None,
            };
            if let Some(list) = list
                && !list.contains(&name)
            {
                list.push(name);
            }
        }
        syn::visit::visit_expr_method_call(self, call);
    }
}

/// A call of raw SQL: `db.sql("…", (…))`, `db.execute(…)`, or through `raw_unscoped`.
struct Raw {
    sql: String,
    method: String,
    /// How many values the call gives, when its parameters are a tuple written there.
    given: Option<usize>,
    unscoped: bool,
    span: Span,
}

impl Raw {
    fn read(call: &ExprMethodCall) -> Option<Raw> {
        let method = call.method.to_string();
        if method != "sql" && method != "execute" {
            return None;
        }
        let Some(Expr::Lit(literal)) = call.args.first() else {
            return None;
        };
        let Lit::Str(sql) = &literal.lit else {
            return None;
        };
        let given = match call.args.iter().nth(1) {
            Some(Expr::Tuple(tuple)) => Some(tuple.elems.len()),
            _ => None,
        };
        let unscoped = matches!(
            call.receiver.as_ref(),
            Expr::MethodCall(inner) if inner.method == "raw_unscoped"
        );
        Some(Raw {
            sql: sql.value(),
            span: call.method.span(),
            method,
            given,
            unscoped,
        })
    }
}

/// What index a query lacks.
#[derive(Debug, PartialEq, Eq)]
enum Missing {
    Filter(Vec<String>),
    Search(Vec<String>),
    Sort {
        sorted: Vec<String>,
        index: Vec<String>,
    },
}

/// Whether an index serves a query with these columns: one starting with a column of its
/// filter, which then keeps the read to the rows it finds; without one, for a sort with a
/// limit, one with the columns compared for equality, then those of the sort.
fn missing_index(
    table: &Table,
    equal: &[String],
    compared: &[String],
    searched: &[String],
    sorted: &[String],
) -> Option<Missing> {
    let filtered: Vec<String> = equal.iter().chain(compared).cloned().collect();
    let starts_with = |columns: &[String]| {
        table
            .indexes
            .iter()
            .any(|index| index.first().is_some_and(|first| columns.contains(first)))
    };
    // An index on a boolean or an enum alone is not suggested: it does not narrow the read.
    let narrowing: Vec<String> = filtered
        .iter()
        .filter(|c| !table.few_values.contains(c))
        .cloned()
        .collect();
    if !narrowing.is_empty() && !starts_with(&narrowing) {
        return Some(Missing::Filter(filtered));
    }
    // A filter an index serves, such as the owner of the rows, reads these rows only: their
    // sort or search is not reported, an index for each would cost more than it saves.
    if starts_with(&narrowing) {
        return None;
    }
    if !searched.is_empty() {
        return Some(Missing::Search(searched.to_vec()));
    }
    let sorted: Vec<String> = sorted.iter().filter(|c| *c != "id").cloned().collect();
    if sorted.is_empty() {
        return None;
    }
    let in_order = table.indexes.iter().any(|index| {
        let skipped = index.iter().take_while(|c| equal.contains(c)).count();
        index[skipped..].starts_with(&sorted)
    });
    match in_order {
        true => None,
        false => {
            let mut index: Vec<String> = equal.to_vec();
            index.extend(sorted.iter().cloned());
            index.push("id".into());
            Some(Missing::Sort { sorted, index })
        }
    }
}

/// `1M`, `250k`, `500`.
pub(crate) fn rows_text(rows: u64) -> String {
    for (scale, suffix) in [(1_000_000_000, "G"), (1_000_000, "M"), (1_000, "k")] {
        if rows >= scale && rows.is_multiple_of(scale / 10) {
            let tenths = rows / (scale / 10);
            return match tenths % 10 {
                0 => format!("{}{suffix}", tenths / 10),
                rest => format!("{}.{rest}{suffix}", tenths / 10),
            };
        }
    }
    rows.to_string()
}

fn quoted(columns: &[String]) -> String {
    listed(columns.iter().map(String::as_str))
}

/// `` `a`, `b` and `c` ``.
fn listed<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let quoted: Vec<String> = names.map(|name| format!("`{name}`")).collect();
    match quoted.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => quoted.join(""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain(code: &str) -> Chain {
        let expr: Expr = syn::parse_str(code).unwrap();
        let mut expr = &expr;
        while let Expr::Await(inner) = expr {
            expr = &inner.base;
        }
        let Expr::MethodCall(call) = expr else {
            panic!("{code}")
        };
        Chain::read(call, &[]).unwrap()
    }

    #[test]
    fn chains_say_what_they_filter_and_sort() {
        let read = chain(
            "Order::owned_by(&user).query().filter(|o| o.status.eq(s).and(o.total.gt(3)).and(o.note.contains(t))).order_by(|o| (o.created_at.desc(), o.id.asc())).page(db, page).with_total()",
        );
        assert_eq!(read.model, "Order");
        assert!(read.owned && read.limited && read.with_total && !read.numbered);
        assert_eq!(read.equal, ["status"]);
        assert_eq!(read.compared, ["total"]);
        assert_eq!(read.searched, ["note"]);
        assert_eq!(read.sorted, ["created_at", "id"]);
        assert!(!chain("Shop::query().filter(|s| s.name.eq(n)).all(db)").limited);
        let expr: Expr = syn::parse_str("orders.iter().filter(|o| o.x.eq(1)).count()").unwrap();
        let Expr::MethodCall(call) = expr else {
            panic!()
        };
        assert!(Chain::read(&call, &[]).is_none());
    }

    fn orders() -> Table {
        Table {
            name: "orders".into(),
            model: "Order".into(),
            columns: [
                ("id", "id"),
                ("user", "user_id"),
                ("status", "status"),
                ("created_at", "created_at"),
            ]
            .iter()
            .map(|(f, c)| (f.to_string(), c.to_string()))
            .collect(),
            indexes: vec![
                vec!["id".into()],
                vec!["user_id".into(), "created_at".into()],
            ],
            owned_by: Some("user".into()),
            owned: true,
            few_values: vec!["status".into()],
            expected_rows: None,
            location: "src/orders/model.rs:7".into(),
        }
    }

    fn columns(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn indexes_serve_filters_and_sorts() {
        let table = orders();
        assert_eq!(
            missing_index(&table, &columns(&["created_at"]), &[], &[], &[]),
            Some(Missing::Filter(columns(&["created_at"])))
        );
        // An enum alone: few values, no index suggested.
        assert_eq!(
            missing_index(&table, &columns(&["status"]), &[], &[], &[]),
            None
        );
        // The owner's index serves the filter, then its sort.
        assert_eq!(
            missing_index(
                &table,
                &columns(&["user_id", "status"]),
                &[],
                &[],
                &columns(&["created_at", "id"])
            ),
            None
        );
        // A filter on the owner reads the owner's rows only: their sort is not reported.
        assert_eq!(
            missing_index(
                &table,
                &columns(&["user_id"]),
                &[],
                &[],
                &columns(&["status"])
            ),
            None
        );
        // An enum narrows nothing: the sort reads every row with its value.
        assert_eq!(
            missing_index(&table, &columns(&["status"]), &[], &[], &columns(&["id"])),
            None
        );
        assert_eq!(
            missing_index(
                &table,
                &columns(&["status"]),
                &[],
                &[],
                &columns(&["created_at"])
            ),
            Some(Missing::Sort {
                sorted: columns(&["created_at"]),
                index: columns(&["status", "created_at", "id"])
            })
        );
        assert_eq!(
            missing_index(&table, &[], &[], &[], &columns(&["created_at", "id"])),
            Some(Missing::Sort {
                sorted: columns(&["created_at"]),
                index: columns(&["created_at", "id"])
            })
        );
        assert_eq!(
            missing_index(&table, &[], &[], &columns(&["status"]), &[]),
            Some(Missing::Search(columns(&["status"])))
        );
        assert_eq!(
            missing_index(&table, &columns(&["id"]), &[], &[], &[]),
            None
        );
    }

    #[test]
    fn a_large_table_is_counted_by_estimate_and_a_task_takes_its_db() {
        let root = std::env::temp_dir().join("balise-check-queries");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("src/main.rs"),
            r#"
async fn list(db: Db, page: PageParams) -> Result<Page<Order>> {
    balise::spawn(async move |db: Db| Order::query().count(db).await);
    tokio::spawn(async move { Order::query().count(db).await });
    Order::owned_by(&user).query().page(db, page).with_total().await
}
"#,
        )
        .unwrap();
        let mut table = orders();
        table.expected_rows = Some(2_000_000);
        let schema = Schema {
            postgres: true,
            tables: vec![table],
        };
        let found = check(&root, Some(&schema));
        let codes: Vec<(&str, usize)> = found
            .diagnostics
            .iter()
            .map(|d| (d.code.as_str(), d.line))
            .collect();
        assert_eq!(codes, [("PERF0008", 5)]);
        assert!(found.diagnostics[0].message.contains("declared at 2M rows"));
        assert_eq!(
            found.diagnostics[0].edit,
            Some(Edit::Rename {
                location: "src/main.rs:5".into(),
                from: "with_total".into(),
                to: "with_estimated_total".into(),
            })
        );
        assert!(found.candidates.is_empty());
    }

    #[test]
    fn an_accepted_finding_is_not_reported_and_waits_for_its_decision() {
        let root = std::env::temp_dir().join("balise-check-accepted");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("src/main.rs"),
            r#"
async fn recent(db: Db) -> Result<Vec<Order>> {
    Order::all_owners("admin")
        .query()
        .filter(|o| o.created_at.gt(since))
        .accept(PERF0007, "an admin screen read once a day")
        .limit(20)
        .all(db)
        .await?;
    Order::all_owners("admin")
        .query()
        .filter(|o| o.created_at.gt(since))
        .limit(20)
        .all(db)
        .await
}
"#,
        )
        .unwrap();
        let mut table = orders();
        table.expected_rows = Some(2_000_000);
        let schema = Schema {
            postgres: true,
            tables: vec![table],
        };
        let found = check(&root, Some(&schema));
        let codes: Vec<(&str, usize)> = found
            .diagnostics
            .iter()
            .map(|d| (d.code.as_str(), d.line))
            .collect();
        assert_eq!(codes, [("PERF0007", 10)]);
        assert_eq!(
            found.diagnostics[0].edit,
            Some(Edit::Index {
                model: "Order".into(),
                location: "src/orders/model.rs:7".into(),
                fields: vec!["created_at".into()],
            })
        );
        assert_eq!(
            found.accepted,
            [Accepted {
                code: "PERF0007".into(),
                reason: "an admin screen read once a day".into(),
                location: "src/main.rs:6".into(),
                function: "recent".into(),
                table: Some("orders".into()),
                rows: Some(2_000_000),
            }]
        );
    }

    #[test]
    fn a_chain_kept_in_a_variable_is_followed() {
        let root = std::env::temp_dir().join("balise-check-locals");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("src/main.rs"),
            r#"
async fn mine(db: Db, page: PageParams, filters: Filters) -> Result<Page<Order>> {
    let mut orders = Order::owned_by(&user)
        .query()
        .order_by(|o| o.created_at.desc());
    if let Some(status) = filters.status {
        orders = orders.filter(|o| o.status.eq(status));
    }
    orders.page(db, page).await
}

async fn every(db: Db, page: PageParams, filters: Filters) -> Result<Page<Order>> {
    let mut orders = Order::all_owners("an admin screen").query();
    if let Some(user) = filters.user {
        orders = orders.filter(|o| o.user.eq(user));
    }
    orders = orders.order_by(|o| o.quantity.desc());
    orders.page(db, page).await
}

async fn found(db: Db) -> Result<Vec<Order>> {
    let orders = Order::all_owners("a job").query();
    let orders = orders.filter(|o| o.quantity.gt(50));
    orders.limit(5).all(db).await
}
"#,
        )
        .unwrap();
        let mut table = orders();
        table.expected_rows = Some(2_000_000);
        table.columns.push(("quantity".into(), "quantity".into()));
        let schema = Schema {
            postgres: true,
            tables: vec![table],
        };
        let found = check(&root, Some(&schema));
        let codes: Vec<(&str, usize)> = found
            .diagnostics
            .iter()
            .map(|d| (d.code.as_str(), d.line))
            .collect();
        // The owner's list is not reported; the list of every owner sorts the whole table
        // when its filter is not given; a filter always applied is followed.
        assert_eq!(codes, [("PERF0007", 13), ("PERF0007", 22)]);
        let messages: Vec<&str> = found
            .diagnostics
            .iter()
            .map(|d| d.message.as_str())
            .collect();
        assert!(
            messages[0].contains("to sort on `quantity`"),
            "{messages:?}"
        );
        assert!(
            messages[1].contains("for a filter on `quantity`"),
            "{messages:?}"
        );
    }

    #[test]
    fn sizes_read_as_they_are_declared() {
        assert_eq!(rows_text(1_000_000), "1M");
        assert_eq!(rows_text(1_500_000), "1.5M");
        assert_eq!(rows_text(250_000), "250k");
        assert_eq!(rows_text(500), "500");
    }
}
