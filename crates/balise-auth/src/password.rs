//! Passwords, hashed with Argon2id on the pool of blocking work: a hash takes the time of a
//! request, which the server's threads must not spend.

use std::sync::Mutex;

use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::{Algorithm, Argon2, Params, Version};
use balise_core::config::Environment;
use balise_core::error::Error;
use balise_core::error_codes::EXT0001;

use crate::settings::settings;

/// The cost of a hash: memory in KiB, passes, lanes.
type Cost = (u32, u32, u32);

/// OWASP's minimum for Argon2id; tests hash with the cheapest, since their passwords protect
/// nothing.
fn cost() -> Cost {
    match settings(|s| s.environment) {
        Environment::Test => (Params::MIN_M_COST, 1, 1),
        Environment::Dev | Environment::Prod => (19 * 1024, 2, 1),
    }
}

fn hasher((memory, passes, lanes): Cost) -> Argon2<'static> {
    let params = Params::new(memory, passes, lanes, None).expect("valid Argon2 parameters");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

/// How a hash of this cost starts: `$argon2id$v=19$m=19456,t=2,p=1$`.
fn prefix((memory, passes, lanes): Cost) -> String {
    format!("$argon2id$v=19$m={memory},t={passes},p={lanes}$")
}

/// The hash of `password`, as the user model keeps it in `password_hash`: Argon2id, with a
/// salt of its own, in the PHC format that holds its parameters.
///
/// ```ignore
/// let password_hash = balise::auth::hash_password(&body.password).await?;
/// ```
#[doc(alias("argon2", "bcrypt", "hash", "password_hash", "encrypt_password"))]
pub async fn hash_password(password: &str) -> Result<String, Error> {
    let password = password.to_string();
    let cost = cost();
    balise_engine::blocking(move || hash_now(cost, &password)).await
}

fn hash_now(cost: Cost, password: &str) -> Result<String, Error> {
    match hasher(cost).hash_password(password.as_bytes()) {
        Ok(hash) => Ok(hash.to_string()),
        Err(error) => Err(Error::coded(
            500,
            EXT0001,
            &[("cause", &format!("a password could not be hashed: {error}"))],
        )),
    }
}

/// What checking a password says.
pub(crate) enum Checked {
    Wrong,
    /// The password is right; `rehash` is its hash at today's cost, when the stored one was
    /// made at another.
    Right {
        rehash: Option<String>,
    },
}

/// Checks `password` against `stored`. Without a stored hash, or with one that is not a hash
/// (an account whose password is not chosen yet), against a hash of nothing, so that every
/// refusal takes the time of a real check.
pub(crate) async fn check(stored: Option<String>, password: &str) -> Result<Checked, Error> {
    let password = password.to_string();
    let cost = cost();
    balise_engine::blocking(move || check_now(cost, stored, &password)).await
}

fn check_now(cost: Cost, stored: Option<String>, password: &str) -> Result<Checked, Error> {
    // A hash that is not one, written by hand or by a factory, matches no password.
    let (stored, real) = match stored {
        Some(stored) if PasswordHash::new(&stored).is_ok() => (stored, true),
        _ => (dummy(cost)?, false),
    };
    let right = PasswordHash::new(&stored).is_ok_and(|parsed| {
        hasher(cost)
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    });
    if !(right && real) {
        return Ok(Checked::Wrong);
    }
    let rehash = match stored.starts_with(&prefix(cost)) {
        true => None,
        false => Some(hash_now(cost, password)?),
    };
    Ok(Checked::Right { rehash })
}

/// A hash at today's cost, of a password nobody has.
static DUMMY: Mutex<Option<(Cost, String)>> = Mutex::new(None);

fn dummy(cost: Cost) -> Result<String, Error> {
    let mut dummy = DUMMY.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((made_at, hash)) = dummy.as_ref()
        && *made_at == cost
    {
        return Ok(hash.clone());
    }
    let hash = hash_now(cost, &crate::session::new_token()?)?;
    *dummy = Some((cost, hash.clone()));
    Ok(hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHEAP: Cost = (Params::MIN_M_COST, 1, 1);

    #[test]
    fn a_hash_holds_its_cost_and_a_salt_of_its_own() {
        let first = hash_now(CHEAP, "correct horse").unwrap();
        assert!(first.starts_with(&prefix(CHEAP)), "{first}");
        assert_ne!(first, hash_now(CHEAP, "correct horse").unwrap());
        assert!(prefix((19 * 1024, 2, 1)).starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
    }

    #[test]
    fn a_password_is_hashed_again_when_the_cost_changes() {
        let older = (Params::MIN_M_COST * 2, 1, 1);
        let stored = hash_now(older, "correct horse").unwrap();
        let checked =
            |stored: &str, password| check_now(CHEAP, Some(stored.to_string()), password).unwrap();
        let Checked::Right {
            rehash: Some(rehash),
        } = checked(&stored, "correct horse")
        else {
            panic!("right, at another cost");
        };
        assert!(rehash.starts_with(&prefix(CHEAP)));
        assert!(matches!(
            checked(&rehash, "correct horse"),
            Checked::Right { rehash: None }
        ));
        assert!(matches!(checked(&stored, "wrong"), Checked::Wrong));
        assert!(matches!(checked("not a hash", ""), Checked::Wrong));
        assert!(matches!(
            check_now(CHEAP, None, "").unwrap(),
            Checked::Wrong
        ));
    }
}
