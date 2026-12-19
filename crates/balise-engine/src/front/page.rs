//! `balise page`, a page rendered in a headless browser: the CLI leaves what it asks in the
//! journal's folder, a file named by a token, and opens the browser on [`ENTER`] with it. The
//! app signs the browser in as the user asked, marks the rendering in a cookie the page's
//! script reads, and sends it to the page. Once the page has settled, the script sends its
//! text, links, fields, what it was rendered with, the elements it was asked to measure,
//! console errors, calls and channels to [`REPORT`], which the journal
//! keeps for the CLI.

use balise_core::error_codes::DEV0026;
use balise_core::event::{Event, Level};
use balise_core::journal;
use balise_core::json::{self, Value};
use balise_core::sessions::{self, Jar};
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

/// Where the page's script reads the actions to run: `?token=…`, once.
pub const ACTIONS: &str = "/__balise/page/actions";

/// The cookie that tells the page's script it is rendered: `<token>.<milliseconds>`, the
/// time it has to settle for the whole rendering, actions included, and `.<session>` when
/// the session is kept.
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
    // `--session`: the name of the session kept for the next commands.
    let kept = string(&asked, "session")
        .filter(|name| sessions::valid_name(name))
        .map(str::to_string);
    // What `balise page` is to do once the page has settled, and to read from it, for its
    // script to read: the actions, the elements to inspect, the properties to add.
    let plan: Vec<(String, Value)> = ["actions", "inspect", "style"]
        .into_iter()
        .filter_map(|key| match field(&asked, key) {
            Some(Value::Array(items)) if !items.is_empty() => {
                Some((key.to_string(), Value::Array(items.clone())))
            }
            _ => None,
        })
        .collect();
    if !plan.is_empty()
        && let Some(folder) = journal::folder()
    {
        let mut body = String::new();
        json::write_value(&mut body, &Value::Object(plan));
        let _ = std::fs::write(
            folder
                .join(journal::PAGES)
                .join(format!("{token}.actions.json")),
            body,
        );
    }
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
    // A session opened by `--as` replaces the one kept; kept without it, its cookies go to
    // the browser, and what the app sets is kept by the request log.
    let mut cookies: Vec<String> = Vec::new();
    if let (Some(name), false) = (&kept, call)
        && let Some(folder) = journal::folder()
    {
        match (&user, &session) {
            (Some(user), Some(cookie)) => {
                let mut jar = Jar {
                    user: Some(user.clone()),
                    cookies: Vec::new(),
                };
                jar.set(cookie);
                let _ = jar.write(&folder, name);
            }
            _ => {
                if let Some(jar) = Jar::read(&folder, name) {
                    cookies = jar
                        .cookies
                        .iter()
                        .map(|(name, value)| {
                            format!("{name}={value}; Path=/; HttpOnly; SameSite=Lax")
                        })
                        .collect();
                }
            }
        }
    }
    if call {
        let mut body = String::new();
        let cookie = session.map_or(Value::Null, Value::Text);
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
            ("kind".into(), Value::Text("page_note".into())),
            ("token".into(), Value::Text(token.clone())),
            ("notes".into(), notes_value(notes)),
        ]));
    }
    let mut response = Response::new(Full::new(Bytes::new()));
    *response.status_mut() = StatusCode::SEE_OTHER;
    let headers = response.headers_mut();
    if let Ok(location) = to.parse() {
        headers.insert(LOCATION, location);
    }
    let session_part = kept.map(|name| format!(".{name}")).unwrap_or_default();
    let mark =
        format!("{COOKIE}={token}.{settle}{session_part}; Path=/; Max-Age=120; SameSite=Lax");
    let session = match cookies.is_empty() {
        true => session,
        false => None,
    };
    for cookie in session.into_iter().chain(cookies).chain([mark]) {
        if let Ok(value) = cookie.parse() {
            headers.append(SET_COOKIE, value);
        }
    }
    response
}

/// Keeps in the session `name` the cookies a response of the app set.
pub fn keep_session(name: &str, cookies: impl Iterator<Item = String>) {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let Some(folder) = journal::folder() else {
        return;
    };
    let _lock = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut jar = Jar::read(&folder, name).unwrap_or_default();
    let mut changed = false;
    for cookie in cookies {
        changed |= jar.set(&cookie);
    }
    if changed {
        let _ = jar.write(&folder, name);
    }
}

fn notes_value(notes: Vec<String>) -> Value {
    Value::Array(notes.into_iter().map(Value::Text).collect())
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
        ("kind".into(), Value::Text("page".into())),
        ("token".into(), Value::Text(token.to_string())),
        ("failed".into(), event),
    ]));
    text(StatusCode::BAD_REQUEST, &message)
}

/// What the rendering the query names is asked, once: a JSON object with its `actions`
/// (`fill label=value`, `click text`), the selectors to `inspect` and the `style` properties to
/// add; empty when it asks none.
pub fn actions(query: &str) -> Response<Full<Bytes>> {
    let path = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("token="))
        .filter(|token| is_token(token))
        .and_then(|token| {
            Some(
                journal::folder()?
                    .join(journal::PAGES)
                    .join(format!("{token}.actions.json")),
            )
        });
    let body = path
        .as_ref()
        .and_then(|path| {
            let body = std::fs::read_to_string(path).ok()?;
            std::fs::remove_file(path).ok()?;
            Some(body)
        })
        .unwrap_or_else(|| "{}".to_string());
    let mut response = text(StatusCode::OK, &body);
    response.headers_mut().insert(
        CONTENT_TYPE,
        "application/json".parse().expect("a valid header"),
    );
    response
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
            let mut fields = vec![("message".into(), Value::Text(message.to_string()))];
            if let Some(location) = located(port, string(error, "stack").unwrap_or_default()).await
            {
                fields.push(("location".into(), Value::Text(location)));
            }
            errors.push(Value::Object(fields));
        }
    }
    let kept = |key: &str| field(&report, key).cloned().unwrap_or(Value::Null);
    journal::record(&Value::Object(vec![
        ("kind".into(), Value::Text("page".into())),
        ("token".into(), Value::Text(token.to_string())),
        ("page".into(), kept("page")),
        ("settled".into(), kept("settled")),
        ("text".into(), kept("text")),
        ("links".into(), kept("links")),
        ("fields".into(), kept("fields")),
        ("environment".into(), kept("environment")),
        ("elements".into(), kept("elements")),
        ("collapsed".into(), kept("collapsed")),
        ("inspect_candidates".into(), kept("inspect_candidates")),
        ("errors".into(), Value::Array(errors)),
        ("calls".into(), kept("calls")),
        ("channels".into(), kept("channels")),
        ("actions".into(), kept("actions")),
        ("visited".into(), kept("visited")),
        ("failed_action".into(), kept("failed_action")),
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
        Some(Value::Text(text)) => Some(text),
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

        // A session kept: its cookies go to the browser, its name to the script, and the
        // actions wait for the script to read them, once.
        let dir = journal::folder().unwrap();
        Jar {
            user: Some("ann".into()),
            cookies: vec![("balise_session".into(), "abc".into())],
        }
        .write(&dir, "ann")
        .unwrap();
        let acting = "e".repeat(32);
        ask(
            &acting,
            r##"{"to":"/orders/new","settle_ms":15000,"session":"ann","actions":["fill Quantity=2","click Create"],"inspect":["nav","#a, .b"],"style":["height"]}"##,
        );
        let response = enter(&format!("token={acting}")).await;
        assert_eq!(
            header(&response, "set-cookie"),
            [
                "balise_session=abc; Path=/; HttpOnly; SameSite=Lax".to_string(),
                format!("balise_page={acting}.15000.ann; Path=/; Max-Age=120; SameSite=Lax"),
            ]
        );
        let body = |response: Response<Full<Bytes>>| async move {
            String::from_utf8(
                response
                    .into_body()
                    .collect()
                    .await
                    .unwrap()
                    .to_bytes()
                    .to_vec(),
            )
            .unwrap()
        };
        assert_eq!(
            body(actions(&format!("token={acting}"))).await,
            r##"{"actions":["fill Quantity=2","click Create"],"inspect":["nav","#a, .b"],"style":["height"]}"##
        );
        assert_eq!(body(actions(&format!("token={acting}"))).await, "{}");
        // What the app sets while the page acts is kept under the session's name.
        keep_session(
            "ann",
            [
                "other=1; Path=/".to_string(),
                "balise_session=; Max-Age=0".to_string(),
            ]
            .into_iter(),
        );
        let kept = Jar::read(&dir, "ann").unwrap();
        assert_eq!(kept.cookies, [("other".to_string(), "1".to_string())]);
        assert_eq!(kept.user.as_deref(), Some("ann"));
        // A name that is not one keeps nothing.
        let odd = "f".repeat(32);
        ask(&odd, r#"{"to":"/","settle_ms":15000,"session":"../x"}"#);
        assert_eq!(
            header(&enter(&format!("token={odd}")).await, "set-cookie"),
            [format!(
                "balise_page={odd}.15000; Path=/; Max-Age=120; SameSite=Lax"
            )]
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
            r#"{{"token":"{visitor}","page":"/orders","settled":true,"text":"Orders","environment":{{"width":390,"height":844,"dark":true}},"elements":[{{"selector":"nav","count":0}}],"collapsed":[{{"name":"div.map","width":1280,"height":0}}],"inspect_candidates":["root"],"actions":[{{"kind":"click","text":"Create"}}],"visited":["/","/orders"],"errors":[{{"message":"boom","stack":""}}],"calls":[{{"method":"GET","path":"/api/orders","status":200}}]}}"#
        );
        assert_eq!(
            keep(1, report.as_bytes()).await.status(),
            StatusCode::NO_CONTENT
        );
        let kept = records(&visitor);
        assert_eq!(string(&kept[0], "text"), Some("Orders"));
        assert!(matches!(field(&kept[0], "actions"), Some(Value::Array(a)) if a.len() == 1));
        assert!(matches!(field(&kept[0], "visited"), Some(Value::Array(v)) if v.len() == 2));
        assert!(matches!(field(&kept[0], "elements"), Some(Value::Array(e)) if e.len() == 1));
        assert!(matches!(field(&kept[0], "collapsed"), Some(Value::Array(e)) if e.len() == 1));
        assert!(matches!(
            field(&kept[0], "environment"),
            Some(Value::Object(_))
        ));
        assert!(
            matches!(field(&kept[0], "inspect_candidates"), Some(Value::Array(c)) if c.len() == 1)
        );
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
