//! What a channel's handler returns, the name of one of its instances, and publishing.

use std::marker::PhantomData;
use std::panic::Location;

use balise_core::error::Error;
use balise_core::handler::{FromRequest, IntoResponse, Request, Response, Source};
use balise_core::output::Output;
use balise_core::task::{FromTask, Task, task_future};

/// What a channel's handler returns once it allows the subscription: `Ok(Channel::open())`.
/// `E` is the `Output` its events are.
pub struct Channel<E> {
    event: PhantomData<fn() -> E>,
    source: Option<Source>,
}

impl<E: Output> Channel<E> {
    /// Allows the subscription.
    pub fn open() -> Channel<E> {
        Channel {
            event: PhantomData,
            source: None,
        }
    }

    /// Allows the subscription to a channel fed by `source`, work that lasts as long as
    /// someone is subscribed: an `async move` closure with services as parameters, like a
    /// task's.
    ///
    /// ```ignore
    /// #[channel("/servers/{server_id}/metrics")]
    /// async fn server_metrics(server_id: Path<ServerId>, db: Db) -> Result<Channel<Metrics>> {
    ///     Server::get(db, server_id).await?; // who may subscribe
    ///     Ok(Channel::fed_by(async move |channels: Channels, http: Http| {
    ///         loop {
    ///             let metrics = read_metrics(&http, server_id).await?;
    ///             channels.publish(server_metrics(server_id), metrics); // sent at once
    ///             balise::sleep(Duration::from_secs(1)).await;
    ///         }
    ///     }))
    /// }
    /// ```
    ///
    /// Each instance of the channel (each path) has one source, shared by its subscribers:
    /// the first one starts it, and it is stopped `realtime.source_linger` (10 s) after the
    /// last one has left, or when the app stops, at its current `await`. **It is built by the
    /// request of the first subscriber and serves all of them: it depends on the path only,
    /// and must capture nothing about who subscribes** (no user, no rights, no preference).
    /// Who may subscribe stays decided by the handler, for each subscriber.
    ///
    /// What it publishes is sent at once. It has no transaction: each statement of its `db`
    /// commits on its own. A source that fails closes its subscriptions with its error, and
    /// one that returns `Ok(())` closes them with `RT0007`; Balise does not restart it, the
    /// next subscription does. A subscriber that joins gets the events sent from then on.
    ///
    /// Each event makes the reads of the channel's resource stale, as any channel's: for a
    /// source that sends often, the page subscribes with `invalidate: false`.
    #[doc(alias("source", "stream", "live", "feed", "producer", "interval", "poll"))]
    #[track_caller]
    pub fn fed_by<Params>(source: impl Task<Params>) -> Channel<E> {
        let at = Location::caller();
        Channel {
            event: PhantomData,
            source: Some(Source {
                work: task_future(source),
                at,
            }),
        }
    }
}

impl<E> IntoResponse for Channel<E> {
    const ANSWERS: balise_core::handler::Answers = balise_core::handler::Answers::Nothing;

    fn into_response(self, _: &Request) -> Response {
        Response {
            status: 200,
            headers: Vec::new(),
            body: Vec::new(),
            error: None,
            file: None,
            source: self.source,
        }
    }
}

#[cfg(feature = "dev")]
impl<E: Output + balise_core::describe::DescribeOutput> balise_core::describe::DescribeResponse
    for Channel<E>
{
    fn describe(route: &mut balise_core::describe::RouteBuilder) {
        let ty = E::describe(route.types());
        route.answers(200, Some(ty));
    }
}

/// One instance of a channel, to publish on: `shop_orders(shop_id)`, the function of the same
/// name as the channel's handler, which `#[channel]` writes.
pub struct Topic<E> {
    key: String,
    event: PhantomData<fn(E)>,
}

impl<E> Topic<E> {
    #[doc(hidden)]
    pub fn new(path: &'static str, values: Vec<String>) -> Topic<E> {
        Topic {
            key: key(path, &values),
            event: PhantomData,
        }
    }
}

/// What subscribers and publishers of one instance of a channel share: its declared path,
/// and the values of its parameters, as the path's segments read them.
pub fn key(path: &str, values: &[String]) -> String {
    let mut key = path.to_string();
    for value in values {
        key.push('\0');
        key.push_str(value);
    }
    key
}

/// Publishes events on channels, in a handler or a task: `channels: Channels`. An event
/// published in a request is sent once it succeeds, after its transaction is committed, and
/// never when it fails; in a task, the same once the task returns `Ok`; in the source of a
/// channel ([`Channel::fed_by`]), at once.
pub struct Channels {
    _private: (),
}

impl Channels {
    /// Publishes `event` to the subscribers of `topic`: `channels.publish(shop_orders(shop_id),
    /// OrderEvent { … })`.
    pub fn publish<E: Output>(&self, topic: Topic<E>, event: E) {
        let mut json = String::new();
        event.write_json(&mut json);
        crate::deferred::publish(topic.key, json);
    }
}

impl FromRequest for Channels {
    async fn from_request(_: &mut Request) -> Result<Channels, Error> {
        Ok(Channels { _private: () })
    }
}

impl FromTask for Channels {
    async fn from_task() -> Result<Channels, Error> {
        Ok(Channels { _private: () })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_instance_is_its_path_and_values() {
        assert_eq!(
            key("/shops/{shop_id}/orders", &["shop_1".into()]),
            "/shops/{shop_id}/orders\0shop_1"
        );
        assert_eq!(key("/live", &[]), "/live");
    }
}
