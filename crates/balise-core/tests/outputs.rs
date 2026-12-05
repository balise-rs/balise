//! The error bodies and the logs of `crates/balise-core/tests/outputs/` are what the renderers write, key order
//! included.
//!
//! Each case is built with the values written in the files. The same files are checked end to
//! end on the routes of the reference case once the ORM writes rows.

use std::path::Path;

use balise_core::error::Error;
use balise_core::error_codes::{DB0003, DB0042, PERF0001};
use balise_core::event::{Event, Level, RequestLine};
use balise_core::json::{Number, Value};

const REQUEST_ID_SERVER_ERROR: &str = "req_7f3a2c";
const REQUEST_ID_NOT_FOUND: &str = "req_9b21e0";
const REQUEST_ID_N_PLUS_ONE: &str = "req_4c8d11";

fn server_error() -> Error {
    Error::coded(500, DB0003, &[("address", "db:5432")])
        .at("src/orders/mod.rs", 31)
        .with_cause("connection refused (os error 111), 3 attempts in 5 s")
}

fn not_found() -> Error {
    Error::coded(
        404,
        DB0042,
        &[("model", "Order"), ("which", "with id ord_01JB8XQ5")],
    )
    .at("src/orders/mod.rs", 26)
    .with_detail("No Order with id ord_01JB8XQ5 for usr_01JB7K2M: it belongs to another user")
}

/// 2026-10-11 at this time of day, UTC, in milliseconds since the epoch.
fn at(hours: u64, minutes: u64, seconds: u64, millis: u64) -> u64 {
    1_791_676_800_000 + ((hours * 60 + minutes) * 60 + seconds) * 1000 + millis
}

/// The summary of a request, with its error if any, as the engine builds it.
fn summary(
    time_ms: u64,
    line: (&str, &str, u16, u64, u32),
    handler: &str,
    request_id: &str,
    error: Option<&Error>,
) -> Event {
    let (method, path, status, duration_ms, queries) = line;
    let duration_us = duration_ms * 1000;
    let line = RequestLine {
        method: method.into(),
        path: path.into(),
        status,
        duration_us,
        queries: Some(queries),
        query_budget: None,
        response_over: None,
        warnings: Vec::new(),
    };
    let mut event = Event::request(line, request_id);
    event.time_ms = time_ms;
    event.handler = Some(handler.into());
    if let Some(error) = error {
        error.summarize(&mut event);
    }
    event
}

fn server_error_events() -> Vec<Event> {
    let error = server_error();
    let mut event = error.event();
    event.time_ms = at(12, 2, 11, 478);
    event.handler = Some("orders::create".into());
    event.request_id = Some(REQUEST_ID_SERVER_ERROR.into());
    vec![
        summary(
            at(12, 1, 58, 120),
            ("GET", "/api/orders", 200, 4, 1),
            "orders::list",
            "req_51e07a",
            None,
        ),
        event,
        summary(
            at(12, 2, 11, 479),
            ("POST", "/api/orders", 500, 5004, 0),
            "orders::create",
            REQUEST_ID_SERVER_ERROR,
            Some(&error),
        ),
    ]
}

fn not_found_events() -> Vec<Event> {
    vec![summary(
        at(12, 3, 40, 201),
        ("GET", "/api/orders/ord_01JB8XQ5", 404, 3, 1),
        "orders::get",
        REQUEST_ID_NOT_FOUND,
        Some(&not_found()),
    )]
}

fn n_plus_one_events() -> Vec<Event> {
    let fix = "Load the users with the orders: add `.with(|o| o.user)` to the query on line 64, then read `order.user.loaded()` in the loop. 1 query instead of 20.";
    let mut event = Event::coded(Level::Warn, PERF0001, &[("count", "20"), ("fix", fix)]);
    event.time_ms = at(12, 5, 12, 330);
    event.location = Some("src/orders/mod.rs:72".into());
    event.handler = Some("orders::latest".into());
    event.request_id = Some(REQUEST_ID_N_PLUS_ONE.into());
    let query = "SELECT … FROM users WHERE (id = $1) ORDER BY id ASC LIMIT 1";
    event.fields = vec![
        ("query".into(), Value::String(query.into())),
        ("repeated".into(), Value::Number(Number::Unsigned(20))),
        ("total_ms".into(), Value::Number(Number::Unsigned(38))),
    ];
    // Past the budget, with the warning raised for it.
    let over = |time_ms, duration_ms, request_id| {
        let mut summary = summary(
            time_ms,
            ("GET", "/api/admin/orders/latest", 200, duration_ms, 21),
            "orders::latest",
            request_id,
            None,
        );
        let line = summary.request.as_mut().unwrap();
        line.query_budget = Some(10);
        line.warnings = vec!["PERF0001"];
        summary
    };
    vec![
        event,
        over(at(12, 5, 12, 331), 52, REQUEST_ID_N_PLUS_ONE),
        over(at(12, 5, 19, 0), 47, "req_e3a90f"),
    ]
}

#[test]
fn n_plus_one_logs_match_the_reference_files() {
    let events = n_plus_one_events();
    assert_eq!(text(&events), raw("3-n-plus-one/dev.txt"));
    // The JSON lines of the first request: the file does not have the second.
    assert_eq!(json(&events[..2]), raw("3-n-plus-one/prod.jsonl"));
}

#[test]
fn server_error_logs_match_the_reference_files() {
    let events = server_error_events();
    assert_eq!(text(&events), raw("1-server-error/dev.txt"));
    assert_eq!(json(&events), raw("1-server-error/prod.jsonl"));
}

#[test]
fn not_found_logs_match_the_reference_files() {
    let events = not_found_events();
    assert_eq!(text(&events), raw("2-not-found/dev.txt"));
    assert_eq!(json(&events), raw("2-not-found/prod.jsonl"));
}

fn text(events: &[Event]) -> String {
    events.iter().map(|e| e.render_text(false) + "\n").collect()
}

fn json(events: &[Event]) -> String {
    events.iter().map(|e| e.render_json() + "\n").collect()
}

fn raw(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/outputs")
        .join(name);
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn server_error_bodies_match_the_reference_files() {
    let error = server_error();
    let dev = error.render(REQUEST_ID_SERVER_ERROR, true);
    let prod = error.render(REQUEST_ID_SERVER_ERROR, false);
    assert_eq!(dev.status, 500);
    assert_eq!(prod.status, 500);
    assert_eq!(body(dev.body), file("1-server-error/response-dev.json"));
    assert_eq!(body(prod.body), file("1-server-error/response-prod.json"));
}

#[test]
fn not_found_bodies_match_the_reference_files() {
    let error = not_found();
    let dev = error.render(REQUEST_ID_NOT_FOUND, true);
    let prod = error.render(REQUEST_ID_NOT_FOUND, false);
    assert_eq!(dev.status, 404);
    assert_eq!(body(dev.body), file("2-not-found/response-dev.json"));
    assert_eq!(body(prod.body), file("2-not-found/response-prod.json"));
}

fn body(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap()
}

/// The file's JSON without the whitespace between tokens: the bytes a response carries.
fn file(name: &str) -> String {
    let text = raw(name);
    let mut compact = String::with_capacity(text.len());
    let (mut in_string, mut escaped) = (false, false);
    for c in text.chars() {
        if in_string {
            compact.push(c);
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
        } else if !c.is_whitespace() {
            compact.push(c);
            in_string = c == '"';
        }
    }
    compact
}
