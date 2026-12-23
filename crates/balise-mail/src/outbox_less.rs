//! Without a database: a mail is sent from memory once its request succeeds, tried a few
//! times, and lost if the app stops meanwhile.

use std::time::Duration;

use balise_core::config::Environment;
use balise_core::error_codes::{MAIL0002, MAIL0003};
use balise_core::event::{Event, Level};

use crate::mail::Outgoing;
use crate::settings::settings;
use crate::transport::{Failure, deliver};

/// How many times a mail is tried from memory.
const ATTEMPTS: u32 = 3;

/// Sends `mail` in a task of its own; in tests, at once, for `app.mails()`.
pub(crate) fn send(mail: Outgoing) {
    if settings(|s| s.environment) == Environment::Test {
        crate::testing::capture(mail);
        return;
    }
    balise_core::after::detach(async move {
        let mut wait = Duration::from_secs(1);
        for attempt in 1..=ATTEMPTS {
            let failure = match deliver(&mail).await {
                Ok(()) => return,
                Err(failure) => failure,
            };
            let (cause, again) = match failure {
                Failure::Later(cause) => (cause, attempt < ATTEMPTS),
                Failure::Never(cause) => (cause, false),
            };
            let shown = balise_core::text::format_duration(wait);
            let args = [
                ("message_id", mail.message_id.as_str()),
                ("to", mail.to.as_str()),
                ("cause", cause.as_str()),
                ("wait", shown.as_str()),
                ("attempts", &attempt.to_string()),
            ];
            if !again {
                Event::coded(Level::Error, MAIL0003, &args).emit();
                return;
            }
            Event::coded(Level::Warn, MAIL0002, &args).emit();
            tokio::time::sleep(wait).await;
            wait *= 2;
        }
    });
}
