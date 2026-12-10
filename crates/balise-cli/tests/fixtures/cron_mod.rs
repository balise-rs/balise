//! Routes that only a server cron holding a token may call: one guard checks the header.

use balise::prelude::*;

#[cfg(test)]
mod tests;

#[derive(AppError)]
pub enum CronError {
    #[error(
        status = 401,
        code = "CRN0001",
        message = "The token is missing or wrong",
        fix = "Send `Authorization: Bearer <token>`."
    )]
    Unauthorized,
}

/// What the scheduler is given, from `balise.toml` and the variables of the deploy.
#[derive(Settings)]
#[settings(section = "cron")]
pub struct Cron {
    /// The token the scheduler sends in `Authorization: Bearer …`.
    pub token: Secret,
    /// Optional secondary token, not required in production.
    pub backup_token: Option<Secret>,
}

#[balise::guard]
async fn cron_only(headers: Headers, cron: Cron) -> Result<()> {
    match headers.bearer_is(cron.token.expose()) {
        true => Ok(()),
        false => Err(CronError::Unauthorized.into()),
    }
}

#[derive(Output)]
pub struct Ran {
    pub job: String,
}

#[post("/cron/run")]
async fn run(headers: Headers) -> Ran {
    Ran {
        job: headers.get("x-job").unwrap_or("none").to_string(),
    }
}
