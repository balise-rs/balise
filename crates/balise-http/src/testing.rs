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
            url: target.without_query(),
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
        // The newest answer to the same call wins: a test changes what a service says.
        faked
            .fakes
            .retain(|fake| !(fake.url == self.url && fake.method == self.method));
        faked.fakes.push(Fake {
            method: self.method.clone(),
            url: self.url.clone(),
            answer,
        });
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
        let key = target.without_query();
        let matching = |fake: &&Fake| {
            fake.url == key && fake.method.as_deref().is_none_or(|m| m == call.method)
        };
        // A fake of this method before one of any method.
        let best = faked
            .fakes
            .iter()
            .rev()
            .filter(matching)
            .max_by_key(|fake| fake.method.is_some());
        best.map(|fake| fake.answer.clone())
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
