//! Sensitive decisions: what trades a guarantee for something else, decided by the user or
//! the agent as `.balise/policy.toml` says, and recorded in `.balise/approvals.toml`.
//!
//! Three types are found so far: a budget of `budgets.toml` above the default of its route,
//! a migration frozen with `--breaking`, and a finding accepted, by a query or among those of
//! production. A decision is pending until an approval covers it: for a budget, one of at
//! least the same value; for a migration, one of its content; for a finding a query accepts,
//! one given while its table's declared size was more than a tenth of what it is now; for a
//! production finding, any.

use std::path::Path;
use std::time::Duration;

use balise_core::json::{Number, Value};
use balise_core::text::{format_duration, format_size};

use crate::check::queries::Accepted;
use crate::value::{array, get};

/// Where decisions are recorded.
pub const FILE: &str = ".balise/approvals.toml";

/// A decision that no approval covers yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    /// What `balise approve` names it by: `orders::list.queries`, `migration.0004_drop_note`.
    pub id: String,
    /// `budget`, `breaking_migration`: a type of `.balise/policy.toml`.
    pub kind: &'static str,
    /// What is decided, in a sentence.
    pub what: String,
    /// The value it is decided at: a number of queries, bytes, milliseconds; the hash of a
    /// migration.
    pub value: u64,
    /// Where it is written: `budgets.toml:4`.
    pub location: String,
}

/// A decision taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approval {
    pub id: String,
    pub kind: String,
    pub value: u64,
    pub reason: String,
    /// `human:<name>` or `agent`.
    pub author: String,
    /// `2026-10-29`.
    pub date: String,
}

/// How a value of a budget is shown: `14`, `5 MB`, `2 m`.
type Shown = fn(u64) -> String;

/// The budgets of a route, each with its key in `budgets.toml`, its key in the routes the app
/// gives, and how a value is shown.
const BUDGETS: &[(&str, &str, Shown)] = &[
    ("queries", "queries", |n| n.to_string()),
    ("response_size", "response_size", |n| {
        format_size(n as usize)
    }),
    ("body_size", "body_size", |n| format_size(n as usize)),
    ("timeout", "timeout_ms", |n| {
        format_duration(Duration::from_millis(n))
    }),
];

/// The decisions of the project at `root` that no approval covers: its budgets, from the
/// routes the app gives (`routes`), its migrations, and the findings its queries accept.
pub fn pending(root: &Path, routes: Option<&Value>, accepted: &[Accepted]) -> Vec<Pending> {
    let approvals = approvals(root);
    let covered = |id: &str, value: u64, exact: bool| {
        approvals.iter().any(|approval| {
            approval.id == id
                && match exact {
                    true => approval.value == value,
                    false => approval.value >= value,
                }
        })
    };
    let mut found = Vec::new();
    for route in routes.map(|routes| array(routes, "routes")).unwrap_or(&[]) {
        let handler = text(route, "handler");
        for (budget, key, shown) in BUDGETS {
            let origin = get(route, "origins")
                .map(|origins| text(origins, budget))
                .unwrap_or_default();
            if !origin.starts_with("budgets.toml") {
                continue;
            }
            let value = number(route, key);
            let default = get(route, "defaults").map_or(0, |defaults| number(defaults, key));
            let id = format!("{handler}.{budget}");
            // Lowering is free; raising is decided once for a value, and covers less.
            if value <= default || covered(&id, value, false) {
                continue;
            }
            found.push(Pending {
                what: format!(
                    "`{budget}` of `{handler}` raised to {}, above its default of {}",
                    shown(value),
                    shown(default)
                ),
                id,
                kind: "budget",
                value,
                location: origin,
            });
        }
    }
    for (id, accepted) in accept_ids(accepted) {
        let rows = accepted.rows.unwrap_or(0);
        // Approved at a size, it holds until the table is declared ten times larger.
        let before = approvals
            .iter()
            .filter(|approval| approval.id == id)
            .map(|approval| approval.value)
            .max();
        if before.is_some_and(|before| rows < before.saturating_mul(10) || rows == before) {
            continue;
        }
        let table = accepted
            .table
            .as_deref()
            .map(|table| format!(" on `{table}`"))
            .unwrap_or_default();
        let mut what = format!(
            "`.accept({})`{table} in `{}`: \"{}\"",
            accepted.code, accepted.function, accepted.reason
        );
        if let Some(before) = before {
            what.push_str(&format!(
                ", accepted at {}, now declared at {}",
                size(before),
                size(rows)
            ));
        }
        found.push(Pending {
            id,
            kind: "accept",
            what,
            value: rows,
            location: accepted.location.clone(),
        });
    }
    // A production finding accepted: decided once.
    for (id, what, location) in crate::prod::accepted(root) {
        if approvals.iter().any(|approval| approval.id == id) {
            continue;
        }
        found.push(Pending {
            id,
            kind: "accept",
            what,
            value: 0,
            location,
        });
    }
    for (name, text) in breaking_migrations(root) {
        let id = format!("migration.{name}");
        let value = fingerprint(&text);
        if covered(&id, value, true) {
            continue;
        }
        found.push(Pending {
            what: format!("migration `{name}` frozen with `--breaking`: a deploy with downtime"),
            id,
            kind: "breaking_migration",
            value,
            location: format!("migrations/{name}/up.sql"),
        });
    }
    found
}

/// Each accepted finding with its id, `orders::search.PERF0007`: its function and its code,
/// so that moving it needs no new decision; `#2` for a second one in the same function.
fn accept_ids(accepted: &[Accepted]) -> Vec<(String, &Accepted)> {
    let mut ids: Vec<(String, &Accepted)> = Vec::new();
    for accepted in accepted {
        let base = format!("{}.{}", accepted.function, accepted.code);
        let same = ids
            .iter()
            .filter(|(id, _)| *id == base || id.starts_with(&format!("{base}#")))
            .count();
        let id = match same {
            0 => base,
            n => format!("{base}#{}", n + 1),
        };
        ids.push((id, accepted));
    }
    ids
}

/// A declared size: `10k rows`, `no size`.
fn size(rows: u64) -> String {
    match rows {
        0 => "no size".to_string(),
        rows => format!("{} rows", crate::check::queries::rows_text(rows)),
    }
}

/// The frozen migrations marked breaking, with their SQL.
fn breaking_migrations(root: &Path) -> Vec<(String, String)> {
    let Ok(entries) = std::fs::read_dir(root.join("migrations")) else {
        return Vec::new();
    };
    let mut found: Vec<(String, String)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_string();
            let text = std::fs::read_to_string(entry.path().join("up.sql")).ok()?;
            (name != "draft" && balise_orm::migration::parse(&text).breaking)
                .then_some((name, text))
        })
        .collect();
    found.sort();
    found
}

/// The approvals of `.balise/approvals.toml`, oldest first.
pub fn approvals(root: &Path) -> Vec<Approval> {
    let text = std::fs::read_to_string(root.join(FILE)).unwrap_or_default();
    let mut found = Vec::new();
    let mut current: Option<Approval> = None;
    for line in text.lines().map(str::trim) {
        if line == "[[approval]]" {
            found.extend(current.take());
            current = Some(Approval {
                id: String::new(),
                kind: String::new(),
                value: 0,
                reason: String::new(),
                author: String::new(),
                date: String::new(),
            });
            continue;
        }
        let (Some(approval), Some((key, value))) = (current.as_mut(), line.split_once('=')) else {
            continue;
        };
        let value = value.trim();
        let string = || unquote(value);
        match key.trim() {
            "id" => approval.id = string(),
            "type" => approval.kind = string(),
            "value" => approval.value = value.parse().unwrap_or(0),
            "reason" => approval.reason = string(),
            "author" => approval.author = string(),
            "date" => approval.date = string(),
            _ => {}
        }
    }
    found.extend(current);
    found
}

/// Records an approval at the end of `.balise/approvals.toml`.
pub fn record(root: &Path, approval: &Approval) -> std::io::Result<()> {
    let path = root.join(FILE);
    let mut text = std::fs::read_to_string(&path).unwrap_or_else(|_| {
        "# Sensitive decisions taken, one per section: written by `balise approve`, never by\n\
         # hand. `balise approvals` lists them.\n"
            .to_string()
    });
    text.push_str(&format!(
        "\n[[approval]]\nid = {}\ntype = {}\nvalue = {}\nreason = {}\nauthor = {}\ndate = {}\n",
        quote(&approval.id),
        quote(&approval.kind),
        approval.value,
        quote(&approval.reason),
        quote(&approval.author),
        quote(&approval.date),
    ));
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, text)
}

/// Who takes decisions of `kind` in the project's policy: `human` unless it says `agent`.
pub fn who(root: &Path, kind: &str) -> &'static str {
    let text = std::fs::read_to_string(root.join(".balise/policy.toml")).unwrap_or_default();
    let agent = text.lines().any(|line| {
        line.split_once('=').is_some_and(|(key, value)| {
            key.trim() == kind && value.trim().trim_matches('"') == "agent"
        })
    });
    if agent { "agent" } else { "human" }
}

/// Today, `2026-10-29`, in UTC.
pub fn today() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    balise_core::event::rfc3339(now)[..10].to_string()
}

/// A short hash of a text, the same on every machine.
fn fingerprint(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    hash >> 1
}

fn text(value: &Value, key: &str) -> String {
    get(value, key)
        .and_then(crate::commands::routes::as_text)
        .unwrap_or_default()
        .to_string()
}

fn number(value: &Value, key: &str) -> u64 {
    match get(value, key) {
        Some(Value::Number(Number::Unsigned(n))) => *n,
        Some(Value::Number(Number::Integer(n))) => u64::try_from(*n).unwrap_or(0),
        _ => 0,
    }
}

/// A TOML string, as `balise approve` writes it.
pub(crate) fn quote(text: &str) -> String {
    let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{}\"", escaped.replace('\n', " "))
}

pub(crate) fn unquote(text: &str) -> String {
    let inner = text
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(text);
    inner.replace("\\\"", "\"").replace("\\\\", "\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(queries: u64, origin: &str) -> Value {
        balise_core::json::parse(
            format!(
                r#"{{"routes":[{{"handler":"orders::list","queries":{queries},"response_size":1048576,"body_size":2097152,"timeout_ms":30000,"origins":{{"queries":"{origin}","response_size":"default for a list","body_size":"config","timeout":"config"}},"defaults":{{"queries":10,"response_size":1048576,"body_size":2097152,"timeout_ms":30000}}}}]}}"#
            )
            .as_bytes(),
        )
        .unwrap()
    }

    #[test]
    fn a_raised_budget_waits_for_an_approval_of_at_least_its_value() {
        let root = std::env::temp_dir().join("balise-decisions");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let routes = route(14, "budgets.toml:2");
        let found = pending(&root, Some(&routes), &[]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "orders::list.queries");
        assert_eq!(
            found[0].what,
            "`queries` of `orders::list` raised to 14, above its default of 10"
        );
        // A lower budget, or one from the defaults, is nothing to decide.
        assert!(pending(&root, Some(&route(8, "budgets.toml:2")), &[]).is_empty());
        assert!(pending(&root, Some(&route(14, "default for a list")), &[]).is_empty());

        let approval = Approval {
            id: "orders::list.queries".into(),
            kind: "budget".into(),
            value: 14,
            reason: "the export reads \"every\" shop".into(),
            author: "agent".into(),
            date: "2026-10-29".into(),
        };
        record(&root, &approval).unwrap();
        assert_eq!(approvals(&root), [approval]);
        assert!(pending(&root, Some(&routes), &[]).is_empty());
        assert!(pending(&root, Some(&route(12, "budgets.toml:2")), &[]).is_empty());
        assert_eq!(
            pending(&root, Some(&route(15, "budgets.toml:2")), &[]).len(),
            1
        );
    }

    #[test]
    fn a_breaking_migration_waits_for_an_approval_of_its_content() {
        let root = std::env::temp_dir().join("balise-decisions-migrations");
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("migrations/0002_drop_note");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("up.sql"),
            "-- breaking: drop column `orders.note`\nALTER TABLE orders DROP COLUMN note;\n",
        )
        .unwrap();
        let found = pending(&root, None, &[]);
        let [pending_one] = found.as_slice() else {
            panic!("{found:?}")
        };
        assert_eq!(pending_one.kind, "breaking_migration");
        assert_eq!(pending_one.id, "migration.0002_drop_note");
        assert_eq!(who(&root, "breaking_migration"), "human");
    }

    fn accepted(rows: Option<u64>) -> Accepted {
        Accepted {
            code: "PERF0007".into(),
            reason: "a name search on a small table".into(),
            location: "src/products/mod.rs:12".into(),
            function: "products::search".into(),
            table: Some("products".into()),
            rows,
        }
    }

    #[test]
    fn an_accepted_finding_comes_back_when_its_table_grows_tenfold() {
        let root = std::env::temp_dir().join("balise-decisions-accept");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let found = pending(&root, None, &[accepted(Some(10_000))]);
        let [one] = found.as_slice() else {
            panic!("{found:?}")
        };
        assert_eq!(one.id, "products::search.PERF0007");
        assert_eq!(one.kind, "accept");
        assert_eq!(
            one.what,
            "`.accept(PERF0007)` on `products` in `products::search`: \"a name search on a small table\""
        );
        // Two in one function: each its own id.
        let two = pending(&root, None, &[accepted(None), accepted(None)]);
        assert_eq!(two[1].id, "products::search.PERF0007#2");

        record(
            &root,
            &Approval {
                id: one.id.clone(),
                kind: "accept".into(),
                value: 10_000,
                reason: "small".into(),
                author: "agent".into(),
                date: "2026-10-29".into(),
            },
        )
        .unwrap();
        assert!(pending(&root, None, &[accepted(Some(10_000))]).is_empty());
        assert!(pending(&root, None, &[accepted(Some(99_000))]).is_empty());
        let back = pending(&root, None, &[accepted(Some(100_000))]);
        assert_eq!(back.len(), 1);
        assert!(
            back[0]
                .what
                .ends_with(", accepted at 10k rows, now declared at 100k rows"),
            "{}",
            back[0].what
        );
    }
}
