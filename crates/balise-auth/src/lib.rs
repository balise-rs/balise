//! Authentication: sessions in a cookie, kept in the database, the app's user model, and
//! sign-in.
//!
//! A session is a random token in an `HttpOnly` cookie; the database keeps its hash only, in
//! the table `balise_sessions`, which Balise manages as the app's own tables: the migrations
//! create it. A session ends after `session.idle` without a request, or `session.lifetime`
//! after it started, and at once when it is signed out or revoked, with its subscriptions.
//!
//! The user model is the app's, in `src/users/model.rs`: `#[auth::user]` checks the fields
//! sign-in needs and gives it `User::authenticate`. Passwords are hashed with Argon2id;
//! failed sign-ins are counted per identifier, and per device for a browser that signed in
//! before.

mod current;
mod password;
mod session;
mod settings;
mod table;
mod user;

pub use current::Current;
pub use password::hash_password;
#[doc(hidden)]
pub use session::SessionUser;
pub use session::Sessions;
#[doc(hidden)]
pub use user::{AuthUser, authenticate, normalize};
