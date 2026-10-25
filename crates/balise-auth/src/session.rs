//! Sessions: started, ended and revoked by [`Sessions`]; read by the current user.

use std::fmt::Write as _;
use std::sync::RwLock;
use std::time::Duration;

use balise_core::config::{Config, Environment, Kind, Setting};
use balise_core::cookies;
use balise_core::error::Error;
use balise_core::extract::FromParam;
use balise_core::handler::{FromRequest, Request};
use balise_core::task::FromTask;
use balise_core::time::DateTime;
use balise_orm::{Db, Row, row_column};
use sha2::{Digest, Sha256};

use crate::table::RowId;

/// How long a session lasts after it started, whatever its use.
const LIFETIME: &str = "session.lifetime";
/// How long a session lasts without a request.
const IDLE: &str = "session.idle";

const DEFAULT_LIFETIME: Duration = Duration::from_secs(30 * 24 * 3600);
const DEFAULT_IDLE: Duration = Duration::from_secs(7 * 24 * 3600);

/// How often a session's last request is written: not at each one.
const TOUCH: Duration = Duration::from_secs(3600);

/// What the configuration says of sessions.
struct Settings {
    lifetime: Duration,
    idle: Duration,
    /// In production: the cookie is sent over HTTPS only, and named `__Host-…`, which the
    /// browser keeps to this host. Browsers do not all keep a secure cookie of
    /// `http://localhost`.
    secure: bool,
}

static SETTINGS: RwLock<Settings> = RwLock::new(Settings {
    lifetime: DEFAULT_LIFETIME,
    idle: DEFAULT_IDLE,
    secure: true,
});

fn settings<T>(read: impl FnOnce(&Settings) -> T) -> T {
    read(&SETTINGS.read().unwrap_or_else(|e| e.into_inner()))
}

fn duration(config: &Config, key: &str, default: Duration) -> Duration {
    config
        .module(key)
        .and_then(balise_core::text::parse_duration)
        .unwrap_or(default)
}

balise_core::__register_configure!(CONFIGURE, |config| {
    *SETTINGS.write().unwrap_or_else(|e| e.into_inner()) = Settings {
        lifetime: duration(config, LIFETIME, DEFAULT_LIFETIME),
        idle: duration(config, IDLE, DEFAULT_IDLE),
        secure: config.environment == Environment::Prod,
    };
});

/// A duration of sessions, as `balise.toml` writes it.
fn set_duration(config: &mut Config, key: &'static str, text: Option<&str>) -> bool {
    match text {
        Some(text) if balise_core::text::parse_duration(text).is_some_and(|d| !d.is_zero()) => {
            config.set_module(key, text.to_string());
            true
        }
        _ => false,
    }
}

/// A duration as `balise.toml` writes it, in the largest unit that is whole.
fn toml_duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    match seconds {
        s if s % 86_400 == 0 => format!("{}d", s / 86_400),
        s if s % 3600 == 0 => format!("{}h", s / 3600),
        s if s % 60 == 0 => format!("{}min", s / 60),
        s => format!("{s}s"),
    }
}

balise_core::__register_setting!(
    LIFETIME_SETTING,
    Setting {
        key: LIFETIME,
        // How long someone stays signed in: a wrong value never falls back to a default.
        kind: Kind::Critical,
        expected: "a duration such as `30d`, `12h` or `30min`",
        also: &[],
        apply: |config, raw| set_duration(config, LIFETIME, raw.text()),
        value: |config| Some(toml_duration(duration(config, LIFETIME, DEFAULT_LIFETIME))),
    }
);

balise_core::__register_setting!(
    IDLE_SETTING,
    Setting {
        key: IDLE,
        kind: Kind::Critical,
        expected: "a duration such as `7d`, `12h` or `30min`",
        also: &[],
        apply: |config, raw| set_duration(config, IDLE, raw.text()),
        value: |config| Some(toml_duration(duration(config, IDLE, DEFAULT_IDLE))),
    }
);

// The subscriptions of a connection are those of its session: closed when it ends.
balise_core::__register_connection_tag!(TAG, |headers| token(headers).map(hash));

/// The cookie's name: `__Host-` in production, which the browser accepts from HTTPS only,
/// for this host and every path.
fn cookie_name() -> &'static str {
    match settings(|s| s.secure) {
        true => "__Host-balise_session",
        false => "balise_session",
    }
}

/// The token of a request's session cookie, when it has one that may be.
fn token(headers: &[(String, String)]) -> Option<&str> {
    cookies::read(headers, cookie_name())
        .filter(|token| token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// 32 bytes of the system's random source, in hexadecimal.
fn new_token() -> Result<String, Error> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| {
        let cause = error.to_string();
        Error::coded(
            500,
            balise_core::error_codes::EXT0001,
            &[("cause", &format!("no random source for a session: {cause}"))],
        )
        .with_cause(cause)
    })?;
    Ok(hex(&bytes))
}

/// What the database keeps of a token: its SHA-256, in hexadecimal.
fn hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// The cookie of a session, or the one that removes it.
fn cookie(token: Option<&str>) -> String {
    let (value, max_age) = match token {
        Some(token) => (token, settings(|s| s.lifetime).as_secs()),
        None => ("", 0),
    };
    let secure = match settings(|s| s.secure) {
        true => "; Secure",
        false => "",
    };
    format!(
        "{}={value}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Lax{secure}",
        cookie_name()
    )
}

/// Starts, ends and revokes sessions: a handler parameter, `sessions: Sessions`.
///
/// ```ignore
/// #[post("/sign-in")]
/// async fn sign_in(db: Db, sessions: Sessions, body: Body<SignIn>) -> Result<NoContent> {
///     let user = User::authenticate(db, &body.email, &body.password).await?;
///     sessions.sign_in(&user.id).await?;
///     Ok(NoContent)
/// }
/// ```
///
/// Its cookie is sent once the request succeeds, after its transaction is committed: a
/// request that fails starts no session.
#[doc(alias("session", "login", "logout", "cookie", "sign_in", "sign_out"))]
pub struct Sessions {
    db: Db,
    /// The hash of the session the request came with.
    current: Option<String>,
}

impl Sessions {
    /// Starts a session for `user`, by its id: `sessions.sign_in(&user.id)`. The session the
    /// request came with, if any, ends: a session is never kept across a sign-in, so that
    /// one set before it, by someone else, is worth nothing after.
    pub async fn sign_in(&self, user: &impl FromParam) -> Result<(), Error> {
        self.end_current().await?;
        let user = user.to_param();
        // The sessions of this user that ended by themselves go.
        let (lifetime, idle) = settings(|s| (s.lifetime, s.idle));
        let now = DateTime::now();
        self.db
            .execute(
                "DELETE FROM balise_sessions WHERE user_id = $1 AND (created_at < $2 OR last_seen_at < $3)",
                (user.clone(), now - lifetime, now - idle),
            )
            .await?;
        let token = new_token()?;
        self.db
            .execute(
                "INSERT INTO balise_sessions (id, token_hash, user_id, created_at, last_seen_at) VALUES ($1, $2, $3, $4, $4)",
                (RowId::new(), hash(&token), user, now),
            )
            .await?;
        cookies::set(cookie(Some(&token)));
        Ok(())
    }

    /// Ends the session the request came with, and removes its cookie.
    pub async fn sign_out(&self) -> Result<(), Error> {
        self.end_current().await?;
        cookies::set(cookie(None));
        Ok(())
    }

    /// Ends every session of `user`, on every device, with their subscriptions: after a
    /// password reset, `sessions.revoke_all(&user.id)`. A session started after, in the same
    /// request, stays.
    pub async fn revoke_all(&self, user: &impl FromParam) -> Result<(), Error> {
        let user = user.to_param();
        let ended: Vec<Hash> = self
            .db
            .sql(
                "SELECT token_hash FROM balise_sessions WHERE user_id = $1",
                (user.clone(),),
            )
            .await?;
        self.db
            .execute("DELETE FROM balise_sessions WHERE user_id = $1", (user,))
            .await?;
        for Hash { token_hash } in ended {
            balise_realtime::close_tagged(&token_hash);
        }
        Ok(())
    }

    async fn end_current(&self) -> Result<(), Error> {
        if let Some(current) = &self.current {
            self.db
                .execute(
                    "DELETE FROM balise_sessions WHERE token_hash = $1",
                    (current.clone(),),
                )
                .await?;
            balise_realtime::close_tagged(current);
        }
        Ok(())
    }
}

impl FromRequest for Sessions {
    async fn from_request(request: &mut Request) -> Result<Sessions, Error> {
        let db = Db::from_request(request).await?;
        Ok(Sessions {
            db,
            current: token(&request.headers).map(hash),
        })
    }
}

/// In a task, no session came with it: it revokes.
impl FromTask for Sessions {
    async fn from_task() -> Result<Sessions, Error> {
        Ok(Sessions {
            db: Db::from_task().await?,
            current: None,
        })
    }
}

#[cfg(feature = "dev")]
impl balise_core::describe::DescribeParam for Sessions {
    fn describe(route: &mut balise_core::describe::RouteBuilder) {
        use balise_core::error_codes::DB0019;
        route.param(balise_core::describe::Place::Service, "Sessions", None);
        route.raises(503, DB0019, "Sessions");
    }
}

/// The user of the session a request came with, by the id `sign_in` was given, while the
/// session lasts. What the current user is read from.
pub struct SessionUser(pub Option<String>);

impl FromRequest for SessionUser {
    async fn from_request(request: &mut Request) -> Result<SessionUser, Error> {
        let Some(hash) = token(&request.headers).map(hash) else {
            return Ok(SessionUser(None));
        };
        let db = Db::from_request(request).await?;
        let found: Vec<Found> = db
            .sql(
                "SELECT user_id, created_at, last_seen_at FROM balise_sessions WHERE token_hash = $1",
                (hash.clone(),),
            )
            .await?;
        let Some(found) = found.into_iter().next() else {
            return Ok(SessionUser(None));
        };
        let (lifetime, idle) = settings(|s| (s.lifetime, s.idle));
        let now = DateTime::now();
        if found.created_at < now - lifetime || found.last_seen_at < now - idle {
            db.execute(
                "DELETE FROM balise_sessions WHERE token_hash = $1",
                (hash.clone(),),
            )
            .await?;
            balise_realtime::close_tagged(&hash);
            return Ok(SessionUser(None));
        }
        if found.last_seen_at < now - TOUCH {
            db.execute(
                "UPDATE balise_sessions SET last_seen_at = $1 WHERE token_hash = $2",
                (now, hash),
            )
            .await?;
        }
        Ok(SessionUser(Some(found.user_id)))
    }
}

/// A session as `SessionUser` reads it.
struct Found {
    user_id: String,
    created_at: DateTime,
    last_seen_at: DateTime,
}

impl Row for Found {
    fn from_row(
        names: &[String],
        mut values: Vec<balise_core::shape::Stored>,
    ) -> Result<Found, String> {
        Ok(Found {
            user_id: row_column(names, &mut values, "user_id")?,
            created_at: row_column(names, &mut values, "created_at")?,
            last_seen_at: row_column(names, &mut values, "last_seen_at")?,
        })
    }
}

/// The hash of a session ended.
struct Hash {
    token_hash: String,
}

impl Row for Hash {
    fn from_row(
        names: &[String],
        mut values: Vec<balise_core::shape::Stored>,
    ) -> Result<Hash, String> {
        Ok(Hash {
            token_hash: row_column(names, &mut values, "token_hash")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_kept_as_its_hash_only() {
        let token = new_token().unwrap();
        assert_eq!(token.len(), 64);
        assert_ne!(token, new_token().unwrap());
        assert_eq!(
            hash("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn durations_are_written_in_their_largest_whole_unit() {
        assert_eq!(toml_duration(DEFAULT_LIFETIME), "30d");
        assert_eq!(toml_duration(Duration::from_secs(5400)), "90min");
        assert_eq!(toml_duration(Duration::from_secs(7200)), "2h");
    }
}
