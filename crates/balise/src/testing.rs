//! What `#[balise::test]` runs: a runtime of its own, the seed of the test's fake values, and
//! as its parameters ask, a database of its own and the app, called in the process. The
//! database is dropped when the test ends, passed or not.

use std::collections::VecDeque;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use balise_core::config::load::{self, Files, Mode};
use balise_core::config::{Config, Environment};
use balise_core::console::Console;
use balise_core::error::Error;
use balise_core::json::{Number, Value};
use balise_core::terminal::{Answer, Terminal};
use balise_core::wire::{ReadJson, SendJson};
use balise_engine::{Call, CallBody, Invocation, Server};
#[cfg(feature = "http")]
use balise_http::{
    Http,
    testing::{FakeHttp, HttpCall},
};
use balise_realtime::{Frame, Frames, Session};

/// What a test returns: nothing, or a `Result`, whose error fails it.
pub trait Outcome {
    fn check(self);
}

impl Outcome for () {
    fn check(self) {}
}

impl Outcome for Result<(), Error> {
    #[track_caller]
    fn check(self) {
        if let Err(error) = self {
            panic!("{}", error.event().render_text(false));
        }
    }
}

/// Runs a test that takes nothing.
pub fn run<Fut>(name: &'static str, body: impl FnOnce() -> Fut)
where
    Fut: Future<Output: Outcome>,
{
    balise_engine::run_test(name, async move { body().await.check() });
}

/// What a test receives, as its parameters ask: its database, its app.
pub struct TestContext {
    #[cfg(feature = "orm")]
    db: Option<balise_orm::Db>,
    app: Option<TestApp>,
}

impl TestContext {
    #[cfg(feature = "orm")]
    pub fn db(&mut self) -> balise_orm::Db {
        self.db.unwrap_or_else(|| {
            let event = balise_core::event::Event::coded(
                balise_core::event::Level::Error,
                balise_core::error_codes::DB0015,
                &[("engine", "the database")],
            );
            panic!("{}", event.render_text(false))
        })
    }

    pub fn app(&mut self) -> TestApp {
        self.app.take().expect("one `TestApp` per test")
    }
}

/// Runs a test with a database of its own, and with the app when `app`.
pub fn run_with<Fut>(
    files: Files,
    name: &'static str,
    app: bool,
    body: impl FnOnce(TestContext) -> Fut,
) where
    Fut: Future<Output: Outcome>,
{
    balise_engine::run_test(name, async move {
        let config = config(&files);
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        let database = match balise_orm::testing::TestDatabase::open(&config, &files).await {
            Ok(database) => Some(database),
            Err(event) => panic!("{}", event.render_text(false)),
        };
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        let db = database.as_ref().map(|database| database.db());
        #[cfg(all(feature = "orm", not(any(feature = "postgres", feature = "sqlite"))))]
        let db = None;
        let app = match app {
            true => Some(
                TestApp::new(
                    &config,
                    &files,
                    #[cfg(any(feature = "postgres", feature = "sqlite"))]
                    db,
                )
                .await,
            ),
            false => None,
        };
        // The body calls the app's fakes too, for a function it calls with `app.http()`;
        // the tasks it spawns inherit them.
        #[cfg(feature = "http")]
        let fakes = app.as_ref().map(|app| app.http.clone());
        let context = TestContext {
            #[cfg(feature = "orm")]
            db,
            app,
        };
        // Boxed before it is wrapped: a test's future is large, and each layer that held it
        // by value would copy it on the stack.
        let body = Box::pin(async { body(context).await.check() });
        #[cfg(feature = "http")]
        let body = async {
            match fakes {
                Some(fakes) => balise_http::testing::scoped(fakes, body).await,
                None => body.await,
            }
        };
        let result = Catch(Box::pin(body)).await;
        // Before its database goes: a source may read it.
        balise_realtime::stop_sources().await;
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        if let Some(database) = database {
            database.close().await;
        }
        if let Err(panic) = result {
            resume_unwind(panic);
        }
    });
}

/// The configuration of the `test` environment: `balise.toml`, and the variables.
fn config(files: &Files) -> Config {
    let variables: Vec<(String, String)> = std::env::vars().collect();
    match load::load(
        files,
        Environment::Test,
        Environment::Test,
        &variables,
        Mode::Start,
    ) {
        Ok(loaded) => loaded.config,
        Err(events) => {
            let text: Vec<String> = events.iter().map(|e| e.render_text(false)).collect();
            panic!("{}", text.join("\n"));
        }
    }
}

/// A future whose panic is caught, so that the database is dropped after a failed test.
struct Catch<'a>(Pin<Box<dyn Future<Output = ()> + 'a>>);

impl Future for Catch<'_> {
    type Output = Result<(), Box<dyn std::any::Any + Send>>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match catch_unwind(AssertUnwindSafe(|| self.0.as_mut().poll(cx))) {
            Ok(Poll::Ready(())) => Poll::Ready(Ok(())),
            Ok(Poll::Pending) => Poll::Pending,
            Err(panic) => Poll::Ready(Err(panic)),
        }
    }
}

/// The app, for a test that calls its routes: `app: TestApp` as a parameter of
/// `#[balise::test]`. Requests run in the process, as the server runs them, on the test's
/// database and with its own states.
///
/// ```ignore
/// #[balise::test]
/// async fn creates_an_order(app: TestApp) -> Result<()> {
///     let res = app.post("/orders").body(CreateOrder::fake()).send().await;
///     res.assert_status(201);
///     let order: OrderView = res.json();
///     Ok(())
/// }
/// ```
#[doc(alias("client", "test_client", "request", "http", "supertest", "TestServer"))]
pub struct TestApp {
    server: Arc<Server>,
    /// The API's prefix, which paths go under: `/api`.
    base: String,
    states: Mutex<balise_core::state::Store>,
    /// The configuration of the test, with the settings it changed.
    config: Mutex<Config>,
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    db: Option<balise_orm::Db>,
    /// The cookies its responses set, sent with the next requests, as a browser does: a
    /// session started by a request is the next ones'.
    cookies: Mutex<Vec<(String, String)>>,
    /// The mails its requests sent, captured.
    #[cfg(feature = "mail")]
    mails: balise_mail::testing::Captured,
    /// What the services it calls answer, and the calls it made.
    #[cfg(feature = "http")]
    http: balise_http::testing::Shared,
}

impl TestApp {
    async fn new(
        config: &Config,
        files: &Files,
        #[cfg(any(feature = "postgres", feature = "sqlite"))] db: Option<balise_orm::Db>,
    ) -> TestApp {
        let fail =
            |event: balise_core::event::Event| -> ! { panic!("{}", event.render_text(false)) };
        let server = balise_engine::test_server(config, files).unwrap_or_else(|e| fail(e));
        let routes = balise_core::registry::routes();
        let states = balise_core::state::build(&balise_core::state::STATES, routes, config);
        let states = states.await.unwrap_or_else(|e| fail(e));
        TestApp {
            server,
            base: config.api_base().trim_end_matches('/').to_string(),
            states: Mutex::new(states),
            config: Mutex::new(config.clone()),
            #[cfg(any(feature = "postgres", feature = "sqlite"))]
            db,
            cookies: Mutex::new(Vec::new()),
            #[cfg(feature = "mail")]
            mails: Default::default(),
            #[cfg(feature = "http")]
            http: Default::default(),
        }
    }

    /// The states of the test, with the settings it has now.
    fn states(&self) -> balise_core::state::Store {
        self.states
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Changes a setting of the app, declared with `#[derive(Settings)]`, for this test only:
    /// `<section>.<field>`, its value written as in `balise.toml`. It is checked as a file would
    /// be, and a wrong key or value fails the test.
    ///
    /// ```ignore
    /// app.setting("cron.token", "s3cret");
    /// app.setting("signup.open", false);
    /// ```
    pub fn setting(&self, key: &str, value: impl std::fmt::Display) {
        let mut config = self.config.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(event) = balise_core::settings::set(&mut config, key, &value.to_string()) {
            panic!("{}", event.render_text(false));
        }
        let mut states = self.states.lock().unwrap_or_else(|e| e.into_inner());
        *states = balise_core::settings::installed(&states, &config);
    }

    /// A `GET` of `path`, written as in the route's attribute: `/orders/{id}` filled in,
    /// without the API's prefix.
    pub fn get(&self, path: &str) -> TestRequest<'_> {
        self.request("GET", path)
    }

    /// A `HEAD` of `path`: reaches the path's `GET` route and keeps its status and
    /// headers (including `Content-Length`) with an empty body.
    pub fn head(&self, path: &str) -> TestRequest<'_> {
        self.request("HEAD", path)
    }

    pub fn post(&self, path: &str) -> TestRequest<'_> {
        self.request("POST", path)
    }

    pub fn put(&self, path: &str) -> TestRequest<'_> {
        self.request("PUT", path)
    }

    pub fn patch(&self, path: &str) -> TestRequest<'_> {
        self.request("PATCH", path)
    }

    pub fn delete(&self, path: &str) -> TestRequest<'_> {
        self.request("DELETE", path)
    }

    /// Subscribes to a channel as a page does, its path filled in, without the API's
    /// prefix: `app.subscribe("/shops/shop_1/orders").await`. Its handler runs first, and
    /// may refuse it: `assert_status`.
    pub async fn subscribe(&self, path: &str) -> TestSubscription {
        let headers: Vec<(String, String)> = self.cookie_header().into_iter().collect();
        let subscribed = balise_engine::subscribe_test(self.server.clone(), path, &headers);
        let subscribed = balise_engine::settled(subscribed);
        let subscribed = balise_core::state::with_store(self.states(), subscribed);
        #[cfg(feature = "mail")]
        let subscribed = balise_mail::testing::capturing(self.mails.clone(), subscribed);
        #[cfg(feature = "http")]
        let subscribed = balise_http::testing::scoped(self.http.clone(), subscribed);
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        let (session, mut frames) = match self.db {
            Some(db) => balise_orm::testing::on_database(db, subscribed).await,
            None => subscribed.await,
        };
        #[cfg(not(any(feature = "postgres", feature = "sqlite")))]
        let (session, mut frames) = subscribed.await;
        let (status, refusal) = match frames.recv().await {
            Some(Frame::Refused { status, error, .. }) => (status, error),
            _ => (200, String::new()),
        };
        TestSubscription {
            path: path.to_string(),
            session,
            frames,
            status,
            refusal,
        }
    }

    /// The paths of the channels whose source (`Channel::fed_by`) is running, sorted: one
    /// whose last subscriber left is still listed until `realtime.source_linger` is over.
    ///
    /// ```ignore
    /// let live = app.subscribe("/servers/srv_1/metrics").await;
    /// assert_eq!(app.sources(), ["/servers/srv_1/metrics"]);
    /// live.close().await;
    /// assert!(app.sources().is_empty());
    /// ```
    pub fn sources(&self) -> Vec<String> {
        balise_realtime::sources()
    }

    /// The mails its requests sent so far, in order: captured, never sent. Those still in
    /// the outbox are sent first, as its worker would.
    ///
    /// ```ignore
    /// app.post("/orders").body(CreateOrder::fake()).send().await.assert_status(201);
    /// let mails = app.mails().await;
    /// assert_eq!(mails.last().unwrap().subject, "Your order");
    /// ```
    #[cfg(feature = "mail")]
    pub async fn mails(&self) -> Vec<TestMail> {
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        if let Some(db) = self.db {
            let sending = balise_mail::testing::send_waiting(db);
            let sending = balise_mail::testing::capturing(self.mails.clone(), sending);
            balise_orm::testing::on_database(db, sending).await;
        }
        let mails = self.mails.lock().unwrap_or_else(|e| e.into_inner());
        mails
            .iter()
            .map(|mail| TestMail {
                from: mail.from.clone(),
                to: mail.to.clone(),
                subject: mail.subject.clone(),
                text: mail.text.clone(),
                html: mail.html.clone(),
            })
            .collect()
    }

    /// The job queue of the app: `app.jobs().run().await` runs what is queued, `pending()` and
    /// `failed()` read what is left.
    ///
    /// A request that queues a job (`jobs.enqueue(…)`) already runs it, and the jobs it
    /// queues, when `send()` returns, as a task it spawned: read their effects right after.
    /// What waits (`enqueue_in`, a job that failed and waits to be retried) is left to `run()`.
    ///
    /// ```ignore
    /// app.post("/listings").body(NewListing::fake()).send().await.assert_status(201);
    /// app.jobs().run().await; // delayed jobs and retries, without waiting
    /// assert!(app.jobs().failed().await.is_empty());
    /// ```
    #[cfg(all(feature = "jobs", any(feature = "postgres", feature = "sqlite")))]
    #[doc(alias("queue", "worker", "background", "sidekiq"))]
    pub fn jobs(&self) -> TestJobs<'_> {
        TestJobs { app: self }
    }

    /// What follows a command that committed, as after a request: the jobs it queued that are
    /// due are run, the files of the rows it deleted are removed.
    async fn after_command(&self) {
        #[cfg(all(feature = "jobs", any(feature = "postgres", feature = "sqlite")))]
        if let Some(db) = self.db {
            self.within(balise_jobs::testing::run_due(db))
                .await
                .unwrap_or_else(|error| panic!("{}", error.event().render_text(false)));
        }
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        if let Some(db) = self.db {
            self.within(balise_orm::testing::remove_deleted_files(db))
                .await;
        }
        balise_core::after::detached_done().await;
    }

    /// The database of the test.
    #[cfg(all(feature = "jobs", any(feature = "postgres", feature = "sqlite")))]
    fn database(&self) -> balise_orm::Db {
        self.db
            .expect("`app.jobs()` needs the test's database: ask for `db: Db` or `app: TestApp`")
    }

    /// A command of the app, `#[balise::command]`, as its binary would run it: its name, then
    /// its arguments, one item each. `.run()` runs it on the test's database, states, mails
    /// and fake services, its writes committed when it succeeds, and returns once the tasks it
    /// spawned and the jobs it queued are done.
    ///
    /// ```ignore
    /// let run = app.command(&["import-prices", "tests/prices.csv"]).run().await;
    /// run.assert_code(0);
    /// assert_eq!(run.stdout(), "2 prices imported\n");
    /// assert_eq!(Price::query().count(db).await?, 2);
    ///
    /// let run = app.command(&["purge"]).answer("y").run().await;
    /// ```
    #[doc(alias("manage_py", "artisan", "rake", "management_command", "cli"))]
    pub fn command(&self, words: &[&str]) -> TestCommand<'_> {
        TestCommand {
            app: self,
            words: words.iter().map(|word| word.to_string()).collect(),
            answers: None,
        }
    }

    /// Runs `work` as a request of this app would run: its states, mails, fake services and
    /// database.
    async fn within<T>(&self, work: impl Future<Output = T>) -> T {
        // On the heap: a future held by each layer and each branch here overflows the stack
        // of a test's thread.
        let work = balise_engine::settled(Box::pin(work));
        let work = balise_core::state::with_store(self.states(), work);
        #[cfg(feature = "mail")]
        let work = balise_mail::testing::capturing(self.mails.clone(), work);
        #[cfg(feature = "http")]
        let work = balise_http::testing::scoped(self.http.clone(), work);
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        if let Some(db) = self.db {
            return balise_orm::testing::on_database(db, work).await;
        }
        work.await
    }

    /// Declares what a service the app calls answers; the test never reaches the network.
    /// The URL is without its query (a `?` in it panics: use `.query(…)`), and the fake ends
    /// with what the service answers:
    ///
    /// ```ignore
    /// app.fake_http("https://api.frankfurter.dev/v1/latest")
    ///     .json(json!({ "base": "EUR", "rates": { "USD": 1.08 } }));
    /// app.fake_http("https://api.frankfurter.dev/v1/latest").status(503).empty();
    /// app.fake_http("https://api.frankfurter.dev/v1/latest").timeout();
    /// app.fake_http("https://api.frankfurter.dev/v1/quote").json(json!({ "total": 42 }));
    /// app.post("/quotes").body(json!({ "items": 3 })).send().await.assert_status(200);
    /// assert_eq!(app.http_calls()[0].method(), "POST");
    /// assert!(app.http_calls()[0].body().unwrap().contains("items"));
    /// ```
    ///
    /// A fake answers every method, `GET`, `POST`, `PUT`, `PATCH` or `DELETE`; `.method("POST")`
    /// limits it to one, to answer one method differently from the others. The body a call sent is `app.http_calls()[0].body()`.
    ///
    /// A fake that asks for parameters answers only the calls that send them: `.query(name,
    /// value)`, once per parameter, decoded; a call may send more. One endpoint called by town
    /// code, then by point and radius, has a fake for each, and a fake without `.query(…)` is
    /// the fallback for the other calls of the URL, also when it is declared later:
    ///
    /// ```ignore
    /// app.fake_http("https://api.geo.example/communes")
    ///     .query("codePostal", "75001").json(json!({ "towns": [{ "name": "Paris" }] }));
    /// app.fake_http("https://api.geo.example/communes")
    ///     .query("lat", "48.8").query("lon", "2.3").json(json!({ "towns": [{ "name": "Lutetia" }] }));
    /// ```
    ///
    /// `.once()` answers one call, and the `.once()` fakes of a URL answer in the order
    /// declared, before the others, which answer the calls left:
    ///
    /// ```ignore
    /// app.fake_http(url).once().status(503).empty();      // the 1st call
    /// app.fake_http(url).once().json(json!({ "ok": 1 })); // the 2nd
    /// app.fake_http(url).json(json!({ "ok": 2 }));        // the 3rd and later
    /// ```
    ///
    /// `.key("sha256:…")` declares the public key fingerprint a self-signed service shows
    /// (see `FakeHttp::key`). A stream of server-sent events, for `.events()`, is faked with
    /// `.events()`, its events, then `.end()`, `.cut()` or `.silent()` (see `FakeHttp::events`).
    ///
    /// Among the fakes that match a call, the `.once()` ones answer first, then the one that
    /// asks for the most parameters, the newest among equals. A fake replaces the older ones
    /// with the same URL, method rule and `.query(…)` set, so a test changes what a service
    /// says; a fake without `.method(…)` replaces those of any method. A call no fake
    /// answers fails the test: `UPS0008`, with the names of the parameters it sent and those
    /// the fakes ask for; one that comes after its `.once()` fakes are used up is `UPS0010`.
    #[cfg(feature = "http")]
    #[doc(alias("mock", "stub", "wiremock", "nock", "fake_service", "mock_http"))]
    pub fn fake_http(&self, url: &str) -> FakeHttp {
        FakeHttp::new(self.http.clone(), url)
    }

    /// The app's `Http`, to call a function without a route: `&app.http()` where it takes
    /// `&Http`, `app.http()` where it takes `Http`. `fake_http` answers its calls.
    ///
    /// ```ignore
    /// import(db, &app.http(), listing).await?;
    /// ```
    #[cfg(feature = "http")]
    pub fn http(&self) -> Http {
        balise_http::testing::client()
    }

    /// The calls the app made to other services so far, in order: their method, URL, headers
    /// and body.
    ///
    /// ```ignore
    /// let calls = app.http_calls();
    /// assert_eq!(calls[0].url(), "https://api.frankfurter.dev/v1/latest?base=EUR");
    /// assert_eq!(calls[0].query("base"), Some("EUR")); // decoded, the first of that name
    /// ```
    #[cfg(feature = "http")]
    pub fn http_calls(&self) -> Vec<HttpCall> {
        balise_http::testing::calls(&self.http)
    }

    /// Whether a stored file is still on the app's disk: a regular file at its path in
    /// `storage.dir`. A directory in its place, or nothing, is `false`. Once `send()` returns,
    /// the files of the rows its request deleted or replaced are already gone.
    ///
    /// ```ignore
    /// app.delete("/photos/ph_1").send().await.assert_status(204);
    /// assert!(!app.file_exists(&photo));
    /// ```
    #[doc(alias("exists", "is_deleted", "assert_file", "storage"))]
    pub fn file_exists(&self, file: &balise_core::file::StoredFile) -> bool {
        std::fs::metadata(file.absolute()).is_ok_and(|m| m.is_file())
    }

    /// Signs in as `user`, a row of the app's user model, without its password: the next
    /// requests carry its session, as after the sign-in route.
    ///
    /// It skips sign-in itself: the password, the lockout, and the confirmation of the email
    /// (`403` `AUTH0002` from the sign-in route), so the user may be one whose `confirmed_at`
    /// is `None`. To test what an unconfirmed account gets, call the app's sign-in route.
    ///
    /// ```ignore
    /// let ann = User::fake().create(db).await?;
    /// app.sign_in_as(&ann).await;
    /// app.get("/orders").send().await.assert_status(200);
    /// ```
    #[cfg(all(feature = "auth", any(feature = "postgres", feature = "sqlite")))]
    #[doc(alias("login_as", "act_as", "authenticate", "sign_in_as_new_user"))]
    pub async fn sign_in_as<U: balise_orm::Model>(&self, user: &U) {
        let db = self.db.unwrap_or_else(|| {
            panic!("`app.sign_in_as` writes the session in the test's database: the app has none")
        });
        let (name, token) = balise_auth::test_session(db, &user.row_id())
            .await
            .unwrap_or_else(|error| panic!("{}", error.event().render_text(false)));
        let mut cookies = self.cookies.lock().unwrap_or_else(|e| e.into_inner());
        cookies.retain(|(n, _)| *n != name);
        cookies.push((name, token));
    }

    /// The `Cookie` header of its next request, when it holds cookies.
    fn cookie_header(&self) -> Option<(String, String)> {
        let cookies = self.cookies.lock().unwrap_or_else(|e| e.into_inner());
        let pairs: Vec<String> = cookies.iter().map(|(n, v)| format!("{n}={v}")).collect();
        (!pairs.is_empty()).then(|| ("cookie".to_string(), pairs.join("; ")))
    }

    /// Keeps the cookies a response sets; one set empty, or expired, goes.
    fn keep_cookies(&self, headers: &[(&'static str, String)]) {
        let mut cookies = self.cookies.lock().unwrap_or_else(|e| e.into_inner());
        for (_, cookie) in headers.iter().filter(|(name, _)| *name == "set-cookie") {
            let mut parts = cookie.split(';');
            let Some((name, value)) = parts.next().and_then(|pair| pair.trim().split_once('='))
            else {
                continue;
            };
            let expired = parts.any(|part| part.trim().eq_ignore_ascii_case("max-age=0"));
            cookies.retain(|(n, _)| n != name);
            if !expired && !value.is_empty() {
                cookies.push((name.to_string(), value.to_string()));
            }
        }
    }

    fn request(&self, method: &'static str, path: &str) -> TestRequest<'_> {
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        TestRequest {
            app: self,
            method,
            path: format!("{}{path}", self.base),
            query: query.to_string(),
            headers: Vec::new(),
            body: Vec::new(),
            form: Vec::new(),
            #[cfg(feature = "http")]
            held: None,
        }
    }
}

/// A command of the app a test builds, then runs with `.run().await`.
pub struct TestCommand<'a> {
    app: &'a TestApp,
    words: Vec<String>,
    /// What is typed at its terminal, `None` when it has none.
    answers: Option<VecDeque<String>>,
}

impl TestCommand<'_> {
    /// What is typed at the next question of `console.ask` or `console.confirm`; given again
    /// for the next one. Without any, the command has no terminal, as in a script
    /// (`CFG0020`); a question with no answer left fails the test.
    ///
    /// ```ignore
    /// app.command(&["create-shop"]).answer("Paris").answer("y").run().await.assert_code(0);
    /// ```
    pub fn answer(mut self, line: &str) -> Self {
        self.answers
            .get_or_insert_default()
            .push_back(line.to_string());
        self
    }

    /// Runs it, as `./app <name> …` does.
    pub async fn run(self) -> TestRun {
        Box::pin(self.ran()).await
    }

    async fn ran(self) -> TestRun {
        let written = Buffer::default();
        let errors = Buffer::default();
        let unanswered = Arc::new(Mutex::new(None));
        let complain = |text: &str| errors.push(&format!("{text}\n"));
        let code = match balise_engine::read_command(&self.words) {
            Err(event) => panic!("{}", event.render_text(false)),
            Ok(Invocation::Help(usage)) => {
                written.push(&format!("{usage}\n"));
                0
            }
            Ok(Invocation::Refused { event, usage }) => {
                complain(&event.render_text(false));
                if let Some(usage) = usage {
                    complain(&usage);
                }
                2
            }
            Ok(Invocation::Run(command, work)) => {
                let terminal = Answers {
                    interactive: self.answers.is_some(),
                    answers: self.answers.unwrap_or_default(),
                    asked: errors.clone(),
                    unanswered: unanswered.clone(),
                };
                let console = Console::new(written.clone(), terminal);
                let app = self.app;
                let ran = Box::pin(balise_engine::run_command(command, work, console));
                let ran = Box::pin(app.within(ran)).await;
                app.after_command().await;
                match ran {
                    Ok(()) => 0,
                    Err(error) => {
                        complain(&error.event().render_text(false));
                        1
                    }
                }
            }
        };
        if let Some(question) = unanswered.lock().unwrap_or_else(|e| e.into_inner()).take() {
            panic!("the command asked `{question}`, and no `.answer(…)` is left for it");
        }
        TestRun {
            code,
            stdout: written.text(),
            stderr: errors.text(),
        }
    }
}

/// What a command of the app did, run by a test.
pub struct TestRun {
    code: i32,
    stdout: String,
    stderr: String,
}

impl TestRun {
    /// Its exit code: `0` when it succeeded, `1` when it failed, `2` when its arguments were
    /// refused.
    pub fn code(&self) -> i32 {
        self.code
    }

    /// What it wrote with `console.line`, or its help for `--help`.
    pub fn stdout(&self) -> &str {
        &self.stdout
    }

    /// Its questions and its error. What it logs goes with the test's output.
    pub fn stderr(&self) -> &str {
        &self.stderr
    }

    /// Fails the test unless the command exited with `code`, showing what it wrote.
    #[track_caller]
    pub fn assert_code(&self, code: i32) {
        assert!(
            self.code == code,
            "the command exited with {}, not {code}\nstdout: {}\nstderr: {}",
            self.code,
            self.stdout,
            self.stderr
        );
    }
}

/// An output of a command, kept.
#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);

impl Buffer {
    fn push(&self, text: &str) {
        let mut written = self.0.lock().unwrap_or_else(|e| e.into_inner());
        written.extend_from_slice(text.as_bytes());
    }

    fn text(&self) -> String {
        let written = self.0.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&written).into_owned()
    }
}

impl std::io::Write for Buffer {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let mut written = self.0.lock().unwrap_or_else(|e| e.into_inner());
        written.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The terminal of a test's command: the answers of `.answer(…)`, one per question.
struct Answers {
    interactive: bool,
    answers: VecDeque<String>,
    /// The questions go to its stderr, each on a line, as if answered.
    asked: Buffer,
    /// The first question no answer was left for.
    unanswered: Arc<Mutex<Option<String>>>,
}

impl Terminal for Answers {
    fn interactive(&self) -> bool {
        self.interactive
    }

    fn stdin_is_terminal(&self) -> bool {
        self.interactive
    }

    fn ask(&mut self, prompt: String) -> Answer<'_> {
        self.asked.push(&format!("{prompt}\n"));
        let answer = self.answers.pop_front();
        if answer.is_none() {
            let mut unanswered = self.unanswered.lock().unwrap_or_else(|e| e.into_inner());
            unanswered.get_or_insert(prompt.trim_end().to_string());
        }
        Box::pin(async move { Ok(answer) })
    }

    fn ask_hidden(&mut self, prompt: String) -> Answer<'_> {
        self.ask(prompt)
    }

    fn stdin_line(&mut self) -> Answer<'_> {
        let line = self.answers.pop_front();
        Box::pin(async move { Ok(line) })
    }

    fn say(&mut self, line: &str) {
        self.asked.push(&format!("{line}\n"));
    }

    fn done(&mut self, line: &str) {
        self.asked.push(&format!("{line}\n"));
    }
}

/// A request a test builds, then sends with `.send().await`.
pub struct TestRequest<'a> {
    app: &'a TestApp,
    method: &'static str,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    /// The parts of a `multipart/form-data` body, in order.
    form: Vec<Part>,
    /// The call to hold, and what runs while it waits.
    #[cfg(feature = "http")]
    held: Option<Held<'a>>,
}

/// `.during_call(url, meanwhile)`, until the request is sent.
#[cfg(feature = "http")]
struct Held<'a> {
    url: String,
    meanwhile: Box<dyn FnOnce() -> Pin<Box<dyn Future<Output = ()> + 'a>> + 'a>,
}

/// A part of a form: a text field, or a file.
enum Part {
    Field(String, String),
    File(String, TestFile),
}

/// The boundary between the parts of a form a test sends.
const BOUNDARY: &str = "balise-test-boundary";

impl<'a> TestRequest<'a> {
    /// Adds to the query string: `.query("status=paid&per_page=5")`.
    pub fn query(mut self, query: &str) -> Self {
        if !self.query.is_empty() {
            self.query.push('&');
        }
        self.query.push_str(query);
        self
    }

    /// Sends a header: `.header("x-api-key", "k")`.
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers
            .push((name.to_ascii_lowercase(), value.to_string()));
        self
    }

    /// Sends `Authorization: Bearer <token>`, as a server cron does.
    pub fn bearer(self, token: &str) -> Self {
        self.header("authorization", &format!("Bearer {token}"))
    }

    /// The JSON body: `CreateOrder::fake()` for a valid one, changed with
    /// `.set(|order| order.quantity = 2)`; `json!({ … })` for one the app must refuse. A
    /// `serde_json::Value` is not taken: write it with `json!`.
    pub fn body(mut self, body: impl SendJson) -> Self {
        let mut text = String::new();
        body.write_sent(&mut text);
        self.body = text.into_bytes();
        self.headers.retain(|(name, _)| name != "content-type");
        self.headers
            .push(("content-type".into(), "application/json".into()));
        self
    }

    /// A text field of a form: the body goes as `multipart/form-data`, the way an `Input`
    /// with files is read. `.field("caption", "New")`.
    pub fn field(mut self, name: &str, value: impl ToString) -> Self {
        self.form
            .push(Part::Field(name.to_string(), value.to_string()));
        self
    }

    /// A file of a form: `.file("logo", TestFile::sample("logo.png"))`. Given again for a
    /// field that takes several, a `Vec<File>`.
    pub fn file(mut self, name: &str, file: TestFile) -> Self {
        self.form.push(Part::File(name.to_string(), file));
        self
    }

    /// Pauses the request at its first call to `url`, runs `meanwhile`, then lets the call
    /// be answered: what another request writes between what this one read and what it does
    /// with the answer of a service.
    ///
    /// ```ignore
    /// app.fake_http(GEOCODER).json(json!({ "lat": 48.8 }));
    /// app.post("/properties/{id}/sources")
    ///     .during_call(GEOCODER, async || {
    ///         app.patch("/properties/{id}").body(moved).send().await.assert_status(200);
    ///     })
    ///     .send()
    ///     .await;
    /// ```
    ///
    /// The call held is the first this `send()` makes to `url` (any method and query), from
    /// its handler, a task it spawned or a job it queued; an event stream is held as it
    /// opens. The calls of the requests `meanwhile` sends are not held. Its fake is chosen
    /// when the call arrives, so `.once()` fakes go to calls in that order. A request that
    /// never calls `url` fails the test, `UPS0016`; a failed assertion in `meanwhile` fails
    /// it as any other. `meanwhile` must not wait for what the held request holds, such as a
    /// row its transaction locked: it fails after 30 s. Once per request.
    #[cfg(feature = "http")]
    #[doc(alias("pause", "race", "concurrent", "interleave"))]
    pub fn during_call(mut self, url: &str, meanwhile: impl AsyncFnOnce() + 'a) -> Self {
        assert!(
            self.held.is_none(),
            "a test request takes one `.during_call(…)`"
        );
        balise_http::testing::check_held_url(url);
        self.held = Some(Held {
            url: url.to_string(),
            meanwhile: Box::new(move || Box::pin(meanwhile())),
        });
        self
    }

    /// Sends it, through the app's routes, limits and handlers.
    pub async fn send(self) -> TestResponse {
        // Boxed, as is each layer below: a request sent while another is held would
        // otherwise not fit the stack of a test's thread in a debug build.
        Box::pin(self.answered()).await
    }

    async fn answered(mut self) -> TestResponse {
        if !self.form.is_empty() {
            assert!(
                self.body.is_empty(),
                "a test request has a JSON body, `.body(…)`, or a form, `.field(…)` and `.file(…)`, not both"
            );
            self.body = multipart(&self.form);
            self.headers.retain(|(name, _)| name != "content-type");
            self.headers.push((
                "content-type".into(),
                format!("multipart/form-data; boundary={BOUNDARY}"),
            ));
        }
        let app = self.app;
        if !self.headers.iter().any(|(name, _)| name == "cookie") {
            self.headers.extend(app.cookie_header());
        }
        let call = Call {
            method: self.method.to_string(),
            path: self.path,
            query: self.query,
            headers: self.headers,
            body: CallBody::Bytes(self.body),
        };
        let answer = Box::pin(balise_engine::answer_measured(
            app.server.clone(),
            call,
            false,
        ));
        // What the request spawned is done when it returns.
        let answer = Box::pin(balise_engine::settled(answer));
        // The jobs it queued, and those they queue, that are due now, are done too.
        #[cfg(all(feature = "jobs", any(feature = "postgres", feature = "sqlite")))]
        let answer = {
            let database = app.db;
            Box::pin(async move {
                let answered = answer.await;
                if let Some(db) = database {
                    balise_engine::settled(balise_jobs::testing::run_due(db))
                        .await
                        .unwrap_or_else(|error| panic!("{}", error.event().render_text(false)));
                }
                answered
            })
        };
        let answer = Box::pin(balise_core::state::with_store(app.states(), answer));
        #[cfg(feature = "mail")]
        let answer = Box::pin(balise_mail::testing::capturing(app.mails.clone(), answer));
        #[cfg(feature = "http")]
        let answer = Box::pin(balise_http::testing::scoped(app.http.clone(), answer));
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        let answer = async move {
            match app.db {
                Some(db) => {
                    let response = balise_orm::testing::on_database(db, answer).await;
                    // The files of the rows deleted go once the request committed.
                    balise_orm::testing::on_database(
                        db,
                        balise_orm::testing::remove_deleted_files(db),
                    )
                    .await;
                    response
                }
                None => answer.await,
            }
        };
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        let answer = Box::pin(answer);
        // Around all of it: what runs meanwhile is in none of the scopes of this request.
        #[cfg(feature = "http")]
        let (response, measured) = match self.held {
            Some(Held { url, meanwhile }) => {
                let meanwhile = async move { meanwhile().await };
                let ((response, measured), called) =
                    balise_http::testing::held(&url, meanwhile, answer).await;
                if !called {
                    never_called(&url, response.status);
                }
                (response, measured)
            }
            None => answer.await,
        };
        #[cfg(not(feature = "http"))]
        let (response, measured) = answer.await;
        if let Some(measured) = measured {
            over_budget(&measured);
        }
        app.keep_cookies(&response.headers);
        // A stored file, read as the connection would send it.
        let body = match &response.file {
            Some(file) => std::fs::read(file.absolute()).unwrap_or_default(),
            None => response.body,
        };
        TestResponse {
            status: response.status,
            headers: response.headers,
            body,
        }
    }
}

/// Fails the test whose request never made the call it was to be paused at: `UPS0016`.
#[cfg(feature = "http")]
fn never_called(url: &str, status: u16) -> ! {
    let status = status.to_string();
    let event = balise_core::event::Event::coded(
        balise_core::event::Level::Error,
        balise_core::error_codes::UPS0016,
        &[("url", url), ("status", &status)],
    );
    panic!("{}", event.render_text(false))
}

/// Fails the test when the request went past a budget of its route: `PERF0010`.
fn over_budget(measured: &balise_engine::Measured) {
    use balise_core::error_codes::PERF0010;
    use balise_core::text::format_size;
    let handler = &measured.handler;
    let mut over = Vec::new();
    if let Some(queries) = measured.queries
        && queries > measured.limits.queries
    {
        let fix = format!(
            "Read the rows in fewer queries: `.with(…)` for the relations of the rows, `Model::get_many(db, ids)` for rows by id. If the route needs more, raise `queries` under `[\"{handler}\"]` in `budgets.toml`: a sensitive decision, approved with `balise approve`."
        );
        over.push((
            format!("ran {queries} queries"),
            measured.limits.queries.to_string(),
            measured.origins.queries.shown(),
            fix,
        ));
    }
    if measured.response_size > measured.limits.response_size {
        let fix = format!(
            "Send less: a page of the list (`Page<T>`), or fewer fields in the `Output`. If the route needs more, raise `response_size` under `[\"{handler}\"]` in `budgets.toml`: a sensitive decision, approved with `balise approve`."
        );
        over.push((
            format!("answered {}", format_size(measured.response_size)),
            format_size(measured.limits.response_size),
            measured.origins.response_size.shown(),
            fix,
        ));
    }
    if over.is_empty() {
        return;
    }
    let text: Vec<String> = over
        .into_iter()
        .map(|(what, budget, origin, fix)| {
            let args = [
                ("handler", handler.as_str()),
                ("what", what.as_str()),
                ("budget", budget.as_str()),
                ("origin", origin.as_str()),
            ];
            format!(
                "{}  {}\n  fix: {}\n  more: balise explain {}",
                PERF0010.code(),
                PERF0010.format_message(&args),
                PERF0010.format_fix(&[("fix", &fix)]),
                PERF0010.code()
            )
        })
        .collect();
    panic!("{}", text.join("\n"));
}

/// The body of a form: each part between boundaries.
fn multipart(parts: &[Part]) -> Vec<u8> {
    let mut body = Vec::new();
    for part in parts {
        body.extend_from_slice(format!("--{BOUNDARY}\r\n").as_bytes());
        match part {
            Part::Field(name, value) => {
                let head = format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n");
                body.extend_from_slice(head.as_bytes());
                body.extend_from_slice(value.as_bytes());
            }
            Part::File(name, file) => {
                let head = format!(
                    "Content-Disposition: form-data; name=\"{name}\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n",
                    file.name, file.content_type
                );
                body.extend_from_slice(head.as_bytes());
                body.extend_from_slice(&file.content);
            }
        }
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    body
}

/// A file a test sends in a form, with `.file("logo", TestFile::sample("logo.png"))`.
#[doc(alias("upload", "multipart", "attachment"))]
pub struct TestFile {
    name: String,
    content_type: String,
    content: Vec<u8>,
}

impl TestFile {
    /// A file of the type its extension names, with content Balise recognizes as that type,
    /// since a route checks a file's content: `logo.png`, `report.pdf`, `sheet.csv`.
    pub fn sample(name: &str) -> TestFile {
        let Some((content_type, content)) = balise_core::file::sample(name) else {
            let known = balise_core::file::sample_extensions().join(", .");
            panic!("`{name}` has no extension of a type Balise checks: .{known}");
        };
        TestFile {
            name: name.to_string(),
            content_type: content_type.to_string(),
            content,
        }
    }

    /// A file with this content, which the route checks: its type is the one its
    /// extension names, `application/octet-stream` without one.
    pub fn new(name: &str, content: impl Into<Vec<u8>>) -> TestFile {
        let content_type = balise_core::file::sample(name)
            .map_or("application/octet-stream", |(content_type, _)| content_type);
        TestFile {
            name: name.to_string(),
            content_type: content_type.to_string(),
            content: content.into(),
        }
    }

    /// The same file, `size` long, in octets, for the limits of a route: its content is kept,
    /// then filled up, or cut.
    pub fn size(mut self, size: usize) -> TestFile {
        let fill = match self.content_type.starts_with("text/")
            || self.content_type == "application/json"
        {
            true => b' ',
            false => 0,
        };
        self.content.resize(size, fill);
        self
    }
}

/// How long [`TestSubscription::next`] waits for an event.
const EVENT_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// How long [`TestSubscription::error`] waits for a channel to be closed.
const CLOSE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// A subscription of a test to a channel: the events published on it, in order.
///
/// ```ignore
/// let mut live = app.subscribe(&format!("/shops/{}/orders", shop.id)).await;
/// app.post("/orders").body(CreateOrder::fake()).send().await.assert_status(201);
/// let event: OrderEvent = live.next().await.expect("an event").json();
/// ```
pub struct TestSubscription {
    path: String,
    /// Subscribed while it lives.
    session: Session,
    frames: Frames,
    status: u16,
    /// The error of the channel's handler, when it refused.
    refusal: String,
}

impl TestSubscription {
    /// `200` once subscribed, or the status the channel's handler refused it with.
    pub fn status(&self) -> u16 {
        self.status
    }

    /// Fails the test unless the subscription has this status: `200`, or a refusal.
    #[track_caller]
    pub fn assert_status(&self, status: u16) {
        assert!(
            self.status == status,
            "expected the status {status} for the subscription to `{}`, its channel answered {}: {}",
            self.path,
            self.status,
            self.refusal
        );
    }

    /// The next event published on it, or `None` when none comes within a second: what a
    /// request publishes is sent before its response.
    pub async fn next(&mut self) -> Option<TestEvent> {
        assert!(
            self.status < 300,
            "the subscription to `{}` was refused ({}): {}",
            self.path,
            self.status,
            self.refusal
        );
        loop {
            match self.frames.within(EVENT_WAIT).await? {
                Frame::Event { event, .. } => {
                    return Some(TestEvent {
                        json: event.to_string(),
                    });
                }
                Frame::Refused { status, error, .. } => {
                    panic!(
                        "the subscription to `{}` was closed ({status}): {error}",
                        self.path
                    )
                }
                Frame::Closed { code, message } => {
                    panic!(
                        "the subscription to `{}` was closed: {code} {message}",
                        self.path
                    )
                }
                Frame::Subscribed { .. } => continue,
            }
        }
    }

    /// Unsubscribes. When it was the last subscriber of a channel with a source, the source
    /// is stopped without its linger, and is gone when this returns.
    pub async fn close(self) {
        self.session.leave().await;
    }

    /// Why the channel was closed, or refused: waits for it, skipping the events that come
    /// before, and fails the test when it is still open after 5 seconds.
    ///
    /// ```ignore
    /// let mut live = app.subscribe("/servers/srv_1/metrics").await;
    /// assert_eq!(live.error().await.code(), "SRV0001"); // its source failed
    /// ```
    pub async fn error(&mut self) -> TestError {
        let (status, error) = if self.status >= 300 {
            (self.status, self.refusal.clone())
        } else {
            let end = std::time::Instant::now() + CLOSE_WAIT;
            loop {
                let left = end.saturating_duration_since(std::time::Instant::now());
                match self.frames.within(left).await {
                    Some(Frame::Refused { status, error, .. }) => break (status, error),
                    Some(Frame::Closed { code, message }) => panic!(
                        "the connection of the subscription to `{}` was closed: {code} {message}",
                        self.path
                    ),
                    Some(_) if !left.is_zero() => continue,
                    _ => panic!("the subscription to `{}` is still open", self.path),
                }
            }
        };
        let response = TestResponse {
            status,
            headers: Vec::new(),
            body: format!("{{\"error\":{error}}}").into_bytes(),
        };
        response.error()
    }
}

/// An event a test received from a channel.
pub struct TestEvent {
    json: String,
}

impl TestEvent {
    /// The event as JSON, as the client reads it.
    pub fn text(&self) -> &str {
        &self.json
    }

    /// The event, read as the `Output` it was published as.
    #[track_caller]
    pub fn json<T: ReadJson>(&self) -> T {
        let value = balise_core::json::parse(self.json.as_bytes()).unwrap_or(Value::Null);
        T::read_json(value).unwrap_or_else(|error| {
            panic!(
                "the event is not a `{}`: {error}\nevent: {}",
                short_name(std::any::type_name::<T>()),
                self.json
            )
        })
    }
}

/// What the app answered a test.
pub struct TestResponse {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

impl TestResponse {
    pub fn status(&self) -> u16 {
        self.status
    }

    /// A header of the response, by its name in lowercase.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The body as text.
    pub fn text(&self) -> &str {
        std::str::from_utf8(&self.body).unwrap_or("<not text>")
    }

    /// The body as it is, not read as text: a stored file the route sent, `res.raw_body()`.
    #[doc(alias("body", "file", "download", "binary"))]
    pub fn raw_body(&self) -> &[u8] {
        &self.body
    }

    /// Fails the test unless the status is `status`, with the body.
    #[track_caller]
    pub fn assert_status(&self, status: u16) {
        assert!(
            self.status == status,
            "expected the status {status}, the app answered {}: {}",
            self.status,
            self.text()
        );
    }

    /// The body read as `T`, an `Output` of the API: `let order: OrderView = res.json();`.
    #[track_caller]
    pub fn json<T: ReadJson>(&self) -> T {
        let value = self.value();
        T::read_json(value).unwrap_or_else(|error| {
            panic!(
                "the body is not a `{}`: {error}\nbody: {}",
                short_name(std::any::type_name::<T>()),
                self.text()
            )
        })
    }

    /// Fails the test unless the body has these values: keys `expected` does not name are
    /// not compared, and a list is compared item by item.
    #[track_caller]
    pub fn assert_json_includes(&self, expected: Value) {
        let found = self.value();
        if let Err(path) = includes(&found, &expected, "") {
            panic!("the body differs at `{path}`\nbody: {}", self.text());
        }
    }

    /// The error the app answered: `res.error().code()`, `res.error().fields()`.
    #[track_caller]
    pub fn error(&self) -> TestError {
        let value = self.value();
        let error = match &value {
            Value::Object(fields) => fields.iter().find(|(k, _)| k == "error").map(|(_, v)| v),
            _ => None,
        };
        let Some(Value::Object(error)) = error else {
            panic!(
                "the app answered {} without an error: {}",
                self.status,
                self.text()
            );
        };
        let text = |key: &str| match error.iter().find(|(k, _)| k == key) {
            Some((_, Value::Text(text))) => text.clone(),
            _ => String::new(),
        };
        let fields = match error.iter().find(|(k, _)| k == "fields") {
            Some((_, Value::Object(fields))) => fields
                .iter()
                .map(|(field, value)| {
                    let inner: &[(String, Value)] = match value {
                        Value::Object(inner) => inner,
                        _ => &[],
                    };
                    TestField {
                        name: field.clone(),
                        code: text_of(inner, "code"),
                        rule: text_of(inner, "rule"),
                        params: params_of(inner),
                        message: text_of(inner, "message"),
                    }
                })
                .collect(),
            _ => Vec::new(),
        };
        TestError {
            status: self.status,
            code: text("code"),
            message: text("message"),
            params: params_of(error),
            fields,
        }
    }

    #[track_caller]
    fn value(&self) -> Value {
        balise_core::json::parse(&self.body)
            .unwrap_or_else(|_| panic!("the body is not JSON: {}", self.text()))
    }
}

/// An error the app answered a test, as its body says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestError {
    status: u16,
    code: String,
    message: String,
    params: Vec<(String, String)>,
    fields: Vec<TestField>,
}

/// One field in error, as the body says it: `res.error().field("password")`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestField {
    name: String,
    code: String,
    rule: String,
    params: Vec<(String, String)>,
    message: String,
}

impl TestField {
    /// Its code: `VAL0006`.
    pub fn code(&self) -> &str {
        &self.code
    }

    /// The rule that failed, which an app shows in its own words: `length`, `required`.
    pub fn rule(&self) -> &str {
        &self.rule
    }

    /// A parameter of the rule as text: `min` of a `length` is `"8"`, `values` of a `one_of`
    /// is `["a","b"]`.
    pub fn param(&self, name: &str) -> Option<&str> {
        lookup(&self.params, name)
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

fn lookup<'a>(params: &'a [(String, String)], name: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn text_of(object: &[(String, Value)], key: &str) -> String {
    match object.iter().find(|(k, _)| k == key) {
        Some((_, Value::Text(text))) => text.clone(),
        _ => String::new(),
    }
}

/// The `params` of an error or of a field: texts as they are, numbers and lists as JSON.
fn params_of(object: &[(String, Value)]) -> Vec<(String, String)> {
    match object.iter().find(|(k, _)| k == "params") {
        Some((_, Value::Object(params))) => params
            .iter()
            .map(|(name, value)| {
                let shown = match value {
                    Value::Text(text) => text.clone(),
                    other => {
                        let mut out = String::new();
                        balise_core::json::write_value(&mut out, other);
                        out
                    }
                };
                (name.clone(), shown)
            })
            .collect(),
        _ => Vec::new(),
    }
}

impl TestError {
    pub fn status(&self) -> u16 {
        self.status
    }

    /// Its code: `VAL0001`, `DB0042`, or one of the app's.
    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// Each field in error with its code, in alphabetical order:
    /// `[("quantity", "VAL0006")]`. One field: `res.error().field("quantity")`. To look up
    /// a pair: `fields().iter().any(|(field, code)| *field == "quantity" && *code == "VAL0006")`.
    pub fn fields(&self) -> Vec<(&str, &str)> {
        self.fields
            .iter()
            .map(|field| (field.name.as_str(), field.code.as_str()))
            .collect()
    }

    /// One field in error, with its rule and params: `res.error().field("password")`.
    pub fn field(&self, name: &str) -> Option<&TestField> {
        self.fields.iter().find(|field| field.name == name)
    }

    /// An argument of the error's message, as text: `max` of `An order has at most {max} lines`.
    pub fn param(&self, name: &str) -> Option<&str> {
        lookup(&self.params, name)
    }
}

/// Whether `found` has what `expected` says; otherwise the path where it differs.
fn includes(found: &Value, expected: &Value, path: &str) -> Result<(), String> {
    let at = |key: &str| match path.is_empty() {
        true => key.to_string(),
        false => format!("{path}.{key}"),
    };
    match (found, expected) {
        (Value::Object(found), Value::Object(expected)) => {
            for (key, value) in expected {
                match found.iter().find(|(k, _)| k == key) {
                    Some((_, inner)) => includes(inner, value, &at(key))?,
                    None => return Err(at(key)),
                }
            }
            Ok(())
        }
        (Value::Array(found), Value::Array(expected)) if found.len() == expected.len() => {
            for (i, (found, expected)) in found.iter().zip(expected).enumerate() {
                includes(found, expected, &at(&i.to_string()))?;
            }
            Ok(())
        }
        (Value::Number(a), Value::Number(b)) if number(a) == number(b) => Ok(()),
        (found, expected) if found == expected => Ok(()),
        _ => Err(match path.is_empty() {
            true => "the body".to_string(),
            false => path.to_string(),
        }),
    }
}

fn number(number: &Number) -> f64 {
    match number {
        Number::Integer(n) => *n as f64,
        Number::Unsigned(n) => *n as f64,
        Number::Float(n) => *n,
    }
}

/// `orders::api::OrderView` as `OrderView`.
fn short_name(name: &str) -> &str {
    let generic = name.find('<').unwrap_or(name.len());
    let start = name[..generic].rfind("::").map_or(0, |i| i + 2);
    &name[start..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_writes_what_it_is_given() {
        let note: Option<&str> = None;
        let value = crate::__json!({ "quantity": 0, "tags": ["a", { "b": null }], "note": note, "price": -1.5 });
        let mut text = String::new();
        balise_core::json::write_value(&mut text, &value);
        assert_eq!(
            text,
            r#"{"note":null,"price":-1.5,"quantity":0,"tags":["a",{"b":null}]}"#
        );
    }

    #[test]
    fn an_error_says_its_fields_rules_and_params() {
        let body = br#"{"error":{"code":"VAL0001","message":"Invalid fields: password","fields":{"password":{"code":"VAL0006","rule":"length","params":{"min":8,"max":128,"unit":"characters","values":["a","b"]},"message":"must have from 8 to 128 characters"}},"request_id":"r"}}"#;
        let response = TestResponse {
            status: 422,
            headers: Vec::new(),
            body: body.to_vec(),
        };
        let error = response.error();
        assert_eq!(error.fields(), [("password", "VAL0006")]);
        let field = error.field("password").unwrap();
        assert_eq!((field.code(), field.rule()), ("VAL0006", "length"));
        assert_eq!(field.param("min"), Some("8"));
        assert_eq!(field.param("unit"), Some("characters"));
        assert_eq!(field.param("values"), Some(r#"["a","b"]"#));
        assert_eq!(field.param("other"), None);
        assert_eq!(field.message(), "must have from 8 to 128 characters");
        assert!(error.field("email").is_none());
        assert_eq!(error.param("max"), None);
    }

    #[test]
    fn a_partial_check_ignores_what_it_does_not_name() {
        let found =
            balise_core::json::parse(br#"{"id":"x","quantity":2,"lines":[{"n":1,"a":true}]}"#)
                .unwrap();
        let expected = crate::__json!({ "quantity": 2.0, "lines": [{ "n": 1 }] });
        assert_eq!(includes(&found, &expected, ""), Ok(()));
        let other = crate::__json!({ "lines": [{ "n": 2 }] });
        assert_eq!(includes(&found, &other, ""), Err("lines.0.n".to_string()));
        assert_eq!(short_name("app::orders::api::OrderView"), "OrderView");
        assert_eq!(
            short_name("balise_core::page::Page<app::OrderView>"),
            "Page<app::OrderView>"
        );
    }
}

/// A mail the app sent in a test, captured: `app.mails().await`.
#[cfg(feature = "mail")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestMail {
    pub from: String,
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
}

#[cfg(feature = "mail")]
impl TestMail {
    /// Its links, `https://…` and `http://…`, in its text then its HTML, each once: what the
    /// user would follow.
    pub fn links(&self) -> Vec<String> {
        let mut links: Vec<String> = Vec::new();
        for part in std::iter::once(self.text.as_str()).chain(self.html.as_deref()) {
            let mut rest = part;
            while let Some(at) = ["https://", "http://"]
                .iter()
                .filter_map(|scheme| rest.find(scheme))
                .min()
            {
                let link = &rest[at..];
                let end = link
                    .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')'))
                    .unwrap_or(link.len());
                let found = link[..end].trim_end_matches(['.', ',', ';']);
                if !links.iter().any(|l| l == found) {
                    links.push(found.to_string());
                }
                rest = &link[end..];
            }
        }
        links
    }
}

#[cfg(all(test, feature = "mail"))]
mod mail_tests {
    use super::*;

    #[test]
    fn the_links_of_a_mail_are_found_once() {
        let mail = TestMail {
            from: "app@localhost".into(),
            to: "ann@example.com".into(),
            subject: "Reset".into(),
            text: "Follow https://app.test/reset?token=abc. Or (http://app.test/help)".into(),
            html: Some(r#"<a href="https://app.test/reset?token=abc">Reset</a>"#.into()),
        };
        assert_eq!(
            mail.links(),
            ["https://app.test/reset?token=abc", "http://app.test/help"]
        );
    }
}

/// The job queue of a test's app: `app.jobs()`.
#[cfg(all(feature = "jobs", any(feature = "postgres", feature = "sqlite")))]
pub struct TestJobs<'a> {
    app: &'a TestApp,
}

#[cfg(all(feature = "jobs", any(feature = "postgres", feature = "sqlite")))]
impl TestJobs<'_> {
    /// Runs everything in the queue, without waiting: delayed jobs now, and a job that
    /// failed again at once, until it succeeds or has used its attempts and is given up.
    /// The jobs they queue run too, and the tasks they spawn are waited for. Fails the test
    /// when a job takes more than 30 s.
    pub async fn run(&self) {
        let db = self.app.database();
        let ran = self.app.within(balise_jobs::testing::run_all(db)).await;
        if let Err(error) = ran {
            panic!("{}", error.event().render_text(false));
        }
    }

    /// The jobs still queued, those waiting for a retry included, in the order they were
    /// queued.
    pub async fn pending(&self) -> Vec<TestJob> {
        self.read(balise_jobs::testing::pending(self.app.database()))
            .await
    }

    /// The jobs given up after their last attempt, the latest first.
    pub async fn failed(&self) -> Vec<TestJob> {
        self.read(balise_jobs::testing::failed(self.app.database()))
            .await
    }

    /// Ends the leases of the jobs being run, as if the workers that held them had died: the
    /// jobs are taken again by the next `run()`.
    pub async fn expire_leases(&self) {
        let db = self.app.database();
        let done = self
            .app
            .within(balise_jobs::testing::expire_leases(db))
            .await;
        if let Err(error) = done {
            panic!("{}", error.event().render_text(false));
        }
    }

    async fn read(
        &self,
        read: impl Future<Output = Result<Vec<balise_jobs::testing::QueuedJob>, Error>>,
    ) -> Vec<TestJob> {
        match self.app.within(read).await {
            Ok(jobs) => jobs
                .into_iter()
                .map(|job| TestJob {
                    job: job.job,
                    payload: job.payload,
                    attempts: job.attempts,
                    error: job.error,
                })
                .collect(),
            Err(error) => panic!("{}", error.event().render_text(false)),
        }
    }
}

/// A job in the queue of a test: `app.jobs().pending().await`.
#[cfg(all(feature = "jobs", any(feature = "postgres", feature = "sqlite")))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestJob {
    /// The module path of its function: `app::listings::read_listing`.
    pub job: String,
    /// Its payload, as JSON.
    pub payload: String,
    /// The attempts made so far.
    pub attempts: u32,
    /// What the last attempt failed with; for a job given up, why.
    pub error: Option<String>,
}
