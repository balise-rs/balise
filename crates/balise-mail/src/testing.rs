//! Mails captured in tests: each test's app keeps those its requests and tasks sent, which
//! `app.mails()` gives. Used by the test tooling, never written by hand.

use std::future::Future;
use std::sync::{Arc, Mutex};

use balise_core::registry::Scope;
use balise_core::task::TaskFuture;

use crate::mail::Outgoing;

/// The mails of one test.
pub type Captured = Arc<Mutex<Vec<CapturedMail>>>;

/// A mail captured, as a test reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedMail {
    pub message_id: String,
    pub from: String,
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
}

tokio::task_local! {
    static CAPTURED: Captured;
}

/// Mails sent outside a test's app: kept, never read.
static ELSEWHERE: Mutex<Vec<CapturedMail>> = Mutex::new(Vec::new());

/// The source of a channel is a task of its own: the mails it sends without a database, sent
/// from memory, are those of the test that subscribed.
fn source(work: TaskFuture) -> TaskFuture {
    match CAPTURED.try_with(Clone::clone) {
        Ok(captured) => Box::pin(CAPTURED.scope(captured, work)),
        Err(_) => work,
    }
}

balise_core::__register_scope!(
    MAIL_CAPTURE,
    Scope {
        request: |response, _| response,
        task: |work| work,
        source,
        holds_writes: None,
    }
);

/// Runs `future`, the mails it sends kept in `captured`.
pub async fn capturing<T>(captured: Captured, future: impl Future<Output = T>) -> T {
    CAPTURED.scope(captured, future).await
}

pub(crate) fn capture(mail: Outgoing) {
    let mail = CapturedMail {
        message_id: mail.message_id,
        from: mail.from,
        to: mail.to,
        subject: mail.subject,
        text: mail.text,
        html: mail.html,
    };
    let mut mail = Some(mail);
    let _ = CAPTURED.try_with(|captured| {
        let mut captured = captured.lock().unwrap_or_else(|e| e.into_inner());
        captured.extend(mail.take());
    });
    if let Some(mail) = mail {
        ELSEWHERE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(mail);
    }
}

/// Sends the mails waiting in the outbox of `db`, as the worker would: a test reads them
/// at once, without waiting for it.
#[cfg(feature = "orm")]
pub async fn send_waiting(db: balise_orm::Db) {
    crate::outbox::send_waiting(db).await;
}
