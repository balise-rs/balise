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

#[balise::guard]
async fn cron_only(headers: Headers) -> Result<()> {
    match headers.bearer_is("s3cret") {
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
