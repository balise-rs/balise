//! HTTP engine wrapper: startup, shutdown, error capture.
//!
//! hyper and Tokio are used here and nowhere else. Nothing from them crosses this crate's
//! boundary into the facade: errors leave as Balise events with their codes.

mod assets;
mod commands;
mod csrf;
#[cfg(feature = "dev")]
mod front;
#[cfg(feature = "dev")]
mod introspect;
#[cfg(feature = "dev")]
mod mails;
#[cfg(feature = "dev")]
mod seeds;
mod shutdown;
mod sse;
mod start;
mod startup;
mod subscriptions;
mod tasks;
#[cfg(feature = "test")]
mod testing;

pub use commands::{Invocation, read_command, run_command};
pub use shutdown::signal;
pub use shutdown::{stopped, stopping};
pub use start::{balise_command, start};
pub use startup::{run as run_startups, run_all as run_all_startups, started};
pub use tasks::{Shared, SharedRead, SharedWrite, as_task, blocking, run_job, sleep, spawn};
#[cfg(feature = "test")]
pub use testing::{run_test, settled, subscribe_test, test_server};

use std::convert::Infallible;
use std::future::{Future, poll_fn};
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::pin::pin;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use balise_core::body::{BodySource, Progress, RequestBody};
use balise_core::config::Asset;
use balise_core::config::load::Files;
use balise_core::config::{Config, RealtimeConfig};
use balise_core::error::Error;
use balise_core::error_codes;
use balise_core::error_codes::{
    EXT0001, HTTP0001, HTTP0002, HTTP0003, HTTP0004, HTTP0005, HTTP0006, HTTP0007, HTTP0008,
    HTTP0012, HTTP0013, RUN0001, SEC0001,
};
use balise_core::event::{Event, Level, RequestLine};
use balise_core::findings;
use balise_core::handler::{self, Method};
use balise_core::limits::{Limits, Origins, RouteLimits};
use balise_core::log::{self, Notes, RequestContext};
use balise_core::panic::Catch;
use balise_core::registry::{self, Route};
use balise_core::router::{HEALTH_PATHS, Match, Router};
use balise_core::state;
use balise_core::text::format_duration;
use bytes::Bytes;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Empty, Full};
use hyper::body::{Body as _, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;
use tokio::sync::watch;

/// How long to wait before accepting again when the process is out of file descriptors.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

/// At most one report per period for the same accept error, with the number of occurrences.
const REPORT_PERIOD: Duration = Duration::from_secs(1);

/// What must hold of the app and its configuration for its code to run: to serve, or a
/// command of it.
#[allow(clippy::result_large_err)] // once per run: the size costs nothing
fn checks(config: &Config) -> Result<(), Event> {
    error_codes::check_app_codes()?;
    registry::check_commands()?;
    registry::check_linked_inputs()?;
    balise_core::settings::check()?;
    // What the modules need of the configuration, which `config check` reports as well.
    if let Some(need) = registry::config_checks()
        .iter()
        .flat_map(|check| check(config))
        .next()
    {
        return Err(need.event);
    }
    for check in registry::startup_checks() {
        check()?;
    }
    Ok(())
}

/// Builds the router from the registered routes, starts the runtime, runs the startup tasks
/// of the optional modules (the ORM's migrations) and serves, with each route's limits,
/// until `SIGTERM` or Ctrl-C. Never returns: exits with `0` after a graceful shutdown, and on
/// a fatal error, reports it and exits with a non-zero code.
pub fn run(config: Config, limits: RouteLimits, files: Files) -> ! {
    if let Err(event) = checks(&config) {
        fail(event);
    }
    balise_core::file::set_storage(&config.storage_dir);
    let server = match Router::build(registry::routes(), &config.api_base()) {
        Ok(router) => Arc::new(Server::with_limits(router, &config, limits).serving(files.assets)),
        Err(event) => fail(event),
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => fail(
            Event::coded(Level::Error, RUN0001, &[("cause", &error.to_string())]).with_cause(error),
        ),
    };
    runtime.block_on(async {
        for crash in balise_core::panic::previous_crashes() {
            crash.emit();
        }
        for task in registry::startup_tasks() {
            if let Err(event) = task(&config, &files).await {
                fail(event);
            }
        }
        if let Err(event) = state::create(&state::STATES, registry::routes(), &config).await {
            fail(event);
        }
        #[cfg(feature = "dev")]
        seeds::new_database().await;
        // After the migrations, the states and the dev data, before the first request.
        if let Err(event) = startup::run_all().await {
            fail(event);
        }
        let store = count_findings(&config);
        match bind(&config.address()).await {
            Ok(listener) => serve(listener, server, shutdown::signal()).await,
            Err(event) => fail(event),
        }
        // What the last minute counted.
        if let Some(store) = store {
            save_findings(store).await;
        }
    });
    // Tasks still running past the shutdown timeout stop here.
    std::process::exit(0)
}

/// In production, with a module that keeps them: findings are counted, and go to its store
/// every minute.
fn count_findings(config: &Config) -> Option<&'static registry::FindingsStore> {
    let store = registry::findings_store()
        .filter(|_| config.environment == balise_core::config::Environment::Prod)?;
    findings::enable();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(findings::EVERY);
        every.tick().await;
        loop {
            every.tick().await;
            save_findings(store).await;
        }
    });
    Some(store)
}

/// Whether the last save failed: said once, until one succeeds.
static UNSAVED: AtomicBool = AtomicBool::new(false);

/// Gives the store what was counted; what it refuses is counted again for the next time.
async fn save_findings(store: &'static registry::FindingsStore) {
    let counted = findings::take();
    if counted.is_empty() {
        return;
    }
    match store(counted.clone()).await {
        Ok(()) => UNSAVED.store(false, Ordering::Relaxed),
        Err(cause) => {
            findings::restore(counted);
            if !UNSAVED.swap(true, Ordering::Relaxed) {
                Event::new(
                    Level::Info,
                    "The findings could not be saved: they are kept for the next attempt",
                )
                .with_cause(cause)
                .emit();
            }
        }
    }
}

/// Opens the listening socket, or the event explaining why it could not.
#[allow(clippy::result_large_err)] // startup only: the size costs nothing
pub async fn bind(address: &str) -> Result<TcpListener, Event> {
    TcpListener::bind(address)
        .await
        .map_err(|error| listen_event(address, &error))
}

/// One code per cause, so that each fix matches its cause.
fn listen_event(address: &str, error: &io::Error) -> Event {
    let code = match error.kind() {
        io::ErrorKind::AddrInUse => HTTP0001,
        io::ErrorKind::PermissionDenied => HTTP0004,
        io::ErrorKind::AddrNotAvailable => HTTP0005,
        _ => HTTP0006,
    };
    Event::coded(Level::Error, code, &[("address", address)]).with_cause(error)
}

/// What an accept error means, and what to do next.
enum AcceptError {
    /// The client gave up while the connection was being opened: try the next one.
    FromClient(Event),
    /// The process is out of file descriptors: wait before accepting again.
    OutOfFiles(Event),
    /// Not recognized: report and keep accepting.
    Other(Event),
}

fn accept_error(error: &io::Error) -> AcceptError {
    if error.kind() == io::ErrorKind::ConnectionAborted {
        return AcceptError::FromClient(Event::coded(
            Level::Debug,
            HTTP0002,
            &[("cause", &error.to_string())],
        ));
    }
    if is_out_of_files(error) {
        return AcceptError::OutOfFiles(
            Event::coded(Level::Error, HTTP0007, &[]).with_cause(error),
        );
    }
    AcceptError::Other(
        Event::coded(Level::Error, EXT0001, &[("cause", &error.to_string())]).with_cause(error),
    )
}

/// `EMFILE` (per process) or `ENFILE` (system-wide). The standard library has no `ErrorKind`
/// for them, so they are recognized by their OS code.
fn is_out_of_files(error: &io::Error) -> bool {
    #[cfg(unix)]
    const CODES: &[i32] = &[24, 23];
    #[cfg(windows)]
    const CODES: &[i32] = &[10024];
    #[cfg(not(any(unix, windows)))]
    const CODES: &[i32] = &[];
    error
        .raw_os_error()
        .is_some_and(|code| CODES.contains(&code))
}

/// Reports a repeated error at most once per period, with how many times it happened.
struct Throttle {
    last_report: Option<Instant>,
    unreported: u32,
}

impl Throttle {
    fn report(&mut self, event: Event) {
        if let Some(event) = self.admit(event, Instant::now()) {
            event.emit();
        }
    }

    /// The event to show now, if any, carrying the count of those held back since the last one.
    fn admit(&mut self, event: Event, now: Instant) -> Option<Event> {
        if self
            .last_report
            .is_some_and(|last| now - last < REPORT_PERIOD)
        {
            self.unreported += 1;
            return None;
        }
        let event = match self.unreported {
            0 => event,
            n => {
                let cause = event.cause.clone().unwrap_or_default();
                event.with_cause(format!("{cause}, {n} more times since the last report"))
            }
        };
        self.last_report = Some(now);
        self.unreported = 0;
        Some(event)
    }
}

/// What every request needs: the routes, their limits, and the state of the server.
#[derive(Debug)]
pub struct Server {
    router: Router,
    limits: RouteLimits,
    error_details: bool,
    shutdown_timeout: Duration,
    realtime: RealtimeConfig,
    /// The origins of other sites whose pages may change data (`SEC0001`).
    trusted_origins: Vec<String>,
    /// What `/ready` answers: true while connections are accepted.
    ready: AtomicBool,
    /// Set once the shutdown starts: subscriptions, which never end by themselves, close.
    stopping: watch::Sender<bool>,
    /// The front end's build, in production.
    assets: assets::Assets,
}

impl Server {
    /// A server whose routes have the limits their declarations and `config` give, without
    /// `budgets.toml`.
    pub fn new(router: Router, config: &Config) -> Server {
        // Without budgets, nothing can be wrong.
        let limits = RouteLimits::resolve(registry::routes(), config, "")
            .unwrap_or_else(|_| unreachable!("limits without budgets always resolve"));
        Server::with_limits(router, config, limits)
    }

    /// A server with the limits given; the optional modules read `config`.
    pub fn with_limits(router: Router, config: &Config, limits: RouteLimits) -> Server {
        registry::configure(config);
        Server {
            router,
            limits,
            error_details: config.error_details,
            shutdown_timeout: config.shutdown_timeout,
            realtime: config.realtime,
            trusted_origins: config.security.trusted_origins.clone(),
            ready: AtomicBool::new(false),
            stopping: watch::Sender::new(false),
            assets: assets::Assets::default(),
        }
    }

    /// The same, serving the front end's build outside the API base.
    pub fn serving(mut self, assets: &'static [Asset]) -> Server {
        self.assets = assets::Assets::new(assets);
        self
    }
}

/// The body of a hyper request, read by Balise's extractors.
struct HyperBody(Incoming);

impl BodySource for HyperBody {
    fn poll_chunk(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Vec<u8>, String>>> {
        loop {
            return match Pin::new(&mut self.0).poll_frame(cx) {
                Poll::Pending => Poll::Pending,
                Poll::Ready(None) => Poll::Ready(None),
                Poll::Ready(Some(Err(error))) => Poll::Ready(Some(Err(error.to_string()))),
                Poll::Ready(Some(Ok(frame))) => match frame.into_data() {
                    Ok(data) => Poll::Ready(Some(Ok(data.to_vec()))),
                    // Trailers carry no body.
                    Err(_) => continue,
                },
            };
        }
    }
}

/// Accepts connections until `shutdown` resolves, then waits for what is in progress (see
/// [`shutdown`]). Each connection, and each request, runs in its own task: a client that
/// disconnects does not cancel the handler.
pub async fn serve(listener: TcpListener, server: Arc<Server>, shutdown: impl Future<Output = ()>) {
    let mut throttle = Throttle {
        last_report: None,
        unreported: 0,
    };
    // Each connection holds a receiver: once they are all dropped, the connections are closed.
    let (connections, stopping) = watch::channel(false);
    let mut shutdown = pin!(shutdown);
    server.ready.store(true, Ordering::SeqCst);
    loop {
        let accepted = poll_fn(|cx| match shutdown.as_mut().poll(cx) {
            Poll::Ready(()) => Poll::Ready(None),
            Poll::Pending => listener.poll_accept(cx).map(Some),
        })
        .await;
        let (stream, peer) = match accepted {
            None => break,
            Some(Ok(accepted)) => accepted,
            Some(Err(error)) => {
                match accept_error(&error) {
                    AcceptError::FromClient(event) => event.emit(),
                    AcceptError::OutOfFiles(event) => {
                        throttle.report(event);
                        tokio::time::sleep(ACCEPT_BACKOFF).await;
                    }
                    AcceptError::Other(event) => throttle.report(event),
                }
                continue;
            }
        };
        let server = server.clone();
        let service = service_fn(move |request| respond(server.clone(), request));
        let connection = http1::Builder::new()
            .serve_connection(TokioIo::new(stream), service)
            .with_upgrades();
        // Closed after its request in progress once the shutdown starts.
        let connection = Catch(Box::pin(shutdown::graceful(connection, stopping.clone())));
        tokio::spawn(async move {
            match connection.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => connection_event(&error, peer).emit(),
                Err(report) => report.event("A connection").emit(),
            }
        });
    }
    server.ready.store(false, Ordering::SeqCst);
    server.stopping.send_replace(true);
    // They never end by themselves: cancelled, not waited for as tasks are.
    let _ = tokio::time::timeout(server.shutdown_timeout, balise_realtime::stop_sources()).await;
    drop(listener);
    drop(stopping);
    shutdown::drain(server.shutdown_timeout, connections).await;
}

/// A request, whatever brought it: a connection, or a test.
pub struct Call {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: Vec<(String, String)>,
    pub body: CallBody,
}

pub enum CallBody {
    /// Read from the connection as it arrives.
    Incoming(Incoming),
    /// Held in memory: a test's.
    Bytes(Vec<u8>),
}

/// What a response sends: its whole body, or a stream, the events of channels.
pub(crate) type Body = BoxBody<Bytes, Infallible>;

/// Answers one request from a connection.
async fn respond(
    server: Arc<Server>,
    request: Request<Incoming>,
) -> Result<Response<Body>, Infallible> {
    #[cfg(feature = "dev")]
    if request.method() == hyper::Method::GET && request.uri().path() == mails::PAGE {
        return Ok(mails::page());
    }
    // The sign-in of `balise page` and `balise call`: an app without a front end has it too.
    #[cfg(feature = "dev")]
    if request.method() == hyper::Method::GET && request.uri().path() == front::ENTER {
        return Ok(front::enter(request.uri().query().unwrap_or_default()).await);
    }
    #[cfg(feature = "dev")]
    if let Some(port) = front::port()
        && assets::serves(server.router.base(), request.uri().path())
    {
        return Ok(front::forward(port, server.router.base(), request).await);
    }
    if !server.assets.is_empty()
        && assets::serves(server.router.base(), request.uri().path())
        && let Some(response) =
            server
                .assets
                .answer(request.method(), request.uri().path(), request.headers())
    {
        return Ok(response);
    }
    if let Some(channels) = subscriptions::asked(&server, &request) {
        return Ok(sse::open(server, channels, &request).await);
    }
    let (parts, body) = request.into_parts();
    let headers = parts
        .headers
        .iter()
        .filter_map(|(name, value)| {
            Some((name.as_str().to_string(), value.to_str().ok()?.to_string()))
        })
        .collect();
    let call = Call {
        method: parts.method.to_string(),
        path: parts.uri.path().to_string(),
        query: parts.uri.query().unwrap_or_default().to_string(),
        headers,
        body: CallBody::Incoming(body),
    };
    Ok(to_hyper(answer(server, call, true).await))
}

/// Answers a request, and logs it. `spawned`: in a task of its own, so that a client that
/// disconnects does not cancel the handler; a test awaits it where it calls.
pub async fn answer(server: Arc<Server>, call: Call, spawned: bool) -> handler::Response {
    answer_measured(server, call, spawned).await.0
}

/// What a request measured against the budgets of its route, for a test, which fails past
/// them. `None` without a route.
#[derive(Debug, Clone)]
pub struct Measured {
    /// `orders::list`.
    pub handler: String,
    /// When the `orm` module counts them.
    pub queries: Option<u32>,
    pub response_size: usize,
    pub limits: Limits,
    pub origins: Origins,
}

/// Answers a request as [`answer`] does, with what it measured.
pub async fn answer_measured(
    server: Arc<Server>,
    call: Call,
    spawned: bool,
) -> (handler::Response, Option<Measured>) {
    let started = Instant::now();
    // Set once; whoever answers first, a server or a test.
    log::set_context(current_request);
    log::set_notes(note_request);
    let request_id = request_id();
    let method = call.method.clone();
    let is_head = method == "HEAD";
    let path = call.path.clone();
    // In dev, the page that made the call, which the script of the front end says.
    #[cfg(feature = "dev")]
    let page = front::page(&call.headers);
    #[cfg(not(feature = "dev"))]
    let page = None;
    // In dev, the session `balise page --session` keeps what the app sets.
    #[cfg(feature = "dev")]
    let session = front::session(&call.headers);
    let details = server.error_details;
    let notes = Arc::new(std::sync::Mutex::new(Notes::default()));
    let handled = NOTES.scope(
        notes.clone(),
        handle(server.clone(), call, request_id.clone()),
    );
    let handled = Catch(Box::pin(handled));
    let handled = match spawned {
        true => tokio::spawn(handled).await,
        false => Ok(handled.await),
    };
    let (mut response, route) = match handled {
        Ok(Ok(handled)) => handled,
        // The handler's own panic was answered inside; this one is Balise's.
        Ok(Err(report)) => {
            let error = Error::panicked("Balise's request handling", report);
            (error.into_response(&request_id, details), None)
        }
        Err(error) => {
            let cause = error.to_string();
            let error = Error::coded(500, EXT0001, &[("cause", &cause)]).with_cause(cause);
            (error.into_response(&request_id, details), None)
        }
    };
    // A stored file is looked for before the request is logged: one missing is an error.
    if let Some(file) = response.file.take() {
        let path = file.absolute();
        let found = tokio::task::spawn_blocking(move || std::fs::metadata(path)).await;
        let error = match found {
            Ok(Ok(metadata)) if metadata.is_file() => {
                response
                    .headers
                    .push(("content-length", metadata.len().to_string()));
                response.file = Some(file);
                None
            }
            Ok(Ok(_)) => Some(file.failed(std::io::ErrorKind::NotFound.into())),
            Ok(Err(cause)) => Some(file.failed(cause)),
            Err(error) => {
                let cause = error.to_string();
                Some(Error::coded(500, EXT0001, &[("cause", &cause)]).with_cause(cause))
            }
        };
        if let Some(error) = error {
            response = error.into_response(&request_id, details);
        }
    }
    // Every answer says which request it is, for `balise trace` and for any client.
    response.headers.push(("x-request-id", request_id.clone()));
    let health_check =
        matches!(method.as_str(), "GET" | "HEAD") && HEALTH_PATHS.contains(&path.as_str());
    let line = RequestLine {
        method,
        path,
        status: response.status,
        duration_us: started.elapsed().as_micros() as u64,
        queries: None,
        query_budget: None,
        response_over: None,
        warnings: Vec::new(),
    };
    let notes = std::mem::take(&mut *notes.lock().unwrap_or_else(|e| e.into_inner()));
    // Against the budgets of its route: its summary says what went past them.
    let measured = route.map(|route| Measured {
        handler: route.handler_name(),
        queries: notes.queries,
        // An error's body is Balise's, not what the route answers.
        response_size: match response.status {
            ..400 => response.body.len(),
            _ => 0,
        },
        limits: server.limits.get(route),
        origins: server.limits.origins(route),
    });
    let line = RequestLine {
        queries: notes.queries,
        query_budget: measured.as_ref().and_then(|measured| {
            let budget = measured.limits.queries;
            measured.queries.filter(|q| *q > budget).map(|_| budget)
        }),
        response_over: measured
            .as_ref()
            .filter(|m| m.response_size > m.limits.response_size)
            .map(|m| (m.response_size as u64, m.limits.response_size as u64)),
        warnings: notes.warnings,
        ..line
    };
    #[cfg(feature = "dev")]
    if let (Some(measured), Some(route)) = (&measured, route)
        && balise_core::journal::auditing()
    {
        audited(&line, &request_id, route, measured);
    }
    #[cfg(feature = "dev")]
    if let Some(name) = session {
        front::keep_session(
            &name,
            response
                .headers
                .iter()
                .filter(|(header, _)| header.eq_ignore_ascii_case("set-cookie"))
                .map(|(_, value)| value.clone()),
        );
    }
    log_request(line, &request_id, route, &mut response, health_check, page);
    // RFC 9110: a HEAD answer carries the same status and headers as GET, including
    // Content-Length, and no body. A stored file is never opened or read.
    if is_head {
        if response.file.take().is_none()
            && !matches!(response.status, 100..=199 | 204 | 304)
            && !response
                .headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        {
            response
                .headers
                .push(("content-length", response.body.len().to_string()));
        }
        response.body.clear();
    }
    (response, measured)
}

/// What a request of a test measured, for `balise audit`: `{"kind":"request",…}`.
#[cfg(feature = "dev")]
fn audited(line: &RequestLine, request_id: &str, route: &Route, measured: &Measured) {
    use balise_core::json::{Number, Value};
    let text = |text: &str| Value::Text(text.to_string());
    let count = |n: u64| Value::Number(Number::Unsigned(n));
    let mut record = vec![
        ("kind".to_string(), text("request")),
        ("request_id".to_string(), text(request_id)),
        ("handler".to_string(), text(&measured.handler)),
        ("location".to_string(), text(&route.location())),
        ("method".to_string(), text(&line.method)),
        ("path".to_string(), text(&line.path)),
        ("status".to_string(), count(u64::from(line.status))),
        ("duration_us".to_string(), count(line.duration_us)),
        (
            "response_size".to_string(),
            count(measured.response_size as u64),
        ),
        (
            "response_budget".to_string(),
            count(measured.limits.response_size as u64),
        ),
        (
            "query_budget".to_string(),
            count(u64::from(measured.limits.queries)),
        ),
        (
            "warnings".to_string(),
            Value::Array(line.warnings.iter().map(|code| text(code)).collect()),
        ),
    ];
    if let Some(queries) = measured.queries {
        record.push(("queries".to_string(), count(u64::from(queries))));
    }
    balise_core::journal::record(&Value::Object(record));
}

/// `/health` and `/ready`, for orchestrators.
fn health(server: &Server, path: &str) -> Option<handler::Response> {
    let [health, ready] = HEALTH_PATHS;
    let answer = |status, state: &str| {
        Some(handler::Response::json(
            status,
            format!(r#"{{"status":"{state}"}}"#),
        ))
    };
    match path {
        p if p == health => answer(200, "ok"),
        p if p == ready && server.ready.load(Ordering::SeqCst) => answer(200, "ready"),
        p if p == ready => answer(503, "stopping"),
        _ => None,
    }
}

/// Logs a request: its error first when it is a `5xx`, then its summary; each with the
/// page of the front end that made it, when it is known.
fn log_request(
    line: RequestLine,
    request_id: &str,
    route: Option<&'static Route>,
    response: &mut handler::Response,
    health_check: bool,
    page: Option<String>,
) {
    let handler = match health_check {
        true => Some("health check".to_string()),
        false => route.map(Route::handler_name),
    };
    let page = page.map(|page| ("page".to_string(), balise_core::json::Value::Text(page)));
    let error = response.error.take();
    if let Some(error) = &error
        && error.status() >= 500
    {
        let mut event = error.event();
        event.handler = handler.clone();
        event.request_id = Some(request_id.to_string());
        event.fields.extend(page.clone());
        event.emit();
    }
    let mut summary = Event::request(line, request_id);
    // Orchestrators ask every few seconds: their requests would drown the others.
    if health_check {
        summary.level = Level::Debug;
    }
    summary.handler = handler;
    if let Some(error) = &error {
        error.summarize(&mut summary);
    }
    summary.fields.extend(page);
    summary.emit();
}

tokio::task_local! {
    /// The request the current task runs, for application logs.
    pub(crate) static REQUEST: (String, &'static Route);
}

tokio::task_local! {
    /// What the summary of the request running says beyond its outcome. The tasks it starts
    /// do not share them.
    static NOTES: Arc<std::sync::Mutex<Notes>>;
}

pub(crate) fn note_request(change: &mut dyn FnMut(&mut Notes)) {
    let _ = NOTES.try_with(|notes| change(&mut notes.lock().unwrap_or_else(|e| e.into_inner())));
}

pub(crate) fn current_request() -> Option<RequestContext> {
    REQUEST
        .try_with(|(request_id, route)| RequestContext {
            request_id: request_id.clone(),
            handler: route.handler_name(),
            route: format!("{} {}", route.method.as_str(), route.path),
        })
        .ok()
}

#[cfg(feature = "dev")]
pub(crate) fn current_route_location() -> Option<String> {
    REQUEST
        .try_with(|(_, route)| {
            balise_core::watch::in_application(route.file).then(|| route.location())
        })
        .ok()
        .flatten()
}

/// Routes and runs a request; the route is returned for the logs.
async fn handle(
    server: Arc<Server>,
    call: Call,
    request_id: String,
) -> (handler::Response, Option<&'static Route>) {
    let _handling = tasks::REQUESTS.enter();
    let details = server.error_details;
    let fail = |error: Error| (error.into_response(&request_id, details), None);
    let method = Method::parse(&call.method);
    let path = call.path.as_str();
    if matches!(method, Some(Method::Get | Method::Head))
        && let Some(response) = health(&server, path)
    {
        return (response, None);
    }
    match server.router.find(method, path) {
        Match::Found {
            route,
            params,
            path,
        } => {
            if route.method != Method::Get
                && let Some(origin) = csrf::refused(&call.headers, &server.trusted_origins)
            {
                let args = [
                    ("method", call.method.as_str()),
                    ("path", call.path.as_str()),
                    ("origin", origin.as_str()),
                ];
                let error = Error::coded(403, SEC0001, &args);
                return (error.into_response(&request_id, details), Some(route));
            }
            let limits = server.limits.get(route);
            #[cfg(feature = "dev")]
            balise_core::journal::route(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64),
                &request_id,
                &call.method,
                &call.path,
                &call.query,
                route,
                &params,
                &limits,
            );
            let body = match call.body {
                CallBody::Incoming(body) => RequestBody::new(HyperBody(body), limits.body_size),
                CallBody::Bytes(bytes) => RequestBody::from_bytes(bytes, limits.body_size),
            };
            let progress = body.progress();
            // What the handler reads of its cookies, beside the headers it is given.
            let cookies: Vec<(String, String)> = (call.headers.iter())
                .filter(|(header, _)| header == "cookie")
                .cloned()
                .collect();
            let request = handler::Request {
                method: method.unwrap_or(route.method),
                path,
                params,
                query: call.query,
                headers: call.headers,
                body,
                limits,
                request_id: request_id.clone(),
                error_details: details,
                cache: Default::default(),
            };
            let answering = registry::Answering {
                request_id: request_id.clone(),
                error_details: details,
            };
            // Its guards first, in the scopes of the request: they read the database too.
            let guards = registry::guards_of(route.module);
            let invoke = route.invoke;
            let guarded: handler::ResponseFuture = Box::pin(async move {
                let mut request = request;
                for guard in guards {
                    if let Some(refused) = (guard.check)(&mut request).await {
                        return refused;
                    }
                }
                invoke(request).await
            });
            let handler = registry::request_scoped(guarded, &answering);
            // What it publishes goes once its response is not an error: after its commit.
            let handler = balise_realtime::deferred(handler, |response: &handler::Response| {
                response.status < 400
            });
            // And the work it defers, the mails it sends without a database.
            let handler = balise_core::after::scoped(handler, |response: &handler::Response| {
                response.status < 400
            });
            // And the cookies it sets.
            let handler = balise_core::cookies::scoped(cookies, handler);
            let handler = Catch(tasks::watch(handler, "a handler"));
            let handler = REQUEST.scope((request_id.clone(), route), handler);
            // A timeout cancels the handler, reading of the body included.
            let response = match tokio::time::timeout(limits.timeout, handler).await {
                Ok(Ok(response)) => response,
                Ok(Err(report)) => {
                    let what = format!("`{}`", route.handler_name());
                    Error::panicked(&what, report).into_response(&request_id, details)
                }
                Err(_) => {
                    let timeout = format_duration(limits.timeout);
                    let handler = route.handler_name();
                    let args = [("timeout", timeout.as_str()), ("handler", handler.as_str())];
                    let error = match progress.get() {
                        Progress::Reading => Error::coded(408, HTTP0012, &args),
                        Progress::Waiting | Progress::Done => Error::coded(503, HTTP0013, &args),
                    };
                    error.into_response(&request_id, details)
                }
            };
            (response, Some(route))
        }
        Match::MethodNotAllowed { allowed } => {
            let allowed: Vec<&str> = allowed.iter().map(|m| m.as_str()).collect();
            let allowed = allowed.join(", ");
            let (mut response, route) = fail(Error::coded(
                405,
                HTTP0008,
                &[
                    ("method", call.method.as_str()),
                    ("path", path),
                    ("allowed", &allowed),
                ],
            ));
            response.headers.push(("allow", allowed));
            (response, route)
        }
        Match::NotFound => fail(Error::coded(
            404,
            HTTP0003,
            &[("method", call.method.as_str()), ("path", path)],
        )),
    }
}

/// A short identifier for a request, as logs show it: `req_7f3a2c`. Unique enough to find a
/// request in the logs, not a secret.
fn request_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    static SEED: OnceLock<u64> = OnceLock::new();
    let seed = *SEED.get_or_init(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64)
    });
    // SplitMix64 over a counter: consecutive requests get unrelated-looking ids.
    let mut x = seed.wrapping_add(
        COUNTER
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15),
    );
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    format!("req_{:06x}", x & 0xFF_FFFF)
}

fn to_hyper(response: handler::Response) -> Response<Body> {
    let body = match response.file {
        Some(file) => sse::Stream::from_file(file.absolute()).boxed(),
        None if response.body.is_empty() => Empty::new().boxed(),
        None => Full::new(Bytes::from(response.body)).boxed(),
    };
    let mut hyper_response = Response::new(body);
    *hyper_response.status_mut() =
        StatusCode::from_u16(response.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    for (name, value) in response.headers {
        if let Ok(value) = hyper::header::HeaderValue::from_str(&value) {
            hyper_response
                .headers_mut()
                .append(hyper::header::HeaderName::from_static(name), value);
        }
    }
    hyper_response
}

/// Classifies a connection error: caused by the client (`debug`), or not recognized.
fn connection_event(error: &hyper::Error, peer: SocketAddr) -> Event {
    let from_client = error.is_parse()
        || error.is_incomplete_message()
        || error.is_closed()
        || error.is_canceled()
        || error.is_body_write_aborted()
        || error.is_timeout();
    if from_client {
        Event::coded(
            Level::Debug,
            HTTP0002,
            &[("cause", &format!("{error} ({peer})"))],
        )
    } else {
        Event::coded(Level::Error, EXT0001, &[("cause", &error.to_string())]).with_cause(error)
    }
}

fn fail(event: Event) -> ! {
    event.emit();
    std::process::exit(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_listen_cause_has_its_own_code() {
        let code = |kind| {
            listen_event("0.0.0.0:80", &io::Error::from(kind))
                .code
                .unwrap()
                .code()
        };
        assert_eq!(code(io::ErrorKind::AddrInUse), "HTTP0001");
        assert_eq!(code(io::ErrorKind::PermissionDenied), "HTTP0004");
        assert_eq!(code(io::ErrorKind::AddrNotAvailable), "HTTP0005");
        assert_eq!(code(io::ErrorKind::Other), "HTTP0006");
    }

    #[test]
    #[cfg(unix)]
    fn out_of_files_is_recognized() {
        let error = io::Error::from_raw_os_error(24);
        assert!(matches!(accept_error(&error), AcceptError::OutOfFiles(_)));
    }

    #[test]
    fn an_aborted_connection_is_the_client() {
        let error = io::Error::from(io::ErrorKind::ConnectionAborted);
        assert!(
            matches!(accept_error(&error), AcceptError::FromClient(event) if event.level == Level::Debug)
        );
    }

    #[test]
    fn a_repeated_error_is_reported_once_per_period_with_a_count() {
        let mut throttle = Throttle {
            last_report: None,
            unreported: 0,
        };
        let event = || Event::coded(Level::Error, HTTP0007, &[]).with_cause("os error 24");
        let start = Instant::now();

        assert!(throttle.admit(event(), start).is_some());
        assert!(
            throttle
                .admit(event(), start + Duration::from_millis(100))
                .is_none()
        );
        assert!(
            throttle
                .admit(event(), start + Duration::from_millis(200))
                .is_none()
        );
        let next = throttle.admit(event(), start + REPORT_PERIOD).unwrap();
        assert_eq!(
            next.cause.as_deref(),
            Some("os error 24, 2 more times since the last report")
        );
    }
}
