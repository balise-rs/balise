//! Where a mail goes: to the mail server over SMTP in production, to the dev journal in dev,
//! to the test that sent it in tests.

use std::sync::{Arc, Mutex};

use balise_core::config::Environment;
use lettre::message::{Mailbox, MultiPart, SinglePart};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use crate::mail::Outgoing;
use crate::settings::settings;

/// Why a mail was not sent: worth trying again, or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failure {
    /// The server did not answer, or cannot take it now.
    Later(String),
    /// The server refuses it: a wrong address or sender.
    Never(String),
}

/// Sends `mail` where the environment sends mails.
pub(crate) async fn deliver(mail: &Outgoing) -> Result<(), Failure> {
    match settings(|s| s.environment) {
        Environment::Prod => smtp(mail).await,
        Environment::Dev => {
            captured_in_dev(mail);
            Ok(())
        }
        Environment::Test => {
            crate::testing::capture(mail.clone());
            Ok(())
        }
    }
}

type Smtp = AsyncSmtpTransport<Tokio1Executor>;

/// The connections to the mail server, kept between mails, for the URL they were made for.
static SMTP: Mutex<Option<(String, Arc<Smtp>)>> = Mutex::new(None);

fn transport() -> Result<Arc<Smtp>, Failure> {
    let url = settings(|s| s.smtp_url.clone())
        .ok_or_else(|| Failure::Later("`mail.smtp_url` is not set".into()))?;
    let mut kept = SMTP.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((for_url, transport)) = kept.as_ref()
        && *for_url == url
    {
        return Ok(transport.clone());
    }
    let transport = Smtp::from_url(&secured(&url))
        .map_err(|error| Failure::Never(format!("`mail.smtp_url` cannot be used: {error}")))?
        .build();
    let transport = Arc::new(transport);
    *kept = Some((url, transport.clone()));
    Ok(transport)
}

/// The URL as `lettre` reads it: `smtp://` upgrades with STARTTLS, and refuses a server that
/// cannot, unless it says `tls=none`, for a relay on the same machine; `smtps://` is TLS
/// from the start.
fn secured(url: &str) -> String {
    if !url.starts_with("smtp://") {
        return url.to_string();
    }
    let (base, query) = url.split_once('?').unwrap_or((url, ""));
    let mut pairs: Vec<&str> = query.split('&').filter(|p| !p.is_empty()).collect();
    match pairs.iter().position(|p| p.starts_with("tls=")) {
        Some(at) if pairs[at] == "tls=none" => {
            pairs.remove(at);
        }
        Some(_) => {}
        None => pairs.push("tls=required"),
    }
    match pairs.is_empty() {
        true => base.to_string(),
        false => format!("{base}?{}", pairs.join("&")),
    }
}

async fn smtp(mail: &Outgoing) -> Result<(), Failure> {
    let message = message(mail)?;
    let transport = transport()?;
    match transport.send(message).await {
        Ok(_) => Ok(()),
        Err(error) if error.is_permanent() => Err(Failure::Never(error.to_string())),
        Err(error) => Err(Failure::Later(error.to_string())),
    }
}

/// The mail as SMTP sends it: plain text, or text and HTML for the client to choose.
fn message(mail: &Outgoing) -> Result<Message, Failure> {
    let mailbox = |text: &str, what: &str| {
        text.parse::<Mailbox>()
            .map_err(|error| Failure::Never(format!("{what} `{text}`: {error}")))
    };
    let builder = Message::builder()
        .from(mailbox(&mail.from, "the sender")?)
        .to(mailbox(&mail.to, "the address")?)
        .subject(&mail.subject)
        .message_id(Some(mail.message_id.clone()));
    let built = match &mail.html {
        None => builder.singlepart(SinglePart::plain(mail.text.clone())),
        Some(html) => builder.multipart(MultiPart::alternative_plain_html(
            mail.text.clone(),
            html.clone(),
        )),
    };
    built.map_err(|error| Failure::Never(error.to_string()))
}

/// In dev, the mail goes to the dev journal, where `balise mails` and `/__balise/mails`
/// read it; it is never sent.
fn captured_in_dev(mail: &Outgoing) {
    #[cfg(feature = "dev")]
    {
        use balise_core::json::{Number, Value};
        let text = |text: &str| Value::String(text.to_string());
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let record = Value::Object(vec![
            ("kind".into(), text("mail")),
            ("ms".into(), Value::Number(Number::Unsigned(ms))),
            ("message_id".into(), text(&mail.message_id)),
            ("from".into(), text(&mail.from)),
            ("to".into(), text(&mail.to)),
            ("subject".into(), text(&mail.subject)),
            ("text".into(), text(&mail.text)),
            (
                "html".into(),
                mail.html.as_deref().map_or(Value::Null, text),
            ),
        ]);
        balise_core::journal::record(&record);
    }
    balise_core::event::Event::new(
        balise_core::event::Level::Info,
        format!(
            "A mail to {} was captured, not sent: \"{}\"; `balise mails` shows it",
            mail.to, mail.subject
        ),
    )
    .emit();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smtp_upgrades_unless_told_not_to() {
        assert_eq!(
            secured("smtp://u:p@smtp.example.com:587"),
            "smtp://u:p@smtp.example.com:587?tls=required"
        );
        assert_eq!(
            secured("smtp://127.0.0.1:2525?tls=none"),
            "smtp://127.0.0.1:2525"
        );
        assert_eq!(
            secured("smtp://h?tls=opportunistic"),
            "smtp://h?tls=opportunistic"
        );
        assert_eq!(secured("smtps://h:465"), "smtps://h:465");
    }

    #[test]
    fn a_mail_with_html_has_both_parts() {
        let mail = Outgoing {
            message_id: "<1@example.com>".into(),
            from: "Shop <no-reply@example.com>".into(),
            to: "ann@example.com".into(),
            subject: "Your order".into(),
            text: "Order 1".into(),
            html: Some("<p>Order 1</p>".into()),
        };
        let raw = String::from_utf8(message(&mail).unwrap().formatted()).unwrap();
        assert!(raw.contains("Message-ID: <1@example.com>"), "{raw}");
        assert!(raw.contains("multipart/alternative"), "{raw}");
        assert!(raw.contains("<p>Order 1</p>"), "{raw}");
        let refused = Outgoing {
            from: "nobody".into(),
            ..mail
        };
        assert!(matches!(message(&refused), Err(Failure::Never(_))));
    }
}
