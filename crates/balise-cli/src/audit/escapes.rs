//! The escape hatches of the project's code, which `balise audit` lists so that each stays
//! an exception: a query that reads every row (`.unbounded(reason)`), the rows of every
//! owner (`all_owners(reason)`), raw SQL past the owners (`raw_unscoped(reason)`), writes
//! kept when the request fails (`.independent()`), raw SQL (`db.sql`, `db.execute`), and a
//! finding a query accepts (`.accept(PERF0007, reason)`).
//! The code of tests and datasets is left out: it never runs in production.

use std::path::Path;

use balise_core::json::Value;
use syn::visit::Visit;
use syn::{Expr, ExprCall, ExprMethodCall, Lit};

use crate::check::source;

/// One use of an escape hatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Escape {
    /// `unbounded`, `all_owners`, `raw_unscoped`, `independent`, `raw_sql`, `accept`.
    pub kind: &'static str,
    /// `src/orders/mod.rs:12`.
    pub location: String,
    /// The reason it gives; for raw SQL, the SQL; for a finding accepted, its code first.
    pub reason: Option<String>,
    /// For an `all_owners`, who calls it, once the app gives its routes: `behind
    /// `admin::staff_only``, `behind no guard`, `outside a route handler`.
    pub reach: Option<String>,
}

impl Escape {
    pub fn to_value(&self) -> Value {
        let mut fields = vec![
            ("kind".into(), Value::String(self.kind.into())),
            ("location".into(), Value::String(self.location.clone())),
        ];
        if let Some(reason) = &self.reason {
            fields.push(("reason".into(), Value::String(reason.clone())));
        }
        if let Some(reach) = &self.reach {
            fields.push(("reach".into(), Value::String(reach.clone())));
        }
        Value::Object(fields)
    }
}

/// Every escape hatch of `src/`, file by file; each `all_owners` with who calls it, from the
/// routes the app gives.
pub fn find_reached(root: &Path, routes: Option<&Value>) -> Vec<Escape> {
    let mut found = find(root);
    if let Some(routes) = routes {
        for escape in found
            .iter_mut()
            .filter(|escape| escape.kind == "all_owners")
        {
            let function = crate::decisions::function_of(root, escape);
            escape.reach = Some(crate::decisions::reach(&function, routes).short());
        }
    }
    found
}

/// Every escape hatch of `src/`, file by file.
pub fn find(root: &Path) -> Vec<Escape> {
    let mut files = Vec::new();
    source::collect(&root.join("src"), &mut files);
    files.sort();
    let mut found = Vec::new();
    for path in files {
        let name = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if name.ends_with("/tests.rs") || name.contains("/tests/") || name.contains("/seeds/") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(file) = syn::parse_file(&text) else {
            continue;
        };
        let mut in_file = Vec::new();
        let mut reader = Reader {
            file: &name,
            found: &mut in_file,
        };
        reader.visit_file(&file);
        in_file.sort_by_key(|escape| line_of(&escape.location));
        found.extend(in_file);
    }
    found
}

struct Reader<'a> {
    file: &'a str,
    found: &'a mut Vec<Escape>,
}

impl Reader<'_> {
    fn push(&mut self, kind: &'static str, span: proc_macro2::Span, reason: Option<String>) {
        self.found.push(Escape {
            kind,
            location: format!("{}:{}", self.file, span.start().line),
            reason,
            reach: None,
        });
    }
}

impl<'ast> Visit<'ast> for Reader<'_> {
    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        let method = call.method.to_string();
        let first = call.args.first().and_then(text);
        match method.as_str() {
            "unbounded" | "all_owners" | "raw_unscoped" => {
                let kind = match method.as_str() {
                    "unbounded" => "unbounded",
                    "all_owners" => "all_owners",
                    _ => "raw_unscoped",
                };
                self.push(kind, call.method.span(), first);
            }
            "accept" => {
                let code = match call.args.first() {
                    Some(Expr::Path(path)) => {
                        path.path.segments.last().map(|s| s.ident.to_string())
                    }
                    _ => None,
                };
                if let Some(code) = code.filter(|code| code.starts_with("PERF")) {
                    let reason = call.args.iter().nth(1).and_then(text).unwrap_or_default();
                    self.push(
                        "accept",
                        call.method.span(),
                        Some(format!("{code}: {reason}")),
                    );
                }
            }
            "independent" if call.args.is_empty() => {
                self.push("independent", call.method.span(), None);
            }
            // Raw SQL past the owners is listed once, as `raw_unscoped`.
            "sql" | "execute"
                if first.is_some()
                    && !matches!(
                        call.receiver.as_ref(),
                        Expr::MethodCall(inner) if inner.method == "raw_unscoped"
                    ) =>
            {
                self.push("raw_sql", call.method.span(), first);
            }
            _ => {}
        }
        syn::visit::visit_expr_method_call(self, call);
    }

    /// `Order::all_owners("reason")`.
    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        if let Expr::Path(path) = call.func.as_ref()
            && let Some(last) = path.path.segments.last()
            && last.ident == "all_owners"
        {
            self.push(
                "all_owners",
                last.ident.span(),
                call.args.first().and_then(text),
            );
        }
        syn::visit::visit_expr_call(self, call);
    }
}

fn line_of(location: &str) -> usize {
    location
        .rsplit_once(':')
        .and_then(|(_, line)| line.parse().ok())
        .unwrap_or(0)
}

/// The text of a string literal, on one line.
fn text(expr: &Expr) -> Option<String> {
    let Expr::Lit(literal) = expr else {
        return None;
    };
    let Lit::Str(text) = &literal.lit else {
        return None;
    };
    Some(
        text.value()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_escape_hatch_is_found_with_its_reason() {
        let root = std::env::temp_dir().join("balise-escapes");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src/orders")).unwrap();
        std::fs::write(
            root.join("src/orders/mod.rs"),
            r#"
async fn export(db: Db) -> Result<()> {
    let orders = Order::all_owners("the nightly export")
        .query()
        .unbounded("every order, once a night")
        .all(db)
        .await?;
    db.independent().create(NewAttempt { at }).await?;
    let rows = db.raw_unscoped("totals of every user").sql::<Total>("SELECT 1", ()).await?;
    db.execute("UPDATE shops SET visits = 0", ()).await?;
    Shop::query().filter(|s| s.name.contains(term)).accept(PERF0007, "a few shops").limit(5).all(db).await?;
    Ok(())
}
"#,
        )
        .unwrap();
        std::fs::write(
            root.join("src/orders/tests.rs"),
            "fn t() { Order::all_owners(\"a test\"); }",
        )
        .unwrap();
        let kinds: Vec<(&str, String, Option<String>)> = find(&root)
            .into_iter()
            .map(|e| (e.kind, e.location, e.reason))
            .collect();
        let at = |line: u32| format!("src/orders/mod.rs:{line}");
        let some = |text: &str| Some(text.to_string());
        assert_eq!(
            kinds,
            [
                ("all_owners", at(3), some("the nightly export")),
                ("unbounded", at(5), some("every order, once a night")),
                ("independent", at(8), None),
                ("raw_unscoped", at(9), some("totals of every user")),
                ("raw_sql", at(10), some("UPDATE shops SET visits = 0")),
                ("accept", at(11), some("PERF0007: a few shops")),
            ]
        );
    }
}
