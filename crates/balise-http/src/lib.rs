//! Calling another service: `http.get(url).json::<T>().await?` in a handler or a task.
//!
//! The client is Balise's own: hyper and rustls stay inside, so no type of theirs reaches the
//! app or its error messages. A failing service is an error with a code (`UPS0001` to
//! `UPS0015`), answered `502`, `504` or `500`; in tests, nothing reaches the network, and
//! `app.fake_http(url)` says what the service answers.

mod client;
mod http;
mod pin;
mod settings;
mod sse;
#[cfg(feature = "test")]
#[doc(hidden)]
pub mod testing;
mod url;

pub use http::{Http, HttpEvent, HttpEvents, HttpRequest, HttpResponse};
