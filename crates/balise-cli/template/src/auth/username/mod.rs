//! The /auth routes: sign-up, sign-in, sign-out and the signed-in user, by username. They
//! belong to the app: adapt them.
//!
//! Without mail, a forgotten password cannot be reset by the user: nothing proves who they
//! are. A username taken is said at sign-up, as on every site: a username is public.

mod api;
#[cfg(test)]
mod tests;

use balise::prelude::*;

use crate::users::model::{CurrentUser, NewUser, User};
use api::{CurrentUserView, SignIn, SignUp};

/// A new account, signed in at once; a username taken is `409`, under `username`.
#[post("/auth/sign-up")]
async fn sign_up(
    input: Body<SignUp>,
    db: Db,
    sessions: Sessions,
) -> Result<Created<CurrentUserView>> {
    let user = User::create(
        db,
        NewUser {
            username: auth::normalize(&input.username),
            password_hash: auth::hash_password(&input.password).await?,
        },
    )
    .await?;
    sessions.sign_in(&user.id).await?;
    Ok(Created(user.into()))
}

#[post("/auth/sign-in")]
async fn sign_in(input: Body<SignIn>, db: Db, sessions: Sessions) -> Result<CurrentUserView> {
    let user = User::authenticate(db, &input.username, &input.password).await?;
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
