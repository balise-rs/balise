//! The services of a test: nothing reaches the network, and what a service answers is
//! declared with `app.fake_http(url)`. Used by the test tooling, never written by hand.

use std::future::Future;
use std::sync::{Arc, Mutex};

use balise_core::error::Error;
use balise_core::error_codes::UPS0008;
use balise_core::json;
use balise_core::registry::Scope;
use balise_core::task::TaskFuture;
use balise_core::wire::SendJson;

use crate::client::{Call, Failure, Reply};
use crate::settings::Settings;
use crate::url;

/// The fakes of one test, and the calls its app made.
pub type Shared = Arc<Mutex<Faked>>;

#[derive(Default)]
pub struct Faked {
    fakes: Vec<Fake>,
    calls: Vec<HttpCall>,
}

struct Fake {
    method: Option<String>,
    url: String,
    answer: Answer,
}

#[derive(Clone)]
enum Answer {
    Reply {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    Timeout,
    Unreachable,
}

tokio::task_local! {
    static CURRENT: Shared;
}

/// A task spawned in a test calls the services the test faked: the fakes of the request
/// or task that spawns it go with it.
fn task(future: TaskFuture) -> TaskFuture {
    match CURRENT.try_with(Clone::clone) {
        Ok(shared) => Box::pin(CURRENT.scope(shared, future)),
        Err(_) => future,
    }
}

balise_core::__register_scope!(
    HTTP_FAKES,
    Scope {
        request: |response, _| response,
        task,
    }
);

/// Runs `future`, the calls it makes answered by the fakes of `shared`.
pub async fn scoped<T>(shared: Shared, future: impl Future<Output = T>) -> T {
    CURRENT.scope(shared, future).await
}

/// A call the app made in a test: `app.http_calls().await`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpCall {
    method: String,
    url: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
}

impl HttpCall {
    /// The method: `GET`.
    pub fn method(&self) -> &str {
        &self.method
    }

    /// The URL with its query: `https://api.example.com/v1/latest?base=EUR`.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// A header the app sent, by name, whatever its case: `call.header("authorization")`.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The body the app sent, as text.
    pub fn body(&self) -> Option<&str> {
        self.body.as_deref()
    }
}

/// The calls made so far, in order.
pub fn calls(shared: &Shared) -> Vec<HttpCall> {
    shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .calls
        .clone()
}

/// What a service answers, being declared: `app.fake_http(url).json(json!({ … }))`.
#[must_use = "a fake answers once it ends with `.json(…)`, `.text(…)`, `.bytes(…)`, `.empty()`, `.timeout()` or `.unreachable()`"]
pub struct FakeHttp {
    shared: Shared,
    url: String,
    method: Option<String>,
    status: u16,
    headers: Vec<(String, String)>,
}

impl FakeHttp {
    #[doc(hidden)]
    pub fn new(shared: Shared, url: &str) -> FakeHttp {
        let target = url::parse(url).unwrap_or_else(|reason| {
            panic!("`fake_http` needs a URL that can be called: {reason}")
        });
        FakeHttp {
            shared,
            url: target.match_key(),
            method: None,
            status: 200,
            headers: Vec::new(),
        }
    }

    /// Answers only this method, `"POST"`; any method by default.
    pub fn method(mut self, method: &str) -> FakeHttp {
        self.method = Some(method.to_ascii_uppercase());
        self
    }

    /// Answers with this status, `503`; `200` by default.
    pub fn status(mut self, status: u16) -> FakeHttp {
        self.status = status;
        self
    }

    /// Answers with this header too: `.header("retry-after", "30")`.
    pub fn header(mut self, name: &str, value: &str) -> FakeHttp {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    /// Answers with `body` as JSON: `.json(json!({ "rates": { "USD": 1.08 } }))`.
    pub fn json(mut self, body: impl SendJson) {
        let mut text = String::new();
        json::write_value(&mut text, &balise_core::wire::to_value(body));
        self.headers
            .push(("content-type".into(), "application/json".into()));
        self.text(&text)
    }

    /// Answers with `body` as text.
    pub fn text(self, body: &str) {
        let answer = Answer::Reply {
            status: self.status,
            headers: self.headers.clone(),
            body: body.as_bytes().to_vec(),
        };
        self.register(answer)
    }

    /// Answers with `body` as it is, with its type: `.bytes("image/jpeg", &photo)`.
    pub fn bytes(mut self, content_type: &str, body: &[u8]) {
        self.headers
            .push(("content-type".into(), content_type.into()));
        let answer = Answer::Reply {
            status: self.status,
            headers: self.headers.clone(),
            body: body.to_vec(),
        };
        self.register(answer)
    }

    /// Answers with no body.
    pub fn empty(self) {
        self.text("")
    }

    /// The service takes too long: the call fails as `UPS0003`.
    pub fn timeout(self) {
        self.register(Answer::Timeout)
    }

    /// The service cannot be reached: the call fails as `UPS0001`.
    pub fn unreachable(self) {
        self.register(Answer::Unreachable)
    }

    fn register(self, answer: Answer) {
        let mut faked = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        faked.declare(Fake {
            method: self.method.clone(),
            url: self.url.clone(),
            answer,
        });
    }
}

impl Faked {
    /// The newest answer to a call wins: a test changes what a service says. A fake
    /// replaces the older ones it answers for: those of its method, or of any method when
    /// it has none.
    fn declare(&mut self, fake: Fake) {
        self.fakes.retain(|old| {
            !(old.url == fake.url && (fake.method.is_none() || old.method == fake.method))
        });
        self.fakes.push(fake);
    }

    /// The newest fake that matches the call.
    fn find(&self, key: &str, method: &str) -> Option<Answer> {
        self.fakes
            .iter()
            .rev()
            .find(|fake| fake.url == key && fake.method.as_deref().is_none_or(|m| m == method))
            .map(|fake| fake.answer.clone())
    }
}

/// The answer of the fake that matches `call`, after recording the call.
pub(crate) async fn answer(
    call: Call,
    _settings: Settings,
) -> Result<(String, Result<Reply, Failure>), Error> {
    let target = url::parse(&call.url);
    let Ok(target) = target else {
        return Ok((
            String::new(),
            Err(Failure::Invalid(target.unwrap_err().to_string())),
        ));
    };
    let shared = CURRENT.try_with(|shared| shared.clone()).ok();
    let found = shared.as_ref().and_then(|shared| {
        let mut faked = shared.lock().unwrap_or_else(|e| e.into_inner());
        faked.calls.push(HttpCall {
            method: call.method.clone(),
            url: target.full(),
            headers: call.headers.clone(),
            body: call
                .body
                .as_ref()
                .map(|body| String::from_utf8_lossy(body).into_owned()),
        });
        faked.find(&target.match_key(), &call.method)
    });
    let host = target.authority.clone();
    match found {
        None => Err(Error::coded(
            500,
            UPS0008,
            &[
                ("method", &call.method),
                ("target", &target.without_query()),
            ],
        )),
        Some(Answer::Reply { body, .. }) if body.len() > call.max_response => {
            Ok((host, Err(Failure::TooLarge(call.max_response))))
        }
        Some(Answer::Reply {
            status,
            headers,
            body,
        }) => Ok((
            host,
            Ok(Reply {
                status,
                headers,
                body,
            }),
        )),
        Some(Answer::Timeout) => Ok((host, Err(Failure::Slow(call.timeout)))),
        Some(Answer::Unreachable) => Ok((
            host,
            Err(Failure::Unreachable("a test made it unreachable".into())),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake(method: Option<&str>, url: &str, answer: Answer) -> Fake {
        Fake {
            method: method.map(str::to_string),
            url: url::parse(url).unwrap().match_key(),
            answer,
        }
    }

    fn key(url: &str) -> String {
        url::parse(url).unwrap().match_key()
    }

    fn is_timeout(answer: Option<Answer>) -> bool {
        matches!(answer, Some(Answer::Timeout))
    }

    const U: &str = "https://api.example.com/v1/x";

    #[test]
    fn a_later_fake_without_a_method_replaces_one_of_a_method() {
        let mut faked = Faked::default();
        faked.declare(fake(Some("GET"), U, Answer::Unreachable));
        faked.declare(fake(None, U, Answer::Timeout));
        assert!(is_timeout(faked.find(&key(U), "GET")));
        assert_eq!(faked.fakes.len(), 1);
    }

    #[test]
    fn a_fake_of_a_method_narrows_an_older_one_without() {
        let mut faked = Faked::default();
        faked.declare(fake(None, U, Answer::Unreachable));
        faked.declare(fake(Some("POST"), U, Answer::Timeout));
        assert!(is_timeout(faked.find(&key(U), "POST")));
        assert!(matches!(
            faked.find(&key(U), "GET"),
            Some(Answer::Unreachable)
        ));
    }

    #[test]
    fn a_fake_without_a_method_answers_every_method() {
        let mut faked = Faked::default();
        faked.declare(fake(None, U, Answer::Timeout));
        for method in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
            assert!(is_timeout(faked.find(&key(U), method)), "{method}");
        }
    }

    #[test]
    fn the_last_fake_of_a_url_answers() {
        let mut faked = Faked::default();
        faked.declare(fake(None, U, Answer::Unreachable));
        faked.declare(fake(None, U, Answer::Timeout));
        assert!(is_timeout(faked.find(&key(U), "GET")));
    }

    #[test]
    fn two_spellings_of_a_url_are_one_fake() {
        let mut faked = Faked::default();
        faked.declare(fake(None, U, Answer::Unreachable));
        faked.declare(fake(
            None,
            "HTTPS://API.Example.com:443/v1/x?a=1",
            Answer::Timeout,
        ));
        assert_eq!(faked.fakes.len(), 1);
        assert!(is_timeout(faked.find(&key(U), "GET")));
        assert_ne!(key("https://api.example.com:8443/v1/x"), key(U));
        assert_ne!(key("https://api.example.com/V1/x"), key(U));
    }
}
