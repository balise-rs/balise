//! `Http`, the handler parameter, the request it builds and the answer it gives.

use std::panic::Location;
use std::time::Duration;

use balise_core::error::Error;
use balise_core::error_codes::{
    UPS0001, UPS0002, UPS0003, UPS0004, UPS0005, UPS0006, UPS0007, UPS0009, UPS0011, UPS0012,
    UPS0013, UPS0014, UPS0015,
};
use balise_core::handler::{FromRequest, Request};
use balise_core::input::{Upstream, read_upstream};
use balise_core::output::OutputValue;
use balise_core::task::FromTask;
use balise_core::watch;
use http_body_util::BodyExt;

use crate::client::{self, Call, Failure, Head, Reply, StreamFailure};
use crate::settings::{Settings, settings, show_duration, show_size};
use crate::sse::{Event, Parser};
use crate::url;

/// Calls another service: a handler or task parameter, `http: Http`.
///
/// ```ignore
/// #[derive(Input)]
/// pub struct Rates {
///     pub base: String,
///     pub rates: Map<f64>,
/// }
///
/// #[get("/rates")]
/// async fn rates(http: Http) -> Result<Json<Rates>> {
///     let rates: Rates = http
///         .get("https://api.frankfurter.dev/v1/latest")
///         .query("base", "EUR")
///         .json()
///         .await?;
///     Ok(Json(rates))
/// }
/// ```
///
/// The answer is read as an `Input`: its types, not its rules, and the fields it does not
/// declare are ignored. An answer whose root is a list is a `Vec<Rates>`, and one whose shape
/// the app does not know, or that varies, is a `JsonValue`: `answer["data"][0].as_str()`.
/// A body that may be empty or `null` is an `Option` of one of these: `Option<Rates>`.
/// A service that fails is an error with a code, `502` (`UPS0001`,
/// `UPS0002`, `UPS0004`, `UPS0005`, `UPS0006`, `UPS0009`, `UPS0011`, `UPS0013`, `UPS0015`),
/// `504` (`UPS0003`, `UPS0014`) or `500` (`UPS0007`, `UPS0012`), so `?` answers it; in production the body is the generic one
/// and the code is in the logs. A call has `http.timeout` (10 s), and a test never reaches
/// the network: `app.fake_http(url)`. A service with its own certificate is trusted per call
/// with `.pinned("sha256:…")`. A redirect is not followed unless `http.max_redirects` says so
/// (0 by default). A service that streams server-sent events is read one event at a time with
/// [`.events()`](HttpRequest::events).
#[doc(alias(
    "http_client",
    "client",
    "fetch",
    "reqwest",
    "api_key",
    "upstream",
    "request",
    "service",
    "webhook",
    "curl"
))]
#[derive(Debug, Clone)]
pub struct Http {
    _private: (),
}

impl Http {
    pub(crate) fn new() -> Http {
        Http { _private: () }
    }

    /// A `GET` of `url`: `https://api.example.com/v1/rates`. Redirects are followed only with
    /// `http.max_redirects`, 0 by default.
    pub fn get(&self, url: &str) -> HttpRequest {
        HttpRequest::new("GET", url)
    }

    /// A `POST` to `url`; its body is `.body(&value)`.
    pub fn post(&self, url: &str) -> HttpRequest {
        HttpRequest::new("POST", url)
    }

    /// A `PUT` to `url`.
    pub fn put(&self, url: &str) -> HttpRequest {
        HttpRequest::new("PUT", url)
    }

    /// A `PATCH` of `url`.
    pub fn patch(&self, url: &str) -> HttpRequest {
        HttpRequest::new("PATCH", url)
    }

    /// A `DELETE` of `url`.
    pub fn delete(&self, url: &str) -> HttpRequest {
        HttpRequest::new("DELETE", url)
    }
}

impl FromRequest for Http {
    async fn from_request(_request: &mut Request) -> Result<Http, Error> {
        Ok(Http::new())
    }
}

impl FromTask for Http {
    async fn from_task() -> Result<Http, Error> {
        Ok(Http::new())
    }
}

#[cfg(feature = "dev")]
impl balise_core::describe::DescribeParam for Http {
    fn describe(route: &mut balise_core::describe::RouteBuilder) {
        route.param(balise_core::describe::Place::Service, "Http", None);
        for (status, code) in [
            (502, UPS0001),
            (502, UPS0002),
            (504, UPS0003),
            (502, UPS0004),
            (502, UPS0005),
            (502, UPS0006),
            (502, UPS0009),
            (502, UPS0011),
            (500, UPS0007),
            (500, UPS0012),
            (502, UPS0013),
            (504, UPS0014),
            (502, UPS0015),
        ] {
            route.raises(status, code, "Http");
        }
    }
}

/// A call to another service, being built: `http.get(url).query(…).bearer(…).json().await?`.
#[derive(Debug, Clone)]
pub struct HttpRequest {
    method: &'static str,
    url: String,
    query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
    body: Option<Vec<u8>>,
    timeout: Option<Duration>,
    max_size: Option<usize>,
    pinned: Option<String>,
    last_event_id: Option<String>,
    idle_timeout: Option<Duration>,
    max_event: Option<usize>,
}

impl HttpRequest {
    fn new(method: &'static str, url: &str) -> HttpRequest {
        HttpRequest {
            method,
            url: url.to_string(),
            query: Vec::new(),
            headers: Vec::new(),
            body: None,
            timeout: None,
            max_size: None,
            pinned: None,
            last_event_id: None,
            idle_timeout: None,
            max_event: None,
        }
    }

    /// Adds `name=value` to the query string, encoded: `.query("base", "EUR")`.
    pub fn query(mut self, name: &str, value: impl ToString) -> HttpRequest {
        self.query.push((name.to_string(), value.to_string()));
        self
    }

    /// Adds a header: `.header("X-Api-Key", key)`. The value is never logged.
    pub fn header(mut self, name: &str, value: impl ToString) -> HttpRequest {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    /// Sends the key or token as `Authorization: Bearer …`. Read it from a setting, never
    /// write it in the code.
    #[doc(alias("api_key", "token", "authorization", "credentials"))]
    pub fn bearer(self, token: &str) -> HttpRequest {
        self.header("Authorization", format!("Bearer {token}"))
    }

    /// Sends `body` as JSON: an `Output` or a value of one, such as a `Vec` of them.
    #[track_caller]
    pub fn body(mut self, body: &impl OutputValue) -> HttpRequest {
        let _guard = watch::enter(
            watch::Call::Named("HttpRequest::body"),
            Some(Location::caller()),
        );
        let mut text = String::new();
        body.write_json(&mut text);
        self.body = Some(text.into_bytes());
        self.header("Content-Type", "application/json")
    }

    /// Gives this call `limit` instead of `http.timeout`, redirects and answer included. For
    /// [`events`](Self::events), it bounds opening the stream only: see
    /// [`idle_timeout`](Self::idle_timeout).
    pub fn timeout(mut self, limit: Duration) -> HttpRequest {
        self.timeout = Some(limit);
        self
    }

    /// Gives this call `bytes` as the largest answer instead of `http.max_response`, larger
    /// or smaller: `.max_size(8 * 1024 * 1024)`. A larger answer is `UPS0006`. It applies to
    /// the calls that read a whole answer, not to [`events`](Self::events), which has no total
    /// size: see [`max_event`](Self::max_event).
    #[doc(alias("limit", "max_response", "size", "cap"))]
    pub fn max_size(mut self, bytes: usize) -> HttpRequest {
        self.max_size = Some(bytes);
        self
    }

    /// Trusts the service by the SHA-256 fingerprint of its public key (SPKI) instead of the
    /// public certificate authorities: `.pinned("sha256:<64 hex>")`.
    ///
    /// Only the leaf certificate's public key is checked (its name, dates and issuer are
    /// ignored), so a service reached by IP address or a certificate renewed with the same key
    /// keeps working. Compute the digest of a PEM certificate with:
    /// `openssl x509 -in cert.pem -pubkey -noout | openssl pkey -pubin -outform der | openssl dgst -sha256`.
    /// Requires an `https://` URL (`UPS0012` for an `http://` URL or a malformed fingerprint).
    /// If the service shows another key, TLS fails before any request byte is sent (`502`
    /// `UPS0011`), distinct from `UPS0001` (unreachable). Redirects to another host or port
    /// never inherit the pin.
    ///
    /// ```ignore
    /// let status: Status = http
    ///     .get(&url)
    ///     .pinned(&fingerprint)
    ///     .json()
    ///     .await
    ///     .map_err(|err| match err.code() {
    ///         "UPS0011" => AgentError::KeyChanged.into(),
    ///         "UPS0001" => AgentError::Unreachable.into(),
    ///         _ => err,
    ///     })?;
    /// ```
    #[doc(alias("fingerprint", "tls", "certificate", "self_signed", "spki", "trust"))]
    pub fn pinned(mut self, fingerprint: &str) -> HttpRequest {
        self.pinned = Some(fingerprint.to_string());
        self
    }

    /// Asks [`events`](Self::events) for what follows the event `id`, sent as
    /// `Last-Event-ID`: after a cut, pass the `events.last_event_id()` of the stream. An empty
    /// `id` sends nothing, and the other calls ignore it. As any header but `Accept` and
    /// `Content-Type`, it does not follow a redirect to another host.
    #[doc(alias("resume", "after", "cursor", "sse"))]
    pub fn last_event_id(mut self, id: &str) -> HttpRequest {
        self.last_event_id = Some(id.to_string()).filter(|id| !id.is_empty());
        self
    }

    /// Lets the stream of [`events`](Self::events) stay silent for `limit` instead of
    /// `http.idle_timeout` (60 s); a longer silence is `UPS0014`. The other calls ignore it:
    /// they have [`timeout`](Self::timeout).
    #[doc(alias("heartbeat", "keepalive", "silence", "read_timeout"))]
    pub fn idle_timeout(mut self, limit: Duration) -> HttpRequest {
        self.idle_timeout = Some(limit);
        self
    }

    /// Lets one event of [`events`](Self::events) hold `bytes` of data instead of
    /// `http.max_event` (1 MB); a larger one is `UPS0015`. The other calls ignore it: they have
    /// [`max_size`](Self::max_size).
    pub fn max_event(mut self, bytes: usize) -> HttpRequest {
        self.max_event = Some(bytes);
        self
    }

    /// Opens a stream of server-sent events and gives them one by one, as the service sends
    /// them. It returns once the service has answered `200` with `text/event-stream`, within
    /// `http.timeout`; the stream then has no total time nor size, only a longest silence
    /// ([`idle_timeout`](Self::idle_timeout)) and a largest event
    /// ([`max_event`](Self::max_event)). Dropping the [`HttpEvents`] closes the connection.
    ///
    /// ```ignore
    /// #[derive(Input)]
    /// pub struct Metric {
    ///     pub cpu: f64,
    /// }
    ///
    /// let mut events = http.get(&url).bearer(&key).events().await?;
    /// while let Some(event) = events.next().await? {
    ///     if event.name() == "metric" {
    ///         let metric: Metric = event.json()?;
    ///     }
    /// }
    /// ```
    ///
    /// Refused to open: `UPS0005` (`401`, `403`), `UPS0009` (`3xx`), `UPS0002` (any other
    /// status, `429` too), and the errors of an unreachable service. Once open, `next()` tells
    /// a normal end, `Ok(None)`, from a cut, `UPS0013`. Balise never reconnects: call again
    /// with [`last_event_id`](Self::last_event_id). A route is bound by `limits.timeout`, so a
    /// stream that lasts is read in a `balise::spawn` task.
    #[doc(alias("sse", "stream", "event_source", "subscribe"))]
    pub async fn events(mut self) -> Result<HttpEvents, Error> {
        let settings = settings();
        for (name, value) in [
            ("Accept", "text/event-stream"),
            ("Cache-Control", "no-cache"),
        ] {
            if !self.has_header(name) {
                self = self.header(name, value);
            }
        }
        if let Some(id) = self.last_event_id.clone() {
            self = self.header("Last-Event-ID", id);
        }
        let idle_timeout = self.idle_timeout.unwrap_or(settings.idle_timeout);
        let parser = Parser::new(
            self.last_event_id.take(),
            self.max_event.unwrap_or(settings.max_event),
        );
        let call = self.into_call(settings);
        if settings.environment == balise_core::config::Environment::Test {
            #[cfg(feature = "test")]
            {
                let (host, result) = crate::testing::open_stream(call).await?;
                let opened = result.map_err(|failure| failed(&host, failure))?;
                accepted(&host, opened.status, &opened.headers)?;
                let source = Source::Fake {
                    body: Some(opened.body.into()),
                    ending: opened.ending,
                };
                return Ok(HttpEvents::new(
                    host,
                    opened.headers,
                    source,
                    parser,
                    idle_timeout,
                ));
            }
            // A test never reaches the network, even built without the fakes.
            #[cfg(not(feature = "test"))]
            return Err(no_fakes(call));
        }
        let (host, result) = client::open_stream(call, settings).await;
        let head = result.map_err(|failure| failed(&host, failure))?;
        accepted(&host, head.status, &head.headers)?;
        Ok(HttpEvents::live(host, head, parser, idle_timeout))
    }

    fn has_header(&self, name: &str) -> bool {
        self.headers
            .iter()
            .any(|(known, _)| known.eq_ignore_ascii_case(name))
    }

    fn into_call(self, settings: Settings) -> Call {
        Call {
            method: self.method.to_string(),
            url: url::with_query(&self.url, &self.query),
            headers: self.headers,
            body: self.body,
            timeout: self.timeout.unwrap_or(settings.timeout),
            max_response: self.max_size.unwrap_or(settings.max_response),
            pinned: self.pinned,
        }
    }

    /// Makes the call and gives the answer whatever its status: the route reads
    /// `response.status()` itself. A service that cannot be reached, is too slow or answers
    /// too much is an error.
    ///
    /// To have both the raw answer and its typed fields, `send()` once, then
    /// `response.text()?` and `response.json::<Rates>()?`: both borrow the response. A field
    /// `Rates` does not declare is still ignored, and a status that is not a success is an
    /// error for both. [`HttpRequest::json`] asks for JSON with `Accept: application/json` and
    /// `send()` does not: add `.header("Accept", "application/json")` for a service that
    /// chooses its format by it.
    pub async fn send(self) -> Result<HttpResponse, Error> {
        let settings = settings();
        let call = self.into_call(settings);
        if settings.environment == balise_core::config::Environment::Test {
            #[cfg(feature = "test")]
            {
                let (host, result) = crate::testing::answer(call, settings).await?;
                return outcome(host, result);
            }
            // A test never reaches the network, even built without the fakes.
            #[cfg(not(feature = "test"))]
            return Err(no_fakes(call));
        }
        let (host, result) = client::make(call, settings).await;
        outcome(host, result)
    }

    /// Makes the call and reads the answer as `T`, an `Input`, a `Vec` of them, or a
    /// `JsonValue`: `let rates: Rates = …`. Its types are checked, not its rules, and a field
    /// `T` does not declare is ignored. An `Option` of one of them is `None` for an empty body
    /// or a `null`. An answer that is not a success is an error, see [`HttpResponse::json`].
    /// For both the text and the JSON of one call, see [`HttpRequest::send`].
    // Not an `async fn`, which would not take the caller's line.
    #[track_caller]
    pub fn json<T: Upstream>(mut self) -> impl Future<Output = Result<T, Error>> {
        let at = Location::caller();
        async move {
            if !self.has_header("accept") {
                self = self.header("Accept", "application/json");
            }
            let response = self.send().await?;
            let _guard = watch::enter(watch::Call::Named("Http::json"), Some(at));
            response.json()
        }
    }

    /// Makes the call and gives the answer as text. An answer that is not a success is an
    /// error, see [`HttpResponse::text`]. For both the text and the JSON of one call, see
    /// [`HttpRequest::send`].
    pub async fn text(self) -> Result<String, Error> {
        self.send().await?.text()
    }

    /// Makes the call and gives the answer as it is, for an image or a PDF: keep it with
    /// `StoredFile::from_bytes`. A status that is not a success is an error, as for `text`.
    #[doc(alias("download", "binary", "image", "photo", "file", "blob"))]
    pub async fn bytes(self) -> Result<Vec<u8>, Error> {
        self.send().await?.bytes()
    }
}

/// What a service answered, whatever its status.
#[derive(Debug, Clone)]
pub struct HttpResponse {
    host: String,
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResponse {
    /// The status: `200`.
    pub fn status(&self) -> u16 {
        self.status
    }

    /// Whether the status is a success, `2xx`.
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// A header of the answer, by name, whatever its case: `response.header("retry-after")`.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The answer as `T`, an `Input`, a `Vec` of them (an answer whose root is a list), or a
    /// `JsonValue` (any root): its types are checked, not its rules, and a field `T` does not
    /// declare is ignored. A status that is not a success is `UPS0005` for `401` and `403`,
    /// `UPS0009` for a `3xx`, else `UPS0002`; an answer `T` cannot read is `UPS0004`.
    ///
    /// An empty body, a `204` included, is read only as an `Option`: `Option<Rates>` is `None`
    /// for an empty body (no byte, or only whitespace) or a `null`, and `Some` otherwise.
    #[track_caller]
    pub fn json<T: Upstream>(&self) -> Result<T, Error> {
        let _guard = watch::enter(
            watch::Call::Named("HttpResponse::json"),
            Some(Location::caller()),
        );
        self.succeeded()?;
        read_upstream(&self.body)
            .map_err(|cause| Error::coded(502, UPS0004, &[("host", &self.host), ("cause", &cause)]))
    }

    /// The answer as text. A status that is not a success is an error as for
    /// [`json`](Self::json).
    pub fn text(&self) -> Result<String, Error> {
        self.succeeded()?;
        String::from_utf8(self.body.clone()).map_err(|_| {
            Error::coded(
                502,
                UPS0004,
                &[("host", &self.host), ("cause", "the answer is not text")],
            )
        })
    }

    /// The answer as it is, bytes. A status that is not a success is an error as for
    /// [`json`](Self::json).
    #[doc(alias("download", "binary", "image", "photo", "file", "blob"))]
    pub fn bytes(&self) -> Result<Vec<u8>, Error> {
        self.succeeded()?;
        Ok(self.body.clone())
    }

    /// The type the service says the answer has, without its parameters and in lower case:
    /// `image/jpeg`. It is a claim: `StoredFile::from_bytes` checks the content itself.
    pub fn content_type(&self) -> Option<String> {
        let value = self.header("content-type")?;
        Some(
            value
                .split(';')
                .next()
                .unwrap_or(value)
                .trim()
                .to_ascii_lowercase(),
        )
    }

    fn succeeded(&self) -> Result<(), Error> {
        match self.status {
            200..=299 => Ok(()),
            _ => Err(refused(&self.host, self.status)),
        }
    }
}

/// The error of a status that does not give what was asked.
fn refused(host: &str, status: u16) -> Error {
    let code = match status {
        401 | 403 => UPS0005,
        300..=399 => UPS0009,
        _ => UPS0002,
    };
    Error::coded(
        502,
        code,
        &[("host", host), ("status", &status.to_string())],
    )
}

/// Whether the answer to `.events()` opens a stream.
fn accepted(host: &str, status: u16, headers: &[(String, String)]) -> Result<(), Error> {
    if status != 200 {
        return Err(refused(host, status));
    }
    let is_stream = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .and_then(|(_, value)| value.split(';').next())
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("text/event-stream"));
    match is_stream {
        true => Ok(()),
        false => Err(unreadable(host, "the answer is not `text/event-stream`")),
    }
}

fn unreadable(host: &str, cause: &str) -> Error {
    Error::coded(502, UPS0004, &[("host", host), ("cause", cause)])
}

/// A stream of server-sent events being read: [`HttpRequest::events`]. Dropping it closes the
/// connection.
pub struct HttpEvents {
    host: String,
    headers: Vec<(String, String)>,
    /// Gone once the stream ended or failed.
    source: Option<Source>,
    parser: Parser,
    idle_timeout: Duration,
}

/// Where the bytes of a stream come from.
enum Source {
    Live(Box<Head>),
    /// What a fake service sends, then how it stops.
    #[cfg(feature = "test")]
    Fake {
        body: Option<bytes::Bytes>,
        ending: crate::testing::Ending,
    },
}

impl std::fmt::Debug for HttpEvents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpEvents")
            .field("host", &self.host)
            .field("open", &self.source.is_some())
            .finish_non_exhaustive()
    }
}

impl HttpEvents {
    fn new(
        host: String,
        headers: Vec<(String, String)>,
        source: Source,
        parser: Parser,
        idle_timeout: Duration,
    ) -> HttpEvents {
        HttpEvents {
            host,
            headers,
            source: Some(source),
            parser,
            idle_timeout,
        }
    }

    fn live(host: String, head: Head, parser: Parser, idle_timeout: Duration) -> HttpEvents {
        let headers = head.headers.clone();
        let source = Source::Live(Box::new(head));
        HttpEvents::new(host, headers, source, parser, idle_timeout)
    }

    /// The next event, as soon as it has arrived whole; `None` once the service has ended the
    /// stream. A cut is `UPS0013`, a silence longer than
    /// [`idle_timeout`](HttpRequest::idle_timeout) `UPS0014`, an event over
    /// [`max_event`](HttpRequest::max_event) `UPS0015`, text that is not UTF-8 `UPS0004`.
    /// After the end or an error, the connection is closed and it returns `None`.
    pub async fn next(&mut self) -> Result<Option<HttpEvent>, Error> {
        let next = self.read().await;
        if !matches!(next, Ok(Some(_))) {
            self.source = None;
        }
        match next {
            Ok(event) => Ok(event.map(|event| HttpEvent {
                host: self.host.clone(),
                event,
            })),
            Err(failure) => Err(self.broken(failure)),
        }
    }

    async fn read(&mut self) -> Result<Option<Event>, StreamFailure> {
        // The silence is measured from the last byte, not from the last frame.
        let mut quiet = tokio::time::Instant::now();
        loop {
            let Some(source) = &mut self.source else {
                return Ok(None);
            };
            if let Some(event) = self.parser.next()? {
                return Ok(Some(event));
            }
            match source {
                Source::Live(head) => {
                    let left = self.idle_timeout.saturating_sub(quiet.elapsed());
                    let frame = tokio::time::timeout(left, head.body.frame())
                        .await
                        .map_err(|_| StreamFailure::Idle(self.idle_timeout))?;
                    let Some(frame) = frame else {
                        return Ok(None);
                    };
                    let frame =
                        frame.map_err(|error| StreamFailure::Cut(client::describe_cut(&error)))?;
                    if let Ok(data) = frame.into_data()
                        && !data.is_empty()
                    {
                        self.parser.feed(data);
                        quiet = tokio::time::Instant::now();
                    }
                }
                #[cfg(feature = "test")]
                Source::Fake { body, ending } => match body.take() {
                    Some(body) => self.parser.feed(body),
                    None => {
                        return match ending {
                            crate::testing::Ending::End => Ok(None),
                            crate::testing::Ending::Cut => {
                                Err(StreamFailure::Cut("a test cut it".into()))
                            }
                            crate::testing::Ending::Silent => {
                                Err(StreamFailure::Idle(self.idle_timeout))
                            }
                        };
                    }
                },
            }
        }
    }

    fn broken(&self, failure: StreamFailure) -> Error {
        let host = &self.host;
        match failure {
            StreamFailure::Cut(cause) => {
                Error::coded(502, UPS0013, &[("host", host), ("cause", &cause)])
            }
            StreamFailure::Idle(limit) => Error::coded(
                504,
                UPS0014,
                &[("host", host), ("limit", &show_duration(limit))],
            ),
            StreamFailure::TooLarge(limit) => Error::coded(
                502,
                UPS0015,
                &[("host", host), ("limit", &show_size(limit))],
            ),
            StreamFailure::InvalidUtf8 => unreadable(host, "the stream is not UTF-8 text"),
        }
    }

    /// The id to resume after, for [`HttpRequest::last_event_id`]: that of the last event
    /// received, or of the last one that had an id; the one the stream was opened with until
    /// then. An empty `id:` of the service forgets it.
    pub fn last_event_id(&self) -> Option<&str> {
        self.parser.last_id.as_deref()
    }

    /// How long the service asks to wait before opening the stream again, its last `retry:`,
    /// if it sent one.
    pub fn retry(&self) -> Option<Duration> {
        self.parser.retry
    }

    /// A header of the answer that opened the stream, by name, whatever its case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// One server-sent event: [`HttpEvents::next`].
#[derive(Debug, Clone)]
pub struct HttpEvent {
    host: String,
    event: Event,
}

impl HttpEvent {
    /// What kind of event it is, its `event:` line; `"message"` when it has none.
    #[doc(alias("event", "kind", "type"))]
    pub fn name(&self) -> &str {
        &self.event.name
    }

    /// The `id:` of this event, if it has one. To resume, prefer
    /// [`HttpEvents::last_event_id`], which keeps the last id over events without one.
    #[doc(alias("identifier", "last_event_id"))]
    pub fn id(&self) -> Option<&str> {
        self.event.id.as_deref()
    }

    /// What it carries, its `data:` lines joined by `\n`.
    #[doc(alias("text", "body", "content", "payload"))]
    pub fn data(&self) -> &str {
        &self.event.data
    }

    /// The data read as JSON into `T`, an `Input`, a `Vec` of them, a `JsonValue` or an
    /// `Option` of one of them, as [`HttpResponse::json`] reads an answer: `502` `UPS0004` if `T` cannot read it.
    #[track_caller]
    pub fn json<T: Upstream>(&self) -> Result<T, Error> {
        let _guard = watch::enter(
            watch::Call::Named("HttpEvent::json"),
            Some(Location::caller()),
        );
        read_upstream(self.event.data.as_bytes()).map_err(|cause| unreadable(&self.host, &cause))
    }
}

/// The error of a call made in a test built without the fakes.
#[cfg(not(feature = "test"))]
fn no_fakes(call: Call) -> Error {
    match url::parse(&call.url) {
        Ok(target) => {
            if let Err(reason) = crate::pin::validate(call.pinned.as_deref(), target.tls) {
                return failed("", Failure::InvalidPin(reason.into()));
            }
            Error::coded(
                500,
                balise_core::error_codes::UPS0008,
                &[
                    ("method", &call.method),
                    ("target", &target.without_query()),
                    ("detail", ""),
                ],
            )
        }
        Err(reason) => failed("", Failure::Invalid(reason.into())),
    }
}

/// The answer, or the error that says why there is none.
pub(crate) fn outcome(host: String, result: Result<Reply, Failure>) -> Result<HttpResponse, Error> {
    match result {
        Ok(reply) => Ok(HttpResponse {
            host,
            status: reply.status,
            headers: reply.headers,
            body: reply.body,
        }),
        Err(failure) => Err(failed(&host, failure)),
    }
}

/// Why `host` gave no answer, as an error.
fn failed(host: &str, failure: Failure) -> Error {
    match failure {
        Failure::Invalid(reason) => Error::coded(500, UPS0007, &[("reason", &reason)]),
        Failure::InvalidPin(reason) => Error::coded(500, UPS0012, &[("reason", &reason)]),
        Failure::WrongKey(cause) => {
            let error = Error::coded(502, UPS0011, &[("host", host)]);
            match cause {
                Some(cause) => error.with_cause(cause),
                None => error,
            }
        }
        Failure::Unreachable(cause) => {
            Error::coded(502, UPS0001, &[("host", host), ("cause", &cause)])
        }
        Failure::Slow(limit) => Error::coded(
            504,
            UPS0003,
            &[("host", host), ("limit", &show_duration(limit))],
        ),
        Failure::TooLarge(limit) => Error::coded(
            502,
            UPS0006,
            &[("host", host), ("limit", &show_size(limit))],
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use crate::settings;

    const HTTP: Http = Http { _private: () };

    /// A service on this machine that answers each connection with `answers[i]` as written,
    /// and keeps what it received.
    async fn service(
        answers: Vec<impl AsRef<[u8]> + Send + 'static>,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let received = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = received.clone();
        tokio::spawn(async move {
            for answer in answers {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut buffer = [0u8; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = stream.read(&mut buffer).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..n]);
                }
                kept.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&request).into_owned());
                if answer.as_ref() == b"hang" {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    continue;
                }
                stream.write_all(answer.as_ref()).await.unwrap();
                let _ = stream.shutdown().await;
            }
        });
        (base, received)
    }

    #[tokio::test]
    async fn a_success_is_read_as_text_and_the_request_is_well_formed() {
        let (base, received) = service(vec![
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nX-Rate: 3\r\n\r\nhello",
        ])
        .await;
        let response = HTTP
            .get(&format!("{base}/v1/latest?x=1"))
            .query("base", "E U")
            .bearer("secret")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.header("x-rate"), Some("3"));
        assert_eq!(response.text().unwrap(), "hello");
        let request = received.lock().unwrap()[0].to_ascii_lowercase();
        assert!(
            request.starts_with("get /v1/latest?x=1&base=e%20u http/1.1"),
            "{request}"
        );
        assert!(
            request.contains("authorization: bearer secret"),
            "{request}"
        );
        assert!(request.contains("user-agent: balise/"), "{request}");
    }

    #[tokio::test]
    async fn a_status_that_is_not_a_success_is_returned_by_send_and_an_error_by_text() {
        let answer = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n";
        let (base, _) = service(vec![
            answer,
            answer,
            "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n",
        ])
        .await;
        let url = format!("{base}/x");
        let response = HTTP.get(&url).send().await.unwrap();
        assert_eq!((response.status(), response.is_success()), (503, false));
        let error = HTTP.get(&url).text().await.unwrap_err();
        assert_eq!((error.status(), error.code()), (502, "UPS0002"));
        assert!(error.message().contains("answered 503"));
        let error = HTTP.get(&url).text().await.unwrap_err();
        assert_eq!((error.status(), error.code()), (502, "UPS0005"));
    }

    #[tokio::test]
    async fn a_redirect_that_is_not_followed_is_ups0009_whatever_its_status() {
        let (base, _) = service(vec![
            "HTTP/1.1 302 Found\r\nLocation: /elsewhere\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 301 Moved Permanently\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\n\r\n",
        ])
        .await;
        let url = format!("{base}/x");
        for status in [302, 301, 304] {
            let error = HTTP.get(&url).bytes().await.unwrap_err();
            assert_eq!((error.status(), error.code()), (502, "UPS0009"));
            assert!(
                error.message().contains(&format!("answered {status}")),
                "{}",
                error.message()
            );
            assert!(
                balise_core::error_codes::UPS0009
                    .fix()
                    .contains("http.max_redirects")
            );
        }
    }

    #[tokio::test]
    async fn a_service_that_is_down_is_unreachable() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/x", listener.local_addr().unwrap());
        drop(listener);
        let error = HTTP.get(&url).text().await.unwrap_err();
        assert_eq!((error.status(), error.code()), (502, "UPS0001"));
        assert!(error.message().contains("refused"), "{}", error.message());
    }

    #[tokio::test]
    async fn a_service_that_does_not_answer_in_time_is_a_504() {
        let (base, _) = service(vec!["hang"]).await;
        let error = HTTP
            .get(&format!("{base}/x"))
            .timeout(Duration::from_millis(100))
            .text()
            .await
            .unwrap_err();
        assert_eq!((error.status(), error.code()), (504, "UPS0003"));
        assert!(error.message().contains("100ms"), "{}", error.message());
    }

    #[tokio::test]
    async fn an_answer_over_the_limit_is_cut_off() {
        let big = Box::leak(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                6 * 1024 * 1024,
                "a".repeat(6 * 1024 * 1024)
            )
            .into_boxed_str(),
        );
        let (base, _) = service(vec![big]).await;
        let error = HTTP.get(&format!("{base}/x")).text().await.unwrap_err();
        assert_eq!((error.status(), error.code()), (502, "UPS0006"));
        assert!(error.message().contains("5MB"), "{}", error.message());
    }

    #[tokio::test]
    async fn bytes_are_given_as_they_are_and_a_call_has_its_own_limit() {
        let mut answer =
            b"HTTP/1.1 200 OK\r\nContent-Type: Image/JPEG; q=1\r\nContent-Length: 6\r\n\r\n"
                .to_vec();
        answer.extend_from_slice(&[0xff, 0xd8, 0xff, 0x00, 0xfe, 0x80]);
        let (base, _) = service(vec![answer.clone(), answer.clone(), answer]).await;
        let url = format!("{base}/x");
        let response = HTTP.get(&url).send().await.unwrap();
        assert_eq!(response.content_type().as_deref(), Some("image/jpeg"));
        assert_eq!(
            response.bytes().unwrap(),
            vec![0xff, 0xd8, 0xff, 0x00, 0xfe, 0x80]
        );
        assert_eq!(HTTP.get(&url).max_size(6).bytes().await.unwrap().len(), 6);
        let error = HTTP.get(&url).max_size(5).bytes().await.unwrap_err();
        assert_eq!((error.status(), error.code()), (502, "UPS0006"));
        assert!(error.message().contains("5B"), "{}", error.message());
    }

    #[tokio::test]
    async fn a_url_that_cannot_be_called_is_a_500_that_does_not_repeat_it() {
        let error = HTTP
            .get("ftp://secret-host/x?key=abc")
            .text()
            .await
            .unwrap_err();
        assert_eq!((error.status(), error.code()), (500, "UPS0007"));
        assert!(!error.message().contains("abc"));
    }

    #[tokio::test]
    async fn a_redirect_is_followed_only_up_to_the_setting_and_a_key_stays_with_its_service() {
        let (other, received_by_other) =
            service(vec!["HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"]).await;
        let redirect: &'static str = Box::leak(
            format!("HTTP/1.1 302 Found\r\nLocation: {other}/there\r\nContent-Length: 0\r\n\r\n")
                .into_boxed_str(),
        );
        let (base, _) = service(vec![redirect, redirect]).await;
        let call = || Call {
            method: "GET".into(),
            url: format!("{base}/x"),
            headers: vec![
                ("Authorization".into(), "Bearer k".into()),
                ("X-Api-Key".into(), "k".into()),
                ("Accept".into(), "application/json".into()),
            ],
            body: None,
            timeout: Duration::from_secs(5),
            max_response: settings::settings().max_response,
            pinned: None,
        };
        let none = settings::settings();
        let (_, answer) = client::make(call(), none).await;
        assert_eq!(answer.unwrap().status, 302);
        let following = settings::Settings {
            max_redirects: 1,
            ..none
        };
        let (host, answer) = client::make(call(), following).await;
        assert_eq!(answer.unwrap().status, 200);
        assert_eq!(host, other.trim_start_matches("http://"));
        let request = received_by_other.lock().unwrap()[0].to_ascii_lowercase();
        assert!(request.starts_with("get /there"), "{request}");
        assert!(!request.contains("authorization"), "{request}");
        assert!(!request.contains("x-api-key"), "{request}");
        assert!(request.contains("accept: application/json"), "{request}");
    }

    #[test]
    fn a_hop_carries_every_header_only_while_it_stays_with_its_service_over_a_safe_scheme() {
        let headers = vec![
            ("X-Api-Key".to_string(), "k".to_string()),
            ("Cookie".to_string(), "a=b".to_string()),
            ("accept".to_string(), "application/json".to_string()),
            ("Content-Type".to_string(), "application/json".to_string()),
        ];
        let names = |kept: Vec<(String, String)>| -> Vec<String> {
            kept.into_iter().map(|(name, _)| name).collect()
        };
        let secure = url::parse("https://a.example/x").unwrap();
        let same = url::parse("https://a.example/y").unwrap();
        assert_eq!(names(client::carried(&headers, &secure, &same)).len(), 4);
        let other = url::parse("https://b.example/y").unwrap();
        assert_eq!(
            names(client::carried(&headers, &secure, &other)),
            ["accept", "Content-Type"]
        );
        // The same host, but from `https` to `http`.
        let downgraded = url::parse("http://a.example/y").unwrap();
        assert_eq!(
            names(client::carried(&headers, &secure, &downgraded)),
            ["accept", "Content-Type"]
        );
        // From `http` to `https` of the same host keeps them.
        let plain = url::parse("http://a.example/x").unwrap();
        assert_eq!(names(client::carried(&headers, &plain, &same)).len(), 4);
    }

    #[test]
    fn same_service_limits_pin_inheritance_to_same_https_host_and_port() {
        let a = url::parse("https://Agent.Local:8443/status").unwrap();
        let same_case = url::parse("https://agent.local:8443/v2/status").unwrap();
        let other_port = url::parse("https://agent.local:9443/status").unwrap();
        let other_host = url::parse("https://other.local:8443/status").unwrap();
        let downgraded = url::parse("http://agent.local:8443/status").unwrap();
        assert!(client::same_service(&a, &same_case));
        assert!(!client::same_service(&a, &other_port));
        assert!(!client::same_service(&a, &other_host));
        assert!(!client::same_service(&a, &downgraded));
        assert!(!client::same_service(&downgraded, &a));
    }

    #[test]
    fn server_name_accepts_ipv6_host_as_url_parse_stores_it() {
        let target = url::parse("https://[::1]:8443/status").unwrap();
        assert_eq!(target.host, "::1");
        assert!(rustls::pki_types::ServerName::try_from(target.host).is_ok());
    }

    /// A local TLS service using test-only self-signed certs/keys. Returns the bound port,
    /// the requests that completed TLS and reached HTTP, the count of failed TLS handshakes,
    /// and a join handle that finishes once all `answers` connections have been handled.
    async fn tls_service_on(
        listener: TcpListener,
        cert_hex: &str,
        key_hex: &str,
        answers: Vec<String>,
    ) -> (
        u16,
        std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
        tokio::task::JoinHandle<()>,
    ) {
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Mutex};

        let cert = CertificateDer::from(crate::pin::test_certs::decode_hex(cert_hex));
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
            crate::pin::test_certs::decode_hex(key_hex),
        ));
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let port = listener.local_addr().unwrap().port();
        let received = Arc::new(Mutex::new(Vec::new()));
        let handshake_errors = Arc::new(AtomicUsize::new(0));
        let kept = received.clone();
        let errs = handshake_errors.clone();
        let task = tokio::spawn(async move {
            for answer in answers {
                let (tcp, _) = listener.accept().await.unwrap();
                match acceptor.accept(tcp).await {
                    Ok(mut stream) => {
                        let mut request = Vec::new();
                        let mut buffer = [0u8; 1024];
                        while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                            let n = stream.read(&mut buffer).await.unwrap_or(0);
                            if n == 0 {
                                break;
                            }
                            request.extend_from_slice(&buffer[..n]);
                        }
                        if !request.is_empty() {
                            kept.lock()
                                .unwrap()
                                .push(String::from_utf8_lossy(&request).into_owned());
                        }
                        let _ = stream.write_all(answer.as_bytes()).await;
                        let _ = stream.shutdown().await;
                    }
                    Err(_) => {
                        errs.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }
        });
        (port, received, handshake_errors, task)
    }

    async fn tls_service(
        cert_hex: &str,
        key_hex: &str,
        answers: Vec<&str>,
    ) -> (
        u16,
        std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let owned = answers.into_iter().map(str::to_string).collect();
        tls_service_on(listener, cert_hex, key_hex, owned).await
    }

    #[tokio::test]
    async fn pinned_call_accepts_self_signed_expired_cert_by_ip_and_name_and_after_renewal() {
        use crate::pin::test_certs::*;

        let ok = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
        let (port, received, _, task) = tls_service(CERT_A1_HEX, KEY_A_HEX, vec![ok, ok]).await;

        // By IPv4 address (expired cert, non-matching CN).
        let text = HTTP
            .get(&format!("https://127.0.0.1:{port}/status"))
            .pinned(FP_A)
            .text()
            .await
            .unwrap();
        assert_eq!(text, "ok");

        // By DNS name (`localhost`), with uppercase hex in the fingerprint.
        let upper = format!(
            "sha256:{}",
            FP_A.strip_prefix("sha256:").unwrap().to_ascii_uppercase()
        );
        let text = HTTP
            .get(&format!("https://localhost:{port}/status"))
            .pinned(FP_B)
            .pinned(&upper) // later `.pinned` replaces earlier one
            .text()
            .await
            .unwrap();
        assert_eq!(text, "ok");
        task.await.unwrap();
        assert_eq!(received.lock().unwrap().len(), 2);

        // Renewed certificate with the same keypair works with the exact same fingerprint.
        let (port2, _, _, task2) = tls_service(
            CERT_A2_HEX,
            KEY_A_HEX,
            vec!["HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\nrenewed"],
        )
        .await;
        let text = HTTP
            .get(&format!("https://127.0.0.1:{port2}/status"))
            .pinned(FP_A)
            .text()
            .await
            .unwrap();
        assert_eq!(text, "renewed");
        task2.await.unwrap();
    }

    #[tokio::test]
    async fn pinned_call_works_over_ipv6_when_available() {
        use crate::pin::test_certs::*;

        let Ok(listener) = TcpListener::bind("[::1]:0").await else {
            // Skip cleanly on machines without IPv6 loopback.
            return;
        };
        let (port, _, _, task) = tls_service_on(
            listener,
            CERT_A1_HEX,
            KEY_A_HEX,
            vec!["HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nipv6".into()],
        )
        .await;
        let text = HTTP
            .get(&format!("https://[::1]:{port}/status"))
            .pinned(FP_A)
            .text()
            .await
            .unwrap();
        assert_eq!(text, "ipv6");
        task.await.unwrap();
    }

    #[tokio::test]
    async fn wrong_key_fails_with_ups0011_before_sending_anything() {
        use crate::pin::test_certs::*;
        use std::sync::atomic::Ordering;

        let (port, received, handshake_errors, task) = tls_service(
            CERT_B_HEX,
            KEY_B_HEX,
            vec!["HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"],
        )
        .await;
        let error = HTTP
            .get(&format!("https://127.0.0.1:{port}/secret"))
            .bearer("super-secret-token")
            .pinned(FP_A)
            .text()
            .await
            .unwrap_err();
        assert_eq!((error.status(), error.code()), (502, "UPS0011"));
        assert!(
            error.message().contains("showed another key"),
            "{}",
            error.message()
        );
        let rendered = error.event().render_text(false);
        assert!(rendered.contains(FP_B), "{rendered}");
        assert!(!rendered.contains("super-secret-token"), "{rendered}");
        task.await.unwrap();
        assert!(
            received.lock().unwrap().is_empty(),
            "bearer token must never be sent when the key does not match"
        );
        assert_eq!(handshake_errors.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn two_services_with_different_keys_work_side_by_side() {
        use crate::pin::test_certs::*;

        let ok_a = "HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nfrom-a";
        let ok_b = "HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nfrom-b";
        let (port_a, _, _, task_a) = tls_service(CERT_A1_HEX, KEY_A_HEX, vec![ok_a, ok_a]).await;
        let (port_b, _, _, task_b) = tls_service(CERT_B_HEX, KEY_B_HEX, vec![ok_b, ok_b]).await;

        let (res_a, res_b) = tokio::join!(
            HTTP.get(&format!("https://127.0.0.1:{port_a}/x"))
                .pinned(FP_A)
                .text(),
            HTTP.get(&format!("https://127.0.0.1:{port_b}/x"))
                .pinned(FP_B)
                .text(),
        );
        assert_eq!(res_a.unwrap(), "from-a");
        assert_eq!(res_b.unwrap(), "from-b");

        // Swapping their pins fails both with UPS0011.
        let (err_a, err_b) = tokio::join!(
            HTTP.get(&format!("https://127.0.0.1:{port_a}/x"))
                .pinned(FP_B)
                .text(),
            HTTP.get(&format!("https://127.0.0.1:{port_b}/x"))
                .pinned(FP_A)
                .text(),
        );
        assert_eq!(err_a.unwrap_err().code(), "UPS0011");
        assert_eq!(err_b.unwrap_err().code(), "UPS0011");
        task_a.await.unwrap();
        task_b.await.unwrap();
    }

    #[tokio::test]
    async fn unpinned_call_still_refuses_self_signed_cert_with_ups0001() {
        use crate::pin::test_certs::*;

        let (port, received, _, task) = tls_service(
            CERT_A1_HEX,
            KEY_A_HEX,
            vec!["HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"],
        )
        .await;
        let error = HTTP
            .get(&format!("https://127.0.0.1:{port}/status"))
            .text()
            .await
            .unwrap_err();
        assert_eq!((error.status(), error.code()), (502, "UPS0001"));
        task.await.unwrap();
        assert!(received.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn redirect_keeps_pin_on_same_service_and_drops_it_on_another_service() {
        use crate::pin::test_certs::*;

        let following = settings::Settings {
            max_redirects: 2,
            ..settings::settings()
        };

        // Same service (same host and port): keeps the pin and succeeds.
        let (port_same, _, _, task_same) = tls_service(
            CERT_A1_HEX,
            KEY_A_HEX,
            vec![
                "HTTP/1.1 302 Found\r\nLocation: /v2/next\r\nContent-Length: 0\r\n\r\n",
                "HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nsame",
            ],
        )
        .await;
        let (_, reply) = client::make(
            Call {
                method: "GET".into(),
                url: format!("https://127.0.0.1:{port_same}/v1"),
                headers: Vec::new(),
                body: None,
                timeout: Duration::from_secs(5),
                max_response: following.max_response,
                pinned: Some(FP_A.into()),
            },
            following,
        )
        .await;
        assert_eq!(reply.unwrap().body, b"same");
        task_same.await.unwrap();

        // Cross-service redirect to another self-signed server (both different key and same key):
        // the pin is dropped, default Mozilla CAs refuse the second server (UPS0001), and the
        // second server receives nothing.
        for (other_cert, other_key) in [(CERT_B_HEX, KEY_B_HEX), (CERT_A1_HEX, KEY_A_HEX)] {
            let (port_other, received_other, _, task_other) = tls_service(
                other_cert,
                other_key,
                vec!["HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nno"],
            )
            .await;
            let redirect = format!(
                "HTTP/1.1 302 Found\r\nLocation: https://127.0.0.1:{port_other}/next\r\nContent-Length: 0\r\n\r\n"
            );
            let listener_first = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let (port_first, _, _, task_first) =
                tls_service_on(listener_first, CERT_A1_HEX, KEY_A_HEX, vec![redirect]).await;
            let (host, result) = client::make(
                Call {
                    method: "GET".into(),
                    url: format!("https://127.0.0.1:{port_first}/start"),
                    headers: vec![("Authorization".into(), "Bearer secret".into())],
                    body: None,
                    timeout: Duration::from_secs(5),
                    max_response: following.max_response,
                    pinned: Some(FP_A.into()),
                },
                following,
            )
            .await;
            let error = outcome(host, result).unwrap_err();
            assert_eq!((error.status(), error.code()), (502, "UPS0001"));
            task_first.await.unwrap();
            task_other.await.unwrap();
            assert!(received_other.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn invalid_pin_or_http_url_fails_with_ups0012_without_echoing_input() {
        use crate::pin::test_certs::FP_A;

        let error = HTTP
            .get("http://127.0.0.1:1/x")
            .pinned(FP_A)
            .text()
            .await
            .unwrap_err();
        assert_eq!((error.status(), error.code()), (500, "UPS0012"));
        assert!(error.message().contains("https://"), "{}", error.message());

        let error = HTTP
            .get("https://127.0.0.1:1/x")
            .pinned("secret-passed-by-mistake")
            .text()
            .await
            .unwrap_err();
        assert_eq!((error.status(), error.code()), (500, "UPS0012"));
        assert!(
            !error.message().contains("secret-passed-by-mistake"),
            "{}",
            error.message()
        );
    }

    const STREAM: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\n\
        Transfer-Encoding: chunked\r\n\r\n";

    async fn read_head(stream: &mut (impl tokio::io::AsyncRead + Unpin)) -> String {
        let mut request = Vec::new();
        let mut buffer = [0u8; 1024];
        while !request.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = stream.read(&mut buffer).await.unwrap();
            assert!(n > 0, "the request is cut");
            request.extend_from_slice(&buffer[..n]);
        }
        String::from_utf8_lossy(&request).to_ascii_lowercase()
    }

    async fn send_chunk(stream: &mut (impl tokio::io::AsyncWrite + Unpin), text: &str) {
        let chunk = format!("{:x}\r\n{text}\r\n", text.len());
        stream.write_all(chunk.as_bytes()).await.unwrap();
    }

    /// Opens the stream `request` asks of a local service the test then drives by hand:
    /// what it received, its side of the connection, and what the call gave.
    async fn open(
        request: impl FnOnce(String) -> HttpRequest,
    ) -> (String, tokio::net::TcpStream, HttpEvents) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/events", listener.local_addr().unwrap());
        let serve = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let received = read_head(&mut stream).await;
            stream.write_all(STREAM.as_bytes()).await.unwrap();
            (received, stream)
        };
        let (events, (received, stream)) = tokio::join!(request(url).events(), serve);
        (received, stream, events.unwrap())
    }

    async fn next(events: &mut HttpEvents) -> HttpEvent {
        events.next().await.unwrap().expect("an event")
    }

    #[tokio::test]
    async fn events_are_given_as_they_are_sent_and_the_stream_ends() {
        let (received, mut server, mut events) = open(|url| HTTP.get(&url)).await;
        assert!(received.contains("accept: text/event-stream"), "{received}");
        assert!(received.contains("cache-control: no-cache"), "{received}");
        assert!(!received.contains("last-event-id"), "{received}");
        assert!(events.header("content-type").is_some());
        // Each is read before the next one is written.
        send_chunk(&mut server, "event: metric\nid: 1\ndata: [1,").await;
        send_chunk(&mut server, "2]\nretry: 500\n\n").await;
        let event = next(&mut events).await;
        assert_eq!((event.name(), event.id()), ("metric", Some("1")));
        assert_eq!(event.data(), "[1,2]");
        let value: balise_core::json::Value = event.json().unwrap();
        assert_eq!(value.to_string(), "[1,2]");
        assert_eq!(events.retry(), Some(Duration::from_millis(500)));
        send_chunk(&mut server, "data: not json\n\n").await;
        let event = next(&mut events).await;
        assert_eq!((event.name(), event.id()), ("message", None));
        assert_eq!(events.last_event_id(), Some("1"));
        let error = event.json::<balise_core::json::Value>().unwrap_err();
        assert_eq!((error.status(), error.code()), (502, "UPS0004"));
        server.write_all(b"0\r\n\r\n").await.unwrap();
        assert!(events.next().await.unwrap().is_none());
        assert!(events.next().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_cut_is_told_from_an_end_and_the_stream_resumes_after_an_event() {
        let (_, mut server, mut events) = open(|url| HTTP.get(&url)).await;
        // The third event is not whole: it is not received.
        send_chunk(
            &mut server,
            "id: é1\ndata: a\n\ndata: b\n\nid: 3\ndata: c\n",
        )
        .await;
        drop(server);
        next(&mut events).await;
        next(&mut events).await;
        let error = events.next().await.unwrap_err();
        assert_eq!((error.status(), error.code()), (502, "UPS0013"));
        assert!(error.message().contains("closed"), "{}", error.message());
        assert!(events.next().await.unwrap().is_none());
        let last = events.last_event_id().unwrap().to_string();
        assert_eq!(last, "é1");

        let (received, _, events) =
            open(|url| HTTP.post(&url).body(&"go".to_string()).last_event_id(&last)).await;
        assert!(received.starts_with("post /events"), "{received}");
        assert!(received.contains("last-event-id: é1"), "{received}");
        assert_eq!(events.last_event_id(), Some("é1"));
    }

    #[tokio::test]
    async fn a_stream_has_no_total_time_nor_size() {
        let (_, mut server, mut events) = open(|url| HTTP.get(&url).max_size(64)).await;
        // Past `http.timeout`, which bounded the opening only.
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(30)).await;
        tokio::time::resume();
        let event = format!("data: {}\n\n", "a".repeat(64 * 1024));
        // Past `http.max_response` in total.
        for _ in 0..100 {
            let (_, got) = tokio::join!(send_chunk(&mut server, &event), next(&mut events));
            assert_eq!(got.data().len(), 64 * 1024);
        }
    }

    #[tokio::test]
    async fn an_event_too_large_or_not_utf8_is_an_error_and_closes_the_connection() {
        for text in [
            format!("data: {}\n\n", "a".repeat(65)),
            format!("data: {0}\ndata: {0}\n\n", "a".repeat(40)),
            format!(": {}", "a".repeat(200)),
        ] {
            let (_, mut server, mut events) = open(|url| HTTP.get(&url).max_event(64)).await;
            send_chunk(&mut server, &text).await;
            let error = events.next().await.unwrap_err();
            assert_eq!((error.status(), error.code()), (502, "UPS0015"));
            assert!(error.message().contains("64B"), "{}", error.message());
            closed(server).await;
        }
        let (_, mut server, mut events) = open(|url| HTTP.get(&url)).await;
        server.write_all(b"2\r\n\xff\n\r\n").await.unwrap();
        let error = events.next().await.unwrap_err();
        assert_eq!((error.status(), error.code()), (502, "UPS0004"));
    }

    /// Waits for the app to close its side.
    async fn closed(mut server: tokio::net::TcpStream) {
        let mut buffer = [0u8; 64];
        let read = tokio::time::timeout(Duration::from_secs(20), server.read(&mut buffer));
        // A reset closes too.
        assert_eq!(read.await.expect("still open").unwrap_or(0), 0);
    }

    #[tokio::test]
    async fn dropping_the_stream_closes_the_connection() {
        let (_, mut server, mut events) = open(|url| HTTP.get(&url)).await;
        send_chunk(&mut server, "data: a\n\n").await;
        next(&mut events).await;
        drop(events);
        closed(server).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_silence_is_an_error_and_a_heartbeat_breaks_it() {
        // A pipe in memory: with no socket, the paused clock moves only when both sides wait.
        let (client_side, mut server) = tokio::io::duplex(4096);
        let target = url::parse("http://agent.local/events").unwrap();
        let request = client::build("GET", &target, &[], None).unwrap();
        let serve = async {
            read_head(&mut server).await;
            server.write_all(STREAM.as_bytes()).await.unwrap();
        };
        let (head, ()) = tokio::join!(client::send_head(client_side, request), serve);
        let minute = Duration::from_secs(60);
        let mut events = HttpEvents::live(
            "agent.local".into(),
            head.unwrap(),
            Parser::new(None, 1024),
            minute,
        );
        let beats = async {
            for _ in 0..5 {
                tokio::time::sleep(Duration::from_secs(40)).await;
                send_chunk(&mut server, ": ping\n").await;
            }
            send_chunk(&mut server, "data: late\n\n").await;
        };
        let started = tokio::time::Instant::now();
        let (event, ()) = tokio::join!(next(&mut events), beats);
        assert_eq!(event.data(), "late");
        assert!(started.elapsed() >= Duration::from_secs(200));
        let error = events.next().await.unwrap_err();
        assert_eq!((error.status(), error.code()), (504, "UPS0014"));
        assert!(error.message().contains("60s"), "{}", error.message());
        // The connection is closed with it.
        let mut buffer = [0u8; 8];
        assert_eq!(server.read(&mut buffer).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn a_stream_that_does_not_open_is_an_error_of_its_own() {
        let answers = [
            ("401 Unauthorized", "UPS0005"),
            ("403 Forbidden", "UPS0005"),
            ("429 Too Many Requests", "UPS0002"),
            ("503 Service Unavailable", "UPS0002"),
            ("204 No Content", "UPS0002"),
            ("302 Found\r\nLocation: /elsewhere", "UPS0009"),
            ("200 OK\r\nContent-Type: text/html", "UPS0004"),
        ];
        let (base, _) = service(
            answers
                .iter()
                .map(|(status, _)| format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n"))
                .collect(),
        )
        .await;
        for (status, code) in answers {
            let error = HTTP.get(&base).events().await.unwrap_err();
            assert_eq!((error.status(), error.code()), (502, code), "{status}");
        }
        let (base, _) = service(vec!["hang"]).await;
        let error = HTTP
            .get(&base)
            .timeout(Duration::from_millis(100))
            .events()
            .await
            .unwrap_err();
        assert_eq!((error.status(), error.code()), (504, "UPS0003"));
    }

    #[tokio::test]
    async fn a_pinned_key_is_checked_on_a_stream_as_on_a_call() {
        use crate::pin::test_certs::*;

        let answer = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
            Content-Length: 9\r\n\r\ndata: a\n\n";
        let (port, _, _, task) = tls_service(CERT_A1_HEX, KEY_A_HEX, vec![answer]).await;
        let url = format!("https://127.0.0.1:{port}/events");
        let mut events = HTTP.get(&url).pinned(FP_A).events().await.unwrap();
        assert_eq!(next(&mut events).await.data(), "a");
        task.await.unwrap();

        let (port, received, _, task) = tls_service(CERT_B_HEX, KEY_B_HEX, vec![answer]).await;
        let url = format!("https://127.0.0.1:{port}/events");
        let error = HTTP.get(&url).pinned(FP_A).events().await.unwrap_err();
        assert_eq!((error.status(), error.code()), (502, "UPS0011"));
        task.await.unwrap();
        assert!(received.lock().unwrap().is_empty());

        let error = HTTP
            .get("http://127.0.0.1:1/x")
            .pinned(FP_A)
            .events()
            .await
            .unwrap_err();
        assert_eq!((error.status(), error.code()), (500, "UPS0012"));
    }

    #[test]
    fn a_stream_can_be_read_in_a_spawned_task() {
        fn send<T: Send>(_: &T) {}
        let call = HTTP.get("http://agent.local/events").events();
        send(&call);
        fn events(mut events: HttpEvents) {
            send(&events.next());
        }
        let _ = events;
    }
}
