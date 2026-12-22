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

#[derive(Model)]
#[model(public)]
pub struct Visit {
    pub id: VisitId,
    pub room: String,
}

#[derive(Output)]
pub struct Visits {
    pub count: u32,
}

/// Its source writes, then reads: each statement on the test's database.
#[channel("/accounts/visits/{room}")]
async fn visits(room: Path<String>) -> Result<Channel<Visits>> {
    Ok(Channel::fed_by(async move |channels: Channels, db: Db| {
        Visit::create(db, NewVisit { room: room.to_string() }).await?;
        loop {
            let all = Visit::query().unbounded("a test's few").all(db).await?;
            let count = all.len() as u32;
            channels.publish(visits(room.clone()), Visits { count });
            balise::sleep(std::time::Duration::from_millis(10)).await;
        }
    }))
}
