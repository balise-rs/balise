//! The pages' side of the dev server: a script added to each page, which reports what the
//! page throws, logged as `WEB0002` where its stack points in `frontend/src/`, and marks
//! the page's calls to the API with the page.

use balise_core::error_codes::WEB0002;
use balise_core::event::{Event, Level};
use balise_core::json::{self, Value};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::header::{CACHE_CONTROL, CONTENT_TYPE};
use hyper::{Request, Response, StatusCode};

use super::source_map;

/// The script, served by the app itself.
pub const SCRIPT: &str = "/__balise/dev.js";

/// Where the script sends what the page throws.
pub const REPORTS: &str = "/__balise/browser";

/// The header the script puts on the page's calls to the API: the page's path.
pub const PAGE_HEADER: &str = "x-balise-page";

/// The header the script puts on the page's calls when the session is kept: its name.
pub const SESSION_HEADER: &str = "x-balise-session";

/// A report is a message and a stack: more is not one.
const MAX_REPORT: usize = 64 * 1024;

/// The lines of the stack kept in the event.
const STACK_LINES: usize = 8;

/// Where the fix goes when the stack does not say.
const SOMEWHERE: &str = "the first line of `frontend/src/` in the stack";

/// The script, for the API under `base`.
pub fn script(base: &str) -> Response<Full<Bytes>> {
    let mut quoted = String::new();
    json::write_string(&mut quoted, base);
    let text = include_str!("dev.js").replace("__BALISE_API_BASE__", &quoted);
    let mut response = Response::new(Full::new(Bytes::from(text)));
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        "text/javascript; charset=utf-8"
            .parse()
            .expect("a valid header"),
    );
    headers.insert(CACHE_CONTROL, "no-store".parse().expect("a valid header"));
    response
}

/// A page with the script first in its head, before the page's own scripts.
pub fn inject(html: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(html).ok()?;
    let at = text
        .find("<head")
        .and_then(|head| text[head..].find('>').map(|end| head + end + 1))
        .unwrap_or(0);
    let tag = format!("<script src=\"{SCRIPT}\"></script>");
    Some(format!("{}{tag}{}", &text[..at], &text[at..]).into_bytes())
}

/// The page that made a call to the API, as the script says it.
pub fn page(headers: &[(String, String)]) -> Option<String> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(PAGE_HEADER))
        .map(|(_, page)| page.clone())
}

/// The session that a call to the API belongs to, as the script says it.
pub fn session(headers: &[(String, String)]) -> Option<String> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(SESSION_HEADER))
        .map(|(_, name)| name.clone())
        .filter(|name| balise_core::sessions::valid_name(name))
}

/// Logs what the page threw, at the place in the source its stack points to: the module
/// the dev server serves there is read again for its source map.
pub async fn report(port: u16, request: Request<Incoming>) -> Response<Full<Bytes>> {
    let Ok(body) = Limited::new(request.into_body(), MAX_REPORT)
        .collect()
        .await
    else {
        return status(StatusCode::PAYLOAD_TOO_LARGE);
    };
    let Ok(report) = json::parse(&body.to_bytes()) else {
        return status(StatusCode::BAD_REQUEST);
    };
    let text = |key| match &report {
        Value::Object(fields) => fields.iter().find_map(|(k, v)| match v {
            Value::String(text) if k == key => Some(text.as_str()),
            _ => None,
        }),
        _ => None,
    };
    let page = text("page").unwrap_or("/");
    let message = text("message").unwrap_or("an error without a message");
    let stack = text("stack").unwrap_or_default();
    let mut location = None;
    if let Some((module, line, column)) = first_frame(stack) {
        let (line, _) = match super::get(port, module).await {
            Some(code) => source_map::original(&code, line, column).unwrap_or((line, column)),
            None => (line, column),
        };
        let path = module.split('?').next().unwrap_or(module);
        location = Some(format!("frontend{path}:{line}"));
    }
    let mut event = Event::coded(
        Level::Error,
        WEB0002,
        &[
            ("page", page),
            ("message", message),
            ("location", location.as_deref().unwrap_or(SOMEWHERE)),
        ],
    );
    event.location = location;
    let lines: Vec<Value> = stack
        .lines()
        .map(str::trim)
        .filter(|line| line.contains("://"))
        .take(STACK_LINES)
        .map(|line| Value::String(without_origin(line)))
        .collect();
    if !lines.is_empty() {
        event.fields.push(("stack".into(), Value::Array(lines)));
    }
    event.emit();
    status(StatusCode::NO_CONTENT)
}

fn status(status: StatusCode) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::new()));
    *response.status_mut() = status;
    response
}

/// The first frame of a stack in the app's own modules: its path on the dev server, line
/// and column. Chrome writes `at f (http://host/src/a.tsx?t=1:12:9)`, Firefox and Safari
/// `f@http://host/src/a.tsx:12:9`.
pub(super) fn first_frame(stack: &str) -> Option<(&str, usize, usize)> {
    stack.lines().find_map(|line| {
        let url = &line[line.find("://")? + 3..];
        let url = url.trim_end().trim_end_matches(')');
        let module = &url[url.find('/')?..];
        let (module, column) = module.rsplit_once(':')?;
        let (module, line) = module.rsplit_once(':')?;
        let outside = ["/node_modules/", "/@", "/__balise/"]
            .iter()
            .any(|outside| module.starts_with(outside));
        if outside {
            return None;
        }
        Some((module, line.parse().ok()?, column.parse().ok()?))
    })
}

/// `at f (/src/a.tsx:12:9)`, from `at f (http://localhost:5173/src/a.tsx:12:9)`.
fn without_origin(line: &str) -> String {
    let Some(scheme) = line.find("://") else {
        return line.to_string();
    };
    let start = line[..scheme]
        .rfind(|c: char| !c.is_ascii_alphabetic())
        .map_or(0, |i| i + 1);
    let rest = &line[scheme + 3..];
    match rest.find('/') {
        Some(path) => format!("{}{}", &line[..start], &rest[path..]),
        None => line.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_comes_first_in_the_head() {
        let page = b"<!doctype html><html><head lang=\"en\"><script type=\"module\" src=\"/src/main.tsx\"></script></head></html>";
        let page = String::from_utf8(inject(page).unwrap()).unwrap();
        assert!(page.starts_with(
            "<!doctype html><html><head lang=\"en\"><script src=\"/__balise/dev.js\"></script><script type=\"module\""
        ));
        assert!(
            String::from_utf8(inject(b"<p>x</p>").unwrap())
                .unwrap()
                .starts_with("<script")
        );
    }

    #[test]
    fn the_script_knows_the_api_base() {
        let response = script("/api");
        assert_eq!(
            response.headers()[CONTENT_TYPE],
            "text/javascript; charset=utf-8"
        );
    }

    #[test]
    fn the_first_frame_of_the_app_is_found() {
        let chrome = "Error: boom\n    at http://localhost:5173/node_modules/.vite/deps/react.js:10:3\n    at OrderList (http://localhost:3000/src/pages/orders/OrderList.tsx?t=17:12:9)\n";
        assert_eq!(
            first_frame(chrome),
            Some(("/src/pages/orders/OrderList.tsx?t=17", 12, 9))
        );
        let firefox = "OrderList@http://localhost:3000/src/pages/Home.tsx:4:11\n";
        assert_eq!(first_frame(firefox), Some(("/src/pages/Home.tsx", 4, 11)));
        assert_eq!(first_frame("at /@vite/client:1:1"), None);
        assert_eq!(first_frame("no stack"), None);
    }

    #[test]
    fn stack_lines_lose_their_origin() {
        assert_eq!(
            without_origin("at OrderList (http://localhost:3000/src/a.tsx:12:9)"),
            "at OrderList (/src/a.tsx:12:9)"
        );
        assert_eq!(
            without_origin("OrderList@http://localhost:3000/src/a.tsx:4:1"),
            "OrderList@/src/a.tsx:4:1"
        );
    }

    #[test]
    fn the_page_is_read_from_its_header() {
        let headers = [("X-Balise-Page".to_string(), "/orders".to_string())];
        assert_eq!(page(&headers).as_deref(), Some("/orders"));
        assert_eq!(page(&[]), None);
    }
}
