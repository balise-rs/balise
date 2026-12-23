//! What `./app user password` does, apart from the terminal it talks to and the database it
//! opens.
//!
//! Questions are asked outside any transaction: each read and the write run as a task of
//! their own, so that the app, running meanwhile, never waits for someone typing.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use balise_core::command::{self, Args};
use balise_core::error::Error;
use balise_core::error_codes::{AUTH0009, AUTH0010, AUTH0011, AUTH0013};
use balise_core::event::{Event, Level};
use balise_core::extract::FromParam;
use balise_core::input::Rule;
use balise_core::task::{FromTask, TaskFuture};
use balise_orm::{Db, Id};

use crate::session::{Sessions, hash};
use crate::settings::settings;
use crate::terminal::Terminal;
use crate::user::{AuthUser, normalize};

/// Runs `work` as a task: its writes are committed together when it succeeds.
async fn unit<T: Send + 'static>(
    work: impl Future<Output = Result<T, Error>> + Send + 'static,
) -> Result<T, Event> {
    let done = Arc::new(Mutex::new(None));
    let slot = done.clone();
    let task: TaskFuture = Box::pin(async move {
        let value = work.await?;
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(value);
        Ok(())
    });
    let task = balise_core::registry::task_scoped(task);
    let task = balise_realtime::deferred(task, Result::is_ok);
    balise_core::after::scoped(task, Result::is_ok)
        .await
        .map_err(|error: Error| error.event())?;
    let value = done.lock().unwrap_or_else(|e| e.into_inner()).take();
    Ok(value.expect("a task that succeeded kept its value"))
}

fn coded(code: &'static balise_core::error_codes::ErrorCode, args: &[(&str, &str)]) -> Event {
    Event::coded(Level::Error, code, args)
}

fn missing(values: &[String], reason: &str) -> Event {
    let values = match values.split_last() {
        Some((last, first)) if !first.is_empty() => format!("{} and {last}", first.join(", ")),
        _ => values.concat(),
    };
    coded(AUTH0009, &[("values", &values), ("reason", reason)])
}

const NO_TERMINAL: &str = "there is no terminal to ask for them";
const ENDED: &str = "the input ended before it was given";

/// The rule of the password the user model declares, `password_length`: the commands set no
/// password without one.
#[allow(clippy::result_large_err)] // once per run: the size costs nothing
fn password_rule<U: AuthUser>(command: &str) -> Result<&'static [Rule], Event> {
    let rules = balise_core::input::inherited(U::RULES, "password");
    match rules.is_empty() {
        true => Err(coded(
            AUTH0013,
            &[("command", command), ("model", U::RUST_NAME)],
        )),
        false => Ok(rules),
    }
}

/// What a password is asked with: `(8 to 128 characters)`.
fn hint(rules: &[Rule]) -> String {
    let lengths = rules.iter().find_map(|rule| match rule {
        Rule::Length { min, max } => Some((*min, *max)),
        _ => None,
    });
    match lengths {
        Some((Some(min), Some(max))) => format!(" ({min} to {max} characters)"),
        Some((Some(min), None)) => format!(" (at least {min} characters)"),
        Some((None, Some(max))) => format!(" (at most {max} characters)"),
        _ => String::new(),
    }
}

/// Why `password` is refused, without anything of it, its length included.
fn refusal(password: &str, rules: &[Rule]) -> Option<String> {
    if password.is_empty() {
        return Some("is required".to_string());
    }
    let password = password.to_string();
    rules
        .iter()
        .find_map(|rule| rule.check(&password).err())
        .map(|broken| broken.message)
}

/// The new password: the first line of stdin with `--password-stdin`, else typed twice.
async fn read_password(
    terminal: &mut dyn Terminal,
    stdin: bool,
    rules: &[Rule],
    label: &str,
) -> Result<String, Event> {
    let ended = || missing(&["the password".to_string()], ENDED);
    if stdin {
        let password = terminal.stdin_line().await?.ok_or_else(ended)?;
        return match refusal(&password, rules) {
            None => Ok(password),
            Some(problem) => Err(coded(
                AUTH0011,
                &[("field", "password"), ("problem", &problem)],
            )),
        };
    }
    let prompt = format!("{label}{}: ", hint(rules));
    loop {
        let password = terminal
            .ask_hidden(prompt.clone())
            .await?
            .ok_or_else(ended)?;
        if let Some(problem) = refusal(&password, rules) {
            terminal.say(&format!("✗ password {problem}"));
            continue;
        }
        let again = terminal.ask_hidden("Password again: ".to_string());
        if again.await?.ok_or_else(ended)? == password {
            return Ok(password);
        }
        terminal.say("✗ The two passwords differ");
    }
}

/// `Email`, `Username`: what the identifier is asked as.
fn label(identifier: &str) -> String {
    let mut label = identifier.to_string();
    if let Some(first) = label.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    label
}

/// `--password-stdin` reads a pipe or a file: typed at a terminal, the password would show.
#[allow(clippy::result_large_err)]
fn read_from_stdin(command: &str, args: &Args, terminal: &dyn Terminal) -> Result<bool, Event> {
    let stdin = args.flag("password-stdin");
    if stdin && terminal.stdin_is_terminal() {
        return Err(command::refused(
            command,
            "`--password-stdin` reads the password from a pipe or a file: typed at a terminal, it would be shown",
        ));
    }
    Ok(stdin)
}

/// The delays the app running sees a change after.
#[derive(Debug, Clone, Copy, Default)]
pub struct Delays {
    /// `realtime.recheck`, when the app has channels.
    pub recheck: Option<Duration>,
}

/// What the change of a password says of the sessions it ended, from the settings.
fn sessions_ended(cache: Duration, delays: Delays) -> String {
    let shown = balise_settings::auth::toml_duration;
    let mut said = match cache.is_zero() {
        true => "Its sessions have ended.".to_string(),
        false => format!(
            "Its sessions end within {} (`session.cache`).",
            shown(cache)
        ),
    };
    if let Some(recheck) = delays.recheck {
        said.push_str(&format!(
            " Its open subscriptions close within {} (`realtime.recheck`).",
            shown(recheck + cache)
        ));
    }
    said
}

/// `./app user password`: the account found by its email or username, its password changed,
/// its sessions ended and the wait after failed sign-ins lifted.
pub async fn change_password<U: AuthUser>(
    args: Args,
    delays: Delays,
    terminal: &mut dyn Terminal,
) -> Result<(), Event> {
    const COMMAND: &str = "user password";
    let rules = password_rule::<U>(COMMAND)?;
    let stdin = read_from_stdin(COMMAND, &args, terminal)?;
    let given = args.value(U::IDENTIFIER);
    if !terminal.interactive() {
        let mut absent = Vec::new();
        if given.is_none() {
            absent.push(format!("the {}", U::IDENTIFIER));
        }
        if !stdin {
            absent.push("the password (`--password-stdin`)".to_string());
        }
        if !absent.is_empty() {
            return Err(missing(&absent, NO_TERMINAL));
        }
    }
    let identifier = match given {
        Some(given) => given.to_string(),
        None => {
            let prompt = format!("{}: ", label(U::IDENTIFIER));
            let answer = terminal.ask(prompt).await?;
            answer.ok_or_else(|| missing(&[format!("the {}", U::IDENTIFIER)], ENDED))?
        }
    };
    let identifier = normalize(&identifier);
    let wanted = identifier.clone();
    let found = unit(async move {
        let db = <Db as FromTask>::from_task().await?;
        Ok(U::find(db, wanted)
            .await?
            .map(|user| (user.row_id(), user.confirmed())))
    })
    .await?;
    let Some((id, confirmed)) = found else {
        return Err(coded(
            AUTH0010,
            &[("identifier", U::IDENTIFIER), ("value", &identifier)],
        ));
    };
    let password = read_password(terminal, stdin, rules, "New password").await?;
    let password_hash = crate::hash_password(&password)
        .await
        .map_err(|error| error.event())?;
    let key = hash(&identifier);
    unit(change::<U>(id, key, password_hash, confirmed)).await?;
    let mut message = format!("✓ Password changed for {identifier}.");
    if !confirmed {
        message.push_str(" Its email is now confirmed.");
    }
    message.push(' ');
    message.push_str(&sessions_ended(settings(|s| s.cache), delays));
    message.push_str(" The wait after failed sign-ins is lifted.");
    terminal.done(&message);
    Ok(())
}

async fn change<U: AuthUser>(
    id: Id<U>,
    identifier_hash: String,
    password_hash: String,
    confirmed: bool,
) -> Result<(), Error> {
    let db = <Db as FromTask>::from_task().await?;
    U::set_password_hash(db, id, password_hash).await?;
    // Whoever has the machine vouches for the address: the new password signs in at once.
    if !confirmed {
        U::confirm(db, id).await?;
    }
    db.execute(
        "DELETE FROM balise_sign_in_failures WHERE identifier_hash = $1",
        (identifier_hash,),
    )
    .await?;
    // The links already sent would change the password again.
    db.execute(
        "DELETE FROM balise_auth_tokens WHERE user_id = $1",
        (id.to_param(),),
    )
    .await?;
    let sessions = <Sessions as FromTask>::from_task().await?;
    sessions.revoke_all(&id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_said_of_the_sessions_follows_the_settings() {
        let cache = Duration::from_secs(10);
        let channels = Delays {
            recheck: Some(Duration::from_secs(60)),
        };
        assert_eq!(
            sessions_ended(cache, Delays::default()),
            "Its sessions end within 10s (`session.cache`)."
        );
        assert_eq!(
            sessions_ended(cache, channels),
            "Its sessions end within 10s (`session.cache`). Its open subscriptions close within 70s (`realtime.recheck`)."
        );
        assert_eq!(
            sessions_ended(Duration::ZERO, Delays::default()),
            "Its sessions have ended."
        );
    }

    #[test]
    fn a_refused_password_is_not_described() {
        let rules: &[Rule] = &[Rule::Length {
            min: Some(8),
            max: Some(128),
        }];
        assert_eq!(hint(rules), " (8 to 128 characters)");
        assert_eq!(
            refusal("s3cret", rules).as_deref(),
            Some("must have from 8 to 128 characters")
        );
        assert_eq!(refusal("", rules).as_deref(), Some("is required"));
        assert_eq!(refusal("correct horse", rules), None);
    }
}
