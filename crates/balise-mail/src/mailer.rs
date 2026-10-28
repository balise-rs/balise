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
