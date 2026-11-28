//! What a channel's handler returns, the name of one of its instances, and publishing.

use std::marker::PhantomData;

use balise_core::error::Error;
use balise_core::handler::{FromRequest, IntoResponse, Request, Response};
use balise_core::output::Output;
use balise_core::task::FromTask;

/// What a channel's handler returns once it allows the subscription: `Ok(Channel::open())`.
/// `E` is the `Output` its events are.
pub struct Channel<E> {
    event: PhantomData<fn() -> E>,
}

impl<E: Output> Channel<E> {
    /// Allows the subscription.
    pub fn open() -> Channel<E> {
        Channel { event: PhantomData }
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
/// never when it fails; in a task, the same once the task returns `Ok`.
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
