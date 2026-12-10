//! The links of the module's mails: a token that works once, for one user and one purpose,
//! kept as its hash in `balise_auth_tokens`. Only the last link of a purpose works, and a
//! user is sent a few an hour at most.

use std::time::Duration;

use balise_core::config::Requirement;
use balise_core::error::Error;
use balise_core::error_codes::{AUTH0005, AUTH0006};
use balise_core::event::{Event, Level};
use balise_core::time::DateTime;
use balise_orm::{Db, Row, row_column};

use crate::session::{hash, is_token, new_token};
use crate::settings::settings;
use crate::table::RowId;

/// What a link is for: `user.link(db, Purpose::ConfirmEmail)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// Confirms the email of an account: valid `auth.confirm_ttl` (24 hours), to the page
    /// `/confirm-email` of the app.
    ConfirmEmail,
    /// Lets the user choose a new password: valid `auth.reset_ttl` (1 hour), to the page
    /// `/reset-password` of the app.
    ResetPassword,
}

impl Purpose {
    fn name(self) -> String {
        match self {
            Purpose::ConfirmEmail => "confirm_email".into(),
            Purpose::ResetPassword => "reset_password".into(),
        }
    }

    /// The page of the app the link opens, which sends its token back to the API.
    fn page(self) -> &'static str {
        match self {
            Purpose::ConfirmEmail => "/confirm-email",
            Purpose::ResetPassword => "/reset-password",
        }
    }

    fn lifetime(self) -> Duration {
        match self {
            Purpose::ConfirmEmail => settings(|s| s.confirm_ttl),
            Purpose::ResetPassword => settings(|s| s.reset_ttl),
        }
    }
}

/// The links of one purpose a user is sent in an hour, at most.
const MAX_PER_HOUR: usize = 3;

const HOUR: Duration = Duration::from_secs(3600);

/// A new link for `user`, by its id as a path writes it: `{app.url}/confirm-email?token=…`.
/// The links sent before for this purpose stop working. None when `MAX_PER_HOUR` were sent
/// in the last hour: no mail then, and the request answers as it would have.
#[doc(hidden)]
pub async fn link(db: Db, user: String, purpose: Purpose) -> Result<Option<String>, Error> {
    let Some(app_url) = settings(|s| s.app_url.clone()) else {
        return Err(Error::coded(500, AUTH0006, &[]));
    };
    let now = DateTime::now();
    // Those that no longer count, for the limit or as links, go.
    db.execute(
        "DELETE FROM balise_auth_tokens WHERE user_id = $1 AND purpose = $2 AND created_at < $3",
        (
            user.clone(),
            purpose.name(),
            now - purpose.lifetime().max(HOUR),
        ),
    )
    .await?;
    let recent: Vec<Created> = db
        .sql(
            "SELECT created_at FROM balise_auth_tokens WHERE user_id = $1 AND purpose = $2 AND created_at > $3",
            (user.clone(), purpose.name(), now - HOUR),
        )
        .await?;
    if recent.len() >= MAX_PER_HOUR {
        return Ok(None);
    }
    let token = new_token()?;
    db.execute(
        "INSERT INTO balise_auth_tokens (id, token_hash, user_id, purpose, created_at) VALUES ($1, $2, $3, $4, $5)",
        (RowId::new(), hash(&token), user, purpose.name(), now),
    )
    .await?;
    Ok(Some(format!("{app_url}{}?token={token}", purpose.page())))
}

/// The id of the user a link was sent to, as a path writes it, once: the token is spent,
/// with the other links of its purpose. `AUTH0005` for a token that is not one of this
/// purpose, expired, spent, or replaced by a newer link.
#[doc(hidden)]
pub async fn redeem(db: Db, purpose: Purpose, token: &str) -> Result<String, Error> {
    let invalid = invalid_link;
    if !is_token(token) {
        return Err(invalid());
    }
    let token_hash = hash(token);
    let found: Vec<Token> = db
        .sql(
            "SELECT user_id, purpose, created_at FROM balise_auth_tokens WHERE token_hash = $1",
            (token_hash.clone(),),
        )
        .await?;
    let Some(found) = found.into_iter().next() else {
        return Err(invalid());
    };
    if found.purpose != purpose.name() || found.created_at < DateTime::now() - purpose.lifetime() {
        return Err(invalid());
    }
    let newer: Vec<Created> = db
        .sql(
            "SELECT created_at FROM balise_auth_tokens WHERE user_id = $1 AND purpose = $2 AND created_at > $3",
            (found.user_id.clone(), purpose.name(), found.created_at),
        )
        .await?;
    if !newer.is_empty() {
        return Err(invalid());
    }
    // One request spends it: another, at the same time, finds it gone.
    let spent = db
        .execute(
            "DELETE FROM balise_auth_tokens WHERE token_hash = $1",
            (token_hash,),
        )
        .await?;
    if spent == 0 {
        return Err(invalid());
    }
    db.execute(
        "DELETE FROM balise_auth_tokens WHERE user_id = $1 AND purpose = $2",
        (found.user_id.clone(), purpose.name()),
    )
    .await?;
    Ok(found.user_id)
}

/// A link that does not work, or no longer: `AUTH0005`.
#[doc(hidden)]
pub fn invalid_link() -> Error {
    Error::coded(400, AUTH0005, &[])
}

/// When users sign in by email: in production, the links of mails need `app.url`
/// (`AUTH0006`), a setting of `balise.toml`. `#[auth::user]` registers it for a user model
/// with an email, for the startup and `config check`.
#[doc(hidden)]
pub fn link_requirements(config: &balise_core::config::Config) -> Vec<Requirement> {
    match crate::settings::app_url(config) {
        Some(_) => Vec::new(),
        None => vec![Requirement {
            name: "app.url",
            secret: false,
            event: Event::coded(Level::Error, AUTH0006, &[]),
        }],
    }
}

/// A token as `redeem` reads it.
struct Token {
    user_id: String,
    purpose: String,
    created_at: DateTime,
}

impl Row for Token {
    fn from_row(
        names: &[String],
        mut values: Vec<balise_core::shape::Stored>,
    ) -> Result<Token, String> {
        Ok(Token {
            user_id: row_column(names, &mut values, "user_id")?,
            purpose: row_column(names, &mut values, "purpose")?,
            created_at: row_column(names, &mut values, "created_at")?,
        })
    }
}

struct Created {
    #[allow(dead_code)] // counted, not read
    created_at: DateTime,
}

impl Row for Created {
    fn from_row(
        names: &[String],
        mut values: Vec<balise_core::shape::Stored>,
    ) -> Result<Created, String> {
        Ok(Created {
            created_at: row_column(names, &mut values, "created_at")?,
        })
    }
}
