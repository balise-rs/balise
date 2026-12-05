//! `balise page`, a page rendered in a headless browser: the CLI leaves what it asks in the
//! journal's folder, a file named by a token, and opens the browser on [`ENTER`] with it. The
//! app signs the browser in as the user asked, marks the rendering in a cookie the page's
//! script reads, and sends it to the page. Once the page has settled, the script sends its
//! text, links, fields, console errors, calls and channels to [`REPORT`], which the journal
//! keeps for the CLI.

use balise_core::error_codes::DEV0026;
use balise_core::event::{Event, Level};
use balise_core::journal;
use balise_core::json::{self, Value};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::header::{CONTENT_TYPE, LOCATION, SET_COOKIE};
use hyper::{Request, Response, StatusCode};

use super::{browser, source_map};

/// Where the browser starts a rendering: `?token=…`.
pub const ENTER: &str = "/__balise/page/enter";

/// Where the page's script sends what it saw.
pub const REPORT: &str = "/__balise/page";

/// The cookie that tells the page's script it is rendered: `<token>.<milliseconds>`, the
/// time it has to settle.
const COOKIE: &str = "balise_page";

/// What a page reports: its text, with its errors and calls, is not more.
const MAX_REPORT: usize = 1024 * 1024;

/// A token of the CLI's: 32 hexadecimal digits, a file name and nothing else.
fn is_token(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Starts the rendering whose token the query gives: reads and removes what the CLI asked,
/// signs the browser in or out, and sends it to the page.
pub async fn enter(query: &str) -> Response<Full<Bytes>> {
    let token = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("token="))
        .filter(|token| is_token(token))
        .map(str::to_string);
    let asked = token.as_ref().and_then(|token| {
        let path = journal::folder()?
            .join(journal::PAGES)
            .join(format!("{token}.json"));
        let bytes = std::fs::read(&path).ok()?;
        // It works once.
        std::fs::remove_file(&path).ok()?;
        json::parse(&bytes).ok()
    });
    let (Some(token), Some(asked)) = (token, asked) else {
        return text(
            StatusCode::NOT_FOUND,
            "No rendering of `balise page` has this token: it was used, or never asked.",
        );
    };
    let to = string(&asked, "to")
        .filter(|to| to.starts_with('/') && !to.starts_with("//"))
        .unwrap_or("/")
        .to_string();
    let settle = match field(&asked, "settle_ms") {
        Some(Value::Number(json::Number::Integer(ms))) if *ms > 0 => *ms as u64,
        Some(Value::Number(json::Number::Unsigned(ms))) => *ms,
        _ => 10_000,
    };
    let user = string(&asked, "as").map(str::to_string);
    // `balise call` asks for the session only: the cookie in JSON, or the error in JSON.
    let call = field(&asked, "call") == Some(&Value::Bool(true));
    let mut notes = Vec::new();
    let session = match (balise_core::registry::dev_sign_in(), &user) {
        (Some(sign_in), _) => match (sign_in.run)(user.clone()).await {
            Ok(session) => {
                notes = session.notes;
                Some(session.cookie)
            }
            Err(error) => return refused(&token, error.event(), call),
        },
        (None, Some(user)) => {
            return refused(
                &token,
                Event::coded(Level::Error, DEV0026, &[("value", user)]),
                call,
            );
        }
        (None, None) => None,
    };
    if call {
        let mut body = String::new();
        let cookie = session.map_or(Value::Null, Value::String);
        let mut answer = vec![("cookie".into(), cookie)];
        if !notes.is_empty() {
            answer.push(("notes".into(), notes_value(notes)));
        }
        json::write_value(&mut body, &Value::Object(answer));
        let mut response = text(StatusCode::OK, &body);
        response.headers_mut().insert(
            CONTENT_TYPE,
            "application/json".parse().expect("a valid header"),
        );
        return response;
    }
    // What the CLI says of this session, beside the report it waits for.
    if !notes.is_empty() {
        journal::record(&Value::Object(vec![
            ("kind".into(), Value::String("page_note".into())),
            ("token".into(), Value::String(token.clone())),
            ("notes".into(), notes_value(notes)),
        ]));
    }
    let mut response = Response::new(Full::new(Bytes::new()));
    *response.status_mut() = StatusCode::SEE_OTHER;
    let headers = response.headers_mut();
    if let Ok(location) = to.parse() {
        headers.insert(LOCATION, location);
    }
    let mark = format!("{COOKIE}={token}.{settle}; Path=/; Max-Age=120; SameSite=Lax");
    for cookie in session.into_iter().chain([mark]) {
        if let Ok(value) = cookie.parse() {
            headers.append(SET_COOKIE, value);
        }
    }
    response
}

fn notes_value(notes: Vec<String>) -> Value {
    Value::Array(notes.into_iter().map(Value::String).collect())
}

/// A sign-in that cannot be done: to `balise call`, the event as JSON; to a page, the
/// journal says why.
fn refused(token: &str, event: Event, call: bool) -> Response<Full<Bytes>> {
    if !call {
        return failed(token, event);
    }
    let mut response = text(StatusCode::BAD_REQUEST, &event.render_json());
    response.headers_mut().insert(
        CONTENT_TYPE,
        "application/json".parse().expect("a valid header"),
    );
    response
}

/// A rendering that cannot start: the journal says why, for the CLI that waits.
fn failed(token: &str, event: Event) -> Response<Full<Bytes>> {
    let message = event.message.clone();
    let event = json::parse(event.render_json().as_bytes()).unwrap_or(Value::Null);
    journal::record(&Value::Object(vec![
        ("kind".into(), Value::String("page".into())),
        ("token".into(), Value::String(token.to_string())),
        ("failed".into(), event),
    ]));
    text(StatusCode::BAD_REQUEST, &message)
}

/// Keeps what the page's script saw, its errors at their place in `frontend/src/`.
pub async fn report(port: u16, request: Request<Incoming>) -> Response<Full<Bytes>> {
    match Limited::new(request.into_body(), MAX_REPORT)
        .collect()
        .await
    {
        Ok(body) => keep(port, &body.to_bytes()).await,
        Err(_) => text(StatusCode::PAYLOAD_TOO_LARGE, ""),
    }
}

async fn keep(port: u16, body: &[u8]) -> Response<Full<Bytes>> {
    let Ok(report) = json::parse(body) else {
        return text(StatusCode::BAD_REQUEST, "");
    };
    let Some(token) = string(&report, "token").filter(|token| is_token(token)) else {
        return text(StatusCode::BAD_REQUEST, "");
    };
    let mut errors = Vec::new();
    if let Some(Value::Array(seen)) = field(&report, "errors") {
        for error in seen {
            let message = string(error, "message").unwrap_or("an error without a message");
            let mut fields = vec![("message".into(), Value::String(message.to_string()))];
            if let Some(location) = located(port, string(error, "stack").unwrap_or_default()).await
            {
                fields.push(("location".into(), Value::String(location)));
            }
            errors.push(Value::Object(fields));
        }
    }
    let kept = |key: &str| field(&report, key).cloned().unwrap_or(Value::Null);
    journal::record(&Value::Object(vec![
        ("kind".into(), Value::String("page".into())),
        ("token".into(), Value::String(token.to_string())),
        ("page".into(), kept("page")),
        ("settled".into(), kept("settled")),
        ("text".into(), kept("text")),
        ("links".into(), kept("links")),
        ("fields".into(), kept("fields")),
        ("errors".into(), Value::Array(errors)),
        ("calls".into(), kept("calls")),
        ("channels".into(), kept("channels")),
    ]));
    text(StatusCode::NO_CONTENT, "")
}

/// Where in `frontend/src/` a stack points: `frontend/src/pages/Home.tsx:12`.
async fn located(port: u16, stack: &str) -> Option<String> {
    let (module, line, column) = browser::first_frame(stack)?;
    let (line, _) = match super::get(port, module).await {
        Some(code) => source_map::original(&code, line, column).unwrap_or((line, column)),
        None => (line, column),
    };
    let path = module.split('?').next().unwrap_or(module);
    Some(format!("frontend{path}:{line}"))
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

fn string<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    match field(value, key) {
        Some(Value::String(text)) => Some(text),
        _ => None,
    }
}

fn text(status: StatusCode, message: &str) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::from(message.to_string())));
    *response.status_mut() = status;
    if !message.is_empty() {
        response.headers_mut().insert(
            CONTENT_TYPE,
            "text/plain; charset=utf-8".parse().expect("a valid header"),
        );
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_a_file_name_and_nothing_else() {
        assert!(is_token("0123456789abcdef0123456789ABCDEF"));
        assert!(!is_token("../../../../etc/passwd"));
        assert!(!is_token("0123456789abcdef0123456789abcde"));
        assert!(!is_token("0123456789abcdef0123456789abcde/"));
    }

    fn header(response: &Response<Full<Bytes>>, name: &str) -> Vec<String> {
        response
            .headers()
            .get_all(name)
            .iter()
            .map(|value| value.to_str().unwrap().to_string())
            .collect()
    }

    fn records(token: &str) -> Vec<Value> {
        journal::read()
            .into_iter()
            .filter(|record| string(record, "token") == Some(token))
            .collect()
    }

    // One test: the journal is opened once, for the process.
    #[tokio::test]
    async fn a_rendering_starts_once_and_its_report_is_kept() {
        let root = std::env::temp_dir().join(format!("balise-page-{}", std::process::id()));
        let pages = root.join(journal::DIR).join(journal::PAGES);
        std::fs::create_dir_all(&pages).unwrap();
        journal::open(&root);
        let ask = |token: &str, asked: &str| {
            std::fs::write(pages.join(format!("{token}.json")), asked).unwrap();
        };

        // As a visitor: the mark, and the page.
        let visitor = "a".repeat(32);
        ask(&visitor, r#"{"to":"/orders?page=2","settle_ms":15000}"#);
        let response = enter(&format!("token={visitor}")).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(header(&response, "location"), ["/orders?page=2"]);
        assert_eq!(
            header(&response, "set-cookie"),
            [format!(
                "balise_page={visitor}.15000; Path=/; Max-Age=120; SameSite=Lax"
            )]
        );
        // Once.
        assert_eq!(
            enter(&format!("token={visitor}")).await.status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            enter("token=../../balise.toml").await.status(),
            StatusCode::NOT_FOUND
        );

        // Somewhere else than the app: its root.
        let away = "b".repeat(32);
        ask(&away, r#"{"to":"//evil.example","settle_ms":15000}"#);
        assert_eq!(
            header(&enter(&format!("token={away}")).await, "location"),
            ["/"]
        );

        // A user, without a user model: the CLI reads why.
        let user = "c".repeat(32);
        ask(
            &user,
            r#"{"to":"/","as":"ann@example.com","settle_ms":15000}"#,
        );
        assert_eq!(
            enter(&format!("token={user}")).await.status(),
            StatusCode::BAD_REQUEST
        );
        let failed = records(&user);
        let event = field(&failed[0], "failed").unwrap();
        assert_eq!(string(event, "code"), Some("DEV0026"));

        // `balise call` asks for the session only: JSON, nothing in the journal.
        let call = "d".repeat(32);
        ask(&call, r#"{"to":"/","as":"ann","call":true}"#);
        let response = enter(&format!("token={call}")).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(header(&response, "content-type"), ["application/json"]);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let event = json::parse(&body).unwrap();
        assert_eq!(string(&event, "code"), Some("DEV0026"));
        assert!(records(&call).is_empty());

        // What the page saw.
        let report = format!(
            r#"{{"token":"{visitor}","page":"/orders","settled":true,"text":"Orders","errors":[{{"message":"boom","stack":""}}],"calls":[{{"method":"GET","path":"/api/orders","status":200}}]}}"#
        );
        assert_eq!(
            keep(1, report.as_bytes()).await.status(),
            StatusCode::NO_CONTENT
        );
        let kept = records(&visitor);
        assert_eq!(string(&kept[0], "text"), Some("Orders"));
        assert_eq!(field(&kept[0], "settled"), Some(&Value::Bool(true)));
        let Some(Value::Array(errors)) = field(&kept[0], "errors") else {
            panic!("no errors: {kept:?}");
        };
        assert_eq!(string(&errors[0], "message"), Some("boom"));
        assert_eq!(
            keep(1, br#"{"token":"../x"}"#).await.status(),
            StatusCode::BAD_REQUEST
        );

        std::fs::remove_dir_all(&root).unwrap();
    }
}
