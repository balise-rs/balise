//! `Http`, the handler parameter, the request it builds and the answer it gives.

use std::time::Duration;

use balise_core::error::Error;
use balise_core::error_codes::{
    UPS0001, UPS0002, UPS0003, UPS0004, UPS0005, UPS0006, UPS0007, UPS0009, UPS0011, UPS0012,
};
use balise_core::handler::{FromRequest, Request};
use balise_core::input::{Upstream, read_upstream};
use balise_core::output::OutputValue;
use balise_core::task::FromTask;

use crate::client::{self, Call, Failure, Reply};
use crate::settings::{settings, show_duration, show_size};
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
/// A service that fails is an error with a code, `502` (`UPS0001`,
/// `UPS0002`, `UPS0004`, `UPS0005`, `UPS0006`, `UPS0009`, `UPS0011`), `504` (`UPS0003`) or
/// `500` (`UPS0007`, `UPS0012`), so `?` answers it; in production the body is the generic one
/// and the code is in the logs. A call has `http.timeout` (10 s), and a test never reaches
/// the network: `app.fake_http(url)`. A service with its own certificate is trusted per call
/// with `.pinned("sha256:…")`. A redirect is not followed unless `http.max_redirects` says so
/// (0 by default).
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
        Ok(Http { _private: () })
    }
}

impl FromTask for Http {
    async fn from_task() -> Result<Http, Error> {
        Ok(Http { _private: () })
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
    pub fn body(mut self, body: &impl OutputValue) -> HttpRequest {
        let mut text = String::new();
        body.write_json(&mut text);
        self.body = Some(text.into_bytes());
        self.header("Content-Type", "application/json")
    }

    /// Gives this call `limit` instead of `http.timeout`, redirects and answer included.
    pub fn timeout(mut self, limit: Duration) -> HttpRequest {
        self.timeout = Some(limit);
        self
    }

    /// Gives this call `bytes` as the largest answer instead of `http.max_response`, larger
    /// or smaller: `.max_size(8 * 1024 * 1024)`. A larger answer is `UPS0006`.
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

    /// Makes the call and gives the answer whatever its status: the route reads
    /// `response.status()` itself. A service that cannot be reached, is too slow or answers
    /// too much is an error.
    pub async fn send(self) -> Result<HttpResponse, Error> {
        let settings = settings();
        let call = Call {
            method: self.method.to_string(),
            url: url::with_query(&self.url, &self.query),
            headers: self.headers,
            body: self.body,
            timeout: self.timeout.unwrap_or(settings.timeout),
            max_response: self.max_size.unwrap_or(settings.max_response),
            pinned: self.pinned,
        };
        if settings.environment == balise_core::config::Environment::Test {
            #[cfg(feature = "test")]
            {
                let (host, result) = crate::testing::answer(call, settings).await?;
                return outcome(host, result);
            }
            // A test never reaches the network, even built without the fakes.
            #[cfg(not(feature = "test"))]
            return match url::parse(&call.url) {
                Ok(target) => {
                    if let Err(reason) = crate::pin::validate(call.pinned.as_deref(), target.tls) {
                        return outcome(String::new(), Err(Failure::InvalidPin(reason.into())));
                    }
                    Err(Error::coded(
                        500,
                        balise_core::error_codes::UPS0008,
                        &[
                            ("method", &call.method),
                            ("target", &target.without_query()),
                            ("detail", ""),
                        ],
                    ))
                }
                Err(reason) => outcome(String::new(), Err(Failure::Invalid(reason.into()))),
            };
        }
        let (host, result) = client::make(call, settings).await;
        outcome(host, result)
    }

    /// Makes the call and reads the answer as `T`, an `Input`, a `Vec` of them, or a
    /// `JsonValue`: `let rates: Rates = …`. Its types are checked, not its rules, and a field
    /// `T` does not declare is ignored. An answer that is not a success is an error, see
    /// [`HttpResponse::json`].
    pub async fn json<T: Upstream>(mut self) -> Result<T, Error> {
        if !self
            .headers
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case("accept"))
        {
            self = self.header("Accept", "application/json");
        }
        self.send().await?.json()
    }

    /// Makes the call and gives the answer as text. An answer that is not a success is an
    /// error, see [`HttpResponse::text`].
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
    pub fn json<T: Upstream>(&self) -> Result<T, Error> {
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
        let status = self.status.to_string();
        match self.status {
            200..=299 => Ok(()),
            401 | 403 => Err(Error::coded(
                502,
                UPS0005,
                &[("host", &self.host), ("status", &status)],
            )),
            300..=399 => Err(Error::coded(
                502,
                UPS0009,
                &[("host", &self.host), ("status", &status)],
            )),
            _ => Err(Error::coded(
                502,
                UPS0002,
                &[("host", &self.host), ("status", &status)],
            )),
        }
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
        Err(Failure::Invalid(reason)) => Err(Error::coded(500, UPS0007, &[("reason", &reason)])),
        Err(Failure::InvalidPin(reason)) => Err(Error::coded(500, UPS0012, &[("reason", &reason)])),
        Err(Failure::WrongKey(cause)) => {
            let mut error = Error::coded(502, UPS0011, &[("host", &host)]);
            if let Some(cause) = cause {
                error = error.with_cause(cause);
            }
            Err(error)
        }
        Err(Failure::Unreachable(cause)) => Err(Error::coded(
            502,
            UPS0001,
            &[("host", &host), ("cause", &cause)],
        )),
        Err(Failure::Slow(limit)) => Err(Error::coded(
            504,
            UPS0003,
            &[("host", &host), ("limit", &show_duration(limit))],
        )),
        Err(Failure::TooLarge(limit)) => Err(Error::coded(
            502,
            UPS0006,
            &[("host", &host), ("limit", &show_size(limit))],
        )),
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
}
