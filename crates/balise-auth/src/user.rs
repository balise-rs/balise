//! The app's user model, as `#[auth::user]` describes it, and sign-in: the password checked,
//! failures counted per identifier, and devices that signed in before.

use std::future::Future;
use std::time::Duration;

use balise_core::cookies;
use balise_core::error::Error;
use balise_core::error_codes::{AUTH0001, AUTH0002, AUTH0003};
use balise_core::extract::FromParam;
use balise_core::input::ModelRules;
use balise_core::time::DateTime;
use balise_orm::{Db, Id, Model, Row, row_column};

use crate::password::{self, Checked};
use crate::session::{cookie, hash, is_token, new_token};
use crate::settings::settings;
use crate::table::RowId;

/// The app's user model, as `#[auth::user]` writes it: never implemented by hand.
#[doc(hidden)]
pub trait AuthUser: Model + ModelRules {
    /// What users sign in with, in messages: `email` or `username`.
    const IDENTIFIER: &'static str;
    /// The user whose identifier this is, as sign-up wrote it.
    fn find(db: Db, identifier: String)
    -> impl Future<Output = Result<Option<Self>, Error>> + Send;
    fn password_hash(&self) -> &str;
    /// Whether the account may sign in: its email confirmed, when it signs in by email.
    fn confirmed(&self) -> bool;
    fn set_password_hash(
        db: Db,
        id: Id<Self>,
        hash: String,
    ) -> impl Future<Output = Result<(), Error>> + Send;
    /// Confirms the email of the account, now; nothing without an email to confirm.
    fn confirm(db: Db, id: Id<Self>) -> impl Future<Output = Result<(), Error>> + Send;
}

/// An identifier as sign-up writes it and sign-in compares it: without the spaces around it,
/// in lowercase. `auth::normalize(&input.email)`.
pub fn normalize(identifier: &str) -> String {
    identifier.trim().to_lowercase()
}

/// How far back failed sign-ins count.
const WINDOW: Duration = Duration::from_secs(24 * 3600);

/// How long a device is known after it signed in.
const DEVICE_LIFETIME: Duration = Duration::from_secs(365 * 24 * 3600);

/// The user whose identifier and password these are; what `User::authenticate` runs.
#[doc(hidden)]
pub async fn authenticate<U: AuthUser>(
    db: Db,
    identifier: &str,
    password: &str,
) -> Result<U, Error> {
    let identifier = normalize(identifier);
    let key = hash(&identifier);
    let user = U::find(db, identifier).await?;
    let device = known_device(db, user.as_ref()).await?;
    if let Some(wait) = locked(db, &key, device.as_deref()).await? {
        let seconds = (wait.as_micros().div_ceil(1_000_000) as u64).max(1);
        // In whole minutes, from one.
        let shown = match seconds {
            s if s < 60 => s,
            s => s.div_ceil(60) * 60,
        };
        let wait_text = balise_core::text::format_duration(Duration::from_secs(shown));
        let error = Error::coded(
            429,
            AUTH0003,
            &[("identifier", U::IDENTIFIER), ("wait", &wait_text)],
        );
        return Err(error.with_header("retry-after", seconds.to_string()));
    }
    let stored = user.as_ref().map(|user| user.password_hash().to_string());
    let checked = password::check(stored, password).await?;
    let (user, rehash) = match (user, checked) {
        (Some(user), Checked::Right { rehash }) => (user, rehash),
        _ => {
            // Kept though the request fails: the count must survive the error it answers.
            db.independent()
                .insert(
                    "INSERT INTO balise_sign_in_failures (id, identifier_hash, device_hash, at) VALUES ($1, $2, $3, $4)",
                    (RowId::new(), key, device, DateTime::now()),
                )
                .await?;
            return Err(Error::coded(
                401,
                AUTH0001,
                &[("identifier", U::IDENTIFIER)],
            ));
        }
    };
    if !user.confirmed() {
        return Err(Error::coded(403, AUTH0002, &[]));
    }
    // The count of this device starts again; those of others stay, an attacker's among them.
    let since = DateTime::now() - WINDOW;
    match &device {
        Some(device) => {
            db.execute(
                "DELETE FROM balise_sign_in_failures WHERE (identifier_hash = $1 AND device_hash = $2) OR at < $3",
                (key, device.clone(), since),
            )
            .await?
        }
        None => {
            db.execute(
                "DELETE FROM balise_sign_in_failures WHERE (identifier_hash = $1 AND device_hash IS NULL) OR at < $2",
                (key, since),
            )
            .await?
        }
    };
    if let Some(rehash) = rehash {
        U::set_password_hash(db, user.row_id(), rehash).await?;
    }
    if device.is_none() {
        remember_device(db, &user.row_id().to_param()).await?;
    }
    Ok(user)
}

/// The hash of the request's device cookie, when that device signed in to `user` before.
async fn known_device<U: AuthUser>(db: Db, user: Option<&U>) -> Result<Option<String>, Error> {
    let (Some(user), Some(token)) = (user, cookies::received(device_cookie_name())) else {
        return Ok(None);
    };
    if !is_token(&token) {
        return Ok(None);
    }
    let token_hash = hash(&token);
    let found: Vec<Device> = db
        .sql(
            "SELECT user_id, created_at FROM balise_devices WHERE token_hash = $1",
            (token_hash.clone(),),
        )
        .await?;
    let known = found.iter().any(|device| {
        device.user_id == user.row_id().to_param()
            && device.created_at > DateTime::now() - DEVICE_LIFETIME
    });
    Ok(known.then_some(token_hash))
}

/// How long the identifier still waits, from this device: failures of the last 24 hours,
/// counted for this device when it is known, for unknown devices otherwise. After
/// `auth.max_failures` of them, `auth.lockout` after the last, then twice as long after each
/// further series, up to 24 hours.
async fn locked(db: Db, key: &str, device: Option<&str>) -> Result<Option<Duration>, Error> {
    let since = DateTime::now() - WINDOW;
    let failures: Vec<Failure> = match device {
        Some(device) => {
            db.sql(
                "SELECT at FROM balise_sign_in_failures WHERE identifier_hash = $1 AND device_hash = $2 AND at > $3",
                (key.to_string(), device.to_string(), since),
            )
            .await?
        }
        None => {
            db.sql(
                "SELECT at FROM balise_sign_in_failures WHERE identifier_hash = $1 AND device_hash IS NULL AND at > $2",
                (key.to_string(), since),
            )
            .await?
        }
    };
    let Some(last) = failures.iter().map(|failure| failure.at).max() else {
        return Ok(None);
    };
    let (max, lockout) = settings(|s| (s.max_failures, s.lockout));
    let since_last = DateTime::now().as_micros() - last.as_micros();
    let since_last = Duration::from_micros(since_last.max(0) as u64);
    Ok(wait(failures.len() as u32, max, lockout, since_last))
}

/// How long `count` failures make the identifier wait, `since_last` after the last one.
fn wait(count: u32, max: u32, lockout: Duration, since_last: Duration) -> Option<Duration> {
    let series = count / max.max(1);
    if series == 0 {
        return None;
    }
    let delay = lockout
        .saturating_mul(1 << (series - 1).min(16))
        .min(WINDOW);
    delay.checked_sub(since_last).filter(|wait| !wait.is_zero())
}

/// Gives the request's browser a device cookie for `user`: it keeps its own count of failures
/// for this account.
async fn remember_device(db: Db, user: &str) -> Result<(), Error> {
    let now = DateTime::now();
    db.execute(
        "DELETE FROM balise_devices WHERE user_id = $1 AND created_at < $2",
        (user.to_string(), now - DEVICE_LIFETIME),
    )
    .await?;
    let token = new_token()?;
    db.execute(
        "INSERT INTO balise_devices (id, token_hash, user_id, created_at) VALUES ($1, $2, $3, $4)",
        (RowId::new(), hash(&token), user.to_string(), now),
    )
    .await?;
    cookies::set(cookie(
        device_cookie_name(),
        &token,
        DEVICE_LIFETIME.as_secs(),
    ));
    Ok(())
}

fn device_cookie_name() -> &'static str {
    match settings(|s| s.secure) {
        true => "__Host-balise_device",
        false => "balise_device",
    }
}

struct Device {
    user_id: String,
    created_at: DateTime,
}

impl Row for Device {
    fn from_row(
        names: &[String],
        mut values: Vec<balise_core::shape::Stored>,
    ) -> Result<Device, String> {
        Ok(Device {
            user_id: row_column(names, &mut values, "user_id")?,
            created_at: row_column(names, &mut values, "created_at")?,
        })
    }
}

struct Failure {
    at: DateTime,
}

impl Row for Failure {
    fn from_row(
        names: &[String],
        mut values: Vec<balise_core::shape::Stored>,
    ) -> Result<Failure, String> {
        Ok(Failure {
            at: row_column(names, &mut values, "at")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn each_series_of_failures_waits_twice_as_long() {
        let lockout = 15 * MINUTE;
        assert_eq!(wait(9, 10, lockout, Duration::ZERO), None);
        assert_eq!(wait(10, 10, lockout, Duration::ZERO), Some(lockout));
        assert_eq!(wait(10, 10, lockout, 5 * MINUTE), Some(10 * MINUTE));
        assert_eq!(wait(10, 10, lockout, lockout), None);
        assert_eq!(wait(25, 10, lockout, Duration::ZERO), Some(30 * MINUTE));
        assert_eq!(wait(500, 10, lockout, Duration::ZERO), Some(WINDOW));
    }

    #[test]
    fn identifiers_are_compared_as_written_at_sign_up() {
        assert_eq!(normalize("  Ann@Example.COM "), "ann@example.com");
    }
}
