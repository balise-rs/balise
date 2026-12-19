//! `Http`, the handler parameter, the request it builds and the answer it gives.

use std::time::Duration;

use balise_core::error::Error;
use balise_core::error_codes::{
    UPS0001, UPS0002, UPS0003, UPS0004, UPS0005, UPS0006, UPS0007, UPS0009,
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
/// `UPS0002`, `UPS0004`, `UPS0005`, `UPS0006`, `UPS0009`) or `504` (`UPS0003`), so `?` answers
/// it; in production the body is the generic one and the code is in the logs. A call has
/// `http.timeout` (10 s), and a test never reaches the network: `app.fake_http(url)`.
/// A redirect is not followed unless `http.max_redirects` says so (0 by default).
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
            (500, UPS0007),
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
                Ok(target) => Err(Error::coded(
                    500,
                    balise_core::error_codes::UPS0008,
                    &[
                        ("method", &call.method),
                        ("target", &target.without_query()),
                        ("detail", ""),
                    ],
                )),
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
}
