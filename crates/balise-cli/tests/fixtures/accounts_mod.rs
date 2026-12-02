//! Sessions, before users: signed in by an id given in the path.

use balise::__private::SessionUser;
use balise::prelude::*;

#[cfg(test)]
mod tests;

#[derive(Output)]
pub struct Me {
    pub user: Option<String>,
}

#[post("/accounts/{user}/sign-in")]
async fn sign_in(user: Path<String>, sessions: Sessions) -> Result<NoContent> {
    sessions.sign_in(&user.to_string()).await?;
    Ok(NoContent)
}

#[post("/accounts/sign-out")]
async fn sign_out(sessions: Sessions) -> Result<NoContent> {
    sessions.sign_out().await?;
    Ok(NoContent)
}

#[get("/accounts/me")]
async fn me(user: SessionUser) -> Result<Me> {
    Ok(Me { user: user.0 })
}

#[derive(AppError)]
pub enum AccountError {
    #[error(
        status = 403,
        code = "ACC0001",
        message = "This account is another user's",
        fix = "Sign in as its user."
    )]
    NotYours,
}

/// A channel reading the session: its handler runs on the test's database.
#[channel("/accounts/{user}/live")]
async fn live(user: Path<String>, me: SessionUser) -> Result<Channel<Me>> {
    match me.0.as_deref() == Some(user.as_str()) {
        true => Ok(Channel::open()),
        false => Err(AccountError::NotYours.into()),
    }
}
