//! The text of a migration's `up.sql`: a header, then its parts, each after a marker line.
//!
//! ```sql
//! -- Draft migration: …
//! -- rename: orders.contact=email
//!
//! -- generated
//! ALTER TABLE products ADD COLUMN category text;
//!
//! -- data: products.category
//! UPDATE products SET category = 'tools';
//!
//! -- before drop: products.kind
//! INSERT INTO product_kinds (product_id, kind) SELECT id, kind FROM products;
//!
//! -- generated
//! ALTER TABLE products ALTER COLUMN category SET NOT NULL;
//! ALTER TABLE products DROP COLUMN kind;
//!
//! -- sql: written by hand
//! CREATE INDEX …;
//! ```
//!
//! The draft is rewritten from the models; what is written by hand (data steps, the steps
//! before a drop, the SQL part) is read back and kept. A step before a drop is optional. A `-- write:` line marks what is left to write.

use crate::diff::Decision;
use crate::sql::Step;

const GENERATED: &str = "-- generated";
const DATA: &str = "-- data: ";
const MOVED: &str = "-- before drop: ";
const SQL: &str = "-- sql: written by hand";
const WRITE: &str = "-- write: ";
const RENAME: &str = "-- rename: ";
const DROP: &str = "-- drop: ";
const BREAKING: &str = "-- breaking: ";

/// The draft's header: what it is, and what can be edited.
pub const DRAFT_HEADER: &[&str] = &[
    "Draft migration, rewritten from the models by `balise dev` and `balise migrate`.",
    "Only the data steps and the SQL written by hand are edited; `balise migrate freeze` makes it a migration.",
];

/// A migration's `up.sql`, read.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    /// The decisions recorded in the header.
    pub decisions: Vec<Decision>,
    /// Each data step's SQL, by column: `products.category`.
    pub data: Vec<(String, String)>,
    /// The SQL of each step before a drop, by column or table: `orders.quantity`.
    pub moved: Vec<(String, String)>,
    /// The SQL written by hand, when it has its part.
    pub sql: Option<String>,
    /// Whether it was frozen with `--breaking`.
    pub breaking: bool,
}

/// What a part of `up.sql` is.
enum Part {
    Header,
    Generated,
    Data(String),
    Moved(String),
    Sql,
}

pub fn parse(text: &str) -> Parsed {
    let mut parsed = Parsed::default();
    let mut part = Part::Header;
    let mut lines: Vec<&str> = Vec::new();
    let close = |part: &Part, lines: &mut Vec<&str>, parsed: &mut Parsed| {
        let body = lines.join("\n").trim().to_string();
        lines.clear();
        match part {
            Part::Data(column) => parsed.data.push((column.clone(), body)),
            Part::Moved(name) => parsed.moved.push((name.clone(), body)),
            Part::Sql => parsed.sql = Some(body),
            Part::Header | Part::Generated => {}
        }
    };
    for line in text.lines() {
        let next = if line == GENERATED {
            Some(Part::Generated)
        } else if line == SQL {
            Some(Part::Sql)
        } else {
            line.strip_prefix(DATA)
                .map(|column| Part::Data(column.trim().to_string()))
                .or_else(|| {
                    line.strip_prefix(MOVED)
                        .map(|name| Part::Moved(name.trim().to_string()))
                })
        };
        if let Some(next) = next {
            close(&part, &mut lines, &mut parsed);
            part = next;
            continue;
        }
        if let Part::Header = part {
            if let Some(value) = line.strip_prefix(RENAME) {
                parsed
                    .decisions
                    .extend(Decision::parse("--rename", value.trim()));
            } else if let Some(value) = line.strip_prefix(DROP) {
                parsed
                    .decisions
                    .extend(Decision::parse("--drop", value.trim()));
            } else if line.starts_with(BREAKING) {
                parsed.breaking = true;
            }
        }
        lines.push(line);
    }
    close(&part, &mut lines, &mut parsed);
    parsed
}

/// What is left to write: the data steps and the SQL part that still have a `-- write:`
/// line, as `products.category` and `the SQL written by hand`.
pub fn unwritten(text: &str) -> Vec<String> {
    let parsed = parse(text);
    let mut left: Vec<String> = parsed
        .data
        .iter()
        .filter(|(_, body)| has_write(body))
        .map(|(column, _)| format!("the data step of `{column}`"))
        .collect();
    if parsed.sql.as_deref().is_some_and(has_write) {
        left.push("the SQL written by hand".into());
    }
    left
}

/// Whether a part still has its `-- write:` line.
pub fn has_write(body: &str) -> bool {
    body.lines()
        .any(|line| line.trim_start().starts_with(WRITE))
}

/// The text of a migration: `header`, the decisions, then the steps, with the data steps and
/// the SQL part of `kept` when they still apply.
pub fn render(
    header: &[&str],
    decisions: &[Decision],
    breaking: bool,
    steps: &[Step],
    kept: &Parsed,
) -> String {
    let mut out = String::new();
    for line in header {
        out.push_str(&format!("-- {line}\n"));
    }
    for decision in decisions {
        match decision {
            Decision::Rename { from, to } => out.push_str(&format!("{RENAME}{from}={to}\n")),
            Decision::Drop(name) => out.push_str(&format!("{DROP}{name}\n")),
        }
    }
    if breaking {
        out.push_str(&format!("{BREAKING}deploy with downtime\n"));
    }
    for step in steps {
        out.push('\n');
        match step {
            Step::Generated(statements) => {
                out.push_str(GENERATED);
                out.push('\n');
                for statement in statements {
                    out.push_str(statement);
                    out.push('\n');
                }
            }
            Step::Moved(name) => {
                out.push_str(&format!("{MOVED}{name}\n"));
                match kept.moved.iter().find(|(n, _)| n == name) {
                    Some((_, body)) if !body.is_empty() => {
                        out.push_str(body);
                        out.push('\n');
                    }
                    _ => out.push_str(&format!(
                        "-- optional: SQL that moves what `{name}` holds before it is dropped, such as an `INSERT … SELECT`\n"
                    )),
                }
            }
            Step::Data(column) => {
                out.push_str(&format!("{DATA}{column}\n"));
                match kept.data.iter().find(|(c, _)| c == column) {
                    Some((_, body)) if !body.is_empty() => {
                        out.push_str(body);
                        out.push('\n');
                    }
                    _ => out.push_str(&format!(
                        "{WRITE}an UPDATE that fills `{column}` on the existing rows, then delete this line\n"
                    )),
                }
            }
        }
    }
    if let Some(sql) = &kept.sql {
        out.push_str(&format!("\n{SQL}\n"));
        if !sql.is_empty() {
            out.push_str(sql);
            out.push('\n');
        }
    }
    out
}

/// The SQL part of a draft, to write: for what the models cannot express.
pub fn sql_part() -> String {
    format!("{WRITE}SQL the models cannot express, then delete this line")
}

/// The data steps of `kept` that `steps` no longer have: what was written for them is lost.
pub fn dropped_steps(steps: &[Step], kept: &Parsed) -> Vec<String> {
    kept.data
        .iter()
        .filter(|(column, body)| {
            !has_write(body)
                && !body.is_empty()
                && !steps
                    .iter()
                    .any(|step| matches!(step, Step::Data(c) if c == column))
        })
        .map(|(column, _)| column.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_by_hand_is_kept() {
        let steps = vec![
            Step::Generated(vec![
                "ALTER TABLE products ADD COLUMN category text;".into(),
            ]),
            Step::Data("products.category".into()),
            Step::Generated(vec![
                "ALTER TABLE products ALTER COLUMN category SET NOT NULL;".into(),
            ]),
        ];
        let decisions = [Decision::parse("--rename", "orders.contact=email").unwrap()];
        let first = render(
            &["Draft migration."],
            &decisions,
            false,
            &steps,
            &Parsed::default(),
        );
        assert!(
            first.contains("-- data: products.category\n-- write: an UPDATE"),
            "{first}"
        );
        assert_eq!(unwritten(&first), ["the data step of `products.category`"]);

        let written = first.replace(
            "-- write: an UPDATE that fills `products.category` on the existing rows, then delete this line",
            "UPDATE products SET category = 'tools';",
        );
        let parsed = parse(&written);
        assert_eq!(parsed.decisions, decisions);
        assert!(unwritten(&written).is_empty());
        let again = render(
            &["Draft migration."],
            &parsed.decisions,
            false,
            &steps,
            &parsed,
        );
        assert_eq!(again, written);

        // The data step is no longer needed: what was written for it is said to be lost.
        assert_eq!(dropped_steps(&steps[..1], &parsed), ["products.category"]);
    }

    #[test]
    fn a_step_before_a_drop_is_optional_and_kept() {
        let steps = vec![
            Step::Generated(vec!["CREATE TABLE order_lines (…);".into()]),
            Step::Moved("orders.quantity".into()),
            Step::Generated(vec!["ALTER TABLE orders DROP COLUMN quantity;".into()]),
        ];
        let first = render(
            &["Draft migration."],
            &[],
            false,
            &steps,
            &Parsed::default(),
        );
        assert!(
            first.contains("\n-- before drop: orders.quantity\n-- optional: SQL that moves what `orders.quantity` holds before it is dropped"),
            "{first}"
        );
        // Nothing to write: dropping it without moving it is a choice.
        assert!(unwritten(&first).is_empty());

        let moved = "INSERT INTO order_lines (order_id, quantity) SELECT id, quantity FROM orders;";
        let written = first.replace(
            "-- optional: SQL that moves what `orders.quantity` holds before it is dropped, such as an `INSERT … SELECT`",
            moved,
        );
        let parsed = parse(&written);
        assert_eq!(
            parsed.moved,
            [("orders.quantity".to_string(), moved.to_string())]
        );
        let again = render(&["Draft migration."], &[], false, &steps, &parsed);
        assert_eq!(again, written);
        // Before the drop that follows it.
        assert!(again.find(moved) < again.find("DROP COLUMN quantity"));
    }

    #[test]
    fn the_sql_part_is_kept_and_must_be_written() {
        let kept = Parsed {
            sql: Some(sql_part()),
            ..Parsed::default()
        };
        let text = render(&["Draft migration."], &[], false, &[], &kept);
        assert_eq!(unwritten(&text), ["the SQL written by hand"]);
        assert_eq!(parse(&text).sql, kept.sql);
    }
}
