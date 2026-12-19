//! Sessions: started, ended and revoked by [`Sessions`]; read by the current user.

use std::fmt::Write as _;
use std::time::Duration;

use balise_core::cookies;
use balise_core::error::Error;
use balise_core::extract::FromParam;
use balise_core::handler::{FromRequest, Request};
use balise_core::task::FromTask;
use balise_core::time::DateTime;
use balise_orm::{Db, Row, row_column};
use sha2::{Digest, Sha256};

use crate::session_cache as cache;
use crate::settings::settings;
use crate::table::RowId;

/// How often a session's last request is written: not at each one.
const TOUCH: Duration = Duration::from_secs(3600);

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

/// A cookie of the module, `name=value`, kept `max_age` seconds; `0` removes it.
pub(crate) fn cookie(name: &str, value: &str, max_age: u64) -> String {
    let secure = match settings(|s| s.secure) {
        true => "; Secure",
        false => "",
    };
    format!("{name}={value}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Lax{secure}")
}

/// A token as cookies hold it: 64 hexadecimal digits.
pub(crate) fn is_token(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The token of a request's session cookie, when it has one that may be.
pub(crate) fn token(headers: &[(String, String)]) -> Option<&str> {
    cookies::read(headers, cookie_name()).filter(|token| is_token(token))
}

/// 32 bytes of the system's random source, in hexadecimal.
pub(crate) fn new_token() -> Result<String, Error> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| {
        let cause = error.to_string();
        Error::coded(
            500,
            balise_core::error_codes::EXT0001,
            &[("cause", &format!("no random source for a token: {cause}"))],
        )
        .with_cause(cause)
    })?;
    Ok(hex(&bytes))
}

/// What the database keeps of a token: its SHA-256, in hexadecimal.
pub(crate) fn hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// A new session of `user`, by its id as a path writes it: its token, for the cookie.
async fn insert_session(db: Db, user: String) -> Result<String, Error> {
    let token = new_token()?;
    db.execute(
        "INSERT INTO balise_sessions (id, token_hash, user_id, created_at, last_seen_at) VALUES ($1, $2, $3, $4, $4)",
        (RowId::new(), hash(&token), user, DateTime::now()),
    )
    .await?;
    Ok(token)
}

/// A session of `user` opened by a test, without a request: the cookie that carries it,
/// as its name and value. What `app.sign_in_as(&user)` runs.
#[doc(hidden)]
pub async fn test_session(db: Db, user: &impl FromParam) -> Result<(String, String), Error> {
    let token = insert_session(db, user.to_param()).await?;
    Ok((cookie_name().to_string(), token))
}

/// What `balise page --as` runs in a dev build: a session of the user of `U` whose
/// identifier this is, as the `Set-Cookie` value that carries it; without one, the value
/// that ends the browser's session. `DEV0025` when no user has it. An account whose email
/// is not confirmed gets its session, with a note: a real sign-in refuses it (`AUTH0002`).
#[cfg(feature = "dev")]
#[doc(hidden)]
pub async fn dev_sign_in<U: crate::AuthUser>(
    identifier: Option<String>,
) -> Result<balise_core::registry::DevSession, Error> {
    use balise_core::registry::DevSession;
    let Some(identifier) = identifier else {
        return Ok(DevSession {
            cookie: session_cookie(None),
            notes: Vec::new(),
        });
    };
    let db = <Db as FromTask>::from_task().await?;
    let Some(user) = U::find(db, crate::normalize(&identifier)).await? else {
        return Err(Error::coded(
            404,
            balise_core::error_codes::DEV0025,
            &[("value", &identifier), ("identifier", U::IDENTIFIER)],
        ));
    };
    let token = insert_session(db, balise_orm::Model::row_id(&user).to_param()).await?;
    let mut notes = Vec::new();
    if !user.confirmed() {
        notes.push(format!(
            "`--as {identifier}`: this account has not confirmed its email, so a real sign-in would refuse it (AUTH0002), and no customer has this session: `--as` skips sign-in. Read this answer with that in mind. To confirm the account, follow the link of its mail (`balise mails`)."
        ));
    }
    Ok(DevSession {
        cookie: session_cookie(Some(&token)),
        notes,
    })
}

/// The cookie of a session, or the one that removes it.
fn session_cookie(token: Option<&str>) -> String {
    match token {
        Some(token) => cookie(cookie_name(), token, settings(|s| s.lifetime).as_secs()),
        None => cookie(cookie_name(), "", 0),
    }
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
///
/// In production the cookie is `Secure` and named `__Host-balise_session`, so the app must
/// be served over HTTPS (behind a TLS-terminating reverse proxy): over HTTP, browsers drop
/// it and later requests stay anonymous (`401` `AUTH0004`). In dev and tests it is
/// `balise_session` without `Secure`.
#[doc(alias(
    "session",
    "login",
    "logout",
    "cookie",
    "sign_in",
    "sign_out",
    "session_token"
))]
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
        let token = insert_session(self.db, user).await?;
        cookies::set(session_cookie(Some(&token)));
        Ok(())
    }

    /// Ends the session the request came with, and removes its cookie.
    pub async fn sign_out(&self) -> Result<(), Error> {
        self.end_current().await?;
        cookies::set(session_cookie(None));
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
            .execute(
                "DELETE FROM balise_sessions WHERE user_id = $1",
                (user.clone(),),
            )
            .await?;
        forget_user(&user);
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
            forget(current);
            balise_realtime::close_tagged(current);
        }
        Ok(())
    }
}

/// Drops a session from the cache now, and again once the request's transaction commits: a
/// request that reads it meanwhile finds the row still there, and would keep it.
fn forget(hash: &str) {
    cache::remove(hash);
    let hash = hash.to_string();
    balise_core::after::on_success(move || cache::remove(&hash));
}

/// The same for every session of a user.
fn forget_user(user: &str) {
    cache::remove_user(user);
    let user = user.to_string();
    balise_core::after::on_success(move || cache::remove_user(&user));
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
#[derive(Clone)]
pub struct SessionUser(pub Option<String>);

impl FromRequest for SessionUser {
    async fn from_request(request: &mut Request) -> Result<SessionUser, Error> {
        // Read once a request: a guard and its handler both take the current user.
        if let Some(user) = request.cache.get::<SessionUser>() {
            return Ok(user);
        }
        let user = read_session(request).await?;
        request.cache.insert(user.clone());
        Ok(user)
    }
}

/// Whether a session still lasts, from its times.
fn lasts(found: &Found, now: DateTime, lifetime: Duration, idle: Duration) -> bool {
    found.created_at >= now - lifetime && found.last_seen_at >= now - idle
}

/// The user of the request's session: from memory when it was read lately, else from the
/// database.
async fn read_session(request: &mut Request) -> Result<SessionUser, Error> {
    let Some(hash) = token(&request.headers).map(hash) else {
        return Ok(SessionUser(None));
    };
    let found = match cache::get(&hash) {
        Some(found) => found,
        None => {
            let read_at = cache::generation();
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
            cache::put(&hash, &found, read_at);
            found
        }
    };
    let (lifetime, idle) = settings(|s| (s.lifetime, s.idle));
    let now = DateTime::now();
    if !lasts(&found, now, lifetime, idle) {
        let db = Db::from_request(request).await?;
        db.execute(
            "DELETE FROM balise_sessions WHERE token_hash = $1",
            (hash.clone(),),
        )
        .await?;
        forget(&hash);
        balise_realtime::close_tagged(&hash);
        return Ok(SessionUser(None));
    }
    if found.last_seen_at < now - TOUCH {
        let db = Db::from_request(request).await?;
        db.execute(
            "UPDATE balise_sessions SET last_seen_at = $1 WHERE token_hash = $2",
            (now, hash.clone()),
        )
        .await?;
        cache::seen(&hash, now);
    }
    Ok(SessionUser(Some(found.user_id)))
}

/// A session as `SessionUser` reads it.
#[derive(Clone)]
pub(crate) struct Found {
    pub user_id: String,
    pub created_at: DateTime,
    pub last_seen_at: DateTime,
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
    fn a_session_lasts_by_its_times_whether_read_or_remembered() {
        let now = DateTime::now();
        let (lifetime, idle) = (Duration::from_secs(1000), Duration::from_secs(100));
        let found = |created: u64, seen: u64| Found {
            user_id: "u".into(),
            created_at: now - Duration::from_secs(created),
            last_seen_at: now - Duration::from_secs(seen),
        };
        assert!(lasts(&found(500, 50), now, lifetime, idle));
        assert!(!lasts(&found(500, 150), now, lifetime, idle), "idle");
        assert!(!lasts(&found(1500, 50), now, lifetime, idle), "lifetime");
    }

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
}
