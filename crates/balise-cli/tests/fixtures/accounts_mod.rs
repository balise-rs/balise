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
