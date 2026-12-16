//! The outbox: `balise_outbox`, a table of Balise's registered as the app's models are, so
//! that the migrations create it. A mail is written there in the transaction of what sends
//! it; a worker claims the mails due, a few at a time, sends them, and deletes them. Each
//! claim holds its mails for a while: a worker stopped while it sends leaves them to be
//! claimed again, and sent again with the same `Message-ID`. With several instances, a
//! mail is claimed by one only (`FOR UPDATE SKIP LOCKED` on PostgreSQL; SQLite has one
//! writer).

use std::time::Duration;

use balise_core::error::Error;
use balise_core::error_codes::{MAIL0002, MAIL0003};
use balise_core::event::{Event, Level};
use balise_core::shape::{Shape, Shaped, Stored};
use balise_core::time::DateTime;
use balise_orm::{Db, Engine, FieldInfo, IndexInfo, ModelInfo, Ownership, Row, row_column};
use tokio::sync::Notify;

use crate::mail::Outgoing;
use crate::settings::settings;
use crate::transport::{Failure, deliver};

/// How many mails a worker claims at once.
const BATCH: u32 = 20;
/// How long a claim holds its mails: longer than sending them takes.
const LEASE: Duration = Duration::from_secs(10 * 60);
/// The wait before the first attempt again, doubled at each one.
const FIRST_WAIT: Duration = Duration::from_secs(60);
/// The longest wait between two attempts.
const LONGEST_WAIT: Duration = Duration::from_secs(6 * 3600);

balise_orm::__register_model!(
    OUTBOX,
    ModelInfo {
        name: "BaliseOutbox",
        table: "balise_outbox",
        prefix: "mail",
        ownership: Ownership::Public,
        fields,
        indexes: &[
            IndexInfo {
                columns: &["message_id"],
                unique: true,
                when: &[],
            },
            IndexInfo {
                columns: &["next_attempt_at"],
                unique: false,
                when: &[],
            },
            IndexInfo {
                columns: &["claim"],
                unique: false,
                when: &[],
            },
        ],
        file: "balise-mail",
        line: 0,
        expected_rows: None,
    }
);

fn fields() -> Vec<FieldInfo> {
    let field = |name: &'static str, shape: Shape| FieldInfo {
        name,
        column: name,
        shape,
        rules: &[],
        default: None,
        on_delete: None,
        check: None,
        constraint: None,
        sql_type: None,
    };
    let optional = |shape| Shape::Optional(Box::new(shape));
    vec![
        field("id", Shape::Id { prefix: "mail" }),
        field("message_id", Shape::Text),
        field("sender", Shape::Text),
        field("recipient", Shape::Text),
        field("subject", Shape::Text),
        field("text", Shape::Text),
        field("html", optional(Shape::Text)),
        field(
            "attempts",
            Shape::Integer {
                bits: 32,
                signed: false,
            },
        ),
        field("next_attempt_at", Shape::DateTime),
        // Who holds it, and until when: a worker sending it.
        field("claim", optional(Shape::Text)),
        field("claimed_until", optional(Shape::DateTime)),
        // Given up: when, and why.
        field("failed_at", optional(Shape::DateTime)),
        field("error", optional(Shape::Text)),
        field("created_at", Shape::DateTime),
    ]
}

/// A new mail's id.
struct RowId(u128);

impl Shaped for RowId {
    fn shape() -> Shape {
        Shape::Id { prefix: "mail" }
    }
    fn store(&self) -> Stored {
        Stored::Uuid(self.0)
    }
    fn load(value: Stored) -> Result<RowId, String> {
        match value {
            Stored::Uuid(id) => Ok(RowId(id)),
            other => Err(format!("{}, not an id", other.kind())),
        }
    }
}

/// Writes `mail` to the outbox, in the transaction of the request or task.
pub(crate) async fn write(db: Db, mail: &Outgoing) -> Result<(), Error> {
    db.execute(
        "INSERT INTO balise_outbox (id, message_id, sender, recipient, subject, text, html, attempts, next_attempt_at, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7, 0, $8, $8)",
        (
            RowId(uuid::Uuid::now_v7().as_u128()),
            mail.message_id.clone(),
            mail.from.clone(),
            mail.to.clone(),
            mail.subject.clone(),
            mail.text.clone(),
            mail.html.clone(),
            DateTime::now(),
        ),
    )
    .await?;
    Ok(())
}

static WAKE: Notify = Notify::const_new();

/// Tells the worker that mails were committed: it sends them now, not at its next look.
pub(crate) fn wake() {
    WAKE.notify_one();
}

/// Starts the worker: it sends what is due when woken, and every `mail.poll`.
pub(crate) fn start() {
    tokio::spawn(async {
        loop {
            let poll = settings(|s| s.poll);
            let _ = tokio::time::timeout(poll, WAKE.notified()).await;
            // The app's database, outside any request.
            if let Ok(db) = <Db as balise_core::task::FromTask>::from_task().await {
                send_waiting(db).await;
            }
        }
    });
}

/// Sends the mails due, until none is left.
pub(crate) async fn send_waiting(db: Db) {
    loop {
        let claimed = match claim(db).await {
            Ok(claimed) => claimed,
            Err(error) => {
                let mut event = error.event();
                event.level = Level::Warn;
                event.emit();
                return;
            }
        };
        if claimed.is_empty() {
            return;
        }
        for mail in claimed {
            if let Err(error) = send(db, mail).await {
                error.event().emit();
            }
        }
    }
}

/// A mail claimed by this worker.
struct Claimed {
    mail: Outgoing,
    attempts: u32,
}

impl Row for Claimed {
    fn from_row(names: &[String], mut values: Vec<Stored>) -> Result<Claimed, String> {
        let mut column = |name| row_column::<String>(names, &mut values, name);
        let mail = Outgoing {
            message_id: column("message_id")?,
            from: column("sender")?,
            to: column("recipient")?,
            subject: column("subject")?,
            text: column("text")?,
            html: row_column(names, &mut values, "html")?,
        };
        Ok(Claimed {
            mail,
            attempts: row_column(names, &mut values, "attempts")?,
        })
    }
}

/// Claims the mails due that no worker holds, a few at a time.
async fn claim(db: Db) -> Result<Vec<Claimed>, Error> {
    let claim = uuid::Uuid::now_v7().simple().to_string();
    let now = DateTime::now();
    let sql = match db.engine() {
        Engine::Postgres => {
            "UPDATE balise_outbox SET claim = $1, claimed_until = $2 WHERE id IN (SELECT id FROM balise_outbox WHERE failed_at IS NULL AND next_attempt_at <= $3 AND (claimed_until IS NULL OR claimed_until < $3) ORDER BY created_at LIMIT $4 FOR UPDATE SKIP LOCKED)"
        }
        Engine::Sqlite => {
            "UPDATE balise_outbox SET claim = $1, claimed_until = $2 WHERE id IN (SELECT id FROM balise_outbox WHERE failed_at IS NULL AND next_attempt_at <= $3 AND (claimed_until IS NULL OR claimed_until < $3) ORDER BY created_at LIMIT $4)"
        }
    };
    let held = db
        .execute(sql, (claim.clone(), now + LEASE, now, i64::from(BATCH)))
        .await?;
    if held == 0 {
        return Ok(Vec::new());
    }
    db.sql(
        "SELECT message_id, sender, recipient, subject, text, html, attempts FROM balise_outbox WHERE claim = $1 ORDER BY created_at",
        (claim,),
    )
    .await
}

/// Sends one mail claimed: deleted once sent, tried again later, or given up.
async fn send(db: Db, claimed: Claimed) -> Result<(), Error> {
    let Claimed { mail, attempts } = claimed;
    let failure = match deliver(&mail).await {
        Ok(()) => {
            db.execute(
                "DELETE FROM balise_outbox WHERE message_id = $1",
                (mail.message_id.clone(),),
            )
            .await?;
            return Ok(());
        }
        Err(failure) => failure,
    };
    let attempts = attempts + 1;
    let max = settings(|s| s.max_attempts);
    let (cause, again) = match failure {
        Failure::Later(cause) => (cause, attempts < max),
        Failure::Never(cause) => (cause, false),
    };
    let wait = wait_after(attempts);
    let shown = balise_core::text::format_duration(wait);
    let attempts_shown = attempts.to_string();
    let args = [
        ("message_id", mail.message_id.as_str()),
        ("to", mail.to.as_str()),
        ("cause", cause.as_str()),
        ("wait", shown.as_str()),
        ("attempts", attempts_shown.as_str()),
    ];
    let now = DateTime::now();
    if again {
        Event::coded(Level::Warn, MAIL0002, &args).emit();
        db.execute(
            "UPDATE balise_outbox SET attempts = $1, next_attempt_at = $2, claim = NULL, claimed_until = NULL, error = $3 WHERE message_id = $4",
            (attempts, now + wait, cause.clone(), mail.message_id.clone()),
        )
        .await?;
    } else {
        Event::coded(Level::Error, MAIL0003, &args).emit();
        db.execute(
            "UPDATE balise_outbox SET attempts = $1, failed_at = $2, claim = NULL, claimed_until = NULL, error = $3 WHERE message_id = $4",
            (attempts, now, cause.clone(), mail.message_id.clone()),
        )
        .await?;
    }
    Ok(())
}

/// The wait after `attempts` attempts: a minute after the first, twice as long after each
/// one, six hours at most.
fn wait_after(attempts: u32) -> Duration {
    let doubled = FIRST_WAIT.saturating_mul(1 << attempts.saturating_sub(1).min(16));
    doubled.min(LONGEST_WAIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_doubles_up_to_six_hours() {
        assert_eq!(wait_after(1), Duration::from_secs(60));
        assert_eq!(wait_after(2), Duration::from_secs(120));
        assert_eq!(wait_after(4), Duration::from_secs(480));
        assert_eq!(wait_after(10), LONGEST_WAIT);
        assert_eq!(wait_after(40), LONGEST_WAIT);
    }
}
