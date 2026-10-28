//! A mail sent by a route.

use balise::prelude::*;

#[cfg(test)]
mod tests;

#[post("/welcome/{to}")]
async fn welcome(to: Path<String>, mailer: Mailer) -> Result<NoContent> {
    let mail = Mail {
        to: to.to_string(),
        subject: "Welcome".into(),
        text: format!("Start at https://app.test/start?for={to}"),
        html: None,
    };
    mailer.send(mail).await?;
    Ok(NoContent)
}
