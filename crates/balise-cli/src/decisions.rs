//! Sensitive decisions: what trades a guarantee for something else, decided by the user or
//! the agent as `.balise/policy.toml` says, and recorded in `.balise/approvals.toml`.
//!
//! Every type is found: a budget of `budgets.toml` above the default of its route, a
//! migration frozen with `--breaking`, a finding accepted, by a query or among those of
//! production, an escape hatch of `src/` (`.unbounded(reason)`, `all_owners(reason)`,
//! `raw_unscoped(reason)`), and a dependency the template does not have. A decision is
//! pending until an approval covers it: for a budget, one of at least the same value; for a
//! migration, one of its content; for a finding a query accepts, one given while its table's
//! declared size was more than a tenth of what it is now; for an escape hatch, one of its
//! reason, and for an `all_owners`, of whether its route has a guard; for a production
//! finding or a dependency, any.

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
    /// For an `all_owners` in a route without a guard, the route: `GET /support/orders`.
    pub unguarded: Option<String>,
}

/// Who calls an `all_owners`: the guards of the route whose handler holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// In a route, `GET /support/orders`, behind its guards, `admin::staff_only`.
    Guarded { route: String, guards: String },
    /// In a route without a guard: whoever calls it.
    Unguarded { route: String },
    /// Outside a route handler, a helper or a job: its callers' guards protect it.
    Outside,
}

impl Reach {
    /// Where it is in the sentence of a decision.
    pub fn sentence(&self) -> String {
        match self {
            Reach::Guarded { route, guards } => format!("in `{route}` behind {}", names(guards)),
            Reach::Unguarded { route } => {
                format!("in `{route}`, behind no guard: whoever calls it reads them")
            }
            Reach::Outside => {
                "outside a route handler: the guards of its callers protect it".to_string()
            }
        }
    }

    /// Where it is, short, as the audit lists it.
    pub fn short(&self) -> String {
        match self {
            Reach::Guarded { guards, .. } => format!("behind {}", names(guards)),
            Reach::Unguarded { .. } => "behind no guard".to_string(),
            Reach::Outside => "outside a route handler".to_string(),
        }
    }
}

/// `admin::staff_only, admin::two_factor` as `` `admin::staff_only`, `admin::two_factor` ``.
fn names(guards: &str) -> String {
    guards
        .split(", ")
        .map(|guard| format!("`{guard}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Who calls the code of `function`, from the routes the app gives.
pub fn reach(function: &str, routes: &Value) -> Reach {
    let Some(route) = array(routes, "routes")
        .iter()
        .find(|route| text(route, "handler") == function)
    else {
        return Reach::Outside;
    };
    let path = format!(
        "{} {}",
        crate::commands::routes::method(route),
        text(route, "path")
    );
    match crate::commands::routes::guards(route) {
        guards if guards.is_empty() => Reach::Unguarded { route: path },
        guards => Reach::Guarded {
            route: path,
            guards,
        },
    }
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
                unguarded: None,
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
            unguarded: None,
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
            unguarded: None,
        });
    }
    // Each escape hatch, decided for its function and its reason: moved, it needs no new
    // decision; given another reason, it does. An `all_owners` is decided for whether its
    // route has a guard too: losing its last one, it is decided again.
    for (id, function, escape) in escape_ids(root) {
        let reason = escape.reason.clone().unwrap_or_default();
        let reach = match escape.kind {
            "all_owners" => routes.map(|routes| reach(&function, routes)),
            _ => None,
        };
        let unguarded = match &reach {
            Some(Reach::Unguarded { route }) => Some(route.clone()),
            _ => None,
        };
        let value = match unguarded {
            Some(_) => fingerprint(&format!("{reason}\0unguarded")),
            None => fingerprint(&reason),
        };
        // Without the routes, whether it has a guard is not known: either approval covers it.
        let either = reach.is_none()
            && escape.kind == "all_owners"
            && covered(&id, fingerprint(&format!("{reason}\0unguarded")), true);
        if covered(&id, value, true) || either {
            continue;
        }
        let what = match escape.kind {
            "unbounded" => "reads every row of a query, without a limit".to_string(),
            "all_owners" => match &reach {
                Some(reach) => format!("reads the rows of every owner, {}", reach.sentence()),
                None => "reads the rows of every owner".to_string(),
            },
            _ => "runs raw SQL past the owners".to_string(),
        };
        found.push(Pending {
            what: format!("`{}(\"{reason}\")` {what}", escape.kind),
            id,
            kind: escape.kind,
            value,
            location: escape.location,
            unguarded,
        });
    }
    for (id, what, location) in dependencies(root) {
        if approvals.iter().any(|approval| approval.id == id) {
            continue;
        }
        found.push(Pending {
            id,
            kind: "dependency",
            what,
            value: 0,
            location,
            unguarded: None,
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
            unguarded: None,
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

/// The escape hatches that are decisions, each with its id, `support::every_order.all_owners`:
/// its function and its type; `#2` for a second one in the same function. An `unbounded` on
/// a query filtered on a page's ids, or the ids of a list bounded by `.limit(n)`, is none: they bound it, and the audit still lists it.
fn escape_ids(root: &Path) -> Vec<(String, String, crate::audit::escapes::Escape)> {
    let mut ids: Vec<(String, String, crate::audit::escapes::Escape)> = Vec::new();
    for escape in crate::audit::escapes::find(root) {
        if !matches!(escape.kind, "unbounded" | "all_owners" | "raw_unscoped") {
            continue;
        }
        if escape.page_bounded {
            continue;
        }
        let function = function_of(root, &escape);
        let base = format!("{function}.{}", escape.kind);
        let same = ids
            .iter()
            .filter(|(id, _, _)| *id == base || id.starts_with(&format!("{base}#")))
            .count();
        let id = match same {
            0 => base,
            n => format!("{base}#{}", n + 1),
        };
        ids.push((id, function, escape));
    }
    ids
}

/// The function an escape hatch is in, `support::every_order`; its module outside one.
pub fn function_of(root: &Path, escape: &crate::audit::escapes::Escape) -> String {
    let (file, line) = escape
        .location
        .rsplit_once(':')
        .map_or((escape.location.as_str(), 0), |(file, line)| {
            (file, line.parse().unwrap_or(0))
        });
    crate::check::source::function_at(root, file, line)
        .unwrap_or_else(|| crate::check::source::module_path(file))
}

/// The dependencies of the project its template does not have, each with its id,
/// `dependency.crate.base64` or `dependency.npm.zod`, what it is, and where.
fn dependencies(root: &Path) -> Vec<(String, String, String)> {
    let mut found = Vec::new();
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap_or_default();
    for (name, line) in crates(&manifest) {
        if name != "balise" {
            found.push((
                format!("dependency.crate.{name}"),
                format!("the crate `{name}`, a new dependency"),
                format!("Cargo.toml:{line}"),
            ));
        }
    }
    let package = root.join("frontend/package.json");
    if let Some(value) = std::fs::read(&package)
        .ok()
        .and_then(|bytes| balise_core::json::parse(&bytes).ok())
    {
        let template = crate::template::front_packages();
        for name in packages(&value) {
            if !template.contains(&name) {
                found.push((
                    format!("dependency.npm.{name}"),
                    format!("the npm package `{name}`, a new dependency"),
                    "frontend/package.json".to_string(),
                ));
            }
        }
    }
    found
}

/// The crates of a manifest, with the line of each: under `[dependencies]`,
/// `[dev-dependencies]` and `[build-dependencies]`, or a section of their own,
/// `[dependencies.serde]`.
fn crates(manifest: &str) -> Vec<(String, usize)> {
    const SECTIONS: &[&str] = &["dependencies", "dev-dependencies", "build-dependencies"];
    let mut found: Vec<(String, usize)> = Vec::new();
    let mut section = "";
    for (index, line) in manifest.lines().enumerate() {
        let line = line.trim();
        if let Some(header) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = "";
            if SECTIONS.contains(&header) {
                section = header;
            } else if let Some((table, name)) = header.split_once('.')
                && SECTIONS.contains(&table)
            {
                let name = name.trim_matches('"');
                if !found.iter().any(|(n, _)| n == name) {
                    found.push((name.to_string(), index + 1));
                }
            }
            continue;
        }
        if section.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((name, _)) = line.split_once('=') {
            let name = name.trim().trim_matches('"');
            let name = name.split('.').next().unwrap_or(name);
            if !name.is_empty() && !found.iter().any(|(n, _)| n == name) {
                found.push((name.to_string(), index + 1));
            }
        }
    }
    found
}

/// The packages of a `package.json`: its dependencies and its dev dependencies.
pub(crate) fn packages(value: &Value) -> Vec<String> {
    let mut names = Vec::new();
    for key in ["dependencies", "devDependencies"] {
        if let Some(Value::Object(fields)) = get(value, key) {
            names.extend(fields.iter().map(|(name, _)| name.clone()));
        }
    }
    names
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

    #[test]
    fn escape_hatches_wait_for_an_approval_of_their_reason() {
        let root = std::env::temp_dir().join("balise-decisions-escapes");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src/support")).unwrap();
        let code = |reason: &str| {
            format!(
                "#[get(\"/support/orders\")]\nasync fn every_order(db: Db) -> Result<Vec<OrderView>> {{\n    let orders = Order::all_owners(\"{reason}\").query();\n    let rows = db.raw_unscoped(\"totals of every user\").sql::<Total>(\"SELECT 1\", ()).await?;\n}}\n"
            )
        };
        let file = root.join("src/support/mod.rs");
        std::fs::write(&file, code("support staff read every order")).unwrap();
        let found = pending(&root, None, &[]);
        let ids: Vec<(&str, &str)> = found.iter().map(|p| (p.id.as_str(), p.kind)).collect();
        assert_eq!(
            ids,
            [
                ("support::every_order.all_owners", "all_owners"),
                ("support::every_order.raw_unscoped", "raw_unscoped"),
            ]
        );
        assert_eq!(
            found[0].what,
            "`all_owners(\"support staff read every order\")` reads the rows of every owner"
        );
        assert_eq!(found[0].location, "src/support/mod.rs:3");

        let approval = Approval {
            id: found[0].id.clone(),
            kind: "all_owners".into(),
            value: found[0].value,
            reason: "the support screen".into(),
            author: "human:ann".into(),
            date: "2026-11-27".into(),
        };
        record(&root, &approval).unwrap();
        assert_eq!(pending(&root, None, &[]).len(), 1);
        // Another reason is another decision.
        std::fs::write(&file, code("every order, for the export")).unwrap();
        assert_eq!(pending(&root, None, &[]).len(), 2);
    }

    #[test]
    fn an_unbounded_on_a_page_ids_is_no_decision_but_any_other_is() {
        let root = std::env::temp_dir().join("balise-decisions-page-ids");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src/orders")).unwrap();
        std::fs::write(
            root.join("src/orders/mod.rs"),
            "async fn list(db: Db, orders: Page<Order>) {\n    OrderLine::query().filter(|l| l.order.is_in(orders.ids())).unbounded(\"at most 50 lines an order\").all(db).await;\n}\n\nasync fn export(db: Db) {\n    OrderLine::query().unbounded(\"the nightly export\").all(db).await;\n}\n",
        )
        .unwrap();
        let found = pending(&root, None, &[]);
        let ids: Vec<&str> = found.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["orders::export.unbounded"]);
        // An approval recorded before for the page-ids one stays unused, without a message.
        let approval = Approval {
            id: "orders::list.unbounded".into(),
            kind: "unbounded".into(),
            value: fingerprint("at most 50 lines an order"),
            reason: "r".into(),
            author: "agent".into(),
            date: "2026-12-05".into(),
        };
        record(&root, &approval).unwrap();
        assert_eq!(pending(&root, None, &[]).len(), 1);
    }

    fn support_routes(guards: &str) -> Value {
        balise_core::json::parse(
            format!(
                r#"{{"routes":[{{"handler":"support::every_order","method":"GET","path":"/support/orders","guards":[{guards}]}}]}}"#
            )
            .as_bytes(),
        )
        .unwrap()
    }

    #[test]
    fn all_owners_names_the_guards_of_its_route() {
        let root = std::env::temp_dir().join("balise-decisions-guards");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src/support")).unwrap();
        std::fs::write(
            root.join("src/support/mod.rs"),
            "#[get(\"/support/orders\")]\nasync fn every_order(db: Db) -> Result<Vec<OrderView>> {\n    let orders = Order::all_owners(\"support staff\").query();\n}\n\nasync fn nightly(db: Db) -> Result<()> {\n    let orders = Order::all_owners(\"the nightly export\").query();\n}\n",
        )
        .unwrap();
        let guarded = support_routes(r#""admin::staff_only""#);
        let found = pending(&root, Some(&guarded), &[]);
        let what: Vec<(&str, &Option<String>)> = found
            .iter()
            .map(|p| (p.what.as_str(), &p.unguarded))
            .collect();
        assert_eq!(
            what,
            [
                (
                    "`all_owners(\"support staff\")` reads the rows of every owner, in `GET /support/orders` behind `admin::staff_only`",
                    &None
                ),
                (
                    "`all_owners(\"the nightly export\")` reads the rows of every owner, outside a route handler: the guards of its callers protect it",
                    &None
                ),
            ]
        );
        let unguarded = support_routes("");
        let found = pending(&root, Some(&unguarded), &[]);
        assert_eq!(
            found[0].what,
            "`all_owners(\"support staff\")` reads the rows of every owner, in `GET /support/orders`, behind no guard: whoever calls it reads them"
        );
        assert_eq!(found[0].unguarded.as_deref(), Some("GET /support/orders"));

        // Approved behind a guard: another guard keeps it; no guard is decided again.
        let guarded_value = pending(&root, Some(&guarded), &[])[0].value;
        record(
            &root,
            &Approval {
                id: "support::every_order.all_owners".into(),
                kind: "all_owners".into(),
                value: guarded_value,
                reason: "the support screen".into(),
                author: "human:ann".into(),
                date: "2026-11-29".into(),
            },
        )
        .unwrap();
        let other = support_routes(r#""admin::support_only""#);
        assert_eq!(pending(&root, Some(&other), &[]).len(), 1);
        assert_eq!(pending(&root, None, &[]).len(), 1);
        let again = pending(&root, Some(&unguarded), &[]);
        assert_eq!(again.len(), 2);
        assert_eq!(again[0].id, "support::every_order.all_owners");

        // Approved without a guard, as a public ranking would be.
        record(
            &root,
            &Approval {
                value: again[0].value,
                reason: "everyone may read them".into(),
                ..approvals(&root)[0].clone()
            },
        )
        .unwrap();
        assert_eq!(pending(&root, Some(&unguarded), &[]).len(), 1);
        assert_eq!(pending(&root, None, &[]).len(), 1);
    }

    #[test]
    fn a_dependency_the_template_has_not_waits_for_an_approval() {
        let root = std::env::temp_dir().join("balise-decisions-dependencies");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("frontend")).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"shop\"\n\n[dependencies]\nbalise = { version = \"=0.1.0\" }\nbase64 = \"=0.22.1\"\n\n[dev-dependencies]\nbalise = { version = \"=0.1.0\" }\n\n[dependencies.serde]\nversion = \"=1.0.0\"\n",
        )
        .unwrap();
        std::fs::write(
            root.join("frontend/package.json"),
            r#"{"dependencies":{"react":"19.3.1","zod":"4.0.0"},"devDependencies":{"vite":"8.3.4"}}"#,
        )
        .unwrap();
        let found = pending(&root, None, &[]);
        let ids: Vec<(&str, &str)> = found
            .iter()
            .map(|p| (p.id.as_str(), p.location.as_str()))
            .collect();
        assert_eq!(
            ids,
            [
                ("dependency.crate.base64", "Cargo.toml:6"),
                ("dependency.crate.serde", "Cargo.toml:11"),
                ("dependency.npm.zod", "frontend/package.json"),
            ]
        );
        assert!(found.iter().all(|p| p.kind == "dependency"));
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
