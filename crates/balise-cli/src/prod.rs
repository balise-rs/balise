//! Production brought back to the dev loop. `balise audit --from-prod report.json` imports
//! what `./app report` wrote: the findings of every instance, the tables' real sizes, the
//! indexes and the expensive queries. What the agent handled is recorded in
//! `.balise/prod-findings.toml`, versioned with the code, so that the next import shows only
//! the findings nobody handled, and those back once their fix is deployed.
//!
//! A finding is known by its code, its handler and its file, never its line: code that moves
//! stays known. The report itself stays on this machine, in `.balise/dev/prod/`: its settings
//! and examples are production's, never versioned.
//!
//! Reminders, one line each with the command to give the user, are said once until the next
//! import, and only for a project that reached production: built by `balise build`, or with
//! a report imported.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use balise_core::config::BuildOutput;
use balise_core::error_codes::{self, CLI0012, CLI0025, CLI0026, CLI0027};
use balise_core::json::{self, Number, Value};
use balise_core::text::format_size;
use balise_core::time::{Date, DateTime};

use crate::style::Painter;
use crate::value::{array, get, text};
use crate::{Context, Failure, Report, project};

/// The findings handled, versioned with the code.
pub const FILE: &str = ".balise/prod-findings.toml";
/// The last report imported.
const REPORT: &str = ".balise/dev/prod/report.json";
/// When a report was imported, when the project was built, and the reminders said since.
const STATE: &str = ".balise/dev/prod/state";
/// Past this age, a report is old: its findings are said, with a note, and reminders ask for
/// a new one.
const STALE_DAYS: u64 = 30;
/// Index statistics younger than this say too little of which indexes are unused.
const STATISTICS_DAYS: i32 = 7;
/// A table of this many rows without a declared size gets one proposed.
const SIZED_FROM: u64 = 10_000;
const DAY_MS: u64 = 24 * 3600 * 1000;

/// A finding of the report, the occurrences of every line of its function and file together.
#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    /// `RUN0006.orders::get@src/orders/mod.rs`, `PERF0010.orders::list`.
    pub id: String,
    pub code: String,
    /// `error`, `warn`.
    pub level: String,
    /// Where it was last seen: `src/orders/mod.rs:66`, or the handler.
    pub place: String,
    pub handler: String,
    pub message: String,
    pub fix: String,
    pub count: u64,
    pub first_ms: u64,
    pub last_ms: u64,
}

/// What was decided of a finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Fixed in the code at `commit`, or in the commit after it when the fix was not
    /// committed yet.
    Fixed { commit: String, committed: bool },
    /// Right as it is: a decision, approved as the policy says.
    Accepted { reason: String },
}

/// A finding handled, as `.balise/prod-findings.toml` records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handled {
    pub id: String,
    pub state: State,
    /// The last occurrence the report had when it was handled: one after it is new.
    pub seen_until_ms: u64,
    /// `2026-11-25`.
    pub date: String,
    /// Its line in the file, where its decision is written.
    pub line: usize,
}

/// The id of a finding: its code, then its handler, then its file, never its line.
pub fn id(code: &str, handler: &str, place: &str) -> String {
    let mut id = code.to_string();
    if !handler.is_empty() {
        id.push('.');
        id.push_str(handler);
    }
    if place.contains('/') || place.ends_with(".rs") || place.contains(".rs:") {
        id.push('@');
        id.push_str(place.split(':').next().unwrap_or(place));
    }
    id
}

/// The findings of a report, merged by id, the most frequent first.
pub fn findings(report: &Value) -> Vec<Finding> {
    let mut found: Vec<Finding> = Vec::new();
    for value in array(report, "findings") {
        let code = text(value, "code").unwrap_or_default().to_string();
        let place = text(value, "place").unwrap_or_default().to_string();
        let example = get(value, "example").cloned().unwrap_or(Value::Null);
        let handler = text(&example, "handler")
            .map(str::to_string)
            // A finding of a request is at its handler.
            .or_else(|| (!place.contains('/')).then(|| place.clone()))
            .unwrap_or_default();
        let finding = Finding {
            id: id(&code, &handler, &place),
            level: text(&example, "level").unwrap_or("warn").to_string(),
            message: message(&code, &handler, &example),
            fix: fix(&code, &example),
            count: unsigned(value, "count"),
            first_ms: time_ms(value, "first_seen"),
            last_ms: time_ms(value, "last_seen"),
            code,
            place,
            handler,
        };
        match found.iter_mut().find(|known| known.id == finding.id) {
            Some(known) => {
                known.count += finding.count;
                known.first_ms = known.first_ms.min(finding.first_ms);
                if finding.last_ms > known.last_ms {
                    let count = known.count;
                    let first_ms = known.first_ms;
                    *known = Finding {
                        count,
                        first_ms,
                        ..finding
                    };
                }
            }
            None => found.push(finding),
        }
    }
    found.sort_by(|a, b| {
        let error = |f: &Finding| f.level != "error";
        (error(a), std::cmp::Reverse(a.count), &a.id).cmp(&(
            error(b),
            std::cmp::Reverse(b.count),
            &b.id,
        ))
    });
    found
}

/// What the example says, or for a request over its budget, how far over.
fn message(code: &str, handler: &str, example: &Value) -> String {
    if let Some(message) = text(example, "message")
        && code != "PERF0010"
    {
        return message.to_string();
    }
    let mut over = Vec::new();
    if get(example, "query_budget").is_some() {
        over.push(format!(
            "made {} queries, its budget is {}",
            unsigned(example, "queries"),
            unsigned(example, "query_budget")
        ));
    }
    if get(example, "response_budget").is_some() {
        over.push(format!(
            "answered {}, its budget is {}",
            format_size(unsigned(example, "response_size") as usize),
            format_size(unsigned(example, "response_budget") as usize)
        ));
    }
    match over.is_empty() {
        true => format!("`{handler}` went over its budget"),
        false => format!("`{handler}` {}", over.join(" and ")),
    }
}

/// The example's fix, or its code's when it has none of its own.
fn fix(code: &str, example: &Value) -> String {
    if let Some(fix) = text(example, "fix") {
        return fix.to_string();
    }
    match error_codes::find(code) {
        Some(found) if !found.fix().contains('{') => found.fix().to_string(),
        _ => format!(
            "Reproduce it in a test of its route, with the data production has, then fix it: `balise explain {code}`."
        ),
    }
}

/// The findings handled, in the order of the file; none without it.
pub fn handled(root: &Path) -> Vec<Handled> {
    let text = std::fs::read_to_string(root.join(FILE)).unwrap_or_default();
    let mut found = Vec::new();
    let mut current: Option<(Handled, String, String, bool)> = None;
    let finish = |entry: Option<(Handled, String, String, bool)>| {
        entry.map(|(mut handled, state, extra, committed)| {
            handled.state = match state.as_str() {
                "accepted" => State::Accepted { reason: extra },
                _ => State::Fixed {
                    commit: extra,
                    committed,
                },
            };
            handled
        })
    };
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line == "[[finding]]" {
            found.extend(finish(current.take()));
            let handled = Handled {
                id: String::new(),
                state: State::Accepted {
                    reason: String::new(),
                },
                seen_until_ms: 0,
                date: String::new(),
                line: i + 1,
            };
            current = Some((handled, String::new(), String::new(), true));
            continue;
        }
        let (Some((handled, state, extra, committed)), Some((key, value))) =
            (current.as_mut(), line.split_once('='))
        else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "id" => handled.id = crate::decisions::unquote(value),
            "state" => *state = crate::decisions::unquote(value),
            "commit" | "reason" => *extra = crate::decisions::unquote(value),
            "committed" => *committed = value == "true",
            "seen_until" => handled.seen_until_ms = parse_ms(&crate::decisions::unquote(value)),
            "date" => handled.date = crate::decisions::unquote(value),
            _ => {}
        }
    }
    found.extend(finish(current));
    found
}

/// Records `entry`, in place of what was recorded of its finding before.
fn record(root: &Path, entry: &Handled) -> Result<(), Failure> {
    let mut all: Vec<Handled> = handled(root)
        .into_iter()
        .filter(|known| known.id != entry.id)
        .collect();
    all.push(entry.clone());
    let quote = crate::decisions::quote;
    let mut text = String::from(
        "# The production findings handled: written by `balise audit --fixed` and `--accept`,\n\
         # never by hand. `balise audit --from-prod` shows the others, and these again when they\n\
         # come back once their fix is deployed.\n",
    );
    for handled in &all {
        text.push_str(&format!("\n[[finding]]\nid = {}\n", quote(&handled.id)));
        match &handled.state {
            State::Fixed { commit, committed } => text.push_str(&format!(
                "state = \"fixed\"\ncommit = {}\ncommitted = {committed}\n",
                quote(commit)
            )),
            State::Accepted { reason } => text.push_str(&format!(
                "state = \"accepted\"\nreason = {}\n",
                quote(reason)
            )),
        }
        text.push_str(&format!(
            "seen_until = {}\ndate = {}\n",
            quote(&balise_core::event::rfc3339(handled.seen_until_ms)),
            quote(&handled.date)
        ));
    }
    write(root, FILE, &text)
}

/// The findings accepted, as decisions: their id for `balise approve`, `prod.<id>`, what is
/// decided, and where it is written.
pub fn accepted(root: &Path) -> Vec<(String, String, String)> {
    handled(root)
        .into_iter()
        .filter_map(|handled| match handled.state {
            State::Accepted { reason } => Some((
                format!("prod.{}", handled.id),
                format!(
                    "the production finding `{}` accepted: \"{reason}\"",
                    handled.id
                ),
                format!("{FILE}:{}", handled.line),
            )),
            State::Fixed { .. } => None,
        })
        .collect()
}

/// What an import found of each finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Nobody handled it.
    New,
    /// Fixed, and seen again once the fix is deployed, or after it when the report cannot
    /// say which commit it runs.
    Returning,
    /// Fixed, and seen since by a version without the fix.
    NotDeployed,
    /// Fixed, and not seen since.
    Fixed,
    Accepted,
}

/// The status of each finding of a report from `commit`, against what was handled.
pub fn statuses(
    findings: &[Finding],
    handled: &[Handled],
    commit: Option<&str>,
    context: &Context,
    root: &Path,
) -> Vec<Status> {
    findings
        .iter()
        .map(|finding| {
            let Some(known) = handled.iter().find(|h| h.id == finding.id) else {
                return Status::New;
            };
            match &known.state {
                State::Accepted { .. } => Status::Accepted,
                State::Fixed { .. } if finding.last_ms <= known.seen_until_ms => Status::Fixed,
                State::Fixed {
                    commit: fixed,
                    committed,
                } => match deployed(fixed, *committed, commit, context, root) {
                    Some(false) => Status::NotDeployed,
                    _ => Status::Returning,
                },
            }
        })
        .collect()
}

/// Whether the version at `running` holds a fix made at `fixed`; `None` when git or the
/// report cannot say.
fn deployed(
    fixed: &str,
    committed: bool,
    running: Option<&str>,
    context: &Context,
    root: &Path,
) -> Option<bool> {
    let running = running?;
    let same = fixed.starts_with(running) || running.starts_with(fixed);
    if same {
        return Some(committed);
    }
    let git = |args: &[&str]| context.machine.output("git", args, root, &[]);
    // Both commits must be known here to compare them.
    git(&["cat-file", "-e", &format!("{running}^{{commit}}")]).ok()?;
    git(&["cat-file", "-e", &format!("{fixed}^{{commit}}")]).ok()?;
    Some(git(&["merge-base", "--is-ancestor", fixed, running]).is_ok())
}

/// `balise audit --from-prod <path>`: reads the report, keeps it, and says what it holds.
pub fn import(root: &Path, path: &str, context: &mut Context) -> Result<Report, Failure> {
    let file = context.cwd.join(path);
    let bytes = std::fs::read(&file).map_err(|error| refused(path, &error.to_string()))?;
    // The locations of a report built in this workspace, relative to the project.
    let bytes = project::local(root, String::from_utf8_lossy(&bytes).into_owned()).into_bytes();
    let report = json::parse(&bytes).map_err(|error| refused(path, &error.to_string()))?;
    if get(&report, "app").is_none() || get(&report, "generated_at").is_none() {
        return Err(refused(
            path,
            "it has no `app` nor `generated_at`, which every report starts with",
        ));
    }
    let app = get(&report, "app").cloned().unwrap_or(Value::Null);
    let name = text(&app, "name").unwrap_or_default();
    let ours = project::package_name(root).unwrap_or_default();
    if name.replace('-', "_") != ours.replace('-', "_") {
        return Err(Failure::problem(
            CLI0026,
            &[("path", path), ("other", name), ("name", &ours)],
            &[("name", &ours)],
        ));
    }
    write(root, REPORT, String::from_utf8_lossy(&bytes).trim_end())?;
    let now = now_ms();
    let mut state = read_state(root);
    state.imported = Some(now);
    state.said.clear();
    write_state(root, &state);

    let findings = findings(&report);
    let handled = handled(root);
    let commit = text(&app, "commit");
    let statuses = statuses(&findings, &handled, commit, context, root);
    let approved: Vec<String> = crate::decisions::approvals(root)
        .into_iter()
        .map(|approval| approval.id)
        .collect();
    let imported = Imported {
        report: &report,
        findings: &findings,
        statuses: &statuses,
        handled: &handled,
        approved: &approved,
        now_ms: now,
        locations: model_locations(root, context),
    };
    Ok(Report::new(
        imported.render(Painter(context.color)),
        imported.to_value(),
    ))
}

/// What could not be read as a report.
fn refused(path: &str, cause: &str) -> Failure {
    Failure::problem(CLI0025, &[("path", path), ("cause", cause)], &[])
}

/// Each model's table with its name and where it is declared, from the app; none when it
/// does not build.
fn model_locations(root: &Path, context: &mut Context) -> Vec<(String, String, String)> {
    if !project::has_orm(root) {
        return Vec::new();
    }
    let Ok(schema) =
        crate::app::ask(context, root, "audit", &["schema"]).and_then(|a| a.json("audit"))
    else {
        return Vec::new();
    };
    crate::check::queries::Schema::read(&schema)
        .tables
        .into_iter()
        .map(|table| (table.name, table.model, table.location))
        .collect()
}

struct Imported<'a> {
    report: &'a Value,
    findings: &'a [Finding],
    statuses: &'a [Status],
    handled: &'a [Handled],
    approved: &'a [String],
    now_ms: u64,
    locations: Vec<(String, String, String)>,
}

impl Imported<'_> {
    fn render(&self, p: Painter) -> String {
        let mut parts = vec![self.heading(p)];
        let shown = |wanted: Status| {
            self.findings
                .iter()
                .zip(self.statuses)
                .filter(move |(_, status)| **status == wanted)
                .map(|(finding, _)| finding)
        };
        match get(self.report, "findings") {
            Some(Value::Array(_)) => {
                let new: Vec<&Finding> = shown(Status::New).collect();
                if !new.is_empty() {
                    let mut lines = vec![
                        p.bold("Findings in production, errors first, then the most frequent:"),
                    ];
                    lines.extend(new.iter().map(|finding| item(finding, p)));
                    parts.push(lines.join("\n"));
                }
                let back: Vec<&Finding> = shown(Status::Returning).collect();
                if !back.is_empty() {
                    let mut lines = vec![
                        p.bold("Back since they were fixed, in the version that has the fix:"),
                    ];
                    for finding in back {
                        let mut said = item(finding, p);
                        if let Some(known) = self.handled.iter().find(|h| h.id == finding.id) {
                            said.push_str(&p.dim(&format!("\n  marked fixed on {}", known.date)));
                        }
                        lines.push(said);
                    }
                    parts.push(lines.join("\n"));
                }
                if new.is_empty() && shown(Status::Returning).next().is_none() {
                    parts.push(p.success("No finding in production that nobody handled."));
                }
            }
            Some(other) => parts.push(format!(
                "Findings: {}",
                text(other, "error")
                    .or_else(|| text(other, "note"))
                    .unwrap_or("none in this report")
            )),
            None => parts.push("Findings: none in this report.".into()),
        }
        if let Some(database) = get(self.report, "database") {
            parts.extend(self.database(database, p));
        }
        let mut counts = Vec::new();
        for (status, what) in [
            (Status::Fixed, "fixed"),
            (Status::NotDeployed, "fixed, not deployed yet"),
            (Status::Accepted, "accepted"),
        ] {
            let n = self.statuses.iter().filter(|s| **s == status).count();
            if n > 0 {
                counts.push(format!("{n} {what}"));
            }
        }
        let waiting = self
            .findings
            .iter()
            .zip(self.statuses)
            .filter(|(f, s)| {
                **s == Status::Accepted && !self.approved.contains(&format!("prod.{}", f.id))
            })
            .count();
        if waiting > 0 {
            counts.push(format!(
                "{waiting} accepted waiting for approval: `balise approve` lists them"
            ));
        }
        if !counts.is_empty() {
            parts.push(format!("Handled, in `{FILE}`: {}.", counts.join(", ")));
        }
        if self
            .statuses
            .iter()
            .any(|s| matches!(s, Status::New | Status::Returning))
        {
            parts.push(format!(
                "Once a fix is in the code, mark its finding fixed: `{}`. One right as it is: `{}`.",
                p.command("balise audit --fixed <id>"),
                p.command("balise audit --accept <id> --reason \"…\"")
            ));
        }
        parts.join("\n\n")
    }

    fn heading(&self, p: Painter) -> String {
        let app = get(self.report, "app").cloned().unwrap_or(Value::Null);
        let commit = text(&app, "commit")
            .map(|commit| format!(" at {commit}"))
            .unwrap_or_default();
        let generated = text(self.report, "generated_at").unwrap_or_default();
        let mut heading = p.bold(&format!(
            "Production report of {} {}{commit}, {}, generated {}",
            text(&app, "name").unwrap_or_default(),
            text(&app, "version").unwrap_or_default(),
            text(self.report, "environment").unwrap_or_default(),
            minute(generated)
        ));
        let age = self.now_ms.saturating_sub(parse_ms(generated)) / DAY_MS;
        if age >= STALE_DAYS {
            heading.push_str(&format!(
                "\n{}",
                p.warn(&format!(
                    "It is {age} days old: ask the user for a new one, `{}`.",
                    report_command(&project_name(self.report), BuildOutput::Image)
                ))
            ));
        }
        heading
    }

    fn database(&self, database: &Value, p: Painter) -> Vec<String> {
        let mut parts = Vec::new();
        let mut sizes = Vec::new();
        for table in array(database, "tables") {
            let Some(name) = text(table, "name") else {
                continue;
            };
            let rows = unsigned(table, "rows");
            let declared = match get(table, "expected_rows") {
                Some(Value::Number(_)) => Some(unsigned(table, "expected_rows")),
                _ => None,
            };
            let outgrown = match declared {
                Some(declared) => rows >= declared.saturating_mul(10),
                None => rows >= SIZED_FROM,
            };
            if !outgrown {
                continue;
            }
            let (model, at) = self
                .locations
                .iter()
                .find(|(table, ..)| table == name)
                .map(|(_, model, location)| (format!("`{model}`"), format!(" ({location})")))
                .unwrap_or_else(|| (format!("the model of `{name}`"), String::new()));
            let said = match declared {
                Some(declared) => format!("declares {}", rows_text(declared)),
                None => "declares no size".to_string(),
            };
            sizes.push(format!(
                "  `{name}` holds {} rows and {said}: give {model} `expected_rows = \"{}\"`{at}, so that `balise check` and `balise audit --scale` see its size",
                rows_text(rows),
                rows_text(rounded_up(rows))
            ));
        }
        if !sizes.is_empty() {
            let mut lines = vec![p.bold("Tables larger than their models say:")];
            lines.extend(sizes);
            parts.push(lines.join("\n"));
        }
        if let Some(indexes) = get(database, "indexes") {
            let mut lines = Vec::new();
            for missing in array(indexes, "likely_missing") {
                lines.push(format!(
                    "  `{}`, {} rows, read {} times by scanning it whole and {} by an index: an index on what its queries filter on is likely missing; `balise check` names the queries once its model declares its size",
                    text(missing, "table").unwrap_or_default(),
                    rows_text(unsigned(missing, "rows")),
                    unsigned(missing, "full_scans"),
                    unsigned(missing, "index_scans")
                ));
            }
            let since = text(indexes, "statistics_since").unwrap_or_default();
            let unused = array(indexes, "unused");
            if !unused.is_empty() {
                let days = since
                    .get(..10)
                    .and_then(|date| date.parse::<Date>().ok())
                    .map(|date| Date::today().days_since_epoch() - date.days_since_epoch());
                match days {
                    Some(days) if days >= STATISTICS_DAYS => {
                        for index in unused {
                            lines.push(format!(
                                "  `{}` on `{}` ({}) was never used since {}: drop it in a migration if no rare task needs it",
                                text(index, "index").unwrap_or_default(),
                                text(index, "table").unwrap_or_default(),
                                format_size(unsigned(index, "size_bytes") as usize),
                                &since[..10]
                            ));
                        }
                    }
                    _ => lines.push(format!(
                        "  {} unused since {}: too recent to tell, ask for a report in a week",
                        plural(unused.len(), "index", "indexes"),
                        minute(since)
                    )),
                }
            }
            if !lines.is_empty() {
                lines.insert(0, p.bold("Indexes:"));
                parts.push(lines.join("\n"));
            }
        }
        if let Some(queries) = get(database, "queries") {
            let expensive = array(queries, "most_expensive");
            if !expensive.is_empty() {
                let mut lines =
                    vec![p.bold("The most expensive queries, all their calls together:")];
                for query in expensive {
                    let sql = text(query, "query").unwrap_or_default();
                    let tables: Vec<String> = self
                        .locations
                        .iter()
                        .filter(|(table, ..)| mentions(sql, table))
                        .map(|(_, model, location)| format!("{model} ({location})"))
                        .collect();
                    let models = match tables.is_empty() {
                        true => String::new(),
                        false => format!("\n    {}", p.dim(&format!("on {}", tables.join(", ")))),
                    };
                    lines.push(format!(
                        "  {} in {} calls, {} each: {}{models}",
                        seconds(float(query, "total_ms")),
                        unsigned(query, "calls"),
                        seconds(float(query, "mean_ms")),
                        sql.split_whitespace().collect::<Vec<_>>().join(" ")
                    ));
                }
                parts.push(lines.join("\n"));
            }
        }
        parts
    }

    fn to_value(&self) -> Value {
        let status = |status: &Status| match status {
            Status::New => "new",
            Status::Returning => "returning",
            Status::NotDeployed => "fixed_not_deployed",
            Status::Fixed => "fixed",
            Status::Accepted => "accepted",
        };
        let findings = self
            .findings
            .iter()
            .zip(self.statuses)
            .map(|(finding, s)| {
                let text = |text: &str| Value::Text(text.to_string());
                let number = |n: u64| Value::Number(Number::Unsigned(n));
                Value::Object(vec![
                    ("id".into(), text(&finding.id)),
                    ("status".into(), text(status(s))),
                    ("code".into(), text(&finding.code)),
                    ("level".into(), text(&finding.level)),
                    ("place".into(), text(&finding.place)),
                    ("message".into(), text(&finding.message)),
                    ("fix".into(), text(&finding.fix)),
                    ("count".into(), number(finding.count)),
                    (
                        "first_seen".into(),
                        text(&balise_core::event::rfc3339(finding.first_ms)),
                    ),
                    (
                        "last_seen".into(),
                        text(&balise_core::event::rfc3339(finding.last_ms)),
                    ),
                ])
            })
            .collect();
        Value::Object(vec![
            (
                "app".into(),
                get(self.report, "app").cloned().unwrap_or(Value::Null),
            ),
            (
                "generated_at".into(),
                get(self.report, "generated_at")
                    .cloned()
                    .unwrap_or(Value::Null),
            ),
            ("findings".into(), Value::Array(findings)),
            (
                "database".into(),
                get(self.report, "database").cloned().unwrap_or(Value::Null),
            ),
        ])
    }
}

/// A finding as the import shows it.
fn item(finding: &Finding, p: Painter) -> String {
    let label = match finding.level.as_str() {
        "error" => p.error("error"),
        _ => p.warning("warning"),
    };
    let at = match finding.place == finding.handler || finding.handler.is_empty() {
        true => format!(" at {}", finding.place),
        false => format!(" at {} in {}", finding.place, finding.handler),
    };
    let seen = format!(
        "{} · first {} · last {} · id {}",
        plural(finding.count as usize, "time", "times"),
        minute(&balise_core::event::rfc3339(finding.first_ms)),
        minute(&balise_core::event::rfc3339(finding.last_ms)),
        finding.id
    );
    format!(
        "{label} {}{at}: {}\n  {}\n  {} {}",
        finding.code,
        finding.message,
        p.dim(&seen),
        p.fix("fix:"),
        finding.fix
    )
}

/// `balise audit --fixed <id>`: the finding is fixed in the code as it is now.
pub fn mark_fixed(root: &Path, id: &str, context: &mut Context) -> Result<Report, Failure> {
    let finding = last_finding(root, id)?;
    let git = |args: &[&str]| context.machine.output("git", args, root, &[]);
    let commit = git(&["rev-parse", "--short", "HEAD"])
        .map(|commit| commit.trim().to_string())
        .unwrap_or_default();
    let committed = git(&["status", "--porcelain"]).is_ok_and(|status| !uncommitted_code(&status));
    record(
        root,
        &Handled {
            id: id.to_string(),
            state: State::Fixed {
                commit: commit.clone(),
                committed,
            },
            seen_until_ms: finding.last_ms,
            date: crate::decisions::today(),
            line: 0,
        },
    )?;
    let when = match (commit.is_empty(), committed) {
        (true, _) => String::new(),
        (false, true) => format!(" in {commit}"),
        (false, false) => format!(" in the commit after {commit}"),
    };
    let text = format!(
        "{} marked fixed{when}, recorded in {FILE}. A report shows it again only if it comes back once the fix is deployed.",
        Painter(context.color).bold(id)
    );
    Ok(Report::new(text, handled_value(id, "fixed")))
}

/// Whether `git status --porcelain` says of a change to the code: not of the files Balise
/// writes, nor of a file left there that is not code, such as the report.
fn uncommitted_code(status: &str) -> bool {
    status.lines().any(|line| {
        let path = line.get(3..).unwrap_or_default().trim_matches('"');
        let new = line.starts_with("??");
        !path.starts_with(".balise/")
            && (!new || path.starts_with("src/") || path.starts_with("migrations/"))
    })
}

/// `balise audit --accept <id> --reason "…"`: the finding is right as it is, a decision
/// approved as the policy says.
pub fn accept(root: &Path, id: &str, reason: &str, context: &Context) -> Result<Report, Failure> {
    let finding = last_finding(root, id)?;
    record(
        root,
        &Handled {
            id: id.to_string(),
            state: State::Accepted {
                reason: reason.trim().to_string(),
            },
            seen_until_ms: finding.last_ms,
            date: crate::decisions::today(),
            line: 0,
        },
    )?;
    let decision = format!("prod.{id}");
    let next = match crate::decisions::who(root, "accept") {
        "agent" => format!(
            "decide it: `balise approve {decision} --reason \"…\"`, with why it is right"
        ),
        _ => "the user decides: tell them why, and ask them to run `balise approve` in their terminal".to_string(),
    };
    let p = Painter(context.color);
    let text = format!(
        "{} recorded as accepted in {FILE}. Accepting is a decision, `{decision}`: {next}.",
        p.bold(id)
    );
    Ok(Report::new(text, handled_value(id, "accepted")))
}

fn handled_value(id: &str, state: &str) -> Value {
    Value::Object(vec![
        ("id".into(), Value::Text(id.into())),
        ("state".into(), Value::Text(state.into())),
    ])
}

/// The finding `id` of the last report imported.
fn last_finding(root: &Path, id: &str) -> Result<Finding, Failure> {
    let report = std::fs::read(root.join(REPORT))
        .ok()
        .and_then(|bytes| json::parse(&bytes).ok());
    let findings = report.as_ref().map(findings).unwrap_or_default();
    findings
        .into_iter()
        .find(|finding| finding.id == id)
        .ok_or_else(|| {
            let what = match report {
                Some(_) => " in the last report imported",
                None => ": no report was imported",
            };
            Failure::problem(CLI0027, &[("id", id), ("what", what)], &[])
        })
}

/// When a reminder is said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    /// `balise audit`, without a recent report.
    Audit,
    /// Work on performance: a `PERF` finding, a request over its budget, `explain PERF…`.
    Performance,
    /// `balise check`, with models that declare no size.
    Sizes,
    /// A `balise build` that worked: a version about to reach production.
    Build,
}

impl Moment {
    fn name(self) -> &'static str {
        match self {
            Moment::Audit => "audit",
            Moment::Performance => "performance",
            Moment::Sizes => "sizes",
            Moment::Build => "build",
        }
    }
}

/// The reminder of `moment`, once until the next import, for a project that reached
/// production and has no recent report; after a build, whatever the last report.
/// `models` names those without a size, for `Moment::Sizes`.
pub fn remind(root: &Path, moment: Moment, models: &[String]) -> Option<String> {
    let mut state = read_state(root);
    let deployed = state.imported.is_some() || state.built.is_some() || root.join(FILE).exists();
    let recent = state
        .imported
        .is_some_and(|ms| now_ms().saturating_sub(ms) < STALE_DAYS * DAY_MS);
    if !deployed
        || (recent && moment != Moment::Build)
        || state.said.iter().any(|said| said == moment.name())
        || (moment == Moment::Sizes && models.is_empty())
    {
        return None;
    }
    let name = project::package_name(root).unwrap_or_else(|| "app".into());
    let output = project::config(root, &[]).build_output;
    let ask = format!(
        "ask the user to run `{}` where it runs, then `balise audit --from-prod report.json`",
        report_command(&name, output)
    );
    let line = match moment {
        Moment::Audit => {
            format!("No production report imported in {STALE_DAYS} days: {ask}.")
        }
        Moment::Performance => {
            format!("Production knows the real table sizes and the slow queries: {ask}.")
        }
        Moment::Sizes => format!(
            "{} {} no `expected_rows`, and production knows {}: {ask}.",
            listed(models),
            match models.len() {
                1 => "declares",
                _ => "declare",
            },
            match models.len() {
                1 => "its size",
                _ => "their sizes",
            }
        ),
        Moment::Build => format!("Once this version runs in production with real traffic, {ask}."),
    };
    state.said.push(moment.name().to_string());
    write_state(root, &state);
    Some(line)
}

/// A `balise build` that worked: the project reaches production.
pub fn built(root: &Path) {
    let mut state = read_state(root);
    state.built = Some(now_ms());
    write_state(root, &state);
}

/// The command that writes the report, for the build of the project.
fn report_command(name: &str, output: BuildOutput) -> String {
    match output {
        BuildOutput::Image => format!("docker exec <container> /app/{name} report > report.json"),
        BuildOutput::Binary => format!("./{name} report > report.json"),
    }
}

fn project_name(report: &Value) -> String {
    get(report, "app")
        .and_then(|app| text(app, "name"))
        .unwrap_or("app")
        .to_string()
}

#[derive(Default)]
struct Kept {
    imported: Option<u64>,
    built: Option<u64>,
    said: Vec<String>,
}

fn read_state(root: &Path) -> Kept {
    let text = std::fs::read_to_string(root.join(STATE)).unwrap_or_default();
    let mut state = Kept::default();
    for line in text.lines() {
        match line.split_once(' ') {
            Some(("imported", ms)) => state.imported = ms.parse().ok(),
            Some(("built", ms)) => state.built = ms.parse().ok(),
            Some(("said", name)) => state.said.push(name.to_string()),
            _ => {}
        }
    }
    state
}

fn write_state(root: &Path, state: &Kept) {
    let mut text = String::new();
    if let Some(ms) = state.imported {
        text.push_str(&format!("imported {ms}\n"));
    }
    if let Some(ms) = state.built {
        text.push_str(&format!("built {ms}\n"));
    }
    for said in &state.said {
        text.push_str(&format!("said {said}\n"));
    }
    let _ = write(root, STATE, &text);
}

fn write(root: &Path, file: &str, text: &str) -> Result<(), Failure> {
    let path: PathBuf = root.join(file);
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, format!("{text}\n")));
    written.map_err(|error| {
        Failure::problem(
            CLI0012,
            &[
                ("path", &path.display().to_string()),
                ("cause", &error.to_string()),
            ],
            &[],
        )
    })
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn parse_ms(text: &str) -> u64 {
    text.parse::<DateTime>()
        .map_or(0, |time| (time.as_micros() / 1000).max(0) as u64)
}

fn time_ms(value: &Value, key: &str) -> u64 {
    text(value, key).map_or(0, parse_ms)
}

fn unsigned(value: &Value, key: &str) -> u64 {
    crate::value::number(value, key) as u64
}

fn float(value: &Value, key: &str) -> f64 {
    match get(value, key) {
        Some(Value::Number(Number::Float(n))) => *n,
        Some(Value::Number(Number::Integer(n))) => *n as f64,
        Some(Value::Number(Number::Unsigned(n))) => *n as f64,
        _ => 0.0,
    }
}

/// `2026-11-25 09:58`.
fn minute(time: &str) -> String {
    time.get(..16).unwrap_or(time).replace('T', " ")
}

/// `4.1 s`, `3.4 ms`.
fn seconds(ms: f64) -> String {
    match ms {
        ms if ms >= 1000.0 => format!("{:.1} s", ms / 1000.0),
        ms if ms >= 10.0 => format!("{ms:.0} ms"),
        ms => format!("{ms:.1} ms"),
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    }
}

fn rows_text(rows: u64) -> String {
    crate::check::queries::rows_text(rows)
}

/// A size to declare for `rows`: rounded up to its first digit, `2.3M` to `3M`.
fn rounded_up(rows: u64) -> u64 {
    let mut scale = 1;
    while rows / scale >= 10 {
        scale *= 10;
    }
    rows.div_ceil(scale) * scale
}

/// Whether `sql` names `table`, quoted or not.
fn mentions(sql: &str, table: &str) -> bool {
    sql.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|word| word == table)
}

/// `` `Order`, `Invoice` and `User` ``.
fn listed(names: &[String]) -> String {
    let quoted: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
    match quoted.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(findings: &str) -> Value {
        json::parse(
            format!(
                r#"{{"generated_at":"2026-11-25T10:00:00.000Z","environment":"prod","app":{{"name":"shop","version":"0.1.0","commit":"bbbbbbb"}},"findings":[{findings}]}}"#
            )
            .as_bytes(),
        )
        .unwrap()
    }

    const PANIC: &str = r#"{"code":"RUN0006","place":"src/orders/mod.rs:66","count":3,"first_seen":"2026-11-24T10:00:00.000Z","last_seen":"2026-11-25T09:00:00.000Z","example":{"level":"error","code":"RUN0006","message":"`orders::get` panicked","handler":"orders::get","location":"src/orders/mod.rs:66","fix":"Fix the code."}}"#;
    const MOVED: &str = r#"{"code":"RUN0006","place":"src/orders/mod.rs:70","count":2,"first_seen":"2026-11-23T10:00:00.000Z","last_seen":"2026-11-25T09:30:00.000Z","example":{"level":"error","code":"RUN0006","message":"`orders::get` panicked again","handler":"orders::get","location":"src/orders/mod.rs:70"}}"#;
    const BUDGET: &str = r#"{"code":"PERF0010","place":"orders::list","count":40,"first_seen":"2026-11-24T10:00:00.000Z","last_seen":"2026-11-25T08:00:00.000Z","example":{"level":"warn","handler":"orders::list","queries":31,"query_budget":10}}"#;

    #[test]
    fn a_finding_is_known_without_its_line() {
        let found = findings(&report(&format!("{BUDGET},{PANIC},{MOVED}")));
        let ids: Vec<&str> = found.iter().map(|f| f.id.as_str()).collect();
        // Errors first, then the most frequent.
        assert_eq!(
            ids,
            [
                "RUN0006.orders::get@src/orders/mod.rs",
                "PERF0010.orders::list"
            ]
        );
        let panic = &found[0];
        assert_eq!(panic.count, 5);
        // The last occurrence says where it is now.
        assert_eq!(panic.place, "src/orders/mod.rs:70");
        assert_eq!(panic.message, "`orders::get` panicked again");
        assert_eq!(panic.first_ms, parse_ms("2026-11-23T10:00:00.000Z"));
        assert_eq!(
            found[1].message,
            "`orders::list` made 31 queries, its budget is 10"
        );
        assert_eq!(id("RUN0006", "", "src/jobs.rs:4"), "RUN0006@src/jobs.rs");
    }

    #[test]
    fn handled_findings_are_read_back() {
        let root = std::env::temp_dir().join("balise-prod-handled");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let fixed = Handled {
            id: "RUN0006.orders::get@src/orders/mod.rs".into(),
            state: State::Fixed {
                commit: "aaaaaaa".into(),
                committed: false,
            },
            seen_until_ms: parse_ms("2026-11-25T09:00:00.000Z"),
            date: "2026-11-25".into(),
            line: 0,
        };
        let accepted = Handled {
            id: "PERF0010.orders::list".into(),
            state: State::Accepted {
                reason: "the \"export\" reads every order".into(),
            },
            ..fixed.clone()
        };
        record(&root, &fixed).unwrap();
        record(&root, &accepted).unwrap();
        // Marked again, it is recorded once.
        record(&root, &accepted).unwrap();
        let read = handled(&root);
        assert_eq!(read.len(), 2);
        assert_eq!(read[0], Handled { line: 5, ..fixed });
        assert_eq!(read[1].state, accepted.state);
        assert_eq!(
            accepted_ids(&root),
            ["prod.PERF0010.orders::list".to_string()]
        );
    }

    fn accepted_ids(root: &Path) -> Vec<String> {
        accepted(root).into_iter().map(|(id, ..)| id).collect()
    }

    #[test]
    fn a_reminder_is_said_once_until_the_next_import() {
        let root = std::env::temp_dir().join("balise-prod-reminders");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        // Never in production: nothing to ask for.
        assert_eq!(remind(&root, Moment::Audit, &[]), None);

        built(&root);
        let said = remind(&root, Moment::Audit, &[]).unwrap();
        assert!(
            said.starts_with("No production report imported in 30 days: ask the user to run `docker exec <container> /app/app report > report.json` where it runs, then `balise audit --from-prod report.json`."),
            "{said}"
        );
        assert_eq!(remind(&root, Moment::Audit, &[]), None);
        assert_eq!(remind(&root, Moment::Sizes, &[]), None);
        let models = ["Order".to_string(), "User".to_string()];
        let sizes = remind(&root, Moment::Sizes, &models).unwrap();
        assert!(
            sizes.starts_with("`Order` and `User` declare no `expected_rows`"),
            "{sizes}"
        );

        // A recent report: only a new build asks for the next one.
        let mut state = read_state(&root);
        state.imported = Some(now_ms());
        state.said.clear();
        write_state(&root, &state);
        assert_eq!(remind(&root, Moment::Performance, &[]), None);
        assert!(remind(&root, Moment::Build, &[]).is_some());
        assert_eq!(remind(&root, Moment::Build, &[]), None);
    }

    #[test]
    fn sizes_are_rounded_up_to_their_first_digit() {
        assert_eq!(rows_text(rounded_up(2_300_000)), "3M");
        assert_eq!(rows_text(rounded_up(15_231)), "20k");
        assert_eq!(rows_text(rounded_up(10_000)), "10k");
        assert!(mentions(
            r#"SELECT * FROM "orders" WHERE id = $1"#,
            "orders"
        ));
        assert!(!mentions("SELECT * FROM orders_archive", "orders"));
    }
}
