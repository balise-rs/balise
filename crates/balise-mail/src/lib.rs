//! Mail: `mailer.send(Mail { … })` in a handler or a task. With the `orm` module, the mail is
//! written to the outbox, `balise_outbox`, in the transaction of the request, and a worker
//! sends it at least once; without it, it is sent from memory once the request succeeds.
//! In production, over SMTP; in dev, captured in the dev journal for `balise mails`; in
//! tests, captured for `app.mails()`.

mod mail;
mod mailer;
#[cfg(feature = "orm")]
mod outbox;
#[cfg(not(feature = "orm"))]
mod outbox_less;
mod settings;
#[doc(hidden)]
pub mod testing;
mod transport;

pub use mail::Mail;
pub use mailer::Mailer;

// The mail server and the sender, which a production startup and `config check` need.
balise_core::__register_config_check!(MAIL_CONFIG, settings::requirements);
// At startup, with the outbox, its worker.
balise_core::__register_startup_task!(MAIL_TASK, |_, _| Box::pin(async move {
    #[cfg(feature = "orm")]
    outbox::start();
    Ok(())
}));
