//! In dev, the page and the API on one origin: every request outside the API base goes to
//! the front end's dev server, which `balise dev` starts on the port it gives the app in
//! `BALISE_DEV_FRONT_PORT`. WebSocket upgrades go through too, for hot reloading. Its pages
//! get a script of Balise's, which reports their errors ([`browser`]).

mod browser;
mod page;
mod source_map;

pub use browser::page;
pub use page::ENTER;

/// The session a call says it belongs to, `balise page --session`, when it names one.
pub fn session(headers: &[(String, String)]) -> Option<String> {
    browser::session(headers)
}

/// Keeps the cookies a response of the session sets, for the next commands.
pub fn keep_session(name: &str, cookies: impl Iterator<Item = String>) {
    page::keep_session(name, cookies);
}

/// Starts what `balise page` or `balise call` asked: answered by the app itself, with or
/// without a front end.
pub async fn enter(query: &str) -> Response<crate::Body> {
    page::enter(query).await.map(BodyExt::boxed)
}

use std::sync::OnceLock;

use balise_core::error::Error;
use balise_core::error_codes::HTTP0016;
use balise_core::event::Level;
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::header::{
    CONNECTION, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, HOST, HeaderName,
    TRANSFER_ENCODING, UPGRADE,
};
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;

/// The variable `balise dev` sets when the project has a front end.
const PORT: &str = "BALISE_DEV_FRONT_PORT";

/// The port of the front end's dev server, when there is one.
pub fn port() -> Option<u16> {
    static PORT_GIVEN: OnceLock<Option<u16>> = OnceLock::new();
    *PORT_GIVEN.get_or_init(|| std::env::var(PORT).ok()?.parse().ok())
}

/// Passes `request` to the dev server on `port`, and gives its answer; `HTTP0016` when it
/// does not answer. The script of the pages and their reports are answered here.
pub async fn forward(port: u16, base: &str, request: Request<Incoming>) -> Response<crate::Body> {
    match (request.method(), request.uri().path()) {
        (&Method::GET, browser::SCRIPT) => return browser::script(base).map(BodyExt::boxed),
        (&Method::POST, browser::REPORTS) => {
            return browser::report(port, request).await.map(BodyExt::boxed);
        }
        (&Method::GET, page::ACTIONS) => {
            return page::actions(request.uri().query().unwrap_or_default()).map(BodyExt::boxed);
        }
        (&Method::POST, page::REPORT) => {
            return page::report(port, request).await.map(BodyExt::boxed);
        }
        _ => {}
    }
    let request_id = String::new();
    match pass(port, request).await {
        Ok(response) => response.map(BodyExt::boxed),
        Err(cause) => {
            let error = Error::coded(
                502,
                HTTP0016,
                &[("port", &port.to_string()), ("cause", &cause)],
            );
            let mut event = error.event();
            event.level = Level::Warn;
            event.emit();
            crate::to_hyper(error.into_response(&request_id, true))
        }
    }
}

async fn pass(port: u16, mut request: Request<Incoming>) -> Result<Response<Full<Bytes>>, String> {
    let stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .map_err(|error| error.to_string())?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|error| error.to_string())?;
    tokio::spawn(connection.with_upgrades());
    // The dev server's host, whatever the browser called the app: dev servers refuse a host
    // they do not know (Vite's `server.allowedHosts`), such as the app's name in compose,
    // where `balise page`'s browser reaches it.
    if let Ok(host) = format!("localhost:{port}").parse() {
        request.headers_mut().insert(HOST, host);
    }
    let upgrade = request
        .headers()
        .contains_key(UPGRADE)
        .then(|| hyper::upgrade::on(&mut request));
    let mut response = sender
        .send_request(request)
        .await
        .map_err(|error| error.to_string())?;
    if response.status() == StatusCode::SWITCHING_PROTOCOLS
        && let Some(client) = upgrade
    {
        let server = hyper::upgrade::on(&mut response);
        tokio::spawn(async move {
            if let (Ok(client), Ok(server)) = (client.await, server.await) {
                let _ = tokio::io::copy_bidirectional(
                    &mut TokioIo::new(client),
                    &mut TokioIo::new(server),
                )
                .await;
            }
        });
        let (parts, _) = response.into_parts();
        return Ok(Response::from_parts(parts, Full::new(Bytes::new())));
    }
    let (mut parts, body) = response.into_parts();
    let mut body = body
        .collect()
        .await
        .map_err(|error| error.to_string())?
        .to_bytes();
    // A page, as it is written: with the script first.
    let html = parts
        .headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/html"));
    if html
        && !parts.headers.contains_key(CONTENT_ENCODING)
        && let Some(page) = browser::inject(&body)
    {
        body = Bytes::from(page);
    }
    // The body is whole: its length replaces how it came, and the connection is the app's.
    parts.headers.remove(TRANSFER_ENCODING);
    parts.headers.remove(CONTENT_LENGTH);
    parts.headers.remove(CONNECTION);
    parts.headers.remove(HeaderName::from_static("keep-alive"));
    Ok(Response::from_parts(parts, Full::new(body)))
}

/// The text the dev server on `port` serves at `path`: a module, for its source map.
async fn get(port: u16, path: &str) -> Option<String> {
    let stream = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .ok()?;
    tokio::spawn(connection);
    let request = Request::get(path)
        .header(HOST, format!("localhost:{port}"))
        .body(Full::new(Bytes::new()))
        .ok()?;
    let response = sender.send_request(request).await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = response.into_body().collect().await.ok()?.to_bytes();
    String::from_utf8(body.to_vec()).ok()
}
