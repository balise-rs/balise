//! The exchange itself: one connection per call, TLS by rustls with the roots of Mozilla,
//! HTTP/1.1 by hyper. Nothing of them leaves this module.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::client::conn::http1;
use hyper::header::{HeaderName, HeaderValue};
use hyper_util::rt::TokioIo;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

use crate::pin;
use crate::settings::Settings;
use crate::url::{self, Target};

/// A call, ready to be made.
#[derive(Debug, Clone)]
pub(crate) struct Call {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub timeout: Duration,
    /// The largest answer, in bytes: the call's own, or `http.max_response`.
    pub max_response: usize,
    /// Optional SPKI SHA-256 fingerprint (`"sha256:<64 hex>"`) to trust instead of public CAs.
    pub pinned: Option<String>,
}

/// What the service answered.
#[derive(Debug, Clone)]
pub(crate) struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Why no answer came.
#[derive(Debug)]
pub(crate) enum Failure {
    /// The URL cannot be called: why, without the URL.
    Invalid(String),
    /// The pinned key cannot be used: why, without repeating the input.
    InvalidPin(String),
    /// The service showed another key than the pinned one: optional cause (`server key is …`).
    WrongKey(Option<String>),
    /// No connection, or one cut: the cause.
    Unreachable(String),
    /// Too slow: the limit that was reached.
    Slow(Duration),
    /// The answer is larger than the limit.
    TooLarge(usize),
}

/// Makes `call`: connects, sends, reads the answer, follows redirects up to the setting.
/// Returns the host the answer came from with it, for messages.
pub(crate) async fn make(call: Call, settings: Settings) -> (String, Result<Reply, Failure>) {
    let target = match url::parse(&call.url) {
        Ok(target) => target,
        Err(reason) => return (String::new(), Err(Failure::Invalid(reason.to_string()))),
    };
    let expected_pin = match pin::validate(call.pinned.as_deref(), target.tls) {
        Ok(expected) => expected,
        Err(reason) => return (String::new(), Err(Failure::InvalidPin(reason.to_string()))),
    };
    let host = target.authority.clone();
    let total = call.timeout;
    let shown = Arc::new(std::sync::Mutex::new(host.clone()));
    let followed = follow(call, target, expected_pin, settings, shown.clone());
    let result = match tokio::time::timeout(total, followed).await {
        Ok(result) => result,
        Err(_) => Err(Failure::Slow(total)),
    };
    let host = shown.lock().map(|h| h.clone()).unwrap_or(host);
    (host, result)
}

async fn follow(
    call: Call,
    mut target: Target,
    expected_pin: Option<[u8; 32]>,
    settings: Settings,
    host: Arc<std::sync::Mutex<String>>,
) -> Result<Reply, Failure> {
    let first = target.clone();
    let (mut method, mut body) = (call.method.clone(), call.body.clone());
    let mut redirects = 0;
    loop {
        let headers = carried(&call.headers, &first, &target);
        let hop_pin = if same_service(&first, &target) {
            expected_pin
        } else {
            None
        };
        let reply = exchange(
            &method,
            &target,
            &headers,
            body.clone(),
            hop_pin,
            settings,
            call.max_response,
        )
        .await?;
        let location = reply
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("location"))
            .map(|(_, value)| value.clone());
        match (reply.status, location) {
            (301 | 302 | 303 | 307 | 308, Some(location)) if redirects < settings.max_redirects => {
                redirects += 1;
                target = url::redirect(&target, &location).map_err(|_| {
                    Failure::Unreachable("a redirect to a URL it cannot call".into())
                })?;
                if let Ok(mut shown) = host.lock() {
                    *shown = target.authority.clone();
                }
                if matches!(reply.status, 301..=303) && method != "HEAD" {
                    method = "GET".into();
                    body = None;
                }
            }
            _ => return Ok(reply),
        }
    }
}

/// The headers a hop carries: all of the route's while the call stays with its service, over
/// the same or a safer scheme; once it leaves for another host or falls from `https` to
/// `http`, only `Accept` and `Content-Type`, so that no key follows it.
pub(crate) fn carried(
    headers: &[(String, String)],
    first: &Target,
    now: &Target,
) -> Vec<(String, String)> {
    let left = now.authority != first.authority || (first.tls && !now.tls);
    headers
        .iter()
        .filter(|(name, _)| {
            !left
                || name.eq_ignore_ascii_case("accept")
                || name.eq_ignore_ascii_case("content-type")
        })
        .cloned()
        .collect()
}

/// Whether `now` is still the same HTTPS service as `first`: same scheme (`https`),
/// same host (ignoring ASCII case), and same port. A pinned key never extends beyond it.
pub(crate) fn same_service(first: &Target, now: &Target) -> bool {
    first.tls && now.tls && first.host.eq_ignore_ascii_case(&now.host) && first.port == now.port
}

async fn exchange(
    method: &str,
    target: &Target,
    headers: &[(String, String)],
    body: Option<Vec<u8>>,
    pin: Option<[u8; 32]>,
    settings: Settings,
    max_response: usize,
) -> Result<Reply, Failure> {
    let request = build(method, target, headers, body)?;
    let connecting = async {
        let tcp = TcpStream::connect((target.host.as_str(), target.port))
            .await
            .map_err(|error| Failure::Unreachable(describe_io(&error)))?;
        let _ = tcp.set_nodelay(true);
        match target.tls {
            false => Ok(Connected::Plain(tcp)),
            true => {
                let name = ServerName::try_from(target.host.clone())
                    .map_err(|_| Failure::Unreachable("its host is not a valid name".into()))?;
                let config = match pin {
                    Some(expected) => pin::tls_config(crypto_provider(), expected),
                    None => tls_config(),
                };
                let tls = tokio_rustls::TlsConnector::from(config)
                    .connect(name, tcp)
                    .await
                    .map_err(|error| match pin::wrong_key(&error) {
                        Some(got) => {
                            Failure::WrongKey(Some(format!("server key is {}", pin::format(&got))))
                        }
                        None => Failure::Unreachable(describe_tls(&error)),
                    })?;
                Ok(Connected::Tls(Box::new(tls)))
            }
        }
    };
    let connected = match tokio::time::timeout(settings.connect_timeout, connecting).await {
        Ok(connected) => connected?,
        Err(_) => return Err(Failure::Slow(settings.connect_timeout)),
    };
    match connected {
        Connected::Plain(stream) => talk(stream, request, max_response).await,
        Connected::Tls(stream) => talk(*stream, request, max_response).await,
    }
}

enum Connected {
    Plain(TcpStream),
    Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
}

fn build(
    method: &str,
    target: &Target,
    headers: &[(String, String)],
    body: Option<Vec<u8>>,
) -> Result<hyper::Request<Full<Bytes>>, Failure> {
    let invalid = |what: String| Failure::Invalid(what);
    let mut builder = hyper::Request::builder()
        .method(method)
        .uri(target.path_and_query.as_str())
        .header(hyper::header::HOST, target.authority.as_str())
        .header(hyper::header::CONNECTION, "close");
    let has = |name: &str| headers.iter().any(|(n, _)| n.eq_ignore_ascii_case(name));
    if !has("user-agent") {
        builder = builder.header(
            hyper::header::USER_AGENT,
            concat!("balise/", env!("CARGO_PKG_VERSION")),
        );
    }
    if !has("accept") {
        builder = builder.header(hyper::header::ACCEPT, "*/*");
    }
    for (name, value) in headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| invalid(format!("the header `{name}` is not a valid name")))?;
        let value = HeaderValue::from_str(value)
            .map_err(|_| invalid(format!("the value of the header `{name}` is not valid")))?;
        builder = builder.header(name, value);
    }
    builder
        .body(Full::new(Bytes::from(body.unwrap_or_default())))
        .map_err(|_| invalid("the request is not valid".into()))
}

async fn talk<S>(
    stream: S,
    request: hyper::Request<Full<Bytes>>,
    max: usize,
) -> Result<Reply, Failure>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|error| Failure::Unreachable(describe_http(&error)))?;
    tokio::spawn(async move {
        let _ = connection.await;
    });
    let response = sender
        .send_request(request)
        .await
        .map_err(|error| Failure::Unreachable(describe_http(&error)))?;
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect();
    let declared: Option<usize> = response
        .headers()
        .get(hyper::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok());
    if declared.is_some_and(|length| length > max) {
        return Err(Failure::TooLarge(max));
    }
    let mut body = response.into_body();
    let mut bytes = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|error| Failure::Unreachable(describe_http(&error)))?;
        if let Some(data) = frame.data_ref() {
            if bytes.len() + data.len() > max {
                return Err(Failure::TooLarge(max));
            }
            bytes.extend_from_slice(data);
        }
    }
    Ok(Reply {
        status,
        headers,
        body: bytes,
    })
}

fn crypto_provider() -> Arc<CryptoProvider> {
    static PROVIDER: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    PROVIDER
        .get_or_init(|| Arc::new(rustls::crypto::ring::default_provider()))
        .clone()
}

fn tls_config() -> Arc<ClientConfig> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let mut roots = RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let config = ClientConfig::builder_with_provider(crypto_provider())
                .with_safe_default_protocol_versions()
                .expect("ring supports the default protocol versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
            Arc::new(config)
        })
        .clone()
}

fn describe_io(error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::ConnectionRefused => "the connection was refused".into(),
        std::io::ErrorKind::NotFound => "the name does not resolve".into(),
        _ => lowercase(error.to_string()),
    }
}

fn describe_tls(error: &std::io::Error) -> String {
    format!("the TLS handshake failed: {}", lowercase(error.to_string()))
}

fn describe_http(error: &hyper::Error) -> String {
    match error.is_incomplete_message() || error.is_closed() {
        true => "the connection was closed before the answer".into(),
        false => "the answer is not valid HTTP".into(),
    }
}

fn lowercase(text: String) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => text,
    }
}
