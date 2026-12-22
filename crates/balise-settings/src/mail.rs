//! The settings of the `mail` module, the `[mail]` table of `balise.toml`, and what the
//! configuration the app runs with says of them.

use std::sync::RwLock;
#[cfg(feature = "orm")]
use std::time::Duration;

use balise_core::config::{Config, Environment, Kind, Requirement, Setting};
use balise_core::error_codes::MAIL0004;
use balise_core::event::{Event, Level};

/// The sender of every mail: `Shop <no-reply@example.com>`.
const FROM: &str = "mail.from";
/// The mail server, a secret: `smtps://user:password@smtp.example.com:465`.
const SMTP_URL: &str = "mail.smtp_url";
/// How often the outbox's worker looks for mails to send again, besides being woken by those sent.
#[cfg(feature = "orm")]
const POLL: &str = "mail.poll";
/// How many times a mail is tried before it is given up.
#[cfg(feature = "orm")]
const MAX_ATTEMPTS: &str = "mail.max_attempts";

#[cfg(feature = "orm")]
const DEFAULT_POLL: Duration = Duration::from_secs(5);
#[cfg(feature = "orm")]
const DEFAULT_MAX_ATTEMPTS: u32 = 10;
/// The sender of the mails captured in dev and tests, when `mail.from` is not set.
const CAPTURED_FROM: &str = "app@localhost";

pub struct Settings {
    pub environment: Environment,
    pub from: Option<String>,
    pub smtp_url: Option<String>,
    /// The outbox's: without it, a mail is tried from memory a few times.
    #[cfg(feature = "orm")]
    pub poll: Duration,
    #[cfg(feature = "orm")]
    pub max_attempts: u32,
}

static SETTINGS: RwLock<Settings> = RwLock::new(Settings {
    environment: Environment::Prod,
    from: None,
    smtp_url: None,
    #[cfg(feature = "orm")]
    poll: DEFAULT_POLL,
    #[cfg(feature = "orm")]
    max_attempts: DEFAULT_MAX_ATTEMPTS,
});

pub fn settings<T>(read: impl FnOnce(&Settings) -> T) -> T {
    read(&SETTINGS.read().unwrap_or_else(|e| e.into_inner()))
}

/// The sender of the mails sent now.
pub fn from() -> String {
    settings(|s| s.from.clone()).unwrap_or_else(|| CAPTURED_FROM.to_string())
}

#[cfg(feature = "orm")]
fn poll(config: &Config) -> Duration {
    config
        .module(POLL)
        .and_then(balise_core::text::parse_duration)
        .unwrap_or(DEFAULT_POLL)
}

#[cfg(feature = "orm")]
fn max_attempts(config: &Config) -> u32 {
    config
        .module(MAX_ATTEMPTS)
        .and_then(|n| n.parse().ok())
        .unwrap_or(DEFAULT_MAX_ATTEMPTS)
}

balise_core::__register_configure!(CONFIGURE, |config| {
    *SETTINGS.write().unwrap_or_else(|e| e.into_inner()) = Settings {
        environment: config.environment,
        from: config.module(FROM).map(str::to_string),
        smtp_url: config.module(SMTP_URL).map(str::to_string),
        #[cfg(feature = "orm")]
        poll: poll(config),
        #[cfg(feature = "orm")]
        max_attempts: max_attempts(config),
    };
});

/// In production, the mail server and the sender are needed: the app does not start
/// without them (`MAIL0004`). The server is a secret, given by the deploy.
pub fn requirements(config: &Config) -> Vec<Requirement> {
    if config.environment != Environment::Prod {
        return Vec::new();
    }
    let missing = |key: &str| config.module(key).is_none();
    let (server, sender) = (missing(SMTP_URL), missing(FROM));
    let shown = match (server, sender) {
        (false, false) => return Vec::new(),
        (true, true) => "`mail.smtp_url` and `mail.from`",
        (true, false) => "`mail.smtp_url`",
        (false, true) => "`mail.from`",
    };
    let event = || Event::coded(Level::Error, MAIL0004, &[("missing", shown)]);
    let mut needs = Vec::new();
    if server {
        needs.push(Requirement {
            name: "SMTP_URL",
            secret: true,
            event: event(),
        });
    }
    if sender {
        needs.push(Requirement {
            name: FROM,
            secret: false,
            event: event(),
        });
    }
    needs
}

/// What the app needs to send mails in production, by the module's name: the variables of
/// its secrets and the settings of `balise.toml`. `balise build` lists them.
pub const SECRETS: &[&str] = &["SMTP_URL"];
pub const REQUIRED: &[&str] = &[FROM];

/// A sender as a mail writes it: an address, or a name and an address, `Shop <a@b.fr>`.
pub fn is_valid_sender(text: &str) -> bool {
    sender(text)
}

/// A sender as a mail writes it: an address, or a name and an address, `Shop <a@b.fr>`.
fn sender(text: &str) -> bool {
    #[cfg(feature = "mailbox")]
    {
        text.parse::<lettre::message::Mailbox>().is_ok()
    }
    #[cfg(not(feature = "mailbox"))]
    {
        let address = match text.strip_suffix('>').and_then(|t| t.rsplit_once('<')) {
            Some((_, address)) => address,
            None => text,
        };
        match address.split_once('@') {
            Some((user, domain)) => {
                !user.is_empty()
                    && !domain.is_empty()
                    && !address.contains(char::is_whitespace)
                    && !domain.contains('@')
            }
            None => false,
        }
    }
}

balise_core::__register_setting!(
    FROM_SETTING,
    Setting {
        key: FROM,
        // Who the user receives mails from: a wrong value never falls back to a default.
        kind: Kind::Critical,
        expected: "an address, or a name and an address: `Shop <no-reply@example.com>`",
        also: &[],
        apply: |config, raw| match raw.text().map(str::trim) {
            Some(text) if sender(text) => {
                config.set_module(FROM, text.to_string());
                true
            }
            _ => false,
        },
        value: |config| config.module(FROM).map(str::to_string),
    }
);

balise_core::__register_setting!(
    SMTP_URL_SETTING,
    Setting {
        key: SMTP_URL,
        kind: Kind::Secret,
        expected: "a URL: `smtps://user:password@smtp.example.com:465`, or `smtp://…:587` with STARTTLS (`?tls=none` for a relay on this machine)",
        also: &["SMTP_URL"],
        apply: |config, raw| match raw.text() {
            Some(url) if url.starts_with("smtp://") || url.starts_with("smtps://") => {
                config.set_module(SMTP_URL, url.to_string());
                true
            }
            _ => false,
        },
        value: |config| config.module(SMTP_URL).map(|_| "***".to_string()),
    }
);

#[cfg(feature = "orm")]
balise_core::__register_setting!(
    POLL_SETTING,
    Setting {
        key: POLL,
        kind: Kind::Safe,
        expected: "a duration such as `5s` or `1m`",
        also: &[],
        apply: |config, raw| match raw.text() {
            Some(text) if balise_core::text::parse_duration(text).is_some_and(|d| !d.is_zero()) => {
                config.set_module(POLL, text.to_string());
                true
            }
            _ => false,
        },
        value: |config| Some(format!("{}s", poll(config).as_secs())),
    }
);

#[cfg(feature = "orm")]
balise_core::__register_setting!(
    MAX_ATTEMPTS_SETTING,
    Setting {
        key: MAX_ATTEMPTS,
        kind: Kind::Safe,
        expected: "a number of attempts from 1 to 100",
        also: &[],
        apply: |config, raw| match raw.integer() {
            Some(n @ 1..=100) => {
                config.set_module(MAX_ATTEMPTS, n.to_string());
                true
            }
            _ => false,
        },
        value: |config| Some(max_attempts(config).to_string()),
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_needs_a_mail_server_and_a_sender() {
        let mut config = Config::defaults(Environment::Prod);
        let needs = requirements(&config);
        assert_eq!(needs.len(), 2);
        assert_eq!((needs[0].name, needs[0].secret), ("SMTP_URL", true));
        assert_eq!((needs[1].name, needs[1].secret), ("mail.from", false));
        assert_eq!(
            needs[1].event.message,
            "Mails cannot be sent in production: `mail.smtp_url` and `mail.from` not set"
        );
        config.set_module(SMTP_URL, "smtps://u:p@smtp.example.com:465".into());
        let needs = requirements(&config);
        assert_eq!(needs.len(), 1);
        assert_eq!(
            needs[0].event.message,
            "Mails cannot be sent in production: `mail.from` not set"
        );
        config.set_module(FROM, "Shop <no-reply@example.com>".into());
        assert!(requirements(&config).is_empty());
        assert!(requirements(&Config::defaults(Environment::Dev)).is_empty());
    }

    #[test]
    fn a_sender_may_have_a_name() {
        assert!(sender("Shop <no-reply@example.com>"));
        assert!(sender("no-reply@example.com"));
        assert!(!sender("Shop"));
    }
}
