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
//! SQL written anywhere else would be erased by the next rewrite: [`unrecorded`] and
//! [`orphaned`] find it, so that the CLI refuses instead.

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
    "Edit only the data steps and, at the end, the part under `-- sql: written by hand`; `balise migrate freeze` makes it a migration.",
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
#[derive(Clone)]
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
        // A marker written twice, as by hand, names one part.
        match part {
            Part::Data(column) => add(&mut parsed.data, column, body),
            Part::Moved(name) => add(&mut parsed.moved, name, body),
            Part::Sql => match &mut parsed.sql {
                Some(sql) => append(sql, &body),
                None => parsed.sql = Some(body),
            },
            Part::Header | Part::Generated => {}
        }
    };
    for line in text.lines() {
        if let Some(next) = marker(line) {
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

/// The part that `line` starts, when it is a marker.
fn marker(line: &str) -> Option<Part> {
    if line == GENERATED {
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
    }
}

fn add(parts: &mut Vec<(String, String)>, name: &str, body: String) {
    match parts.iter_mut().find(|(n, _)| n == name) {
        Some((_, first)) => append(first, &body),
        None => parts.push((name.to_string(), body)),
    }
}

fn append(body: &mut String, more: &str) {
    if !body.is_empty() && !more.is_empty() {
        body.push('\n');
    }
    body.push_str(more);
}

/// Whether a line holds SQL: neither empty nor a comment.
fn is_sql(line: &str) -> bool {
    let line = line.trim();
    !line.is_empty() && !line.starts_with("--")
}

/// The lines of SQL of `text`, each with its number and its part.
fn sql_lines(text: &str) -> impl Iterator<Item = (usize, Part, &str)> {
    let mut part = Part::Header;
    text.lines().enumerate().filter_map(move |(index, line)| {
        if let Some(next) = marker(line) {
            part = next;
            return None;
        }
        is_sql(line).then(|| (index + 1, part.clone(), line.trim()))
    })
}

/// The SQL that Balise wrote in `text`, the header and the generated parts of a draft as it
/// is rendered: recorded with the draft, for [`unrecorded`].
pub fn generated_lines(text: &str) -> Vec<String> {
    sql_lines(text)
        .filter(|(_, part, _)| matches!(part, Part::Header | Part::Generated))
        .map(|(_, _, line)| line.to_string())
        .collect()
}

/// The numbers of the lines of SQL in the header and the generated parts of `text` that are
/// not those `recorded`: written by hand where the next rewrite erases them.
pub fn unrecorded(text: &str, recorded: &[String]) -> Vec<usize> {
    let mut left: Vec<&str> = recorded.iter().map(String::as_str).collect();
    sql_lines(text)
        .filter(|(_, part, _)| matches!(part, Part::Header | Part::Generated))
        .filter(|(_, _, line)| match left.iter().position(|l| l == line) {
            Some(found) => {
                left.swap_remove(found);
                false
            }
            None => true,
        })
        .map(|(number, _, _)| number)
        .collect()
}

/// A data step, or a step before a drop, with SQL written for it that no step asks for.
#[derive(Debug, PartialEq, Eq)]
pub struct Orphan {
    /// The column or table its marker names: `orders.quantity`.
    pub name: String,
    /// Whether it is a step before a drop.
    pub before_drop: bool,
    /// The numbers of its lines of SQL.
    pub lines: Vec<usize>,
}

/// The parts of `text` written by hand that `steps` no longer have.
pub fn orphaned(text: &str, steps: &[Step]) -> Vec<Orphan> {
    let mut orphans: Vec<Orphan> = Vec::new();
    for (number, part, _) in sql_lines(text) {
        let (name, before_drop) = match part {
            Part::Data(name) => (name, false),
            Part::Moved(name) => (name, true),
            Part::Header | Part::Generated | Part::Sql => continue,
        };
        let asked = steps.iter().any(|step| match step {
            Step::Data(column) => !before_drop && *column == name,
            Step::Moved(moved) => before_drop && *moved == name,
            Step::Generated(_) => false,
        });
        if asked {
            continue;
        }
        match orphans
            .iter_mut()
            .find(|o| o.name == name && o.before_drop == before_drop)
        {
            Some(orphan) => orphan.lines.push(number),
            None => orphans.push(Orphan {
                name,
                before_drop,
                lines: vec![number],
            }),
        }
    }
    orphans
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

        // The data step is no longer needed: what was written for it has no step.
        assert_eq!(orphaned(&written, &steps), Vec::<Orphan>::new());
        let line = written
            .lines()
            .position(|l| l.starts_with("UPDATE"))
            .unwrap()
            + 1;
        assert_eq!(
            orphaned(&written, &steps[..1]),
            [Orphan {
                name: "products.category".into(),
                before_drop: false,
                lines: vec![line],
            }]
        );
        // Nothing was written for it: nothing is lost.
        assert_eq!(orphaned(&first, &steps[..1]), Vec::<Orphan>::new());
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

    #[test]
    fn sql_written_outside_a_kept_part_is_found() {
        let steps = vec![Step::Generated(vec![
            "CREATE TABLE a (".into(),
            "  id uuid".into(),
            ");".into(),
        ])];
        let text = render(DRAFT_HEADER, &[], false, &steps, &Parsed::default());
        let recorded = generated_lines(&text);
        assert_eq!(recorded, ["CREATE TABLE a (", "id uuid", ");"]);
        assert_eq!(unrecorded(&text, &recorded), Vec::<usize>::new());

        // Comments, the optional parts and the SQL part are not found.
        let kept = format!("{text}-- a note\n\n{SQL}\nINSERT INTO a SELECT 1;\n");
        assert_eq!(unrecorded(&kept, &recorded), Vec::<usize>::new());
        assert_eq!(orphaned(&kept, &steps), Vec::<Orphan>::new());
        let optional = format!("{text}\n-- before drop: a.b\n-- optional: SQL\n");
        assert_eq!(unrecorded(&optional, &recorded), Vec::<usize>::new());
        assert_eq!(orphaned(&optional, &steps), Vec::<Orphan>::new());

        // Appended, or in the header, or repeating a generated line.
        let lines = text.lines().count();
        let appended = format!("{text}INSERT INTO a SELECT 1;\n);\n");
        assert_eq!(unrecorded(&appended, &recorded), [lines + 1, lines + 2]);
        let header = format!("DELETE FROM a;\n{text}");
        assert_eq!(unrecorded(&header, &recorded), [1]);

        // A step before a drop that nothing asks for.
        let moved = format!("{text}\n-- before drop: a.b\nUPDATE a SET id = b;\n");
        assert_eq!(unrecorded(&moved, &recorded), Vec::<usize>::new());
        assert_eq!(orphaned(&moved, &steps)[0].name, "a.b");
    }

    #[test]
    fn a_marker_written_twice_keeps_both_parts() {
        let parsed = parse(&format!(
            "{SQL}\nSELECT 1;\n\n{SQL}\nSELECT 2;\n{DATA}a.b\nSELECT 3;\n{DATA}a.b\nSELECT 4;\n"
        ));
        assert_eq!(parsed.sql.as_deref(), Some("SELECT 1;\nSELECT 2;"));
        assert_eq!(
            parsed.data,
            [("a.b".to_string(), "SELECT 3;\nSELECT 4;".to_string())]
        );
    }
}
