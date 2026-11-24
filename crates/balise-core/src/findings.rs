//! Production findings: what an agent needs to know of production, the events with a code
//! from warnings up (errors, panics, `PERF` warnings) and the requests over their budget,
//! counted by fingerprint. Counted in memory, in production only, and handed every minute to
//! the store of a module, the ORM's table, where the instances add theirs and
//! `./app report` reads them. Nothing is counted without a store.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::error_codes::PERF0010;
use crate::event::{Event, Level};
use crate::json::{Number, Value};

/// The fingerprints kept, in memory as in the store: past it, the one seen the fewest times,
/// the oldest of them, makes room. A burst of one-off errors replaces itself, never all.
pub const MAX: usize = 300;

/// How often what was counted goes to the store.
pub const EVERY: Duration = Duration::from_secs(60);

/// What happened at one place, as many times as it did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// `DB0019`.
    pub code: String,
    /// Where: in application code, `src/orders/mod.rs:31`, or the handler, `orders::get`;
    /// empty when neither is known.
    pub place: String,
    /// The shape of its query, when the event names one; empty otherwise.
    pub query: String,
    pub count: u64,
    /// Milliseconds since the Unix epoch, UTC.
    pub first_ms: u64,
    pub last_ms: u64,
    /// The last occurrence, as the JSON log wrote it: no more than the logs say.
    pub example: String,
}

impl Finding {
    /// Its fingerprint.
    pub fn key(&self) -> (&str, &str, &str) {
        (&self.code, &self.place, &self.query)
    }

    /// As the report writes it.
    pub fn to_value(&self) -> Value {
        let text = |text: &str| Value::String(text.to_string());
        let number = |n: u64| Value::Number(Number::Unsigned(n));
        let mut fields = vec![
            ("code".to_string(), text(&self.code)),
            ("place".to_string(), text(&self.place)),
        ];
        if !self.query.is_empty() {
            fields.push(("query".to_string(), text(&self.query)));
        }
        fields.extend([
            ("count".to_string(), number(self.count)),
            ("first_seen".to_string(), text(&time(self.first_ms))),
            ("last_seen".to_string(), text(&time(self.last_ms))),
        ]);
        let example =
            crate::json::parse(self.example.as_bytes()).unwrap_or_else(|_| text(&self.example));
        fields.push(("example".to_string(), example));
        Value::Object(fields)
    }
}

fn time(ms: u64) -> String {
    crate::time::DateTime::from_micros(ms as i64 * 1000)
        .map(|time| time.to_string())
        .unwrap_or_default()
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static COUNTED: Mutex<Vec<Finding>> = Mutex::new(Vec::new());

/// Starts counting: a production server with a store.
pub fn enable() {
    ENABLED.store(true, Ordering::Relaxed);
}

/// Counts `event` when it is a finding: called for every event written.
pub fn record(event: &Event) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    if let Some(finding) = of(event) {
        let mut counted = COUNTED.lock().unwrap_or_else(|e| e.into_inner());
        add(&mut counted, finding);
    }
}

/// The finding an event makes, if any: a request over its budget is `PERF0010` at its
/// handler; another event, with a code from warnings up, at its place in the code.
fn of(event: &Event) -> Option<Finding> {
    let (code, place) = match &event.request {
        Some(line) if line.query_budget.is_some() || line.response_over.is_some() => (
            PERF0010.code().to_string(),
            event.handler.clone().unwrap_or_else(|| line.path.clone()),
        ),
        // A request's summary repeats the events of its handler.
        Some(_) => return None,
        None if event.level >= Level::Warn => (
            event.code?.code().to_string(),
            event
                .location
                .clone()
                .or_else(|| event.handler.clone())
                .unwrap_or_default(),
        ),
        None => return None,
    };
    let query = event
        .fields
        .iter()
        .find(|(name, _)| name == "query")
        .and_then(|(_, value)| match value {
            Value::String(query) => Some(query.clone()),
            _ => None,
        })
        .unwrap_or_default();
    Some(Finding {
        code,
        place,
        query,
        count: 1,
        first_ms: event.time_ms,
        last_ms: event.time_ms,
        example: event.render_json(),
    })
}

/// Adds `finding` to `table`, in [`MAX`] fingerprints.
pub fn add(table: &mut Vec<Finding>, finding: Finding) {
    if let Some(known) = table.iter_mut().find(|known| known.key() == finding.key()) {
        known.count += finding.count;
        known.first_ms = known.first_ms.min(finding.first_ms);
        if finding.last_ms >= known.last_ms {
            known.last_ms = finding.last_ms;
            known.example = finding.example;
        }
        return;
    }
    if table.len() >= MAX {
        let least = table
            .iter()
            .enumerate()
            .min_by_key(|(_, known)| (known.count, known.last_ms))
            .map(|(i, _)| i);
        if let Some(least) = least {
            table.swap_remove(least);
        }
    }
    table.push(finding);
}

/// What was counted since the last time, for the store.
pub fn take() -> Vec<Finding> {
    std::mem::take(&mut *COUNTED.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Gives back what the store could not keep: counted again with what came since.
pub fn restore(findings: Vec<Finding>) {
    let mut counted = COUNTED.lock().unwrap_or_else(|e| e.into_inner());
    for finding in findings {
        add(&mut counted, finding);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error_codes::{DB0019, RUN0006};
    use crate::event::RequestLine;

    fn finding(code: &str, place: &str, count: u64, last_ms: u64) -> Finding {
        Finding {
            code: code.into(),
            place: place.into(),
            query: String::new(),
            count,
            first_ms: last_ms,
            last_ms,
            example: format!("{{\"at\":{last_ms}}}"),
        }
    }

    #[test]
    fn events_are_counted_by_their_code_and_place() {
        let mut panic = Event::coded(Level::Error, RUN0006, &[("handler", "orders::get")]);
        panic.location = Some("src/orders/mod.rs:31".into());
        let found = of(&panic).unwrap();
        assert_eq!(found.key(), ("RUN0006", "src/orders/mod.rs:31", ""));
        assert!(found.example.contains("\"code\":\"RUN0006\""));

        let mut pool = Event::coded(Level::Warn, DB0019, &[]);
        pool.handler = Some("orders::list".into());
        assert_eq!(of(&pool).unwrap().place, "orders::list");

        // Information, and an error's summary line, are not findings.
        assert_eq!(of(&Event::new(Level::Info, "Listening")), None);
        let line = RequestLine {
            method: "GET".into(),
            path: "/api/orders".into(),
            status: 500,
            duration_us: 1200,
            queries: Some(3),
            query_budget: None,
            response_over: None,
            warnings: Vec::new(),
        };
        let mut summary = Event::new(Level::Info, "GET /api/orders 500");
        summary.request = Some(line.clone());
        summary.handler = Some("orders::list".into());
        assert_eq!(of(&summary), None);
        // A request over its budget is.
        summary.request = Some(RequestLine {
            query_budget: Some(2),
            ..line
        });
        assert_eq!(
            of(&summary).unwrap().key(),
            ("PERF0010", "orders::list", "")
        );
    }

    #[test]
    fn the_table_keeps_what_comes_often() {
        let mut table = Vec::new();
        add(&mut table, finding("DB0019", "orders::list", 1, 10));
        add(&mut table, finding("DB0019", "orders::list", 2, 20));
        assert_eq!(table.len(), 1);
        assert_eq!(
            (table[0].count, table[0].first_ms, table[0].last_ms),
            (3, 10, 20)
        );
        assert_eq!(table[0].example, "{\"at\":20}");

        // Full: a frequent one stays, the one-off seen first makes room.
        table.clear();
        add(&mut table, finding("RUN0006", "src/main.rs:1", 50, 1));
        for i in 0..MAX as u64 {
            add(&mut table, finding("EXT0001", &format!("p{i}"), 1, 100 + i));
        }
        assert_eq!(table.len(), MAX);
        assert!(table.iter().any(|f| f.code == "RUN0006"));
        assert!(!table.iter().any(|f| f.place == "p0"));
        assert!(table.iter().any(|f| f.place == "p1"));
    }

    #[test]
    fn what_the_store_refused_is_counted_again() {
        restore(vec![finding("DB0019", "orders::list", 2, 10)]);
        restore(vec![finding("DB0019", "orders::list", 1, 30)]);
        let taken = take();
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].count, 3);
        assert!(take().is_empty());
    }
}
