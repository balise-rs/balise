//! Subscriptions, whatever their transport: which channels a connection asks for, each one
//! allowed by its handler, run as a `GET` of its path with the connection's headers, then
//! run again every `realtime.recheck`. SSE ([`crate::sse`]) is the only transport; WebSocket
//! will be a second one.

use std::panic::Location;
use std::sync::Arc;

use balise_core::error::Error;
use balise_core::error_codes::{RT0002, RT0003, RT0005, RT0007};
use balise_core::event::{Event, Level};
use balise_core::handler::{Method, Source};
use balise_core::json::Value;
use balise_core::panic::Catch;
use balise_core::registry::{self, Route};
use balise_core::router::Match;
use balise_realtime::{Ending, Feed, Session, error_of, key};
use hyper::Request;
use hyper::body::Incoming;

use crate::{Call, CallBody, REQUEST, Server, answer, handle, request_id, tasks};

/// Where a page subscribes to its channels, under the API base: `?c=/shops/shop_1/orders`
/// for each.
pub const PATH: &str = "/_channels";

/// The channels a request asks to subscribe to: those of `{base}/_channels?c=…`, or the
/// channel its path is. `None` for a request that is not a subscription.
pub fn asked(server: &Server, request: &Request<Incoming>) -> Option<Vec<String>> {
    if request.method() != hyper::Method::GET {
        return None;
    }
    let path = request.uri().path();
    if path == format!("{}{PATH}", server.router.base()) {
        let query = request.uri().query().unwrap_or_default();
        return Some(
            query
                .split('&')
                .filter_map(|pair| pair.strip_prefix("c="))
                .map(balise_core::text::percent_decode)
                .filter(|channel| !channel.is_empty())
                .collect(),
        );
    }
    match server.router.find(Some(Method::Get), path) {
        Match::Found { route, path, .. } if route.channel => Some(vec![path]),
        _ => None,
    }
}

/// The headers a subscription's handler reads: the connection's.
pub fn headers(request: &Request<Incoming>) -> Vec<(String, String)> {
    request
        .headers()
        .iter()
        .filter_map(|(name, value)| {
            Some((name.as_str().to_string(), value.to_str().ok()?.to_string()))
        })
        .collect()
}

/// Subscribes `session` to each of `channels`, each once, `realtime.max_channels` at most:
/// those past it are refused, `RT0005`.
pub async fn subscribe_all(
    server: &Arc<Server>,
    session: &Session,
    channels: &[String],
    headers: &[(String, String)],
) {
    let max = server.realtime.max_channels;
    let mut asked: Vec<&String> = Vec::new();
    for channel in channels {
        if !asked.contains(&channel) {
            asked.push(channel);
        }
    }
    for (i, channel) in asked.into_iter().enumerate() {
        match i < max {
            true => subscribe(server, session, channel, headers, true).await,
            false => refuse_past_max(server, session, channel),
        }
    }
}

/// Subscribes `session` to `channel` once its handler allows it, logged as a request; or
/// refuses it, with the handler's error, or `RT0002` when no channel has this path.
/// `spawned`, as for [`answer`]: a test runs the handler where it calls, with its database.
pub async fn subscribe(
    server: &Arc<Server>,
    session: &Session,
    channel: &str,
    headers: &[(String, String)],
    spawned: bool,
) {
    let Some((instance, route)) = instance(server, channel) else {
        return refuse_unknown(server, session, channel);
    };
    let response = answer(server.clone(), call(server, channel, headers), spawned).await;
    if response.status >= 300 {
        return session.refuse(channel, response.status, error_of(&response.body));
    }
    match response.source {
        Some(source) => {
            let feed = feed(server, route, channel, source);
            session.subscribe_fed(instance, channel.to_string(), feed);
        }
        None => session.subscribe(instance, channel.to_string()),
    }
}

/// Runs the handler of each channel of `session` again, quietly: a channel it refuses now
/// is closed, `RT0003`.
pub async fn recheck(server: &Arc<Server>, session: &Session, headers: &[(String, String)]) {
    for channel in session.channels() {
        let (response, _) = handle(
            server.clone(),
            call(server, &channel, headers),
            request_id(),
        )
        .await;
        if response.status >= 300 {
            let code = response
                .error
                .as_ref()
                .map_or_else(|| response.status.to_string(), |e| e.code().to_string());
            Event::coded(Level::Warn, RT0003, &[("path", &channel), ("code", &code)]).emit();
            session.refuse(&channel, response.status, error_of(&response.body));
        }
    }
}

/// The instance of a channel `channel` is: its declared path and values, and its route.
/// `None` when no channel has this path.
fn instance(server: &Server, channel: &str) -> Option<(String, &'static Route)> {
    let full = format!("{}{channel}", server.router.base());
    match server.router.find(Some(Method::Get), &full) {
        Match::Found { route, params, .. } if route.channel => {
            let values: Vec<String> = params.into_iter().map(|(_, value)| value).collect();
            Some((key(route.path, &values), route))
        }
        _ => None,
    }
}

fn call(server: &Server, channel: &str, headers: &[(String, String)]) -> Call {
    Call {
        method: "GET".into(),
        path: format!("{}{channel}", server.router.base()),
        query: String::new(),
        headers: headers.to_vec(),
        body: CallBody::Bytes(Vec::new()),
    }
}

/// A channel's source, run as the work of no request: no transaction, nothing deferred. Its
/// logs carry an ID of its own, and how it ends is logged and told to its subscribers.
fn feed(
    server: &Server,
    route: &'static Route,
    channel: &str,
    Source { work, at }: Source,
) -> Feed {
    let work = Catch(tasks::watch(
        registry::source_scoped(work),
        "a channel's source",
    ));
    let request_id = request_id();
    let details = server.error_details;
    let channel = channel.to_string();
    let id = request_id.clone();
    let run = async move {
        let result = work.await;
        ending(route, &channel, at, &id, details, result)
    };
    let run = REQUEST.scope((request_id, route), run);
    // A test's source reads the test's states.
    let work: std::pin::Pin<Box<dyn Future<Output = Ending> + Send>> =
        match balise_core::state::scoped() {
            Some(store) => Box::pin(balise_core::state::with_store(store, run)),
            None => Box::pin(run),
        };
    Feed {
        work,
        linger: server.realtime.source_linger,
        stopping: server.stopping.subscribe(),
    }
}

/// Logs how a source ended, and what its subscribers are answered.
fn ending(
    route: &'static Route,
    channel: &str,
    at: &'static Location<'static>,
    request_id: &str,
    details: bool,
    result: Result<Result<(), Error>, balise_core::panic::PanicReport>,
) -> Ending {
    let (error, level) = match result {
        Ok(Ok(())) => {
            let error = Error::coded(410, RT0007, &[("path", channel)]);
            (error, Some(Level::Info))
        }
        Ok(Err(error)) => (error, None),
        Err(report) => {
            let what = format!("The source of `{}`", route.handler_name());
            (Error::panicked(&what, report), None)
        }
    };
    let mut event = error.event();
    if let Some(level) = level {
        event.level = level;
    }
    let at = format!("{}:{}", at.file(), at.line());
    for (name, value) in [("channel", channel.to_string()), ("source_at", at)] {
        event.fields.push((name.into(), Value::Text(value)));
    }
    event.request_id = Some(request_id.to_string());
    event.handler = Some(route.handler_name());
    event.emit();
    let response = error.into_response(request_id, details);
    Ending {
        status: response.status,
        error: error_of(&response.body),
    }
}

fn refuse_unknown(server: &Server, session: &Session, channel: &str) {
    refuse_with(
        server,
        session,
        channel,
        Error::coded(404, RT0002, &[("path", channel)]),
    );
}

fn refuse_past_max(server: &Server, session: &Session, channel: &str) {
    let max = server.realtime.max_channels.to_string();
    let error = Error::coded(400, RT0005, &[("path", channel), ("max", &max)]);
    refuse_with(server, session, channel, error);
}

fn refuse_with(server: &Server, session: &Session, channel: &str, error: Error) {
    let mut event = error.event();
    event.level = Level::Warn;
    event.emit();
    let status = error.status();
    let response = error.into_response(&request_id(), server.error_details);
    session.refuse(channel, status, error_of(&response.body));
}
