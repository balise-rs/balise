//! `Mailer`: what a handler or a task sends mails with.

use balise_core::error::Error;
use balise_core::handler::{FromRequest, Request};
use balise_core::task::FromTask;

use crate::mail::{Mail, Outgoing};

/// Sends mails: a handler or task parameter, `mailer: Mailer`.
///
/// ```ignore
/// mailer
///     .send(Mail {
///         to: order.contact.clone(),
///         subject: "Your order".into(),
///         text: format!("Order {} is received.", order.id),
///         html: None,
///     })
///     .await?;
/// ```
///
/// The mail is sent once the request succeeds: with the `orm` module, it is written in the
/// request's transaction and sent by a worker, at least once, even after a restart; a request
/// that fails sends nothing.
#[doc(alias("mail", "email", "smtp", "send_mail", "mailer", "lettre"))]
pub struct Mailer {
    #[cfg(feature = "orm")]
    db: balise_orm::Db,
}

impl Mailer {
    /// Sends `mail` once the request or task succeeds. Refused only for an address that is
    /// not one, `MAIL0001`; what the mail server answers comes later, in the logs.
    pub async fn send(&self, mail: Mail) -> Result<(), Error> {
        let mail = Outgoing::new(mail)?;
        queued_in_dev(&mail);
        #[cfg(feature = "orm")]
        {
            crate::outbox::write(self.db, &mail).await?;
            balise_core::after::on_success(crate::outbox::wake);
        }
        #[cfg(not(feature = "orm"))]
        balise_core::after::on_success(move || crate::outbox_less::send(mail));
        Ok(())
    }
}

/// In dev, a mail queued inside a request is told to the journal at once, with the request's
/// id, before its commit: `balise call` then knows how many mails to wait for, and which. A
/// request that fails leaves a record the mail never follows, which the readers ignore once
/// it is old.
fn queued_in_dev(mail: &Outgoing) {
    #[cfg(feature = "dev")]
    {
        use balise_core::json::{Number, Value};
        let Some(request) = balise_core::log::context() else {
            return;
        };
        let text = |text: &str| Value::String(text.to_string());
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        balise_core::journal::record(&Value::Object(vec![
            ("kind".into(), text("mail_queued")),
            ("ms".into(), Value::Number(Number::Unsigned(ms))),
            ("request_id".into(), text(&request.request_id)),
            ("message_id".into(), text(&mail.message_id)),
            ("to".into(), text(&mail.to)),
        ]));
    }
    #[cfg(not(feature = "dev"))]
    let _ = mail;
}

impl FromRequest for Mailer {
    async fn from_request(_request: &mut Request) -> Result<Mailer, Error> {
        Mailer::here().await
    }
}

impl FromTask for Mailer {
    async fn from_task() -> Result<Mailer, Error> {
        Mailer::here().await
    }
}

impl Mailer {
    /// The mailer of the request or task running: with its database, the outbox.
    async fn here() -> Result<Mailer, Error> {
        Ok(Mailer {
            #[cfg(feature = "orm")]
            db: <balise_orm::Db as FromTask>::from_task().await?,
        })
    }
}

#[cfg(feature = "dev")]
impl balise_core::describe::DescribeParam for Mailer {
    fn describe(route: &mut balise_core::describe::RouteBuilder) {
        use balise_core::error_codes::MAIL0001;
        route.param(balise_core::describe::Place::Service, "Mailer", None);
        route.raises(500, MAIL0001, "Mailer");
    }
}
