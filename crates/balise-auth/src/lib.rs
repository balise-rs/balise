//! Authentication: sessions in a cookie, kept in the database. The current user comes on
//! top of them.
//!
//! A session is a random token in an `HttpOnly` cookie; the database keeps its hash only, in
//! the table `balise_sessions`, which Balise manages as the app's own tables: the migrations
//! create it. A session ends after `session.idle` without a request, or `session.lifetime`
//! after it started, and at once when it is signed out or revoked, with its subscriptions.

mod session;
mod table;

#[doc(hidden)]
pub use session::SessionUser;
pub use session::Sessions;
