//! Channels: what a client subscribes to, and what the app publishes on them.
//!
//! What every transport shares is here: a channel's handler result ([`Channel`]), the
//! typed name of one of its instances ([`Topic`]), publishing ([`Channels`]), deferred until
//! the request or task that publishes succeeds, and the hub that hands each event to the
//! [`Session`] of each connection subscribed, with its bounded buffer. A transport (SSE now,
//! WebSocket later) only opens the connection, subscribes its session, and writes the
//! [`Frame`]s it receives in its own way.

mod channel;
mod deferred;
mod hub;

pub use channel::{Channel, Channels, Topic, key};
pub use deferred::deferred;
pub use hub::{Frame, Frames, Session, close_tagged, epoch, error_of, publish};
