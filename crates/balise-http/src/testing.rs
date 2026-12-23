//! The services of a test: nothing reaches the network, and what a service answers is
//! declared with `app.fake_http(url)`. Used by the test tooling, never written by hand.

use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;

use tokio::sync::oneshot;

use balise_core::error::Error;
use balise_core::error_codes::{UPS0008, UPS0010};
use balise_core::json;
use balise_core::registry::Scope;
use balise_core::task::TaskFuture;
use balise_core::wire::SendJson;

use crate::client::{Call, Failure, Reply};
use crate::http::Http;
use crate::pin;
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
    /// The pairs a call's query must hold, sorted: more of them is more specific.
    query: Vec<(String, String)>,
    /// Optional SPKI SHA-256 digest this fake service presents during TLS.
    key: Option<[u8; 32]>,
    /// Answers one call, then is spent: the answers of a URL come in the order declared.
    once: bool,
    spent: bool,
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
    /// An event stream: what it sends, then how it stops.
    Stream {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        ending: Ending,
    },
}

/// How a faked stream stops.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Ending {
    End,
    Cut,
    Silent,
}

tokio::task_local! {
    static CURRENT: Shared;
    static HOLD: Arc<Hold>;
}

/// How long what runs during a held call may take: a wait for what the held request holds,
/// a lock of its transaction, would otherwise never end.
const MEANWHILE_WAIT: Duration = Duration::from_secs(30);

/// The call one request of a test pauses: the first to `url`.
struct Hold {
    /// The URL as fakes compare it: without its query.
    url: String,
    /// Taken by the call held: the next ones go through.
    gate: Mutex<Option<Gate>>,
}

struct Gate {
    arrived: oneshot::Sender<()>,
    /// Sent, or dropped when the test fails: either way the call goes on.
    release: oneshot::Receiver<()>,
}

/// Pauses the call being made, when it is the one the test holds.
async fn pause(url: &str) {
    let Ok(hold) = HOLD.try_with(Arc::clone) else {
        return;
    };
    if !url::parse(url).is_ok_and(|target| target.match_key() == hold.url) {
        return;
    }
    let gate = hold.gate.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(gate) = gate {
        // Neither end can be waited for once the test gave up: both errors mean go on.
        let _ = gate.arrived.send(());
        let _ = gate.release.await;
    }
}

/// Runs `work`, its first call to `url` waiting while `meanwhile` runs. Gives what `work`
/// gave, and whether the call was made.
pub async fn held<T>(
    url: &str,
    meanwhile: impl Future<Output = ()>,
    work: impl Future<Output = T>,
) -> (T, bool) {
    let (arrived, arrival) = oneshot::channel::<()>();
    let (release, released) = oneshot::channel();
    let hold = Arc::new(Hold {
        url: key_of(url, "during_call"),
        gate: Mutex::new(Some(Gate {
            arrived,
            release: released,
        })),
    });
    let mut work = pin!(HOLD.scope(hold, work));
    let mut meanwhile = pin!(async {
        if tokio::time::timeout(MEANWHILE_WAIT, meanwhile)
            .await
            .is_err()
        {
            panic!(
                "What runs `during_call` is still running after {}s: it may wait for what the held request holds, such as a row it locked before this call.",
                MEANWHILE_WAIT.as_secs()
            );
        }
    });
    let (mut arrival, mut release) = (Some(arrival), Some(release));
    let (mut output, mut called) = (None, false);
    // Both are polled here, not one after the other: the held call may be a future of
    // `work` whose siblings have to go on for `meanwhile` to end.
    poll_fn(|cx| {
        if output.is_none()
            && let Poll::Ready(done) = work.as_mut().poll(cx)
        {
            output = Some(done);
        }
        // `work` may have just made the call: asked after polling it. Polled, not only
        // read: the call of a task wakes nothing else here.
        if let Some(waiting) = &mut arrival
            && let Poll::Ready(arrived) = Pin::new(waiting).poll(cx)
        {
            called = arrived.is_ok();
            arrival = None;
        }
        if called && let Some(sender) = release.take() {
            match meanwhile.as_mut().poll(cx) {
                Poll::Ready(()) => {
                    let _ = sender.send(());
                    // The held call goes on at the next poll of `work`.
                    cx.waker().wake_by_ref();
                    return Poll::Pending;
                }
                Poll::Pending => release = Some(sender),
            }
        }
        match (output.is_some(), called && release.is_some()) {
            (true, false) => Poll::Ready(()),
            _ => Poll::Pending,
        }
    })
    .await;
    (output.expect("`work` ended"), called)
}

/// A task spawned in a test calls the services the test faked: the fakes of the request
/// or task that spawns it go with it.
fn task(future: TaskFuture) -> TaskFuture {
    // The call a test holds may be made by a task.
    let future: TaskFuture = match HOLD.try_with(Arc::clone) {
        Ok(hold) => Box::pin(HOLD.scope(hold, future)),
        Err(_) => future,
    };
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
        source: task,
        holds_writes: None,
    }
);

/// Runs `future`, the calls it makes answered by the fakes of `shared`.
pub async fn scoped<T>(shared: Shared, future: impl Future<Output = T>) -> T {
    CURRENT.scope(shared, future).await
}

/// The `Http` a test calls a function with: its calls find the fakes of what runs them,
/// as those of a handler do.
pub fn client() -> Http {
    Http::new()
}

/// A call the app made in a test: `app.http_calls().await`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpCall {
    method: String,
    url: String,
    query: Vec<(String, String)>,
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

    /// A parameter of the query the app sent, decoded: `call.query("base")` is
    /// `Some("EUR")` for `?base=EUR`. The first one when the name is repeated.
    pub fn query(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(known, _)| known == name)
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

/// The URL a test names, for `fake_http` or `during_call`: callable, and without query.
fn parsed(url: &str, what: &str) -> url::Target {
    let target = url::parse(url)
        .unwrap_or_else(|reason| panic!("`{what}` needs a URL that can be called: {reason}"));
    if url.contains('?') {
        let instead = match what {
            "fake_http" => ": ask for a parameter with `.query(\"name\", \"value\")`",
            _ => ": any query of a call to it is held",
        };
        panic!("`{what}` needs a URL without its query{instead}");
    }
    target
}

fn key_of(url: &str, what: &str) -> String {
    parsed(url, what).match_key()
}

/// Panics unless `url` can name the calls to hold, as soon as the test declares it.
pub fn check_held_url(url: &str) {
    parsed(url, "during_call");
}

/// What a service answers, being declared: `app.fake_http(url).json(json!({ … }))`.
#[must_use = "a fake answers once it ends with `.json(…)`, `.text(…)`, `.bytes(…)`, `.empty()`, `.timeout()`, `.unreachable()`, or `.events()` then `.end()`, `.cut()` or `.silent()`"]
pub struct FakeHttp {
    shared: Shared,
    url: String,
    tls: bool,
    method: Option<String>,
    query: Vec<(String, String)>,
    key: Option<[u8; 32]>,
    once: bool,
    status: u16,
    headers: Vec<(String, String)>,
}

impl FakeHttp {
    #[doc(hidden)]
    pub fn new(shared: Shared, url: &str) -> FakeHttp {
        let target = parsed(url, "fake_http");
        FakeHttp {
            shared,
            url: target.match_key(),
            tls: target.tls,
            method: None,
            query: Vec::new(),
            key: None,
            once: false,
            status: 200,
            headers: Vec::new(),
        }
    }

    /// Answers only this method, `"POST"`; any method by default.
    pub fn method(mut self, method: &str) -> FakeHttp {
        self.method = Some(method.to_ascii_uppercase());
        self
    }

    /// Answers only a call whose query has this parameter, decoded: a call may send more
    /// parameters than the fakes ask for. Without any `.query(…)`, the fake answers every
    /// call of the URL, and a fake that asks for more wins over one that asks for less:
    ///
    /// ```ignore
    /// app.fake_http("https://api.geo.example/communes").query("codePostal", "75001").json(json!([ … ]));
    /// app.fake_http("https://api.geo.example/communes").json(json!([]));
    /// ```
    pub fn query(mut self, name: &str, value: impl ToString) -> FakeHttp {
        self.query.push((name.to_string(), value.to_string()));
        self.query.sort();
        self.query.dedup();
        self
    }

    /// Answers one call only, then is used up. The `.once()` fakes of a URL answer its
    /// calls in the order declared, before any fake without `.once()`, which answers the
    /// calls left; once all are used up and no other fake is left, a call fails as `UPS0010`:
    ///
    /// ```ignore
    /// app.fake_http(url).once().status(503).empty();      // the 1st call
    /// app.fake_http(url).once().json(json!({ "ok": 1 })); // the 2nd
    /// app.fake_http(url).json(json!({ "ok": 2 }));        // the 3rd and later
    /// ```
    pub fn once(mut self) -> FakeHttp {
        self.once = true;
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

    /// Declares the public key fingerprint (`"sha256:<64 hex>"`) this fake service shows,
    /// compared against `.pinned(…)` on the call: same key answers, another key fails as `502`
    /// `UPS0011`, and an unpinned call fails as `502` `UPS0001`. A fake without `.key(…)`
    /// answers pinned and unpinned calls alike. Panics on a malformed fingerprint or `http://`.
    #[doc(alias("pinned", "fingerprint", "tls", "self_signed", "wrong_key"))]
    pub fn key(mut self, fingerprint: &str) -> FakeHttp {
        let digest = pin::parse(fingerprint).unwrap_or_else(|reason| {
            panic!(
                "`fake_http().key(…)` needs a valid fingerprint (`sha256:` followed by 64 hexadecimal characters): {reason}"
            )
        });
        if !self.tls {
            panic!("`fake_http().key(…)` needs an `https://` URL");
        }
        self.key = Some(digest);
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

    /// Answers with a stream of server-sent events, for `.events()`: its events in order, then
    /// how it stops, `.end()`, `.cut()` or `.silent()`. Refusals are `.status(401).empty()`.
    ///
    /// ```ignore
    /// app.fake_http(url)
    ///     .once()
    ///     .events()
    ///     .event(FakeEvent::json(json!({ "cpu": 12 })).name("metric").id("1"))
    ///     .cut();
    /// app.fake_http(url)
    ///     .events()
    ///     .event(FakeEvent::json(json!({ "cpu": 15 })).name("metric").id("2"))
    ///     .end();
    /// ```
    #[doc(alias("sse", "stream", "event_source"))]
    pub fn events(mut self) -> FakeEvents {
        if !self
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        {
            self.headers
                .push(("content-type".into(), "text/event-stream".into()));
        }
        FakeEvents {
            fake: self,
            body: String::new(),
        }
    }

    fn register(self, answer: Answer) {
        let mut faked = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        faked.declare(Fake {
            method: self.method.clone(),
            url: self.url.clone(),
            query: self.query.clone(),
            key: self.key,
            once: self.once,
            spent: false,
            answer,
        });
    }
}

/// The stream a fake service sends, being declared: `app.fake_http(url).events()`.
#[must_use = "a fake stream answers once it ends with `.end()`, `.cut()` or `.silent()`"]
pub struct FakeEvents {
    fake: FakeHttp,
    /// The events as the service would write them.
    body: String,
}

impl FakeEvents {
    /// Sends this event next.
    pub fn event(mut self, event: FakeEvent) -> FakeEvents {
        if let Some(name) = &event.name {
            self.body.push_str(&format!("event: {name}\n"));
        }
        if let Some(id) = &event.id {
            self.body.push_str(&format!("id: {id}\n"));
        }
        for line in event.data.replace("\r\n", "\n").split(['\r', '\n']) {
            self.body.push_str(&format!("data: {line}\n"));
        }
        self.body.push('\n');
        self
    }

    /// Asks the app to wait `delay` before opening the stream again: `events.retry()`.
    pub fn retry(mut self, delay: Duration) -> FakeEvents {
        self.body
            .push_str(&format!("retry: {}\n", delay.as_millis()));
        self
    }

    /// The service ends the stream: `next()` returns `None` after the events.
    pub fn end(self) {
        self.register(Ending::End)
    }

    /// The connection is cut after the events: `next()` fails as `UPS0013`.
    pub fn cut(self) {
        self.register(Ending::Cut)
    }

    /// The service says nothing more: `next()` fails as `UPS0014` after the events, at once.
    pub fn silent(self) {
        self.register(Ending::Silent)
    }

    fn register(self, ending: Ending) {
        let answer = Answer::Stream {
            status: self.fake.status,
            headers: self.fake.headers.clone(),
            body: self.body.into_bytes(),
            ending,
        };
        self.fake.register(answer)
    }
}

/// An event of a faked stream: `FakeEvent::json(json!({ "cpu": 12 })).name("metric").id("1")`.
#[derive(Debug, Clone)]
pub struct FakeEvent {
    name: Option<String>,
    id: Option<String>,
    data: String,
}

impl FakeEvent {
    /// An event whose data is `body` as JSON.
    pub fn json(body: impl SendJson) -> FakeEvent {
        let mut text = String::new();
        json::write_value(&mut text, &balise_core::wire::to_value(body));
        FakeEvent::text(&text)
    }

    /// An event whose data is `body` as text.
    pub fn text(body: &str) -> FakeEvent {
        FakeEvent {
            name: None,
            id: None,
            data: body.to_string(),
        }
    }

    /// Names the event, `event.name()`; `"message"` by default. Panics on a line break.
    pub fn name(mut self, name: &str) -> FakeEvent {
        self.name = Some(one_line("name", name));
        self
    }

    /// Gives the event an id, `event.id()`. Panics on a line break.
    pub fn id(mut self, id: &str) -> FakeEvent {
        self.id = Some(one_line("id", id));
        self
    }
}

fn one_line(what: &str, value: &str) -> String {
    assert!(
        !value.contains(['\r', '\n']),
        "`FakeEvent::{what}` needs a value without line breaks"
    );
    value.to_string()
}

/// What a call finds among the fakes.
enum Found {
    Answer {
        key: Option<[u8; 32]>,
        answer: Answer,
    },
    /// Its `.once()` fakes all answered, and no other is left: how many did.
    Spent(usize),
    /// No fake asks for it: the names the fakes of the URL ask for, one list per fake.
    Nothing(Vec<Vec<String>>),
}

impl Faked {
    /// The newest answer to a call wins: a test changes what a service says. A fake
    /// replaces the older ones of its URL and its query it answers for: those of its
    /// method, or of any method when it has none, but not the `.once()` fakes still
    /// waiting: the fake declared after them answers the calls they leave. A `.once()`
    /// fake replaces nothing, it waits in line.
    fn declare(&mut self, fake: Fake) {
        if !fake.once {
            self.fakes.retain(|old| {
                !(old.url == fake.url
                    && (old.spent || !old.once)
                    && old.query == fake.query
                    && (fake.method.is_none() || old.method == fake.method))
            });
        }
        self.fakes.push(fake);
    }

    /// The fake that answers a call. The `.once()` fakes first, the oldest, which it
    /// uses up; then the one without that asks for the most, the newest among equals.
    fn find(&mut self, key: &str, method: &str, query: &[(String, String)]) -> Found {
        let matches = |fake: &Fake| {
            fake.url == key
                && fake.method.as_deref().is_none_or(|m| m == method)
                && fake.query.iter().all(|pair| query.contains(pair))
        };
        let pending = self
            .fakes
            .iter()
            .position(|fake| fake.once && !fake.spent && matches(fake));
        if let Some(index) = pending {
            self.fakes[index].spent = true;
            return Found::Answer {
                key: self.fakes[index].key,
                answer: self.fakes[index].answer.clone(),
            };
        }
        let persistent = self
            .fakes
            .iter()
            .enumerate()
            .filter(|(_, fake)| !fake.once && matches(fake))
            .max_by_key(|(index, fake)| (fake.query.len(), *index));
        if let Some((_, fake)) = persistent {
            return Found::Answer {
                key: fake.key,
                answer: fake.answer.clone(),
            };
        }
        let spent = self
            .fakes
            .iter()
            .filter(|fake| fake.spent && matches(fake))
            .count();
        if spent > 0 {
            return Found::Spent(spent);
        }
        Found::Nothing(
            self.fakes
                .iter()
                .filter(|fake| fake.url == key && !fake.query.is_empty())
                .map(|fake| fake.query.iter().map(|(name, _)| name.clone()).collect())
                .collect(),
        )
    }
}

/// `codePostal`, or `lat and lon`: names joined for a message.
fn join_names(names: &[String]) -> String {
    let mut names = names.to_vec();
    let mut seen = std::collections::HashSet::new();
    names.retain(|name| seen.insert(name.clone()));
    names.join(" and ")
}

/// What a call that no fake answers sent, and what the fakes of its URL ask for: names
/// only, a value may be a key.
fn describe(query: &[(String, String)], asked: &[Vec<String>]) -> String {
    let mut sent: Vec<String> = query.iter().map(|(name, _)| name.clone()).collect();
    let mut seen = std::collections::HashSet::new();
    sent.retain(|name| seen.insert(name.clone()));
    let mut parts = Vec::new();
    if !sent.is_empty() {
        parts.push(format!("it sent {}", sent.join(", ")));
    }
    let mut asks: Vec<String> = asked.iter().map(|names| join_names(names)).collect();
    let mut seen = std::collections::HashSet::new();
    asks.retain(|ask| seen.insert(ask.clone()));
    if !asks.is_empty() {
        parts.push(format!("fakes for this URL ask for {}", asks.join(", or ")));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join("; "))
    }
}

/// The fake that matches a call, checked as far as a connection goes: what it answers, or
/// why the call fails before an answer.
struct Matched {
    host: String,
    result: Result<Answer, Failure>,
}

/// Finds the fake that matches `call`, after recording the call.
fn matched(call: &Call) -> Result<Matched, Error> {
    let target = url::parse(&call.url);
    let Ok(target) = target else {
        return Ok(Matched {
            host: String::new(),
            result: Err(Failure::Invalid(target.unwrap_err().to_string())),
        });
    };
    let expected_pin = match pin::validate(call.pinned.as_deref(), target.tls) {
        Ok(expected) => expected,
        Err(reason) => {
            return Ok(Matched {
                host: String::new(),
                result: Err(Failure::InvalidPin(reason.to_string())),
            });
        }
    };
    let shared = CURRENT.try_with(|shared| shared.clone()).ok();
    let query = target.query_pairs();
    let found = shared.as_ref().map(|shared| {
        let mut faked = shared.lock().unwrap_or_else(|e| e.into_inner());
        faked.calls.push(HttpCall {
            method: call.method.clone(),
            url: target.full(),
            query: query.clone(),
            headers: call.headers.clone(),
            body: call
                .body
                .as_ref()
                .map(|body| String::from_utf8_lossy(body).into_owned()),
        });
        let key = target.match_key();
        let found = faked.find(&key, &call.method, &query);
        let count = faked
            .calls
            .iter()
            .filter(|made| {
                made.method == call.method
                    && url::parse(&made.url).is_ok_and(|other| other.match_key() == key)
            })
            .count();
        (found, count)
    });
    let host = target.authority.clone();
    let (fake_key, answer) = match found {
        Some((Found::Answer { key, answer }, _)) => (key, answer),
        Some((Found::Spent(answered), count)) => {
            return Err(Error::coded(
                500,
                UPS0010,
                &[
                    ("method", &call.method),
                    ("target", &target.without_query()),
                    ("count", &count.to_string()),
                    ("answered", &answered.to_string()),
                ],
            ));
        }
        Some((Found::Nothing(asked), _)) => {
            return Err(Error::coded(
                500,
                UPS0008,
                &[
                    ("method", &call.method),
                    ("target", &target.without_query()),
                    ("detail", &describe(&query, &asked)),
                ],
            ));
        }
        None => {
            return Err(Error::coded(
                500,
                UPS0008,
                &[
                    ("method", &call.method),
                    ("target", &target.without_query()),
                    ("detail", ""),
                ],
            ));
        }
    };
    // The connection comes before the key, and the key before the answer.
    let result = match (answer, fake_key) {
        (Answer::Timeout, _) => Err(Failure::Slow(call.timeout)),
        (Answer::Unreachable, _) => Err(Failure::Unreachable("a test made it unreachable".into())),
        (answer, None) => Ok(answer),
        (answer, Some(server_key)) => match expected_pin {
            None => Err(Failure::Unreachable(
                "the service shows a key of its own and the call pins none".into(),
            )),
            Some(pinned) if pinned != server_key => Err(Failure::WrongKey(Some(format!(
                "server key is {}",
                pin::format(&server_key)
            )))),
            Some(_) => Ok(answer),
        },
    };
    Ok(Matched { host, result })
}

/// The whole answer of the fake that matches `call`.
pub(crate) async fn answer(
    call: Call,
    _settings: Settings,
) -> Result<(String, Result<Reply, Failure>), Error> {
    // The fake is chosen as the call arrives, then the test may hold it.
    let matched = matched(&call);
    pause(&call.url).await;
    let Matched { host, result } = matched?;
    let result = result.and_then(|answer| {
        let (status, headers, body) = match answer {
            Answer::Reply {
                status,
                headers,
                body,
            } => (status, headers, body),
            // A stream read as a whole answer: it must end to be one.
            Answer::Stream {
                status,
                headers,
                body,
                ending,
            } => match ending {
                Ending::End => (status, headers, body),
                Ending::Cut => return Err(Failure::Unreachable("a test cut it".into())),
                Ending::Silent => return Err(Failure::Slow(call.timeout)),
            },
            Answer::Timeout | Answer::Unreachable => unreachable!("`matched` gives a failure"),
        };
        match body.len() > call.max_response {
            true => Err(Failure::TooLarge(call.max_response)),
            false => Ok(Reply {
                status,
                headers,
                body,
            }),
        }
    });
    Ok((host, result))
}

/// What the fake of an event stream answers.
pub(crate) struct Opened {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub ending: Ending,
}

/// The stream of the fake that matches `call`. A fake of a whole answer is read as a stream
/// that ends.
pub(crate) async fn open_stream(call: Call) -> Result<(String, Result<Opened, Failure>), Error> {
    // A stream is held as it opens.
    let matched = matched(&call);
    pause(&call.url).await;
    let Matched { host, result } = matched?;
    let result = result.map(|answer| match answer {
        Answer::Reply {
            status,
            headers,
            body,
        } => Opened {
            status,
            headers,
            body,
            ending: Ending::End,
        },
        Answer::Stream {
            status,
            headers,
            body,
            ending,
        } => Opened {
            status,
            headers,
            body,
            ending,
        },
        Answer::Timeout | Answer::Unreachable => unreachable!("`matched` gives a failure"),
    });
    Ok((host, result))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake(method: Option<&str>, url: &str, answer: Answer) -> Fake {
        let target = url::parse(url).unwrap();
        Fake {
            method: method.map(str::to_string),
            url: target.match_key(),
            query: sorted(target.query_pairs()),
            key: None,
            once: false,
            spent: false,
            answer,
        }
    }

    fn sorted(mut pairs: Vec<(String, String)>) -> Vec<(String, String)> {
        pairs.sort();
        pairs
    }

    /// A fake of a URL whose query holds what the fake asks for: `u?a=1`.
    fn once(url: &str, answer: Answer) -> Fake {
        Fake {
            once: true,
            ..fake(None, url, answer)
        }
    }

    fn ask(faked: &mut Faked, url: &str, method: &str) -> Found {
        let target = url::parse(url).unwrap();
        faked.find(&target.match_key(), method, &target.query_pairs())
    }

    fn is_timeout(found: Found) -> bool {
        matches!(
            found,
            Found::Answer {
                answer: Answer::Timeout,
                ..
            }
        )
    }

    fn is_unreachable(found: Found) -> bool {
        matches!(
            found,
            Found::Answer {
                answer: Answer::Unreachable,
                ..
            }
        )
    }

    const U: &str = "https://api.example.com/v1/x";

    #[test]
    fn a_later_fake_without_a_method_replaces_one_of_a_method() {
        let mut faked = Faked::default();
        faked.declare(fake(Some("GET"), U, Answer::Unreachable));
        faked.declare(fake(None, U, Answer::Timeout));
        assert!(is_timeout(ask(&mut faked, U, "GET")));
        assert_eq!(faked.fakes.len(), 1);
    }

    #[test]
    fn a_fake_of_a_method_narrows_an_older_one_without() {
        let mut faked = Faked::default();
        faked.declare(fake(None, U, Answer::Unreachable));
        faked.declare(fake(Some("POST"), U, Answer::Timeout));
        assert!(is_timeout(ask(&mut faked, U, "POST")));
        assert!(is_unreachable(ask(&mut faked, U, "GET")));
    }

    #[test]
    fn a_fake_without_a_method_answers_every_method() {
        let mut faked = Faked::default();
        faked.declare(fake(None, U, Answer::Timeout));
        for method in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
            assert!(is_timeout(ask(&mut faked, U, method)), "{method}");
        }
    }

    #[test]
    fn the_last_fake_of_a_url_answers() {
        let mut faked = Faked::default();
        faked.declare(fake(None, U, Answer::Unreachable));
        faked.declare(fake(None, U, Answer::Timeout));
        assert!(is_timeout(ask(&mut faked, U, "GET")));
    }

    #[test]
    fn two_spellings_of_a_url_are_one_fake() {
        let mut faked = Faked::default();
        faked.declare(fake(None, U, Answer::Unreachable));
        faked.declare(fake(
            None,
            "HTTPS://API.Example.com:443/v1/x",
            Answer::Timeout,
        ));
        assert_eq!(faked.fakes.len(), 1);
        assert!(is_timeout(ask(&mut faked, U, "GET")));
        let key = |url: &str| url::parse(url).unwrap().match_key();
        assert_ne!(key("https://api.example.com:8443/v1/x"), key(U));
        assert_ne!(key("https://api.example.com/V1/x"), key(U));
    }

    #[test]
    fn fakes_of_different_queries_answer_separately() {
        let mut faked = Faked::default();
        faked.declare(fake(None, &format!("{U}?q=1"), Answer::Unreachable));
        faked.declare(fake(None, &format!("{U}?q=2"), Answer::Timeout));
        assert_eq!(faked.fakes.len(), 2);
        assert!(is_unreachable(ask(&mut faked, &format!("{U}?q=1"), "GET")));
        assert!(is_timeout(ask(&mut faked, &format!("{U}?q=2"), "GET")));
        assert!(matches!(
            ask(&mut faked, &format!("{U}?q=3"), "GET"),
            Found::Nothing(_)
        ));
    }

    #[test]
    fn a_call_may_send_more_than_a_fake_asks() {
        let mut faked = Faked::default();
        faked.declare(fake(None, &format!("{U}?a=1"), Answer::Timeout));
        assert!(is_timeout(ask(
            &mut faked,
            &format!("{U}?b=2&a=1&c=3"),
            "GET"
        )));
        assert!(matches!(ask(&mut faked, U, "GET"), Found::Nothing(_)));
    }

    #[test]
    fn a_fallback_declared_later_stays_under_a_specific_fake() {
        let mut faked = Faked::default();
        faked.declare(fake(None, &format!("{U}?a=1"), Answer::Timeout));
        faked.declare(fake(None, U, Answer::Unreachable));
        assert!(is_timeout(ask(&mut faked, &format!("{U}?a=1&b=2"), "GET")));
        assert!(is_unreachable(ask(&mut faked, &format!("{U}?a=2"), "GET")));
        assert!(is_unreachable(ask(&mut faked, U, "GET")));
    }

    #[test]
    fn the_once_fakes_answer_in_order_then_the_persistent_one() {
        let mut faked = Faked::default();
        faked.declare(once(U, Answer::Unreachable));
        faked.declare(once(U, Answer::Timeout));
        faked.declare(fake(
            None,
            U,
            Answer::Reply {
                status: 200,
                headers: Vec::new(),
                body: Vec::new(),
            },
        ));
        assert!(is_unreachable(ask(&mut faked, U, "GET")));
        assert!(is_timeout(ask(&mut faked, U, "GET")));
        for _ in 0..2 {
            assert!(matches!(
                ask(&mut faked, U, "GET"),
                Found::Answer {
                    answer: Answer::Reply { status: 200, .. },
                    ..
                }
            ));
        }
    }

    #[test]
    fn a_persistent_fake_replaces_persistent_ones_not_the_pending_once() {
        let mut faked = Faked::default();
        faked.declare(fake(None, U, Answer::Unreachable));
        faked.declare(once(U, Answer::Timeout));
        faked.declare(fake(None, U, Answer::Unreachable));
        assert_eq!(faked.fakes.len(), 2);
        assert!(is_timeout(ask(&mut faked, U, "GET")));
        faked.declare(fake(None, U, Answer::Unreachable));
        assert_eq!(faked.fakes.len(), 1, "a spent fake is dropped");
    }

    #[test]
    fn used_up_once_fakes_are_reported() {
        let mut faked = Faked::default();
        faked.declare(once(U, Answer::Timeout));
        faked.declare(once(U, Answer::Timeout));
        assert!(is_timeout(ask(&mut faked, U, "GET")));
        assert!(is_timeout(ask(&mut faked, U, "GET")));
        assert!(matches!(ask(&mut faked, U, "GET"), Found::Spent(2)));
    }

    #[test]
    fn the_query_of_a_call_is_read_decoded() {
        let call = HttpCall {
            method: "GET".into(),
            url: "https://h/p?base=EUR&q=a%20b+c&base=USD".into(),
            query: url::parse("https://h/p?base=EUR&q=a%20b+c&base=USD")
                .unwrap()
                .query_pairs(),
            headers: Vec::new(),
            body: None,
        };
        assert_eq!(call.query("base"), Some("EUR"));
        assert_eq!(call.query("q"), Some("a b c"));
        assert_eq!(call.query("none"), None);
    }

    #[test]
    fn what_a_call_sent_is_described_by_names_only() {
        let sent = vec![("key".to_string(), "s3cret".to_string())];
        let asked = vec![vec!["lat".to_string(), "lon".to_string()]];
        let text = describe(&sent, &asked);
        assert!(text.contains("it sent key"), "{text}");
        assert!(text.contains("ask for lat and lon"), "{text}");
        assert!(!text.contains("s3cret"), "{text}");
        assert_eq!(describe(&[], &[]), "");
        let twice = vec![
            ("a".to_string(), "1".to_string()),
            ("b".to_string(), "2".to_string()),
            ("a".to_string(), "3".to_string()),
        ];
        assert!(describe(&twice, &[]).contains("it sent a, b)"));
    }

    #[test]
    #[should_panic(expected = ".query(")]
    fn a_query_in_the_url_of_a_fake_panics() {
        let _ = FakeHttp::new(Shared::default(), "https://api.example.com/x?a=1");
    }

    #[test]
    #[should_panic(expected = "valid fingerprint")]
    fn a_malformed_fingerprint_in_fake_key_panics() {
        let _ = FakeHttp::new(Shared::default(), U).key("not-a-valid-fingerprint");
    }

    #[test]
    #[should_panic(expected = "https://")]
    fn a_fake_key_on_plain_http_panics() {
        let _ = FakeHttp::new(Shared::default(), "http://api.example.com/x")
            .key(crate::pin::test_certs::FP_A);
    }

    #[tokio::test]
    async fn fake_key_checks_pinned_calls_and_rejects_mismatch_or_missing_pin() {
        use crate::http::outcome;
        use crate::pin::test_certs::{FP_A, FP_B};
        use std::time::Duration;

        let shared = Shared::default();
        let make_call = |url: &str, pinned: Option<&str>| Call {
            method: "GET".into(),
            url: url.into(),
            headers: Vec::new(),
            body: None,
            timeout: Duration::from_secs(5),
            max_response: 1024,
            pinned: pinned.map(str::to_string),
        };
        let settings = crate::settings::settings();

        // Fake with key A: matching pin succeeds (including uppercase hex).
        FakeHttp::new(shared.clone(), U).key(FP_A).text("matched");
        let upper_a = format!(
            "sha256:{}",
            FP_A.strip_prefix("sha256:").unwrap().to_ascii_uppercase()
        );
        let (host, res) = scoped(
            shared.clone(),
            answer(make_call(U, Some(&upper_a)), settings),
        )
        .await
        .unwrap();
        assert_eq!(outcome(host, res).unwrap().text().unwrap(), "matched");

        // Wrong pin against fake with key A: 502 UPS0011 with server key cause.
        let (host, res) = scoped(shared.clone(), answer(make_call(U, Some(FP_B)), settings))
            .await
            .unwrap();
        let err = outcome(host, res).unwrap_err();
        assert_eq!((err.status(), err.code()), (502, "UPS0011"));
        assert!(err.event().render_text(false).contains(FP_A));

        // No pin against fake with key A: 502 UPS0001 with clear cause.
        let (host, res) = scoped(shared.clone(), answer(make_call(U, None), settings))
            .await
            .unwrap();
        let err = outcome(host, res).unwrap_err();
        assert_eq!((err.status(), err.code()), (502, "UPS0001"));
        assert!(
            err.message().contains("key of its own") && err.message().contains("pins none"),
            "{}",
            err.message()
        );

        // A fake with no `.key(…)` still answers pinned calls as today.
        let other = "https://public.example.com/v1/x";
        FakeHttp::new(shared.clone(), other).text("public");
        let (host, res) = scoped(
            shared.clone(),
            answer(make_call(other, Some(FP_A)), settings),
        )
        .await
        .unwrap();
        assert_eq!(outcome(host, res).unwrap().text().unwrap(), "public");

        // `.once()` with a rotated key followed by the expected key models a re-pair flow.
        let agent = "https://agent.local/status";
        FakeHttp::new(shared.clone(), agent)
            .once()
            .key(FP_B)
            .text("rotated");
        FakeHttp::new(shared.clone(), agent)
            .key(FP_A)
            .text("paired");
        let (host, res) = scoped(
            shared.clone(),
            answer(make_call(agent, Some(FP_A)), settings),
        )
        .await
        .unwrap();
        assert_eq!(outcome(host, res).unwrap_err().code(), "UPS0011");
        let (host, res) = scoped(
            shared.clone(),
            answer(make_call(agent, Some(FP_A)), settings),
        )
        .await
        .unwrap();
        assert_eq!(outcome(host, res).unwrap().text().unwrap(), "paired");

        // Invalid pin or `http://` with `.pinned(…)` fails with 500 UPS0012 before matching fakes.
        let (host, res) = scoped(
            shared.clone(),
            answer(make_call("http://agent.local/status", Some(FP_A)), settings),
        )
        .await
        .unwrap();
        assert_eq!(outcome(host, res).unwrap_err().code(), "UPS0012");
        let (host, res) = scoped(
            shared.clone(),
            answer(make_call(agent, Some("bad-pin")), settings),
        )
        .await
        .unwrap();
        assert_eq!(outcome(host, res).unwrap_err().code(), "UPS0012");
    }

    #[tokio::test]
    async fn the_siblings_of_a_held_call_go_on() {
        let (sent, received) = oneshot::channel();
        // `meanwhile` waits for a sibling of the held call, in the same future.
        let work = async {
            let mut call = pin!(pause(U));
            let mut sibling = Some(sent);
            poll_fn(|cx| {
                let done = call.as_mut().poll(cx);
                if let Some(sent) = sibling.take() {
                    sent.send(()).unwrap();
                }
                done
            })
            .await;
        };
        let ((), called) = held(U, async { received.await.unwrap() }, work).await;
        assert!(called);
    }

    #[tokio::test]
    async fn only_the_first_call_to_the_url_is_held() {
        let ran = std::sync::atomic::AtomicBool::new(false);
        let meanwhile = async { ran.store(true, std::sync::atomic::Ordering::Relaxed) };
        let ((), called) = held(U, meanwhile, async {
            pause("https://api.example.com/v1/other").await;
            assert!(!ran.load(std::sync::atomic::Ordering::Relaxed));
            pause(&format!("{U}?q=1")).await;
            assert!(ran.load(std::sync::atomic::Ordering::Relaxed));
            pause(U).await;
        })
        .await;
        assert!(called);
    }

    #[tokio::test]
    async fn meanwhile_does_not_run_without_the_call() {
        let (answer, called) = held(U, async { panic!("not run") }, async { 1 }).await;
        assert_eq!((answer, called), (1, false));
    }

    #[tokio::test(start_paused = true)]
    #[should_panic(expected = "still running after 30s")]
    async fn what_runs_meanwhile_does_not_wait_for_ever() {
        held(U, std::future::pending(), pause(U)).await;
    }
}
