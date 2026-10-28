//! The /auth routes: sign-up, email confirmation, sign-in, sign-out, the signed-in user, and
//! password reset. They belong to the app: adapt them, and the mails of `mails.rs`.
//!
//! Sign-up never says whether an email has an account: it answers the same, and a mail
//! tells the rest, to the address only. With `auth.sign_up = "link"` (the default), the
//! password is chosen from the link of the confirmation mail, so that nobody can choose the
//! password of an account whose mailbox is someone else's; with `"password"`, at sign-up.

mod api;
mod mails;
#[cfg(test)]
mod tests;

use balise::prelude::*;

use crate::users::model::{CurrentUser, NewUser, User};
use api::{
    AuthError, AuthSettings, ConfirmEmail, CurrentUserView, RequestPasswordReset, ResetPassword,
    SignIn, SignUp,
};

/// What the sign-up page shows: whether it asks for the password.
#[get("/auth/settings")]
async fn settings() -> Result<AuthSettings> {
    Ok(AuthSettings {
        password_at_sign_up: auth::password_at_sign_up(),
    })
}

/// The same answer whether the email has an account or not: the mail says which.
#[post("/auth/sign-up")]
async fn sign_up(input: Body<SignUp>, db: Db, mailer: Mailer) -> Result<NoContent> {
    let password_hash = match (auth::password_at_sign_up(), &input.password) {
        (true, Some(password)) => auth::hash_password(password).await?,
        (true, None) => return Err(AuthError::PasswordNeeded.into()),
        // Chosen from the link: until then, no password signs in.
        (false, _) => String::new(),
    };
    let email = auth::normalize(&input.email);
    let found = User::query()
        .filter(|u| u.email.eq(email.clone()))
        .first(db)
        .for_update()
        .await?;
    match found {
        None => {
            let user = User::create(
                db,
                NewUser {
                    email,
                    password_hash,
                    confirmed_at: None,
                },
            )
            .await?;
            if let Some(link) = user.link(db, auth::Purpose::ConfirmEmail).await? {
                mailer
                    .send(mails::confirm_email(&user.email, &link))
                    .await?;
            }
        }
        Some(user) if user.confirmed_at.is_none() => {
            // Signed up again before confirming: a new link, and the password given now.
            if let Some(link) = user.link(db, auth::Purpose::ConfirmEmail).await? {
                mailer
                    .send(mails::confirm_email(&user.email, &link))
                    .await?;
            }
            if auth::password_at_sign_up() {
                user.update(db, |u| u.password_hash = password_hash).await?;
            }
        }
        Some(user) => {
            // Their account already: a link to choose a new password, in case it is lost.
            if let Some(link) = user.link(db, auth::Purpose::ResetPassword).await? {
                mailer
                    .send(mails::already_signed_up(&user.email, &link))
                    .await?;
            }
        }
    }
    Ok(NoContent)
}

/// The page of the confirmation mail's link: the email is confirmed, with the password
/// chosen there unless sign-up took it, and the user is signed in.
#[post("/auth/confirm")]
async fn confirm(input: Body<ConfirmEmail>, db: Db, sessions: Sessions) -> Result<CurrentUserView> {
    let password_hash = match (auth::password_at_sign_up(), &input.password) {
        (true, _) => None,
        (false, Some(password)) => Some(auth::hash_password(password).await?),
        (false, None) => return Err(AuthError::PasswordNeeded.into()),
    };
    let user = User::redeem(db, auth::Purpose::ConfirmEmail, &input.token).await?;
    let user = user
        .update(db, |u| {
            u.confirmed_at = Some(DateTime::now());
            if let Some(password_hash) = password_hash {
                u.password_hash = password_hash;
            }
        })
        .await?;
    sessions.sign_in(&user.id).await?;
    Ok(user.into())
}

#[post("/auth/sign-in")]
async fn sign_in(input: Body<SignIn>, db: Db, sessions: Sessions) -> Result<CurrentUserView> {
    let user = User::authenticate(db, &input.email, &input.password).await?;
    sessions.sign_in(&user.id).await?;
    Ok(user.into())
}

#[post("/auth/sign-out")]
async fn sign_out(sessions: Sessions) -> Result<NoContent> {
    sessions.sign_out().await?;
    Ok(NoContent)
}

/// The signed-in user, or `401` (`AUTH0004`): what the front end reads to know who it is.
#[get("/auth/me")]
async fn me(user: CurrentUser, db: Db) -> Result<CurrentUserView> {
    Ok(User::get(db, user.id).await?.into())
}

/// The same answer whether the email has an account or not: only an account gets a mail.
#[post("/auth/password-reset")]
async fn request_password_reset(
    input: Body<RequestPasswordReset>,
    db: Db,
    mailer: Mailer,
) -> Result<NoContent> {
    let email = auth::normalize(&input.email);
    let found = User::query()
        .filter(|u| u.email.eq(email))
        .first(db)
        .await?;
    if let Some(user) = found
        && let Some(link) = user.link(db, auth::Purpose::ResetPassword).await?
    {
        mailer
            .send(mails::reset_password(&user.email, &link))
            .await?;
    }
    Ok(NoContent)
}

/// The page of the reset mail's link: the new password, every session of the user ended,
/// and a new one here. The link proves the mailbox: the email is confirmed too.
#[post("/auth/password-reset/confirm")]
async fn reset_password(
    input: Body<ResetPassword>,
    db: Db,
    sessions: Sessions,
) -> Result<CurrentUserView> {
    let password_hash = auth::hash_password(&input.password).await?;
    let user = User::redeem(db, auth::Purpose::ResetPassword, &input.token).await?;
    let user = user
        .update(db, |u| {
            u.password_hash = password_hash;
            u.confirmed_at = u.confirmed_at.or(Some(DateTime::now()));
        })
        .await?;
    sessions.revoke_all(&user.id).await?;
    sessions.sign_in(&user.id).await?;
    Ok(user.into())
}
