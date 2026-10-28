//! A mail, as the app writes it, and as it goes: with its sender and its `Message-ID`.

use balise_core::error::Error;
use balise_core::error_codes::MAIL0001;

/// A mail to send: `mailer.send(Mail { to, subject, text, html: None })`. `text` is what
/// every mail client shows; `html`, when given, is what those that can show instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mail {
    /// The address it goes to: `ann@example.com`.
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
}

/// A mail on its way, with its sender and its `Message-ID`, fixed when it was sent: the same
/// at each attempt, so that a mail sent twice is known as one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Outgoing {
    pub message_id: String,
    pub from: String,
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
}

impl Outgoing {
    /// The mail as it goes, or `MAIL0001` for an address that is not one.
    pub(crate) fn new(mail: Mail) -> Result<Outgoing, Error> {
        let to = mail.to.trim().to_string();
        if balise_core::input::rules::email(&to).is_err() {
            return Err(Error::coded(500, MAIL0001, &[("address", &to)]));
        }
        let from = crate::settings::from();
        Ok(Outgoing {
            message_id: message_id(&from),
            from,
            to,
            subject: mail.subject,
            text: mail.text,
            html: mail.html,
        })
    }
}

/// `<0192…@example.com>`: unique, under the domain of the sender.
fn message_id(from: &str) -> String {
    let address = match (from.rfind('<'), from.rfind('>')) {
        (Some(start), Some(end)) if start < end => &from[start + 1..end],
        _ => from,
    };
    let domain = address.rsplit_once('@').map_or("localhost", |(_, d)| d);
    format!("<{}@{domain}>", uuid::Uuid::now_v7().simple())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_id_is_under_the_domain_of_its_sender() {
        let id = message_id("Shop <no-reply@shop.example>");
        assert!(
            id.starts_with('<') && id.ends_with("@shop.example>"),
            "{id}"
        );
        assert_ne!(id, message_id("Shop <no-reply@shop.example>"));
        assert!(message_id("a@b.fr").ends_with("@b.fr>"));
    }

    #[test]
    fn a_mail_to_no_address_is_refused() {
        let mail = |to: &str| Mail {
            to: to.into(),
            subject: "Hi".into(),
            text: "Hello".into(),
            html: None,
        };
        let error = Outgoing::new(mail("ann")).unwrap_err();
        assert_eq!(error.code(), "MAIL0001");
        assert_eq!(
            Outgoing::new(mail(" ann@example.com ")).unwrap().to,
            "ann@example.com"
        );
    }
}
