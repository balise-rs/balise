//! Authentication: sessions in a cookie, kept in the database, the app's user model, and
//! sign-in.
//!
//! A session is a random token in an `HttpOnly` cookie; the database keeps its hash only, in
//! the table `balise_sessions`, which Balise manages as the app's own tables: the migrations
//! create it. A session ends after `session.idle` without a request, or `session.lifetime`
//! after it started, and at once when it is signed out or revoked, with its subscriptions.
//! Each lookup is kept in memory for `session.cache`: another instance sees a revocation
//! within that time.
//!
//! The user model is the app's, in `src/users/model.rs`: `#[auth::user]` checks the fields
//! sign-in needs and gives it `User::authenticate`. Passwords are hashed with Argon2id;
//! failed sign-ins are counted per identifier, and per device for a browser that signed in
//! before. By email, the links of its mails, which confirm an email or reset a password,
//! hold a token that works once.

mod accounts;
mod commands;
mod current;
mod password;
mod session;
mod session_cache;
mod settings;
mod table;
mod terminal;
mod tokens;
mod user;

#[doc(hidden)]
pub use accounts::Delays;
#[doc(hidden)]
pub use balise_core::registry::__linkme;
#[doc(hidden)]
pub use commands::{USER_MODELS, UserCommand, UserModel};
pub use current::Current;
pub use password::hash_password;
pub use session::Sessions;
#[cfg(feature = "dev")]
#[doc(hidden)]
pub use session::dev_sign_in;
#[doc(hidden)]
pub use session::{SessionUser, test_session};
pub use settings::password_at_sign_up;
#[doc(hidden)]
pub use terminal::{Answer, Terminal, Tty};
pub use tokens::Purpose;
#[doc(hidden)]
pub use tokens::{invalid_link, link, link_requirements, redeem};
pub use user::normalize;
#[doc(hidden)]
pub use user::{AuthUser, authenticate};

// Production sessions use a `Secure` cookie, which requires HTTPS outside bare loopback.
balise_core::__register_config_check!(AUTH_CONFIG, settings::requirements);
