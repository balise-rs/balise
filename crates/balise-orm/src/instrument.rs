//! Dev instrumentation. Every query a request runs, and those of the tasks it starts, is
//! kept with its SQL, its values and the line of the application that ran it. When the
//! request ends, the queries tell what it did: the same query in a loop (`PERF0001`), the
//! same rows read twice (`PERF0003`), a write per row (`PERF0004`). The plan of each new
//! query is read once (`PERF0005`), and a transaction that waits without a query is reported
//! as it resumes (`PERF0006`).
//!
//! Each finding is reported once per process; the requests that repeat it name its code on
//! their summary. The tests of `balise audit` report every one.

use std::collections::HashSet;
use std::panic::Location;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use balise_core::error_codes::{PERF0001, PERF0003, PERF0004, PERF0005, PERF0006};
use balise_core::event::{Event, Level};
use balise_core::json::{Number, Value};
use balise_core::log;
use balise_core::shape::{Shape, Stored};
use balise_core::text::format_duration;

use crate::database::Link;
use crate::db::Database;
use crate::model::{ModelInfo, Ownership, models};
use crate::scope;

/// Past this without a query, an open transaction is reported.
pub(crate) const QUIET_THRESHOLD: Duration = Duration::from_millis(100);

/// How many times the same query from the same line makes a loop.
const LOOP: usize = 3;

/// An insert of this many rows or more is the batch that fixes a loop, never part of one.
const BATCH: usize = 10;

/// A query a request ran.
pub(crate) struct Record {
    sql: String,
    /// Its values, to tell the same rows from others.
    values: String,
    at: &'static Location<'static>,
    kind: Kind,
    table: String,
    elapsed: Duration,
    /// How many rows an insert writes: the rows of its `VALUES`.
    rows: usize,
    /// A read that takes a lock (`.for_update()`): where the code stops trusting what it read.
    locked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Read,
    Insert,
    Update,
    Delete,
    Other,
    /// `db.commit()`: not a query, only the end of a snapshot.
    Commit,
}

/// The mark `db.commit()` leaves among the queries: a read after it sees what other
/// transactions changed, so it is not a duplicate of one before it.
pub(crate) fn commit_marker(at: &'static Location<'static>) -> Record {
    Record {
        sql: String::new(),
        values: String::new(),
        at,
        kind: Kind::Commit,
        table: String::new(),
        elapsed: Duration::ZERO,
        rows: 0,
        locked: false,
    }
}

/// Keeps a query the application ran for a request, and reads its plan if it is new.
/// `owner` is the scope whose transaction it may have run on.
pub(crate) async fn ran(
    database: &Database,
    owner: u64,
    sql: &str,
    params: &[Stored],
    at: &'static Location<'static>,
    elapsed: Duration,
    locked: bool,
) {
    if !in_application(at.file()) || log::context().is_none() {
        return;
    }
    let Some(scope) = scope::get(scope::current()) else {
        return;
    };
    let (kind, table) = kind_and_table(sql);
    scope.record(Record {
        sql: sql.to_string(),
        values: format!("{params:?}"),
        at,
        kind,
        table: table.clone(),
        elapsed,
        rows: rows_written(kind, sql),
        locked,
    });
    if matches!(kind, Kind::Read | Kind::Update | Kind::Delete) && first_time(sql) {
        explain(database, owner, sql, params, at, scope.what == scope::TASK).await;
    }
}

/// Whether `file` is the application's: Balise and the other dependencies are compiled with
/// absolute paths, and Balise's crates, in its own workspace, under `crates/balise*/src/`.
fn in_application(file: &str) -> bool {
    let balise = file.starts_with("crates/balise") && file.contains("/src/");
    !(Path::new(file).is_absolute() || balise)
}

/// What the queries of a request, or of a task it started, did: run once it ends.
pub(crate) fn findings(task: bool, records: &[Record]) {
    let mut loops: Vec<(&str, &Location<'static>)> = Vec::new();
    for (index, record) in records.iter().enumerate() {
        let key = (record.sql.as_str(), record.at);
        if loops.contains(&key) {
            continue;
        }
        if record.kind == Kind::Insert && record.rows >= BATCH {
            continue;
        }
        let same: Vec<&Record> = records[index..]
            .iter()
            .filter(|other| other.sql == record.sql && same_line(other.at, record.at))
            .collect();
        if same.len() < LOOP {
            continue;
        }
        let distinct: HashSet<&str> = same.iter().map(|r| r.values.as_str()).collect();
        let event = match record.kind {
            Kind::Read if distinct.len() > 1 => {
                Some(n_plus_one(&records[..index], record, same.len()))
            }
            Kind::Insert if !record.sql.contains(" ON CONFLICT ") => {
                Some(written(record, same.len(), "insert", create_many(record)))
            }
            Kind::Update if same_values_but_the_id(&same) => {
                Some(written(record, same.len(), "update", update_all(record)))
            }
            Kind::Delete => Some(written(record, same.len(), "delete", delete_all(record))),
            _ => None,
        };
        if let Some(event) = event {
            loops.push(key);
            report(task, event, &shown(&record.sql), &same);
        }
    }
    duplicates(task, records, &loops);
}

/// How many rows an insert writes: one per tuple of its `VALUES`.
fn rows_written(kind: Kind, sql: &str) -> usize {
    match (kind, sql.split_once(" VALUES ")) {
        (Kind::Insert, Some((_, values))) => values.matches("), (").count() + 1,
        _ => 0,
    }
}

/// `PERF0003`: the same rows read again, with no write to their table, no lock and no commit
/// in between.
fn duplicates(task: bool, records: &[Record], loops: &[(&str, &Location<'static>)]) {
    let mut reported: Vec<(&str, &str)> = Vec::new();
    for (index, record) in records.iter().enumerate() {
        let key = (record.sql.as_str(), record.values.as_str());
        if record.kind != Kind::Read
            || reported.contains(&key)
            || loops.contains(&(record.sql.as_str(), record.at))
        {
            continue;
        }
        let same = same_reads(records, index);
        if same.len() < 2 {
            continue;
        }
        reported.push(key);
        let again = same[1].at;
        let fix = match same_line(record.at, again) {
            true => "Read it once, before the loop, and reuse the value.".to_string(),
            false => format!(
                "Keep the value read {} and pass it to the code {}, instead of reading it again.",
                line_of(record.at, again),
                line_of(again, record.at),
            ),
        };
        let count = same.len().to_string();
        let mut event = Event::coded(Level::Warn, PERF0003, &[("count", &count), ("fix", &fix)]);
        event.location = Some(located(again));
        report(task, event, &shown(&record.sql), &same);
    }
}

/// The read at `index` and the identical reads after it, up to what changes the rows: a write to
/// their table, a lock or a commit.
fn same_reads(records: &[Record], index: usize) -> Vec<&Record> {
    let record = &records[index];
    let mut same = vec![record];
    for other in &records[index + 1..] {
        // A lock or a commit ends what was read: what follows sees what changed since.
        if other.locked || other.kind == Kind::Commit {
            break;
        }
        if other.kind != Kind::Read && other.table == record.table {
            break;
        }
        if other.sql == record.sql && other.values == record.values {
            same.push(other);
        }
    }
    same
}

/// `PERF0001`, with the fix for this query: the relation to load with the rows read before,
/// or the rows to read at once.
fn n_plus_one(before: &[Record], record: &Record, count: usize) -> Event {
    let model = model_of(&record.table);
    let relation = before.iter().rev().find_map(|earlier| {
        if earlier.kind != Kind::Read || earlier.sql == record.sql {
            return None;
        }
        let parent = model_of(&earlier.table)?;
        let field = (parent.fields)()
            .into_iter()
            .find(|field| refers_to(&field.shape, &record.table))?;
        Some((earlier, parent, field.name))
    });
    let fix = match (relation, model) {
        (Some((earlier, parent, field)), _) => {
            let row = snake(parent.name);
            let short = &row[..1];
            format!(
                "Load the {} with the {}: add `.with(|{short}| {short}.{field})` to the query {}, then read `{row}.{field}.loaded()` in the loop. 1 query instead of {count}.",
                record.table,
                earlier.table,
                line_of(earlier.at, record.at),
            )
        }
        (None, Some(model)) if where_clause(&record.sql).is_some_and(by_id) => {
            let rows = match model.ownership {
                Ownership::Public => format!("{}::get_many(db, ids)", model.name),
                _ => format!("{}::owned_by(&user).get_many(db, ids)", model.name),
            };
            format!(
                "Read the {} in one query before the loop: `{rows}`, then find each one by its id. 1 query instead of {count}.",
                record.table
            )
        }
        _ => format!(
            "Read what the loop needs in one query before it, with `.is_in(…)` on the column it filters on, then find each row in memory. 1 query instead of {count}.",
        ),
    };
    let count = count.to_string();
    let mut event = Event::coded(Level::Warn, PERF0001, &[("count", &count), ("fix", &fix)]);
    event.location = Some(located(record.at));
    event
}

/// `PERF0004`, for a write of this kind.
fn written(record: &Record, count: usize, write: &str, fix: String) -> Event {
    let count = count.to_string();
    let mut event = Event::coded(
        Level::Warn,
        PERF0004,
        &[("write", write), ("count", &count), ("fix", &fix)],
    );
    event.location = Some(located(record.at));
    event
}

fn create_many(record: &Record) -> String {
    let model = model_name(&record.table);
    format!(
        "Collect the new rows in a `Vec<New{model}>`, then insert them in one query: `{model}::create_many(db, rows)`."
    )
}

fn update_all(record: &Record) -> String {
    let model = model_name(&record.table);
    format!(
        "Update the rows in one query: `{model}::query().filter(|r| r.id.is_in(ids)).update(db, |r| …)`, or with the filter that chose them."
    )
}

fn delete_all(record: &Record) -> String {
    let model = model_name(&record.table);
    format!(
        "Delete the rows in one query: `{model}::query().filter(|r| r.id.is_in(ids)).delete(db)`, or with the filter that chose them."
    )
}

/// Whether every update writes the same values: only the id, written last, differs.
fn same_values_but_the_id(same: &[&Record]) -> bool {
    let without_id = |record: &Record| {
        let values = record.values.trim_end_matches(']');
        values
            .rsplit_once(", ")
            .map_or("", |(rest, _)| rest)
            .to_string()
    };
    let first = without_id(same[0]);
    same.iter().all(|record| without_id(record) == first)
}

/// Emits a finding the first time; afterwards, only its request's summary names it.
fn report(task: bool, mut event: Event, query: &str, same: &[&Record]) {
    let code = event.code.map_or("", |code| code.code());
    if same.iter().any(|r| accepted(r.at, &r.table, code)) {
        return;
    }
    let key = format!("{code} {} {query}", event.location.as_deref().unwrap_or(""));
    if !first_report(key) {
        log::note(|notes| notes.warn(code));
        return;
    }
    let total: Duration = same.iter().map(|record| record.elapsed).sum();
    event
        .fields
        .push(("query".into(), Value::Text(query.into())));
    event.fields.push((
        "repeated".into(),
        Value::Number(Number::Unsigned(same.len() as u64)),
    ));
    event.fields.push((
        "total_ms".into(),
        Value::Number(Number::Unsigned(total.as_millis() as u64)),
    ));
    emit(task, event);
}

/// With the request it ran for. A task's queries are read apart from its route's, so its
/// finding names a task, and the route that started it: one task started by two routes is
/// one finding.
fn emit(task: bool, mut event: Event) {
    if let Some(context) = log::context() {
        event.request_id = Some(context.request_id);
        if task {
            event.handler = Some("a task".to_string());
            event
                .fields
                .push(("started_by".into(), Value::Text(context.route)));
        } else {
            event.handler = Some(context.handler);
        }
    }
    event.emit();
}

/// The findings the queries of a table accept at a line: `(file, line, table, code)`.
static ACCEPTED: Mutex<Vec<(&'static str, u32, &'static str, &'static str)>> =
    Mutex::new(Vec::new());

/// The findings `.accept(…)` accepts for the queries of `table` run at `at`.
pub(crate) fn accept(at: &'static Location<'static>, table: &'static str, codes: &[&'static str]) {
    let mut accepted = ACCEPTED.lock().unwrap_or_else(|e| e.into_inner());
    for code in codes {
        let key = (at.file(), at.line(), table, *code);
        if !accepted.contains(&key) {
            accepted.push(key);
        }
    }
}

/// Whether a query on `table` run at `at` accepts `code`.
fn accepted(at: &Location<'static>, table: &str, code: &str) -> bool {
    let accepted = ACCEPTED.lock().unwrap_or_else(|e| e.into_inner());
    accepted.iter().any(|(file, line, t, c)| {
        *file == at.file() && *line == at.line() && *t == table && *c == code
    })
}

/// Whether a finding is new to this process. During an audit, each one is: the audit counts
/// the requests that repeat it.
fn first_report(key: String) -> bool {
    if balise_core::journal::auditing() {
        return true;
    }
    static REPORTED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
    let mut reported = REPORTED.lock().unwrap_or_else(|e| e.into_inner());
    reported.get_or_insert_with(HashSet::new).insert(key)
}

fn first_time(sql: &str) -> bool {
    static EXPLAINED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
    let mut explained = EXPLAINED.lock().unwrap_or_else(|e| e.into_inner());
    explained
        .get_or_insert_with(HashSet::new)
        .insert(sql.to_string())
}

/// Reads the plan of a new query, and reports its full scans as information (`PERF0005`).
/// PostgreSQL plans a small table with a full scan whatever its indexes: with
/// `enable_seqscan` off, a full scan left means no index serves the query.
async fn explain(
    database: &Database,
    owner: u64,
    sql: &str,
    params: &[Stored],
    at: &'static Location<'static>,
    task: bool,
) {
    let plan = match database {
        #[cfg(feature = "postgres")]
        Database::Postgres(pool) => {
            // On the transaction of the request when it has one, in a savepoint undone at
            // once: another connection would make the pool open one more, inside the request.
            if let Some(scope) = scope::get(owner) {
                let mut state = scope.state.lock().await;
                if let Some(transaction) = &state.transaction {
                    let begin = "SAVEPOINT balise_explain; SET LOCAL enable_seqscan = off";
                    let end =
                        "ROLLBACK TO SAVEPOINT balise_explain; RELEASE SAVEPOINT balise_explain";
                    let plan = postgres_plan(transaction.link(), begin, end, sql, params).await;
                    // Its time is not the application's.
                    if let Some((since, _)) = &mut state.quiet {
                        *since = Instant::now();
                    }
                    let Some(plan) = plan else {
                        return;
                    };
                    report_scans(task, sql, plan, at);
                    return;
                }
            }
            let Ok(lease) = pool.get().await else {
                return;
            };
            let begin = "BEGIN; SET LOCAL enable_seqscan = off";
            match postgres_plan(Link::Postgres(&lease), begin, "ROLLBACK", sql, params).await {
                Some(plan) => plan,
                None => return,
            }
        }
        #[cfg(feature = "sqlite")]
        Database::Sqlite { readers, .. } => {
            let _ = owner;
            let Ok(lease) = readers.get().await else {
                return;
            };
            let link = Link::Sqlite(&lease);
            let rows = link
                .fetch(&format!("EXPLAIN QUERY PLAN {sql}"), params)
                .await;
            let Ok(rows) = rows else {
                return;
            };
            sqlite_scans(&texts(rows.rows, 3))
        }
    };
    report_scans(task, sql, plan, at);
}

/// The plan of `sql` on PostgreSQL, between `begin` and `end`, which undo the setting.
#[cfg(feature = "postgres")]
async fn postgres_plan(
    link: Link<'_>,
    begin: &str,
    end: &str,
    sql: &str,
    params: &[Stored],
) -> Option<Plan> {
    link.batch(begin).await.ok()?;
    let rows = link.fetch(&format!("EXPLAIN {sql}"), params).await;
    let _ = link.batch(end).await;
    Some(postgres_scans(&texts(rows.ok()?.rows, 0)))
}

fn report_scans(task: bool, sql: &str, plan: Plan, at: &'static Location<'static>) {
    for scan in plan.scans {
        if accepted(at, &scan.table, PERF0005.code()) {
            continue;
        }
        if let Some(event) = full_scan(sql, &scan, plan.sorted) {
            let mut event = event;
            event.location = Some(located(at));
            event.fields.push(("query".into(), Value::Text(shown(sql))));
            emit(task, event);
        }
    }
}

/// The tables a plan reads whole, and whether it sorts rows itself.
#[derive(Debug, Default, PartialEq, Eq)]
struct Plan {
    scans: Vec<Scan>,
    sorted: bool,
}

/// A table read whole: row by row, or along an index without a condition, which reads the
/// rows in its order, as a sort with a limit wants.
#[derive(Debug, PartialEq, Eq)]
struct Scan {
    table: String,
    along_index: bool,
}

fn texts(rows: Vec<Vec<Stored>>, column: usize) -> Vec<String> {
    rows.into_iter()
        .filter_map(
            |mut row| match (column < row.len()).then(|| row.swap_remove(column)) {
                Some(Stored::Text(text)) => Some(text),
                _ => None,
            },
        )
        .collect()
}

/// `Seq Scan on orders`, or an index scanned without a condition: every row is read.
#[cfg(any(feature = "postgres", test))]
fn postgres_scans(lines: &[String]) -> Plan {
    let mut plan = Plan::default();
    let nodes = nodes(lines);
    for (node, details) in nodes {
        let node = node.trim_start_matches("->").trim();
        if node.starts_with("Sort ") || node.starts_with("Incremental Sort ") {
            plan.sorted = true;
        }
        let scanned = if let Some(rest) = node.strip_prefix("Seq Scan on ") {
            Some((rest, false))
        } else if node.starts_with("Index")
            && node.contains(" using ")
            && !details
                .iter()
                .any(|d| d.starts_with("Index Cond:") || d.starts_with("Recheck Cond:"))
        {
            node.split(" on ").nth(1).map(|rest| (rest, true))
        } else {
            None
        };
        if let Some((rest, along_index)) = scanned
            && let Some(table) = rest.split_whitespace().next()
        {
            plan.scans.push(Scan {
                table: table.trim_matches('"').to_string(),
                along_index,
            });
        }
    }
    plan
}

/// The nodes of a PostgreSQL plan in text, each with its detail lines.
#[cfg(any(feature = "postgres", test))]
fn nodes(lines: &[String]) -> Vec<(String, Vec<String>)> {
    let mut nodes: Vec<(String, Vec<String>)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if index == 0 || trimmed.starts_with("->") {
            nodes.push((trimmed.to_string(), Vec::new()));
        } else if let Some((_, details)) = nodes.last_mut() {
            details.push(trimmed.to_string());
        }
    }
    nodes
}

/// `SCAN orders`, `SCAN orders USING INDEX …` without a condition: every row is read.
#[cfg(any(feature = "sqlite", test))]
fn sqlite_scans(details: &[String]) -> Plan {
    let mut plan = Plan::default();
    for detail in details {
        if detail.starts_with("USE TEMP B-TREE FOR ORDER BY")
            || detail.starts_with("USE TEMP B-TREE FOR RIGHT-MOST ORDER BY")
        {
            plan.sorted = true;
        }
        if let Some(rest) = detail.strip_prefix("SCAN ")
            && let Some(table) = rest.split_whitespace().next()
            && !table.starts_with('(')
        {
            plan.scans.push(Scan {
                table: table.to_string(),
                along_index: rest.contains(" USING "),
            });
        }
    }
    plan
}

/// `PERF0005` for a table read whole: for a filter, or for a sort that a limit cuts.
fn full_scan(sql: &str, scan: &Scan, sorted: bool) -> Option<Event> {
    let table = scan.table.as_str();
    let model = model_of(table)?;
    let fields = (model.fields)();
    let column_of = |name: &str| fields.iter().find(|field| field.column == name);
    let filtered = where_clause(sql)
        .map(|part| columns_in(part, &fields))
        .unwrap_or_default();
    let searched: Vec<&str> = filtered
        .iter()
        .copied()
        .filter(|column| searched_in(where_clause(sql).unwrap_or(""), column))
        .collect();
    // An index on a boolean or an enum alone is not suggested: it narrows a read too little.
    let few = |column: &&str| {
        column_of(column).is_some_and(|field| {
            let shape = match &field.shape {
                Shape::Optional(inner) => inner.as_ref(),
                shape => shape,
            };
            matches!(shape, Shape::Bool | Shape::OneOf(_))
        })
    };
    if !filtered.is_empty() && filtered.iter().all(few) {
        return None;
    }
    let (reason, indexed) = if !filtered.is_empty() {
        let indexed: Vec<&str> = filtered
            .iter()
            .copied()
            .filter(|column| !searched.contains(column))
            .collect();
        (format!("for a filter on {}", listed(&filtered)), indexed)
    } else {
        let limited = top_level(sql, " LIMIT ").is_some();
        let sorted_on: Vec<&str> = order_clause(sql)
            .map(|part| columns_in(part, &fields))
            .unwrap_or_default()
            .into_iter()
            .filter(|column| *column != "id")
            .collect();
        if scan.along_index || !(sorted && limited) || sorted_on.is_empty() {
            return None;
        }
        (format!("to sort on {}", listed(&sorted_on)), sorted_on)
    };
    let mut names: Vec<&str> = indexed
        .iter()
        .filter_map(|column| column_of(column).map(|field| field.name))
        .collect();
    // Rows with the same values are sorted by id: an index read in the order of the query
    // ends with it.
    if filtered.is_empty() && !names.is_empty() {
        names.push("id");
    }
    let declared = format!("`{}` ({}:{})", model.name, model.file, model.line);
    let level = crate::model::ranked(model.expected_rows)?;
    let mut fix = match names.is_empty() {
        true => "An index cannot serve a search inside text: add a filter on an indexed column first, such as the owner of the rows.".to_string(),
        false => format!(
            "Add `#[index({})]` to {declared}: the draft migration creates it.",
            names.join(", ")
        ),
    };
    if model.expected_rows.is_none() {
        fix.push_str(&format!(
            " If the table stays small, declare its size instead, `#[model(expected_rows = \"5k\")]` on `{}`: a small table is not reported.",
            model.name
        ));
    }
    let mut event = Event::coded(
        level,
        PERF0005,
        &[("table", table), ("reason", &reason), ("fix", &fix)],
    );
    // What `balise fix` adds to the model.
    if !names.is_empty() {
        let text = |text: &str| Value::Text(text.to_string());
        event.fields.push((
            "index".into(),
            Value::Object(vec![
                ("model".into(), text(model.name)),
                (
                    "location".into(),
                    text(&format!("{}:{}", model.file, model.line)),
                ),
                (
                    "fields".into(),
                    Value::Array(names.iter().map(|name| text(name)).collect()),
                ),
            ]),
        ));
    }
    Some(event)
}

/// Whether `column` is searched inside text in `part`: `strpos(name, $1)`, `instr(name, ?1)`.
fn searched_in(part: &str, column: &str) -> bool {
    ["strpos(", "instr(", "starts_with(", "substr("]
        .iter()
        .any(|function| part.contains(&format!("{function}{column}")))
}

/// `` `status` ``, `` `status` and `shop_id` ``.
fn listed(columns: &[&str]) -> String {
    let quoted: Vec<String> = columns.iter().map(|c| format!("`{c}`")).collect();
    match quoted.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => quoted.join(""),
    }
}

/// The columns of a model named in a part of SQL, in order, once each.
fn columns_in<'a>(part: &str, fields: &'a [crate::model::FieldInfo]) -> Vec<&'a str> {
    let mut columns: Vec<&str> = Vec::new();
    for word in part.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '"')) {
        let word = word.trim_matches('"');
        if let Some(field) = fields.iter().find(|field| field.column == word)
            && !columns.contains(&field.column)
        {
            columns.push(field.column);
        }
    }
    columns
}

/// The condition of a query, without what follows it.
fn where_clause(sql: &str) -> Option<&str> {
    let start = top_level(sql, " WHERE ")? + " WHERE ".len();
    let rest = &sql[start..];
    let end = [
        " ORDER BY ",
        " LIMIT ",
        " GROUP BY ",
        " RETURNING ",
        " FOR UPDATE",
    ]
    .iter()
    .filter_map(|word| top_level(rest, word))
    .min()
    .unwrap_or(rest.len());
    Some(&rest[..end])
}

fn order_clause(sql: &str) -> Option<&str> {
    let start = top_level(sql, " ORDER BY ")? + " ORDER BY ".len();
    let rest = &sql[start..];
    let end = [" LIMIT ", " FOR UPDATE"]
        .iter()
        .filter_map(|word| top_level(rest, word))
        .min()
        .unwrap_or(rest.len());
    Some(&rest[..end])
}

/// Where `word` is in `sql`, outside parentheses and quoted text.
fn top_level(sql: &str, word: &str) -> Option<usize> {
    let bytes = sql.as_bytes();
    let (mut depth, mut quoted) = (0i32, false);
    for (index, byte) in bytes.iter().enumerate() {
        match byte {
            b'\'' => quoted = !quoted,
            b'(' if !quoted => depth += 1,
            b')' if !quoted => depth -= 1,
            _ if depth == 0 && !quoted && sql[index..].starts_with(word) => return Some(index),
            _ => {}
        }
    }
    None
}

/// A read by id: `id = $1`, alone or before the owner's condition.
fn by_id(condition: &str) -> bool {
    let condition = condition.replace(['(', ')'], "");
    ["id = $1", "id = ?1"]
        .iter()
        .any(|by_id| condition == *by_id || condition.starts_with(&format!("{by_id} AND ")))
}

/// A query as findings show it, the columns it reads elided: `SELECT … FROM users WHERE …`.
fn shown(sql: &str) -> String {
    match sql.strip_prefix("SELECT ").and_then(|rest| {
        let from = top_level(rest, " FROM ")?;
        Some(format!("SELECT …{}", &rest[from..]))
    }) {
        Some(shown) => shown,
        None => sql.to_string(),
    }
}

fn kind_and_table(sql: &str) -> (Kind, String) {
    let name = |rest: &str| {
        rest.trim_start()
            .split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == ',')
            .next()
            .unwrap_or("")
            .trim_matches('"')
            .to_string()
    };
    if let Some(rest) = sql.strip_prefix("INSERT INTO ") {
        return (Kind::Insert, name(rest));
    }
    if let Some(rest) = sql.strip_prefix("UPDATE ") {
        return (Kind::Update, name(rest));
    }
    if let Some(rest) = sql.strip_prefix("DELETE FROM ") {
        return (Kind::Delete, name(rest));
    }
    if sql.starts_with("SELECT ") || sql.starts_with("WITH ") {
        // The first table read, inside a subquery of `FROM` if need be.
        let table = sql
            .match_indices(" FROM ")
            .map(|(index, word)| &sql[index + word.len()..])
            .find(|rest| !rest.starts_with('('))
            .map(name)
            .unwrap_or_default();
        return (Kind::Read, table);
    }
    (Kind::Other, String::new())
}

fn model_of(table: &str) -> Option<&'static ModelInfo> {
    models().iter().copied().find(|model| model.table == table)
}

fn model_name(table: &str) -> &str {
    model_of(table).map_or(table, |model| model.name)
}

fn refers_to(shape: &Shape, table: &str) -> bool {
    match shape {
        Shape::Reference { table: to, .. } => *to == table,
        Shape::Optional(inner) => refers_to(inner, table),
        _ => false,
    }
}

/// `OrderItem` → `order_item`.
fn snake(name: &str) -> String {
    let mut out = String::new();
    for (index, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if index > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn same_line(a: &Location<'static>, b: &Location<'static>) -> bool {
    a.file() == b.file() && a.line() == b.line()
}

fn located(at: &Location<'static>) -> String {
    format!("{}:{}", at.file(), at.line())
}

/// `on line 64`, or `at src/shops/mod.rs:12` from another file than `from`.
fn line_of(at: &Location<'static>, from: &Location<'static>) -> String {
    match at.file() == from.file() {
        true => format!("on line {}", at.line()),
        false => format!("at {}", located(at)),
    }
}

/// Since when a transaction runs no query, and the line of its last one.
pub(crate) type Quiet = Option<(Instant, &'static Location<'static>)>;

/// A transaction runs a query again, at `at`, or ends (`None`): `PERF0006` if it waited past
/// the threshold since its last one.
pub(crate) fn resumed(quiet: &mut Quiet, what: &str, at: Option<&'static Location<'static>>) {
    let Some((since, last)) = quiet.take() else {
        return;
    };
    let waited = since.elapsed();
    if waited < QUIET_THRESHOLD {
        return;
    }
    let span = match at {
        Some(at) if at.file() == last.file() => {
            format!(
                "between lines {} and {} of {}",
                last.line(),
                at.line(),
                at.file()
            )
        }
        Some(at) => format!("between {} and {}", located(last), located(at)),
        None => format!("from {} to its end", located(last)),
    };
    let duration = format_duration(waited);
    let mut event = Event::coded(
        Level::Warn,
        PERF0006,
        &[("what", what), ("duration", &duration), ("span", &span)],
    );
    event.location = Some(located(last));
    let key = format!("PERF0006 {span}");
    match first_report(key) {
        true => emit(what == scope::TASK, event),
        false => log::note(|notes| notes.warn(PERF0006.code())),
    }
}

/// A transaction ran a query, at `at`: it waits from now.
pub(crate) fn paused(quiet: &mut Quiet, at: &'static Location<'static>) {
    *quiet = Some((Instant::now(), at));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_insert_counts_its_rows() {
        let one = "INSERT INTO t (a, b) VALUES (?1, ?2) RETURNING a, b";
        let three = "INSERT INTO t (a, b) VALUES (?1, ?2), (?3, ?4), (?5, ?6) RETURNING a, b";
        assert_eq!(rows_written(Kind::Insert, one), 1);
        assert_eq!(rows_written(Kind::Insert, three), 3);
        assert_eq!(rows_written(Kind::Read, three), 0);
    }

    fn lines(plan: &str) -> Vec<String> {
        plan.lines().map(str::to_string).collect()
    }

    fn scan(table: &str, along_index: bool) -> Scan {
        Scan {
            table: table.into(),
            along_index,
        }
    }

    #[test]
    fn a_postgres_plan_tells_full_scans_from_index_scans() {
        let seq = lines(
            "Limit  (cost=10000000000.00..10000000001.00 rows=1 width=8)\n  ->  Seq Scan on orders  (cost=10000000000.00..10000000001.00 rows=1 width=8)\n        Disabled: true\n        Filter: (status = $1)",
        );
        assert_eq!(
            postgres_scans(&seq),
            Plan {
                scans: vec![scan("orders", false)],
                sorted: false
            }
        );
        let whole_index = lines(
            "Index Scan using orders_pkey on orders  (cost=0.15..60.00 rows=10 width=8)\n  Filter: (status = $1)",
        );
        assert_eq!(
            postgres_scans(&whole_index).scans,
            vec![scan("orders", true)]
        );
        let found = lines(
            "Index Scan using orders_user_id_idx on orders  (cost=0.15..8.17 rows=1 width=8)\n  Index Cond: (user_id = $1)\n  Filter: (status = $2)",
        );
        assert!(postgres_scans(&found).scans.is_empty());
        let sorted = lines(
            "Limit\n  ->  Sort  (cost=1.0..1.1 rows=1 width=8)\n        Sort Key: created_at DESC, id\n        ->  Seq Scan on orders",
        );
        assert_eq!(
            postgres_scans(&sorted),
            Plan {
                scans: vec![scan("orders", false)],
                sorted: true
            }
        );
    }

    #[test]
    fn a_sqlite_plan_tells_full_scans_from_searches() {
        let plan = sqlite_scans(&[
            "SCAN orders".to_string(),
            "USE TEMP B-TREE FOR ORDER BY".to_string(),
        ]);
        assert_eq!(
            plan,
            Plan {
                scans: vec![scan("orders", false)],
                sorted: true
            }
        );
        let ordered = sqlite_scans(&["SCAN orders USING INDEX orders_created_at_idx".into()]);
        assert_eq!(ordered.scans, vec![scan("orders", true)]);
        let found =
            sqlite_scans(&["SEARCH orders USING INDEX orders_status_idx (status=?)".into()]);
        assert!(found.scans.is_empty());
    }

    #[test]
    fn queries_are_shown_without_their_columns() {
        assert_eq!(
            shown("SELECT id, email FROM users WHERE id = $1 ORDER BY id LIMIT 2"),
            "SELECT … FROM users WHERE id = $1 ORDER BY id LIMIT 2"
        );
        assert_eq!(
            shown("SELECT a FROM (SELECT a, row_number() OVER (PARTITION BY b) FROM t) AS r"),
            "SELECT … FROM (SELECT a, row_number() OVER (PARTITION BY b) FROM t) AS r"
        );
        assert_eq!(
            shown("DELETE FROM t WHERE id = $1"),
            "DELETE FROM t WHERE id = $1"
        );
    }

    #[test]
    fn parts_of_a_query_are_found_outside_parentheses() {
        let sql = "SELECT id FROM orders WHERE status = $1 AND id IN (SELECT id FROM t WHERE x = 1 ORDER BY x) ORDER BY created_at DESC, id LIMIT 20";
        assert_eq!(
            where_clause(sql),
            Some("status = $1 AND id IN (SELECT id FROM t WHERE x = 1 ORDER BY x)")
        );
        assert_eq!(order_clause(sql), Some("created_at DESC, id"));
        assert_eq!(kind_and_table(sql), (Kind::Read, "orders".to_string()));
        assert_eq!(
            kind_and_table("SELECT a FROM (SELECT a FROM order_items) AS r"),
            (Kind::Read, "order_items".to_string())
        );
        assert_eq!(
            kind_and_table("INSERT INTO \"user\" (id) VALUES ($1)"),
            (Kind::Insert, "user".to_string())
        );
        assert!(by_id("id = $1"));
        assert!(by_id("(id = ?1) AND (user_id = ?2)"));
        assert!(!by_id("user_id = $1"));
    }

    #[test]
    fn application_files_are_told_from_balise() {
        assert!(in_application("src/orders/mod.rs"));
        assert!(in_application("crates/balise/tests/n_plus_one.rs"));
        assert!(!in_application("crates/balise-auth/src/session.rs"));
        assert!(!in_application(
            "/home/me/.cargo/registry/src/index/balise-auth-0.1.0/src/session.rs"
        ));
    }

    #[test]
    fn names_read_as_code() {
        assert_eq!(snake("OrderItem"), "order_item");
        assert_eq!(listed(&["status"]), "`status`");
        assert_eq!(listed(&["a", "b", "c"]), "`a`, `b` and `c`");
    }

    fn read(sql: &str, locked: bool) -> Record {
        let (kind, table) = kind_and_table(sql);
        Record {
            sql: sql.into(),
            values: "[1]".into(),
            at: Location::caller(),
            kind,
            table,
            elapsed: Duration::ZERO,
            rows: 0,
            locked,
        }
    }

    #[test]
    fn a_lock_or_a_commit_separates_two_identical_reads() {
        let sql = "SELECT * FROM users WHERE id = ?1";
        let lock = "SELECT * FROM orders WHERE id = ?1";
        let plain = [read(sql, false), read(sql, false)];
        assert_eq!(same_reads(&plain, 0).len(), 2);
        // A lock, on any table; on SQLite its SQL is the plain read's.
        let locked = [read(sql, false), read(lock, true), read(sql, false)];
        assert_eq!(same_reads(&locked, 0).len(), 1);
        let same_sql = [read(sql, false), read(sql, true), read(sql, false)];
        assert_eq!(same_reads(&same_sql, 0).len(), 1);
        // The reads after the lock are still a duplicate of each other.
        let after = [read(lock, true), read(sql, false), read(sql, false)];
        assert_eq!(same_reads(&after, 1).len(), 2);
        let committed = [
            read(sql, false),
            commit_marker(Location::caller()),
            read(sql, false),
        ];
        assert_eq!(same_reads(&committed, 0).len(), 1);
    }

    #[test]
    fn a_write_to_another_table_does_not_separate_two_reads() {
        let sql = "SELECT * FROM users WHERE id = ?1";
        let other = "UPDATE orders SET status = ?1 WHERE id = ?2";
        let same = [read(sql, false), read(other, false), read(sql, false)];
        assert_eq!(same_reads(&same, 0).len(), 2);
        let write = "UPDATE users SET email = ?1 WHERE id = ?2";
        let split = [read(sql, false), read(write, false), read(sql, false)];
        assert_eq!(same_reads(&split, 0).len(), 1);
    }
}
