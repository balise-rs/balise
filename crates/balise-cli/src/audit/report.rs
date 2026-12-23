//! The report of `balise audit`, built from the runs of the tests: the tests that fail, the
//! findings ranked by impact, what each route did, the problems seen in dev since the last
//! audit, the escape hatches of the code, and what changed since the last audit.

use std::cmp::Reverse;
use std::time::Duration;

use balise_core::error_codes::{PERF0011, PERF0012};
use balise_core::json::{Number, Value};
use balise_core::text::{format_duration, format_size};

use super::escapes::Escape;
use super::{InputRules, Request, RouteRules, Run, TestRun};
use crate::fix::Edit;
use crate::front_tests;
use crate::style::Painter;
use crate::value::{array, get, number, text};

/// How much a finding matters: errors fail the tests, warnings block the end of a task,
/// information is a candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

impl Severity {
    pub fn name(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        }
    }
}

/// A finding of the report: what the requests of the tests did, grouped by code, handler
/// and line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub code: String,
    pub severity: Severity,
    pub handler: String,
    /// Where to fix it: the line of the query, or the handler's.
    pub location: String,
    pub message: String,
    pub fix: String,
    /// How many requests showed it.
    pub requests: usize,
    /// The time its queries took, over these requests.
    pub time_ms: u64,
    /// A test that shows it.
    pub test: String,
    /// Found only on the tables filled by `--scale`.
    pub scale: bool,
    /// Its safe fix, which `balise fix` applies.
    pub edit: Option<Edit>,
}

impl Item {
    /// What `perf-baseline.toml` knows it by: no line, so that it stays known as code moves.
    pub fn baseline_key(&self) -> String {
        let key = crate::baseline::key(&self.code, &self.handler, &self.location);
        match self.scale {
            true => format!("{key} at scale"),
            false => key,
        }
    }

    /// What the next audit knows it by.
    pub fn key(&self) -> String {
        let scale = if self.scale { " at scale" } else { "" };
        format!("{} {} {}{scale}", self.code, self.handler, self.location)
    }
}

/// What a route did in the tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteStat {
    pub handler: String,
    pub requests: usize,
    /// The most queries of one request.
    pub queries: Option<u64>,
    /// The largest response.
    pub response_size: u64,
    /// The median time of its requests.
    pub duration_us: u64,
    /// The same at scale: the most queries, the median time.
    pub scaled: Option<(Option<u64>, u64)>,
}

/// Problems seen in dev, grouped by code and location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub level: String,
    pub code: String,
    pub location: String,
    pub message: String,
    pub count: usize,
}

/// The tables filled at scale, and what the tests did on them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scale {
    pub rows: u64,
    pub fills: Vec<super::Fill>,
    /// The tests that failed on the filled tables: expected, they count on empty ones.
    pub failed: usize,
}

/// What changed since the last audit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    /// When it ran, in milliseconds since the Unix epoch.
    pub since_ms: u64,
    pub fixed: Vec<String>,
    pub new: Vec<String>,
    /// Findings gone with the sources unchanged: not reproduced, never fixed.
    pub vanished: Vec<String>,
    /// Their keys in `perf-baseline.toml`, which keeps them: nothing was fixed.
    pub vanished_keys: Vec<String>,
    /// `orders::list: 21 → 2 queries, 38 → 6 ms`.
    pub routes: Vec<String>,
}

/// A route no test calls whose input has other rules than at the last audit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedRules {
    pub handler: String,
    /// Each input that changed, with the fields whose rules differ.
    pub inputs: Vec<(String, Vec<String>)>,
}

/// What the front-end tests did, for a project with a `test` script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Front {
    Ran(front_tests::Run),
    /// Why they could not run, with its code.
    NotRun(String),
}

/// The report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Audit {
    pub tests: usize,
    /// The tests cargo ran outside the audit: plain `#[test]`s.
    pub unaudited: usize,
    pub failures: Vec<TestRun>,
    pub items: Vec<Item>,
    /// The warnings `perf-baseline.toml` knows: listed apart, never blocking.
    pub known: Vec<Item>,
    pub routes: Vec<RouteStat>,
    /// The handlers no test calls; `None` when the app could not say its routes.
    pub untested: Option<Vec<String>>,
    /// Among them, the routes whose input has other rules than at the last audit.
    pub untested_changed: Vec<ChangedRules>,
    pub scale: Option<Scale>,
    pub seen: Vec<Seen>,
    pub escapes: Vec<Escape>,
    pub changes: Option<Changes>,
    /// The digest of the sources the tests ran on.
    pub sources: String,
    /// The keys of the findings the last audit already had.
    pub recurring: Vec<String>,
    /// The front-end tests, which run once, whatever the scale.
    pub front: Option<Front>,
}

/// What goes into the report besides the run of the tests.
pub struct Inputs<'a> {
    /// The run at scale, with the rows of each table that declares no size.
    pub scaled: Option<(u64, &'a Run)>,
    /// The handlers of the app's routes.
    pub handlers: Option<&'a [String]>,
    /// The rules of the inputs of the routes, when the app said them.
    pub rules: Option<&'a RouteRules>,
    /// The rules the last audit saw; none on a first audit.
    pub previous_rules: Option<&'a InputRules>,
    pub seen: Vec<Seen>,
    pub escapes: Vec<Escape>,
    /// The last report, as [`last`] writes it.
    pub last: Option<&'a Value>,
    /// The keys of the audit's findings `perf-baseline.toml` knows.
    pub baseline: Vec<String>,
    /// The digest of the project's sources, as `sources_digest` gives it.
    pub sources: String,
}

/// Builds the report of `run`.
pub fn build(run: &Run, inputs: Inputs) -> Audit {
    let mut items = items_of(run, false);
    let mut scale = None;
    if let Some((rows, scaled)) = inputs.scaled {
        let known: Vec<String> = items.iter().map(Item::key).collect();
        items.extend(
            items_of(scaled, true)
                .into_iter()
                .filter(|item| !known.contains(&unscaled(&item.key()))),
        );
        items.extend(grown(run, scaled));
        scale = Some(Scale {
            rows,
            fills: scaled.fills.clone(),
            failed: scaled.failed().count(),
        });
    }
    let (known, mut items): (Vec<Item>, Vec<Item>) = items.into_iter().partition(|item| {
        item.severity == Severity::Warning && inputs.baseline.contains(&item.baseline_key())
    });
    items.sort_by_key(|item| {
        (
            item.severity,
            Reverse(item.requests),
            Reverse(item.time_ms),
            item.key(),
        )
    });
    let routes = routes(run, inputs.scaled.map(|(_, scaled)| scaled));
    let untested: Option<Vec<String>> = inputs.handlers.map(|handlers| {
        handlers
            .iter()
            .filter(|handler| !routes.iter().any(|route| route.handler == **handler))
            .cloned()
            .collect()
    });
    let untested_changed = match (&untested, inputs.rules, inputs.previous_rules) {
        (Some(untested), Some(rules), Some(previous)) => changed_rules(untested, rules, previous),
        _ => Vec::new(),
    };
    let mut audit = Audit {
        tests: run.tests.len(),
        unaudited: run.unaudited,
        failures: run.failed().cloned().collect(),
        items,
        known,
        routes,
        untested,
        untested_changed,
        scale,
        seen: inputs.seen,
        escapes: inputs.escapes,
        changes: None,
        front: None,
        sources: inputs.sources,
        recurring: inputs
            .last
            .map(|last| {
                array(last, "findings")
                    .iter()
                    .map(|f| text(f, "key").unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default(),
    };
    audit.changes = inputs.last.map(|last| changes(&audit, last));
    audit
}

/// The untested routes whose inputs had other rules at the last audit. An input that audit
/// did not know is new, not changed.
fn changed_rules(
    untested: &[String],
    rules: &RouteRules,
    previous: &InputRules,
) -> Vec<ChangedRules> {
    let mut changed = Vec::new();
    for handler in untested {
        let mut inputs = Vec::new();
        for input in rules.inputs_of(handler) {
            let (Some(now), Some(before)) = (rules.inputs.get(input), previous.get(input)) else {
                continue;
            };
            let mut fields: Vec<String> = now
                .iter()
                .filter(|field| !before.contains(field))
                .chain(before.iter().filter(|field| !now.contains(field)))
                .map(|(field, _)| field.clone())
                .collect();
            let mut seen = Vec::new();
            fields.retain(|field| {
                let new = !seen.contains(field);
                seen.push(field.clone());
                new
            });
            if !fields.is_empty() {
                inputs.push((input.clone(), fields));
            }
        }
        if !inputs.is_empty() {
            changed.push(ChangedRules {
                handler: handler.clone(),
                inputs,
            });
        }
    }
    changed
}

fn unscaled(key: &str) -> String {
    key.trim_end_matches(" at scale").to_string()
}

/// The budgets the requests went past (`PERF0010`), and the findings of the
/// instrumentation, each grouped by handler and line.
fn items_of(run: &Run, scale: bool) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    // By handler and budget: the furthest a request went, and the request.
    let mut over: Vec<(&Request, Budget, u64, usize, u64)> = Vec::new();
    for request in &run.requests {
        for (budget, value) in over_budget(request) {
            let time_ms = request.duration_us / 1000;
            match over
                .iter_mut()
                .find(|(r, b, ..)| r.handler == request.handler && *b == budget)
            {
                Some((furthest, _, most, count, time)) => {
                    *count += 1;
                    *time += time_ms;
                    if value > *most {
                        (*furthest, *most) = (request, value);
                    }
                }
                None => over.push((request, budget, value, 1, time_ms)),
            }
        }
    }
    for (request, budget, value, count, time_ms) in over {
        let (message, fix) = budget.said(request, value);
        items.push(Item {
            code: "PERF0010".into(),
            severity: Severity::Error,
            handler: request.handler.clone(),
            location: request.location.clone(),
            message,
            fix,
            requests: count,
            time_ms,
            test: request.test.clone(),
            scale,
            edit: None,
        });
    }
    for finding in &run.findings {
        let item = Item {
            code: finding.code.clone(),
            severity: match finding.level.as_str() {
                "warn" => Severity::Warning,
                _ => Severity::Info,
            },
            handler: finding.handler.clone(),
            location: finding.location.clone(),
            message: finding.message.clone(),
            fix: finding.fix.clone(),
            requests: 1,
            time_ms: finding.total_ms,
            test: finding.test.clone(),
            scale,
            edit: finding.edit.clone(),
        };
        match items.iter_mut().find(|i| i.key() == item.key()) {
            Some(known) => {
                known.requests += 1;
                known.time_ms += item.time_ms;
            }
            None => items.push(item),
        }
    }
    items
}

/// Whether `run` shows the finding `key`.
pub fn shows(run: &Run, key: &str) -> bool {
    items_of(run, false).iter().any(|item| item.key() == key)
}

/// A budget the tests check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Budget {
    Queries,
    ResponseSize,
}

impl Budget {
    /// The message and the fix, for a request that went to `value`.
    fn said(self, request: &Request, value: u64) -> (String, String) {
        let handler = &request.handler;
        match self {
            Budget::Queries => (
                format!(
                    "`{handler}` ran {}, its budget is {}",
                    count(value, "query", "queries"),
                    request.query_budget
                ),
                format!(
                    "Read the rows in fewer queries: `.with(…)` for the relations of the rows, `Model::get_many(db, ids)` for rows by id. If the route needs more, raise `queries` under `[\"{handler}\"]` in `budgets.toml`: a sensitive decision."
                ),
            ),
            Budget::ResponseSize => (
                format!(
                    "`{handler}` answered {}, its budget is {}",
                    format_size(value as usize),
                    format_size(request.response_budget as usize)
                ),
                format!(
                    "Send less: a page of the list (`Page<T>`), or fewer fields in the `Output`. If the route needs more, raise `response_size` under `[\"{handler}\"]` in `budgets.toml`: a sensitive decision."
                ),
            ),
        }
    }
}

/// The budgets a request went past, with what it measured.
fn over_budget(request: &Request) -> Vec<(Budget, u64)> {
    let mut over = Vec::new();
    if let Some(queries) = request.queries.filter(|q| *q > request.query_budget) {
        over.push((Budget::Queries, queries));
    }
    if request.response_size > request.response_budget {
        over.push((Budget::ResponseSize, request.response_size));
    }
    over
}

/// `PERF0011`: the requests that ran more queries on the filled tables than on the rows of
/// the tests. A test's requests are compared in order, while they call the same handlers.
fn grown(run: &Run, scaled: &Run) -> Vec<Item> {
    let mut found: Vec<(String, String, u64, u64, String)> = Vec::new();
    for test in &run.tests {
        let small = run.requests.iter().filter(|r| r.test == test.name);
        let large = scaled.requests.iter().filter(|r| r.test == test.name);
        for (small, large) in small.zip(large) {
            if small.handler != large.handler {
                break;
            }
            let (Some(few), Some(many)) = (small.queries, large.queries) else {
                continue;
            };
            if many <= few {
                continue;
            }
            match found
                .iter_mut()
                .find(|(handler, ..)| *handler == small.handler)
            {
                Some((_, _, low, high, _)) if many - few > *high - *low => {
                    (*low, *high) = (few, many);
                }
                Some(_) => {}
                None => found.push((
                    small.handler.clone(),
                    small.location.clone(),
                    few,
                    many,
                    test.name.clone(),
                )),
            }
        }
    }
    found
        .into_iter()
        .map(|(handler, location, small, large, test)| Item {
            code: PERF0011.code().into(),
            severity: Severity::Warning,
            message: PERF0011.format_message(&[
                ("handler", &handler),
                ("small", &small.to_string()),
                ("large", &large.to_string()),
            ]),
            fix: PERF0011.format_fix(&[]),
            handler,
            location,
            requests: 1,
            time_ms: 0,
            test,
            scale: true,
            edit: None,
        })
        .collect()
}

/// Each route the tests called, in the order of their handlers.
fn routes(run: &Run, scaled: Option<&Run>) -> Vec<RouteStat> {
    let mut handlers: Vec<&str> = run.requests.iter().map(|r| r.handler.as_str()).collect();
    handlers.sort();
    handlers.dedup();
    let of = |run: &Run, handler: &str| -> Vec<Request> {
        run.requests
            .iter()
            .filter(|r| r.handler == handler)
            .cloned()
            .collect()
    };
    handlers
        .into_iter()
        .map(|handler| {
            let requests = of(run, handler);
            let scaled = scaled
                .map(|scaled| of(scaled, handler))
                .filter(|r| !r.is_empty());
            RouteStat {
                handler: handler.to_string(),
                requests: requests.len(),
                queries: requests.iter().filter_map(|r| r.queries).max(),
                response_size: requests.iter().map(|r| r.response_size).max().unwrap_or(0),
                duration_us: median(&requests),
                scaled: scaled.map(|requests| {
                    (
                        requests.iter().filter_map(|r| r.queries).max(),
                        median(&requests),
                    )
                }),
            }
        })
        .collect()
}

fn median(requests: &[Request]) -> u64 {
    let mut durations: Vec<u64> = requests.iter().map(|r| r.duration_us).collect();
    durations.sort_unstable();
    durations.get(durations.len() / 2).copied().unwrap_or(0)
}

/// The errors and the coded warnings of the dev journal's events since `since_ms`, grouped
/// by code and location, the most frequent first.
pub fn seen(records: &[crate::journal::Record], since_ms: u64) -> Vec<Seen> {
    let mut seen: Vec<Seen> = Vec::new();
    // Whether the front end's dev server listens, and whether it failed: a page it does not
    // serve yet answers `HTTP0016`, and its own error says why once.
    // Ready until a line says it starts: the journal keeps only its last files.
    let mut front_ready = true;
    let mut front_failed = false;
    for record in records.iter().filter(|r| r.kind() == "event") {
        let Some(event) = record.event() else {
            continue;
        };
        let field = |key: &str| text(event, key).unwrap_or_default().to_string();
        let level = field("level");
        let code = field("code");
        let message = field("message");
        if message.starts_with(crate::dev::front::FRONT_READY) {
            (front_ready, front_failed) = (true, false);
        } else if message.starts_with(crate::dev::front::INSTALLING)
            || message.starts_with(crate::dev::front::STARTING)
        {
            (front_ready, front_failed) = (false, false);
        } else if crate::dev::front::FAILURES.contains(&code.as_str()) {
            (front_ready, front_failed) = (false, true);
        }
        if record.ms() <= since_ms {
            continue;
        }
        if code == "HTTP0016" && (!front_ready || front_failed) {
            continue;
        }
        if !(level == "error" || (level == "warn" && !code.is_empty())) {
            continue;
        }
        // A request's summary repeats its error: the error itself is kept.
        if get(event, "status").is_some() {
            continue;
        }
        let location = match field("location") {
            location if location.is_empty() => field("handler"),
            location => location,
        };
        match seen
            .iter_mut()
            .find(|s| s.code == code && s.location == location)
        {
            Some(known) => known.count += 1,
            None => seen.push(Seen {
                level,
                code,
                location,
                message,
                count: 1,
            }),
        }
    }
    seen.sort_by_key(|s| (s.level != "error", Reverse(s.count)));
    seen
}

/// What changed since `last`, the report the audit before wrote.
fn changes(audit: &Audit, last: &Value) -> Changes {
    let same_scale = number(last, "rows") as u64 == audit.scale.as_ref().map_or(0, |s| s.rows);
    let compared = |key: &str| same_scale || !key.ends_with(" at scale");
    let before: Vec<(String, String, String)> = array(last, "findings")
        .iter()
        .map(|f| {
            (
                text(f, "key").unwrap_or_default().to_string(),
                text(f, "shown").unwrap_or_default().to_string(),
                text(f, "baseline").unwrap_or_default().to_string(),
            )
        })
        .filter(|(key, ..)| compared(key))
        .collect();
    let now: Vec<(String, String)> = audit
        .items
        .iter()
        .map(|item| (item.key(), shown(item)))
        .filter(|(key, _)| compared(key))
        .collect();
    // Gone with the same sources: nothing was fixed, the finding did not reproduce.
    let same_sources = !audit.sources.is_empty() && text(last, "sources") == Some(&audit.sources);
    let (mut fixed, mut vanished, mut vanished_keys) = (Vec::new(), Vec::new(), Vec::new());
    for (key, shown, baseline) in &before {
        if now.iter().any(|(k, _)| k == key) {
            continue;
        }
        match same_sources {
            true => {
                vanished.push(shown.clone());
                vanished_keys.push(baseline.clone());
            }
            false => fixed.push(shown.clone()),
        }
    }
    let new = now
        .iter()
        .filter(|(key, _)| !before.iter().any(|(k, ..)| k == key))
        .map(|(_, shown)| shown.clone())
        .collect();
    let mut routes = Vec::new();
    for route in &audit.routes {
        let Some(old) = array(last, "routes")
            .iter()
            .find(|r| text(r, "handler") == Some(route.handler.as_str()))
        else {
            continue;
        };
        let old_queries = get(old, "queries").map(|_| number(old, "queries") as u64);
        let (old_us, new_us) = (number(old, "duration_us") as u64, route.duration_us);
        let queries = match (old_queries, route.queries) {
            (Some(old), Some(new)) if old != new => Some(format!("{old} → {new} queries")),
            _ => None,
        };
        // Times vary from a run to the next: only a large change is said.
        let slower = old_us.max(new_us) >= 2 * old_us.min(new_us).max(1)
            && old_us.abs_diff(new_us) >= 10_000;
        let time = (queries.is_some() || slower)
            .then(|| format!("{} → {}", milliseconds(old_us), milliseconds(new_us)));
        let said: Vec<String> = queries.into_iter().chain(time).collect();
        if !said.is_empty() {
            routes.push(format!("{}: {}", route.handler, said.join(", ")));
        }
    }
    Changes {
        since_ms: number(last, "ms") as u64,
        fixed,
        new,
        vanished,
        vanished_keys,
        routes,
    }
}

/// `PERF0001 at src/orders/mod.rs:40 (orders::list)`.
fn shown(item: &Item) -> String {
    let scale = if item.scale { ", at scale" } else { "" };
    format!(
        "{} at {} ({}{scale})",
        item.code, item.location, item.handler
    )
}

/// What the next audit compares with: written at `ms`.
pub fn last(audit: &Audit, ms: u64) -> Value {
    let count = |n: u64| Value::Number(Number::Unsigned(n));
    let text = |text: &str| Value::Text(text.to_string());
    let mut route_values = Vec::new();
    for route in &audit.routes {
        let mut fields = vec![
            ("handler".into(), text(&route.handler)),
            ("duration_us".into(), count(route.duration_us)),
        ];
        if let Some(queries) = route.queries {
            fields.push(("queries".into(), count(queries)));
        }
        route_values.push(Value::Object(fields));
    }
    Value::Object(vec![
        ("ms".into(), count(ms)),
        (
            "rows".into(),
            count(audit.scale.as_ref().map_or(0, |s| s.rows)),
        ),
        (
            "findings".into(),
            Value::Array(
                audit
                    .items
                    .iter()
                    .map(|item| {
                        let mut fields = vec![
                            ("key".into(), text(&item.key())),
                            ("shown".into(), text(&shown(item))),
                            ("code".into(), text(&item.code)),
                            ("severity".into(), text(item.severity.name())),
                            ("baseline".into(), text(&item.baseline_key())),
                        ];
                        if let Some(edit) = &item.edit {
                            fields.push(("edit".into(), edit.to_value()));
                        }
                        Value::Object(fields)
                    })
                    .collect(),
            ),
        ),
        ("sources".into(), text(&audit.sources)),
        ("routes".into(), Value::Array(route_values)),
    ])
}

impl Audit {
    pub fn count(&self, severity: Severity) -> usize {
        self.items.iter().filter(|i| i.severity == severity).count()
    }

    /// Whether the audit fails: a test that fails, a budget gone past.
    pub fn failed(&self) -> bool {
        !self.failures.is_empty()
            || !self.front_failures().is_empty()
            || self.count(Severity::Error) > 0
    }

    /// The front-end tests that fail, with why.
    fn front_failures(&self) -> &[(String, Vec<String>)] {
        match &self.front {
            Some(Front::Ran(run)) => &run.failed,
            _ => &[],
        }
    }

    /// The tests that fail for another reason than a budget, which its finding says.
    fn failures_shown(&self) -> Vec<&TestRun> {
        self.failures
            .iter()
            .filter(|test| {
                !test
                    .failure
                    .as_deref()
                    .is_some_and(|failure| failure.starts_with("PERF0010"))
            })
            .collect()
    }

    /// The report as data.
    pub fn to_value(&self) -> Value {
        let count = |n: u64| Value::Number(Number::Unsigned(n));
        let text = |text: &str| Value::Text(text.to_string());
        let mut fields = vec![
            ("tests".into(), count(self.tests as u64)),
            (
                "failures".into(),
                Value::Array(
                    self.failures
                        .iter()
                        .map(|t| {
                            Value::Object(vec![
                                ("test".into(), text(&t.name)),
                                ("failure".into(), text(t.failure.as_deref().unwrap_or(""))),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "findings".into(),
                Value::Array(
                    self.items
                        .iter()
                        .map(|item| {
                            Value::Object(vec![
                                ("code".into(), text(&item.code)),
                                ("severity".into(), text(item.severity.name())),
                                ("handler".into(), text(&item.handler)),
                                ("location".into(), text(&item.location)),
                                ("message".into(), text(&item.message)),
                                ("fix".into(), text(&item.fix)),
                                ("requests".into(), count(item.requests as u64)),
                                ("time_ms".into(), count(item.time_ms)),
                                ("test".into(), text(&item.test)),
                                ("scale".into(), Value::Bool(item.scale)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "routes".into(),
                Value::Array(
                    self.routes
                        .iter()
                        .map(|route| {
                            let mut fields = vec![
                                ("handler".into(), text(&route.handler)),
                                ("requests".into(), count(route.requests as u64)),
                                ("response_size".into(), count(route.response_size)),
                                ("duration_us".into(), count(route.duration_us)),
                            ];
                            if let Some(queries) = route.queries {
                                fields.push(("queries".into(), count(queries)));
                            }
                            if let Some((queries, duration)) = route.scaled {
                                let mut scaled = vec![("duration_us".into(), count(duration))];
                                if let Some(queries) = queries {
                                    scaled.push(("queries".into(), count(queries)));
                                }
                                fields.push(("scale".into(), Value::Object(scaled)));
                            }
                            Value::Object(fields)
                        })
                        .collect(),
                ),
            ),
            (
                "seen_in_dev".into(),
                Value::Array(
                    self.seen
                        .iter()
                        .map(|s| {
                            Value::Object(vec![
                                ("level".into(), text(&s.level)),
                                ("code".into(), text(&s.code)),
                                ("location".into(), text(&s.location)),
                                ("message".into(), text(&s.message)),
                                ("count".into(), count(s.count as u64)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "escapes".into(),
                Value::Array(self.escapes.iter().map(Escape::to_value).collect()),
            ),
            (
                "known".into(),
                Value::Array(
                    self.known
                        .iter()
                        .map(|item| {
                            Value::Object(vec![
                                ("code".into(), text(&item.code)),
                                ("handler".into(), text(&item.handler)),
                                ("location".into(), text(&item.location)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ];
        if let Some(untested) = &self.untested {
            fields.push((
                "untested".into(),
                Value::Array(untested.iter().map(|h| text(h)).collect()),
            ));
        }
        if !self.untested_changed.is_empty() {
            fields.push((
                "untested_changed".into(),
                Value::Array(
                    self.untested_changed
                        .iter()
                        .map(|route| {
                            let inputs = route
                                .inputs
                                .iter()
                                .map(|(input, changed)| {
                                    Value::Object(vec![
                                        ("input".into(), text(input)),
                                        (
                                            "fields".into(),
                                            Value::Array(changed.iter().map(|f| text(f)).collect()),
                                        ),
                                    ])
                                })
                                .collect();
                            Value::Object(vec![
                                ("handler".into(), text(&route.handler)),
                                ("inputs".into(), Value::Array(inputs)),
                            ])
                        })
                        .collect(),
                ),
            ));
        }
        if let Some(scale) = &self.scale {
            let fills = scale
                .fills
                .iter()
                .map(|fill| {
                    let mut fields = vec![
                        ("table".into(), text(&fill.table)),
                        ("rows".into(), count(fill.rows)),
                    ];
                    if let Some(error) = &fill.error {
                        fields.push(("error".into(), text(error)));
                    }
                    Value::Object(fields)
                })
                .collect();
            fields.push((
                "scale".into(),
                Value::Object(vec![
                    ("rows".into(), count(scale.rows)),
                    ("tables".into(), Value::Array(fills)),
                    ("failed".into(), count(scale.failed as u64)),
                ]),
            ));
        }
        if let Some(changes) = &self.changes {
            let list = |items: &[String]| Value::Array(items.iter().map(|i| text(i)).collect());
            fields.push((
                "changes".into(),
                Value::Object(vec![
                    ("fixed".into(), list(&changes.fixed)),
                    ("new".into(), list(&changes.new)),
                    ("not_reproduced".into(), list(&changes.vanished)),
                    ("routes".into(), list(&changes.routes)),
                ]),
            ));
        }
        match &self.front {
            Some(Front::Ran(run)) => {
                let failures = run
                    .failed
                    .iter()
                    .map(|(name, why)| {
                        Value::Object(vec![
                            ("test".into(), text(name)),
                            ("failure".into(), text(&why.join("\n"))),
                        ])
                    })
                    .collect();
                let mut front = vec![("failures".into(), Value::Array(failures))];
                if run.counted {
                    front.push(("passed".into(), count(run.passed as u64)));
                }
                fields.push(("front".into(), Value::Object(front)));
            }
            Some(Front::NotRun(why)) => fields.push((
                "front".into(),
                Value::Object(vec![("not_tested".into(), text(why))]),
            )),
            None => {}
        }
        Value::Object(fields)
    }

    /// The report as a person or an agent reads it.
    pub fn render(&self, p: Painter) -> String {
        let mut parts = Vec::new();
        let failures = self.failures_shown();
        if !failures.is_empty() {
            let mut lines =
                vec![p.error(&format!("✗ {} failing:", plural(failures.len(), "test")))];
            for test in failures {
                lines.push(format!(
                    "  {}: {}",
                    p.bold(&test.name),
                    test.failure.as_deref().unwrap_or("it panicked")
                ));
            }
            parts.push(lines.join("\n"));
        }
        match &self.front {
            Some(Front::Ran(run)) if !run.failed.is_empty() => parts.push(run.said(p)),
            Some(Front::NotRun(why)) => {
                parts.push(format!("{} {why}", p.warn("Front end not tested:")))
            }
            _ => {}
        }
        if !self.items.is_empty() {
            let mut lines = vec![p.bold("Findings, errors first, then the most frequent:")];
            for item in &self.items {
                lines.push(self.item(item, p));
            }
            parts.push(lines.join("\n"));
        }
        if !self.known.is_empty() {
            let mut lines =
                vec![p.bold(&format!("Known findings, in `{}`:", crate::baseline::FILE))];
            for item in &self.known {
                lines.push(p.dim(&format!(
                    "  {} at {} in {}",
                    item.code, item.location, item.handler
                )));
            }
            parts.push(lines.join("\n"));
        }
        if let Some(scale) = &self.scale {
            parts.push(scale_text(scale, p));
        }
        if !self.routes.is_empty() || self.untested.as_ref().is_some_and(|u| !u.is_empty()) {
            parts.push(self.routes_text(p));
        }
        if !self.seen.is_empty() {
            let mut lines = vec![p.bold("Seen in dev since the last audit:")];
            for s in &self.seen {
                let label = match s.level.as_str() {
                    "error" => p.error("error"),
                    _ => p.warning("warning"),
                };
                let code = match s.code.is_empty() {
                    true => String::new(),
                    false => format!(" {}", s.code),
                };
                let at = match s.location.is_empty() {
                    true => String::new(),
                    false => format!(" at {}", s.location),
                };
                lines.push(format!("  {}× {label}{code}{at}: {}", s.count, s.message));
            }
            parts.push(lines.join("\n"));
        }
        if !self.escapes.is_empty() {
            let mut lines = vec![p.bold("Escape hatches, each an exception to keep:")];
            for escape in &self.escapes {
                let reason = escape
                    .reason
                    .as_deref()
                    .map(|r| format!(": \"{r}\""))
                    .unwrap_or_default();
                let reach = escape
                    .reach
                    .as_deref()
                    .map(|reach| format!(", {reach}"))
                    .unwrap_or_default();
                let bound = match escape.page_bounded {
                    true => ", bounded by a page's or a bounded list's ids",
                    false => "",
                };
                lines.push(format!(
                    "  {} at {}{reason}{reach}{bound}",
                    escape.kind, escape.location
                ));
            }
            parts.push(lines.join("\n"));
        }
        if let Some(changes) = &self.changes {
            let mut lines = vec![p.bold(&format!(
                "Since the last audit, {}:",
                balise_core::event::rfc3339(changes.since_ms)
                    .get(..16)
                    .unwrap_or_default()
                    .replace('T', " ")
            ))];
            for fixed in &changes.fixed {
                lines.push(format!("  {} {fixed}", p.success("fixed")));
            }
            for gone in &changes.vanished {
                lines.push(format!(
                    "  {} {gone}: gone with no code change, not fixed",
                    p.dim("not reproduced")
                ));
            }
            for new in &changes.new {
                lines.push(format!("  {} {new}", p.warn("new")));
            }
            for route in &changes.routes {
                lines.push(format!("  {route}"));
            }
            if lines.len() == 1 {
                lines.push("  no finding fixed, new or not reproduced, no route changed".into());
            }
            parts.push(lines.join("\n"));
        }
        parts.push(self.summary(p));
        parts.join("\n\n")
    }

    fn item(&self, item: &Item, p: Painter) -> String {
        let label = match item.severity {
            Severity::Error => p.error("error"),
            Severity::Warning => p.warning("warning"),
            Severity::Info => p.dim("info"),
        };
        let at = match (item.location.is_empty(), item.handler.is_empty()) {
            (false, false) => format!(" at {} in {}", item.location, item.handler),
            (false, true) => format!(" at {}", item.location),
            (true, false) => format!(" in {}", item.handler),
            (true, true) => String::new(),
        };
        let mut seen = vec![plural(item.requests, "request")];
        if item.time_ms > 0 {
            seen.push(milliseconds(item.time_ms * 1000));
        }
        if item.scale {
            seen.push("at scale".into());
        }
        if !item.test.is_empty() {
            seen.push(format!("in {}", item.test));
        }
        format!(
            "{label} {}{at}: {}\n  {}\n  {} {}",
            item.code,
            item.message,
            p.dim(&seen.join(" · ")),
            p.fix("fix:"),
            item.fix
        )
    }

    fn routes_text(&self, p: Painter) -> String {
        let mut lines = vec![p.bold("Routes the tests call:")];
        let width = self
            .routes
            .iter()
            .map(|r| r.handler.len())
            .max()
            .unwrap_or(0);
        for route in &self.routes {
            let queries = |queries: Option<u64>| match queries {
                Some(q) => count(q, "query", "queries"),
                None => String::new(),
            };
            let mut said = vec![plural(route.requests, "request")];
            let mut now = Vec::new();
            if route.queries.is_some() {
                now.push(format!("up to {}", queries(route.queries)));
            }
            now.push(format_size(route.response_size as usize));
            now.push(milliseconds(route.duration_us));
            said.extend(now);
            if let Some((scaled_queries, scaled_us)) = route.scaled {
                let mut at_scale = Vec::new();
                if scaled_queries.is_some() {
                    at_scale.push(queries(scaled_queries));
                }
                at_scale.push(milliseconds(scaled_us));
                said.push(format!("at scale {}", at_scale.join(", ")));
            }
            lines.push(format!(
                "  {:width$}  {}",
                route.handler,
                p.dim(&said.join(" · "))
            ));
        }
        if let Some(untested) = self.untested.as_ref().filter(|u| !u.is_empty()) {
            lines.push(format!(
                "  {} {}",
                p.warn("Called by no test:"),
                untested.join(", ")
            ));
            for route in &self.untested_changed {
                let inputs: Vec<String> = route
                    .inputs
                    .iter()
                    .map(|(input, fields)| {
                        let fields: Vec<String> = fields.iter().map(|f| format!("`{f}`")).collect();
                        format!("rules of `{input}` changed ({})", fields.join(", "))
                    })
                    .collect();
                lines.push(format!(
                    "  {} {}; no test calls `{}`",
                    p.warn("!"),
                    inputs.join(", "),
                    route.handler
                ));
            }
        }
        lines.join("\n")
    }

    /// The last line: the tests, then the findings.
    pub fn summary(&self, p: Painter) -> String {
        let tests = match self.failures.len() {
            0 => format!("{} pass", plural(self.tests, "test")),
            failed => format!("{failed} of {} fail", plural(self.tests, "test")),
        };
        // `balise test` counts them too: said, so that the counts agree.
        let tests = match self.unaudited {
            0 => tests,
            n => format!(
                "{tests} · {} outside the audit (`#[test]`)",
                plural(n, "test")
            ),
        };
        let tests = match &self.front {
            None => tests,
            Some(Front::NotRun(_)) => format!("{tests} · front end not tested"),
            Some(Front::Ran(run)) => {
                let front = match (run.failed.len(), run.counted) {
                    (0, true) if run.passed == 1 => "1 front-end test passes".to_string(),
                    (0, true) => format!("{} front-end tests pass", run.passed),
                    (0, false) => "front-end tests pass".to_string(),
                    (n, true) => format!("{n} of {} front-end tests fail", run.passed + n),
                    (_, false) => "front-end tests fail".to_string(),
                };
                format!("{tests} · {front}")
            }
        };
        let mut counts = format!(
            "{tests} · {} · {} · {}",
            plural(self.count(Severity::Error), "error"),
            plural(self.count(Severity::Warning), "warning"),
            count(
                self.count(Severity::Info) as u64,
                "information",
                "information"
            )
        );
        if !self.known.is_empty() {
            counts.push_str(&format!(" · {}", plural(self.known.len(), "known finding")));
        }
        // What no test calls was not audited: said here, so that a clean line is not read as
        // every route checked.
        if let Some(untested) = self.untested.as_ref().filter(|u| !u.is_empty()) {
            counts.push_str(&format!(
                " · {} called by no test",
                plural(untested.len(), "route")
            ));
            if !self.untested_changed.is_empty() {
                counts.push_str(&format!(
                    " ({} with changed rules)",
                    self.untested_changed.len()
                ));
            }
        }
        match self.failed() {
            true => p.error(&format!("✗ {counts}")),
            false => p.success(&format!("✓ {counts}")),
        }
    }

    /// Takes out what Balise's own work held the event loop with (`PERF0012`), from the
    /// findings and from what was seen in dev: it never blocks the end-of-task hook. Gives
    /// each as its key and the line that says it.
    pub fn take_balise_slowness(&mut self) -> Vec<(String, String)> {
        let mut taken = Vec::new();
        self.items.retain(|item| {
            if item.code != PERF0012.code() {
                return true;
            }
            taken.push((
                item.key(),
                format!(
                    "{} at {} in {}: {}",
                    item.code, item.location, item.handler, item.message
                ),
            ));
            false
        });
        self.seen.retain(|seen| {
            if seen.code != PERF0012.code() {
                return true;
            }
            taken.push((
                format!("{} {}", seen.code, seen.location),
                format!("{} at {}: {}", seen.code, seen.location, seen.message),
            ));
            false
        });
        taken
    }

    /// What the end-of-task hook says, in short: the tests that fail, the errors and
    /// warnings, the problems seen in dev; `None` when nothing is left.
    pub fn hook(&self, shown: usize) -> Option<String> {
        let mut lines = Vec::new();
        for test in self.failures_shown() {
            lines.push(format!(
                "test {} fails: {}\n",
                test.name,
                test.failure.as_deref().unwrap_or("it panicked")
            ));
        }
        for (name, why) in self.front_failures() {
            lines.push(format!(
                "front-end test {name} fails: {}\n",
                why.join("\n  ")
            ));
        }
        for item in self.items.iter().filter(|i| i.severity != Severity::Info) {
            let at = match item.location.is_empty() {
                true => format!(" in {}", item.handler),
                false => format!(" at {} in {}", item.location, item.handler),
            };
            lines.push(format!(
                "{} {}{at}: {}\n  fix: {}\n",
                item.severity.name(),
                item.code,
                item.message,
                item.fix
            ));
        }
        for s in &self.seen {
            let code = match s.code.is_empty() {
                true => String::new(),
                false => format!(" {}", s.code),
            };
            let at = match s.location.is_empty() {
                true => String::new(),
                false => format!(" at {}", s.location),
            };
            lines.push(format!(
                "seen in dev {}×: {}{code}{at}: {}\n",
                s.count, s.level, s.message
            ));
        }
        if lines.is_empty() {
            return None;
        }
        let total = lines.len();
        let mut out = format!(
            "balise audit: {} left. Fix them before finishing:\n",
            plural(total, "problem")
        );
        for line in lines.iter().take(shown) {
            out.push('\n');
            out.push_str(line);
        }
        if total > shown {
            out.push_str(&format!(
                "\n…and {} more: run `balise audit`.\n",
                total - shown
            ));
        }
        Some(out)
    }
}

fn scale_text(scale: &Scale, p: Painter) -> String {
    let mut lines = vec![p.bold(&format!(
        "At scale, {} rows in each table that declares no size:",
        scale.rows
    ))];
    for fill in &scale.fills {
        let declared = fill
            .declared
            .map(|d| match d > fill.target {
                true => format!(", declared {d}, capped"),
                false => ", as declared".to_string(),
            })
            .unwrap_or_default();
        let line = match &fill.error {
            Some(error) => format!("  {}: no rows, {error}", fill.table),
            None => format!("  {}: {} rows{declared}", fill.table, fill.rows),
        };
        lines.push(line);
    }
    if scale.failed > 0 {
        let fail = match scale.failed {
            1 => "1 test fails",
            _ => "tests fail",
        };
        let fail = match scale.failed {
            1 => fail.to_string(),
            n => format!("{n} {fail}"),
        };
        lines.push(p.dim(&format!(
            "  {fail} on the filled tables: expected, a test counts on the rows it creates"
        )));
    }
    lines.join("\n")
}

/// `0.4 ms` below a millisecond, `12 ms`, `1.2 s`.
fn milliseconds(us: u64) -> String {
    match us {
        0..1_000 => format!("0.{} ms", us / 100),
        _ => format_duration(Duration::from_micros(us)),
    }
}

fn plural(n: usize, word: &str) -> String {
    count(n as u64, word, &format!("{word}s"))
}

fn count(n: u64, one: &str, many: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        _ => format!("{n} {many}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run: two tests, one over its budget, an N+1 in two requests, a full scan.
    const RUN: &str = r#"{"kind":"request","request_id":"r1","handler":"orders::list","location":"src/orders/mod.rs:10","method":"GET","path":"/api/orders","status":200,"duration_us":4000,"response_size":900,"response_budget":1048576,"query_budget":10,"warnings":["PERF0001"],"queries":14,"test":"orders::tests::lists"}
{"kind":"event","ms":1,"text":"…","event":{"level":"warn","code":"PERF0001","message":"N+1 queries: the same query ran 12 times in one request","handler":"orders::list","location":"src/orders/mod.rs:22","fix":"Load them with `.with(|o| o.shop)`.","total_ms":3,"request_id":"r1"},"test":"orders::tests::lists"}
{"kind":"event","ms":1,"text":"…","event":{"level":"info","code":"PERF0005","message":"Full scan of `orders` for a filter on `status`: no index serves it","handler":"orders::list","location":"src/orders/mod.rs:20","fix":"Add `#[index(status)]`.","request_id":"r1"},"test":"orders::tests::lists"}
{"kind":"test","name":"orders::tests::lists","passed":false,"duration_ms":20,"failure":"PERF0010  `orders::list` ran 14 queries, its budget is 10 (default for a list)"}
{"kind":"request","request_id":"r2","handler":"orders::list","location":"src/orders/mod.rs:10","method":"GET","path":"/api/orders","status":200,"duration_us":2000,"response_size":800,"response_budget":1048576,"query_budget":10,"warnings":["PERF0001"],"queries":4,"test":"orders::tests::filters"}
{"kind":"event","ms":1,"text":"…","event":{"level":"warn","code":"PERF0001","message":"N+1 queries: the same query ran 3 times in one request","handler":"orders::list","location":"src/orders/mod.rs:22","fix":"Load them with `.with(|o| o.shop)`.","total_ms":1,"request_id":"r2"},"test":"orders::tests::filters"}
{"kind":"request","request_id":"r3","handler":"shops::get","location":"src/shops/mod.rs:8","method":"GET","path":"/api/shops/1","status":200,"duration_us":1000,"response_size":120,"response_budget":262144,"query_budget":10,"warnings":[],"queries":1,"test":"orders::tests::filters"}
{"kind":"test","name":"orders::tests::filters","passed":true,"duration_ms":10}
"#;

    fn inputs<'a>() -> Inputs<'a> {
        Inputs {
            scaled: None,
            handlers: None,
            rules: None,
            previous_rules: None,
            seen: Vec::new(),
            escapes: Vec::new(),
            last: None,
            baseline: Vec::new(),
            sources: String::new(),
        }
    }

    /// `UpdateOrder` with `quantity` allowed up to `max`.
    fn rules_of(max: &str) -> RouteRules {
        RouteRules {
            inputs: [(
                "UpdateOrder".to_string(),
                vec![
                    ("quantity".to_string(), format!("min: 1, max: {max}")),
                    ("note".to_string(), "length: 200".to_string()),
                ],
            )]
            .into(),
            routes: vec![
                ("orders::update".into(), vec!["UpdateOrder".into()]),
                ("shops::get".into(), Vec::new()),
            ],
        }
    }

    fn audit_of(now: &RouteRules, previous: Option<&InputRules>, handlers: &[String]) -> Audit {
        build(
            &Run::read(RUN),
            Inputs {
                handlers: Some(handlers),
                rules: Some(now),
                previous_rules: previous,
                ..inputs()
            },
        )
    }

    #[test]
    fn the_front_end_tests_are_part_of_the_audit() {
        let mut audit = build(&Run::default(), inputs());
        audit.front = Some(Front::Ran(front_tests::Run {
            passed: 4,
            counted: true,
            ..Default::default()
        }));
        assert!(!audit.failed());
        assert_eq!(audit.hook(10), None);
        let said = audit.summary(Painter(false));
        assert!(
            said.contains("0 tests pass · 4 front-end tests pass"),
            "{said}"
        );
        audit.front = Some(Front::Ran(front_tests::Run {
            passed: 3,
            counted: true,
            failed: vec![(
                "frontend/src/a.test.ts > rounds".into(),
                vec!["expected 1 to be 2".into()],
            )],
            ..Default::default()
        }));
        assert!(audit.failed());
        let hook = audit.hook(10).expect("blocks");
        assert!(
            hook.contains("front-end test frontend/src/a.test.ts > rounds fails: expected 1"),
            "{hook}"
        );
        let report = audit.render(Painter(false));
        assert!(
            report.contains("✗ 1 of 4 front-end tests fail:"),
            "{report}"
        );
        audit.front = Some(Front::NotRun("no pnpm (DEV0045)".into()));
        assert!(!audit.failed());
        assert_eq!(audit.hook(10), None);
        let report = audit.render(Painter(false));
        assert!(
            report.contains("Front end not tested: no pnpm (DEV0045)"),
            "{report}"
        );
        assert!(report.contains("· front end not tested ·"), "{report}");
    }

    #[test]
    fn changed_rules_on_an_untested_route_are_said() {
        let handlers = ["orders::list".to_string(), "orders::update".to_string()];
        let previous = rules_of("50").inputs;
        let audit = audit_of(&rules_of("20"), Some(&previous), &handlers);
        let text = audit.render(Painter(false));
        assert!(
            text.contains("Called by no test: orders::update\n  ! rules of `UpdateOrder` changed (`quantity`); no test calls `orders::update`"),
            "{text}"
        );
        assert!(
            audit
                .summary(Painter(false))
                .ends_with(" · 1 route called by no test (1 with changed rules)"),
            "{}",
            audit.summary(Painter(false))
        );
        let mut json = String::new();
        balise_core::json::write_value(&mut json, &audit.to_value());
        assert!(
            json.contains(r#""untested_changed":[{"handler":"orders::update","inputs":[{"input":"UpdateOrder","fields":["quantity"]}]}]"#)
        );
    }

    #[test]
    fn an_audit_with_nothing_changed_repeats_only_the_old_line() {
        let handlers = ["orders::update".to_string()];
        let previous = rules_of("20").inputs;
        let audit = audit_of(&rules_of("20"), Some(&previous), &handlers);
        let text = audit.render(Painter(false));
        assert!(text.contains("Called by no test: orders::update"), "{text}");
        assert!(!text.contains("rules of"), "{text}");
        assert!(!audit.summary(Painter(false)).contains("changed rules"));
    }

    #[test]
    fn a_first_audit_and_a_new_input_say_nothing() {
        let handlers = ["orders::update".to_string()];
        let first = audit_of(&rules_of("20"), None, &handlers);
        assert!(first.untested_changed.is_empty());
        let other: InputRules = [("Other".to_string(), Vec::new())].into();
        let new = audit_of(&rules_of("20"), Some(&other), &handlers);
        assert!(new.untested_changed.is_empty());
    }

    #[test]
    fn a_route_a_test_calls_is_not_reported() {
        // `orders::list` is called by the run; give it the changed input.
        let mut now = rules_of("20");
        now.routes
            .push(("orders::list".into(), vec!["UpdateOrder".into()]));
        let handlers = ["orders::list".to_string()];
        let previous = rules_of("50").inputs;
        let audit = audit_of(&now, Some(&previous), &handlers);
        assert!(audit.untested.as_ref().unwrap().is_empty());
        assert!(audit.untested_changed.is_empty());
        assert!(!audit.render(Painter(false)).contains("rules of"));
    }

    #[test]
    fn without_the_rules_of_the_app_nothing_is_said() {
        let handlers = ["orders::update".to_string()];
        let previous = rules_of("50").inputs;
        let audit = build(
            &Run::read(RUN),
            Inputs {
                handlers: Some(&handlers),
                previous_rules: Some(&previous),
                ..inputs()
            },
        );
        assert!(audit.untested_changed.is_empty());
    }

    #[test]
    fn findings_are_grouped_and_ranked() {
        let run = Run::read(RUN);
        assert_eq!(run.tests.len(), 2);
        assert_eq!(run.requests.len(), 3);
        let audit = build(&run, inputs());
        let ranked: Vec<(&str, Severity, usize)> = audit
            .items
            .iter()
            .map(|i| (i.code.as_str(), i.severity, i.requests))
            .collect();
        assert_eq!(
            ranked,
            [
                ("PERF0010", Severity::Error, 1),
                ("PERF0001", Severity::Warning, 2),
                ("PERF0005", Severity::Info, 1),
            ]
        );
        assert_eq!(
            audit.items[0].message,
            "`orders::list` ran 14 queries, its budget is 10"
        );
        assert_eq!(audit.items[1].time_ms, 4);
        assert!(audit.failed());
        assert_eq!(
            audit.summary(Painter(false)),
            "✗ 1 of 2 tests fail · 1 error · 1 warning · 1 information"
        );
        let routes: Vec<(&str, usize, Option<u64>, u64)> = audit
            .routes
            .iter()
            .map(|r| (r.handler.as_str(), r.requests, r.queries, r.duration_us))
            .collect();
        assert_eq!(
            routes,
            [
                ("orders::list", 2, Some(14), 4000),
                ("shops::get", 1, Some(1), 1000)
            ]
        );
    }

    #[test]
    fn the_report_reads_as_findings_then_routes() {
        let handlers = [
            "orders::list".to_string(),
            "shops::get".to_string(),
            "shops::delete".to_string(),
        ];
        let audit = build(
            &Run::read(RUN),
            Inputs {
                handlers: Some(&handlers),
                escapes: vec![
                    Escape {
                        kind: "unbounded",
                        location: "src/orders/export.rs:12".into(),
                        reason: Some("every order, once a night".into()),
                        reach: None,
                        page_bounded: false,
                    },
                    Escape {
                        kind: "all_owners",
                        location: "src/support/mod.rs:4".into(),
                        reason: Some("support staff read every order".into()),
                        reach: Some("behind `admin::staff_only`".into()),
                        page_bounded: false,
                    },
                ],
                ..inputs()
            },
        );
        let text = audit.render(Painter(false));
        assert!(
            text.starts_with(
                "Findings, errors first, then the most frequent:\nerror PERF0010 at src/orders/mod.rs:10 in orders::list: `orders::list` ran 14 queries, its budget is 10\n  1 request · 4 ms · in orders::tests::lists\n  fix: Read the rows in fewer queries"
            ),
            "{text}"
        );
        assert!(
            text.contains("warning PERF0001 at src/orders/mod.rs:22 in orders::list: N+1 queries: the same query ran 12 times in one request\n  2 requests · 4 ms · in orders::tests::lists\n  fix: Load them with `.with(|o| o.shop)`."),
            "{text}"
        );
        assert!(
            text.contains("Routes the tests call:\n  orders::list  2 requests · up to 14 queries · 900 bytes · 4 ms\n  shops::get    1 request · up to 1 query · 120 bytes · 1 ms\n  Called by no test: shops::delete"),
            "{text}"
        );
        assert!(
            text.contains("Escape hatches, each an exception to keep:\n  unbounded at src/orders/export.rs:12: \"every order, once a night\"\n  all_owners at src/support/mod.rs:4: \"support staff read every order\", behind `admin::staff_only`"),
            "{text}"
        );
        assert!(
            audit
                .summary(Painter(false))
                .ends_with(" · 1 route called by no test"),
            "{}",
            audit.summary(Painter(false))
        );
        // The hook says what blocks, not the information.
        let hook = audit.hook(10).unwrap();
        assert!(
            hook.starts_with("balise audit: 2 problems left. Fix them before finishing:\n\nerror PERF0010 at src/orders/mod.rs:10 in orders::list: `orders::list` ran 14 queries"),
            "{hook}"
        );
        assert!(!hook.contains("PERF0005"), "{hook}");
    }

    #[test]
    fn a_known_warning_is_apart_and_does_not_block() {
        let audit = build(
            &Run::read(RUN),
            Inputs {
                baseline: vec!["PERF0001 orders::list src/orders/mod.rs".into()],
                ..inputs()
            },
        );
        assert_eq!(audit.count(Severity::Warning), 0);
        assert_eq!(audit.known.len(), 1);
        assert!(
            audit
                .summary(Painter(false))
                .ends_with(" · 0 warnings · 1 information · 1 known finding")
        );
        let hook = audit.hook(10).unwrap();
        assert!(!hook.contains("PERF0001"), "{hook}");
    }

    #[test]
    fn a_finding_gone_with_the_same_sources_is_not_reproduced_never_fixed() {
        let with_sources = |sources: &str| Inputs {
            sources: sources.into(),
            ..inputs()
        };
        let before = build(&Run::read(RUN), with_sources("aaaa"));
        let last = last(&before, 1_000);
        let gone: String = RUN
            .lines()
            .filter(|line| !line.contains("PERF0001\",\"message"))
            .collect::<Vec<_>>()
            .join("\n");
        let build_with = |sources: &str| {
            build(
                &Run::read(&gone),
                Inputs {
                    last: Some(&last),
                    ..with_sources(sources)
                },
            )
            .changes
            .unwrap()
        };
        let same = build_with("aaaa");
        assert!(same.fixed.is_empty(), "{same:?}");
        assert!(
            same.vanished
                .contains(&"PERF0001 at src/orders/mod.rs:22 (orders::list)".to_string()),
            "{same:?}"
        );
        assert_eq!(
            same.vanished_keys.len(),
            same.vanished.len(),
            "known findings stay in the baseline"
        );
        let changed = build_with("bbbb");
        assert!(changed.vanished.is_empty(), "{changed:?}");
        assert!(
            changed
                .fixed
                .contains(&"PERF0001 at src/orders/mod.rs:22 (orders::list)".to_string()),
            "{changed:?}"
        );
    }

    #[test]
    fn the_next_audit_says_what_changed() {
        let before = build(&Run::read(RUN), inputs());
        let last = last(&before, 1_000);
        // The N+1 fixed: two queries where there were fourteen.
        let fixed: String = RUN
            .lines()
            .filter(|line| !line.contains("PERF0001\",\"message"))
            .collect::<Vec<_>>()
            .join("\n")
            .replace(r#""queries":14"#, r#""queries":2"#)
            .replace(r#""queries":4,"#, r#""queries":2,"#)
            .replace(r#""duration_us":4000"#, r#""duration_us":30000"#);
        let after = build(
            &Run::read(&fixed),
            Inputs {
                last: Some(&last),
                ..inputs()
            },
        );
        let changes = after.changes.unwrap();
        assert_eq!(
            changes.fixed,
            [
                "PERF0010 at src/orders/mod.rs:10 (orders::list)",
                "PERF0001 at src/orders/mod.rs:22 (orders::list)"
            ]
        );
        assert!(changes.new.is_empty());
        assert_eq!(
            changes.routes,
            ["orders::list: 14 → 2 queries, 4 ms → 30 ms"]
        );
    }

    #[test]
    fn queries_that_grow_with_the_rows_are_an_n_plus_one() {
        let run = Run::read(RUN);
        let scaled = RUN
            .replace(r#""queries":4,"#, r#""queries":24,"#)
            .replace(r#""passed":true"#, r#""passed":false"#);
        let scaled = Run::read(&scaled);
        let audit = build(
            &run,
            Inputs {
                scaled: Some((10_000, &scaled)),
                ..inputs()
            },
        );
        let grown = audit.items.iter().find(|i| i.code == "PERF0011").unwrap();
        assert_eq!(
            grown.message,
            "`orders::list` ran 4 queries with the rows of the tests, 24 with the tables filled: a query runs per row"
        );
        assert!(grown.scale);
        // Found on both runs, a finding is said once.
        assert_eq!(
            audit.items.iter().filter(|i| i.code == "PERF0001").count(),
            1
        );
        assert_eq!(audit.scale.unwrap().failed, 2);
    }

    #[test]
    fn errors_seen_in_dev_are_grouped_since_the_last_audit() {
        let line = |ms: u64, level: &str, code: &str, location: &str| {
            format!(
                r#"{{"kind":"event","ms":{ms},"text":"…","event":{{"level":"{level}","code":"{code}","message":"m","location":"{location}"}}}}"#
            )
        };
        let records: Vec<crate::journal::Record> = [
            line(5, "error", "RUN0003", "src/a.rs:1"),
            line(20, "error", "RUN0003", "src/a.rs:1"),
            line(21, "error", "RUN0003", "src/a.rs:1"),
            line(22, "warn", "PERF0001", "src/b.rs:2"),
            line(23, "warn", "", "src/c.rs:3"),
            line(24, "info", "PERF0005", "src/d.rs:4"),
        ]
        .iter()
        .map(|text| crate::journal::Record {
            value: balise_core::json::parse(text.as_bytes()).unwrap(),
        })
        .collect();
        let seen: Vec<(String, usize)> = seen(&records, 10)
            .into_iter()
            .map(|s| (s.code, s.count))
            .collect();
        assert_eq!(
            seen,
            [("RUN0003".to_string(), 2), ("PERF0001".to_string(), 1)]
        );
    }

    #[test]
    fn a_page_asked_before_the_front_end_listens_is_not_seen() {
        let line = |ms: u64, level: &str, code: &str, message: &str| {
            let code = match code.is_empty() {
                true => String::new(),
                false => format!(r#","code":"{code}""#),
            };
            format!(
                r#"{{"kind":"event","ms":{ms},"text":"…","event":{{"level":"{level}","message":"{message}"{code}}}}}"#
            )
        };
        let read = |lines: Vec<String>| -> Vec<(String, usize)> {
            let records: Vec<crate::journal::Record> = lines
                .iter()
                .map(|text| crate::journal::Record {
                    value: balise_core::json::parse(text.as_bytes()).unwrap(),
                })
                .collect();
            seen(&records, 0)
                .into_iter()
                .map(|s| (s.code, s.count))
                .collect()
        };
        // Before it listens, and after it failed: said once by its own code.
        assert_eq!(
            read(vec![
                line(1, "info", "", "Front end: installing its packages"),
                line(2, "warn", "HTTP0016", "does not answer"),
                line(3, "info", "", "Front end: ready on port 5173"),
                line(4, "warn", "HTTP0016", "does not answer"),
                line(5, "error", "DEV0018", "stopped"),
                line(6, "warn", "HTTP0016", "does not answer"),
            ]),
            [("DEV0018".to_string(), 1), ("HTTP0016".to_string(), 1)]
        );
    }

    #[test]
    fn without_a_front_end_line_a_failed_page_is_seen() {
        let text = r#"{"kind":"event","ms":5,"text":"…","event":{"level":"warn","code":"HTTP0016","message":"m"}}"#;
        let records = vec![crate::journal::Record {
            value: balise_core::json::parse(text.as_bytes()).unwrap(),
        }];
        assert_eq!(seen(&records, 0).len(), 1);
    }

    #[test]
    fn a_task_started_by_two_routes_is_one_finding() {
        let event = |request: &str, route: &str| {
            format!(
                r#"{{"kind":"event","ms":1,"text":"…","event":{{"level":"warn","code":"PERF0003","message":"Duplicate query","handler":"a task","location":"src/sources/pipeline.rs:88","fix":"Keep the value.","total_ms":2,"request_id":"{request}","started_by":"{route}"}},"test":"t"}}"#
            )
        };
        let run = format!(
            "{}\n{}\n",
            event("r1", "POST /api/sources/retry"),
            event("r2", "POST /api/properties")
        );
        let items = items_of(&Run::read(&run), false);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].handler, "a task");
        assert_eq!(items[0].requests, 2);
        assert_eq!(items[0].key(), "PERF0003 a task src/sources/pipeline.rs:88");
    }
}
