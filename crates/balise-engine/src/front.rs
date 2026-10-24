//! In dev, the page and the API on one origin: every request outside the API base goes to
//! the front end's dev server, which `balise dev` starts on the port it gives the app in
//! `BALISE_DEV_FRONT_PORT`. WebSocket upgrades go through too, for hot reloading.

use std::sync::OnceLock;

use balise_core::error::Error;
use balise_core::error_codes::HTTP0016;
use balise_core::event::Level;
use balise_core::router::HEALTH_PATHS;
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::header::{CONNECTION, HeaderName, TRANSFER_ENCODING, UPGRADE};
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;

/// The variable `balise dev` sets when the project has a front end.
const PORT: &str = "BALISE_DEV_FRONT_PORT";

/// The port of the front end's dev server, when there is one.
pub fn port() -> Option<u16> {
    static PORT_GIVEN: OnceLock<Option<u16>> = OnceLock::new();
    *PORT_GIVEN.get_or_init(|| std::env::var(PORT).ok()?.parse().ok())
}

/// Whether a request is the front end's: outside the API base, and not a health check.
/// With the API at the root, every path is the API's.
pub fn serves(base: &str, path: &str) -> bool {
    let api = !base.is_empty()
        && path
            .strip_prefix(base)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
    !base.is_empty() && !api && !HEALTH_PATHS.contains(&path)
}

/// Passes `request` to the dev server on `port`, and gives its answer; `HTTP0016` when it
/// does not answer.
pub async fn forward(port: u16, request: Request<Incoming>) -> Response<Full<Bytes>> {
    let request_id = String::new();
    match pass(port, request).await {
        Ok(response) => response,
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
    let body = body
        .collect()
        .await
        .map_err(|error| error.to_string())?
        .to_bytes();
    // The body is whole: its length replaces how it came, and the connection is the app's.
    parts.headers.remove(TRANSFER_ENCODING);
    parts.headers.remove(CONNECTION);
    parts.headers.remove(HeaderName::from_static("keep-alive"));
    Ok(Response::from_parts(parts, Full::new(body)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_front_end_has_what_is_outside_the_api() {
        assert!(serves("/api", "/"));
        assert!(serves("/api", "/orders/1"));
        assert!(serves("/api", "/apiary"));
        assert!(serves("/api", "/src/main.tsx"));
        assert!(!serves("/api", "/api"));
        assert!(!serves("/api", "/api/orders"));
        assert!(!serves("/api", "/health"));
        assert!(!serves("/api", "/ready"));
        assert!(!serves("", "/"));
    }
}
