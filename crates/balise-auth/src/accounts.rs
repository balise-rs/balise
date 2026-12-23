//! What `./app user create` and `./app user password` do, apart from the terminal they talk to
//! and the database they open.
//!
//! Questions are asked outside any transaction: each read and the write run as a task of
//! their own, so that the app, running meanwhile, never waits for someone typing.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use balise_core::command::{self, Args};
use balise_core::error::Error;
use balise_core::error_codes::{AUTH0008, AUTH0009, AUTH0010, AUTH0011, AUTH0013};
use balise_core::event::{Event, Level};
use balise_core::extract::FromParam;
use balise_core::input::{InputValue, Rule};
use balise_core::shape::{Shape, Shaped, Stored};
use balise_core::task::{FromTask, TaskFuture};
use balise_core::terminal::Terminal;
use balise_core::time::{Date, DateTime, Time};
use balise_orm::{Db, FieldInfo, Id, NewRow, Write};

use crate::session::{Sessions, hash};
use crate::settings::settings;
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

/// Where a field of a new account comes from.
enum Source {
    Id,
    Now,
    Identifier,
    Password,
    Default(fn() -> Stored),
    Empty,
    /// Required, without a default: asked.
    Asked,
}

fn source(field: &FieldInfo, identifier: &str) -> Source {
    match field.name {
        "id" => Source::Id,
        "created_at" | "updated_at" => Source::Now,
        "password_hash" => Source::Password,
        name if name == identifier => Source::Identifier,
        // Whoever has the machine vouches for the address.
        "confirmed_at" if identifier == "email" => Source::Now,
        _ => match (field.default, &field.shape) {
            (Some(default), _) => Source::Default(default),
            (None, Shape::Optional(_)) => Source::Empty,
            (None, _) => Source::Asked,
        },
    }
}

fn typable(shape: &Shape) -> bool {
    matches!(
        shape,
        Shape::Text
            | Shape::Bool
            | Shape::Integer { .. }
            | Shape::Float
            | Shape::DateTime
            | Shape::Date
            | Shape::Time
            | Shape::OneOf(_)
    )
}

/// The fields of the model whose table is `table`.
fn fields_of(table: &str) -> Vec<FieldInfo> {
    let model = balise_orm::models().iter().find(|m| m.table == table);
    model.map_or_else(Vec::new, |m| (m.fields)())
}

/// `display_name` is `--display-name`.
fn option_name(field: &str) -> String {
    field.replace('_', "-")
}

/// The options of `user create`: each field asked that can be typed.
pub(crate) fn field_options(table: &str, identifier: &str) -> Vec<command::Arg> {
    fields_of(table)
        .iter()
        .filter(|field| matches!(source(field, identifier), Source::Asked))
        .filter(|field| typable(&field.shape))
        .map(|field| {
            let value = match &field.shape {
                Shape::OneOf(values) => values.join("|"),
                _ => "value".to_string(),
            };
            let help = format!("`{}`, asked for when not given", field.name);
            command::Arg::option(option_name(field.name), value, help)
        })
        .collect()
}

/// `text` as a value of `T`, which its rules accept, as the database stores it.
fn value<T: InputValue + Shaped>(text: &str, rules: &[Rule]) -> Result<Stored, String> {
    let value = T::from_text(text).ok_or_else(|| format!("must be {}", T::expected()))?;
    match rules.iter().find_map(|rule| rule.check(&value).err()) {
        Some(broken) => Err(broken.message),
        None => Ok(value.store()),
    }
}

/// What a typed `text` stores in `field`, or why it is refused.
fn read(field: &FieldInfo, text: &str) -> Result<Stored, String> {
    let rules = field.rules;
    match &field.shape {
        Shape::Text => value::<String>(text, rules),
        Shape::Bool => value::<bool>(text, rules),
        Shape::Integer { bits, signed } => match (bits, signed) {
            (8, true) => value::<i8>(text, rules),
            (16, true) => value::<i16>(text, rules),
            (32, true) => value::<i32>(text, rules),
            (_, true) => value::<i64>(text, rules),
            (8, false) => value::<u8>(text, rules),
            (16, false) => value::<u16>(text, rules),
            (_, false) => value::<u32>(text, rules),
        },
        Shape::Float => value::<f64>(text, rules),
        Shape::DateTime => value::<DateTime>(text, rules),
        Shape::Date => value::<Date>(text, rules),
        Shape::Time => value::<Time>(text, rules),
        Shape::OneOf(values) => match values.contains(&text) {
            true => Ok(Stored::Text(text.to_string())),
            false => Err(format!("must be one of {}", values.join(", "))),
        },
        other => Err(format!("is a `{}`, which cannot be typed", other.rust())),
    }
}

/// A row ready to insert, built from what was typed.
struct Ready<M>(M);

impl<M: balise_orm::Model + Send> NewRow for Ready<M> {
    type Model = M;
    fn into_model(self) -> M {
        self.0
    }
}

/// Whether an account has this identifier.
async fn taken<U: AuthUser>(identifier: String) -> Result<bool, Event> {
    unit(async move {
        let db = <Db as FromTask>::from_task().await?;
        Ok(U::find(db, identifier).await?.is_some())
    })
    .await
}

/// Why `identifier` cannot be that of a new account: its rules, or an account that has it.
async fn identifier_problem<U: AuthUser>(
    identifier: &str,
    field: &FieldInfo,
) -> Result<Option<(String, String)>, Event> {
    let problem = match identifier.is_empty() {
        true => Some("is required".to_string()),
        false => read(field, identifier).err(),
    };
    if let Some(problem) = problem {
        let remark = format!("{} {problem}", field.name);
        return Ok(Some((problem, remark)));
    }
    Ok(taken::<U>(identifier.to_string()).await?.then(|| {
        (
            format!("`{identifier}` already has an account"),
            format!("{identifier} already has an account"),
        )
    }))
}

fn refused_value(field: &str, problem: &str) -> Event {
    coded(AUTH0011, &[("field", field), ("problem", problem)])
}

/// `./app user create`: the identifier, the password, then each required field of the user
/// model, asked for unless given; the account confirmed.
pub async fn create_user<U: AuthUser>(
    args: Args,
    terminal: &mut dyn Terminal,
) -> Result<(), Event> {
    const COMMAND: &str = "user create";
    let rules = password_rule::<U>(COMMAND)?;
    let stdin = read_from_stdin(COMMAND, &args, terminal)?;
    let fields = fields_of(U::TABLE);
    let asked: Vec<&FieldInfo> = fields
        .iter()
        .filter(|field| matches!(source(field, U::IDENTIFIER), Source::Asked))
        .collect();
    // Before anything is asked: no answer is given in vain.
    if let Some(field) = asked.iter().find(|field| !typable(&field.shape)) {
        let kind = match &field.shape {
            Shape::Reference { .. } => "BelongsTo<…>".to_string(),
            Shape::Id { .. } => "Id<…>".to_string(),
            shape => shape.rust(),
        };
        return Err(coded(
            AUTH0008,
            &[
                ("model", U::RUST_NAME),
                ("field", field.name),
                ("kind", &kind),
            ],
        ));
    }
    let option = |field: &FieldInfo| args.value(&option_name(field.name));
    let given = args.value(U::IDENTIFIER).map(normalize);
    if !terminal.interactive() {
        let mut absent = Vec::new();
        if given.is_none() {
            absent.push(format!("the {}", U::IDENTIFIER));
        }
        absent.extend(
            asked
                .iter()
                .filter(|field| option(field).is_none())
                .map(|field| format!("`--{}`", option_name(field.name))),
        );
        if !stdin {
            absent.push("the password (`--password-stdin`)".to_string());
        }
        if !absent.is_empty() {
            return Err(missing(&absent, NO_TERMINAL));
        }
    }
    let identifier_field = fields
        .iter()
        .find(|field| field.name == U::IDENTIFIER)
        .expect("a user model has its identifier");
    // What was given is checked first, what is missing asked after.
    if let Some(given) = &given
        && let Some((problem, _)) = identifier_problem::<U>(given, identifier_field).await?
    {
        return Err(refused_value(U::IDENTIFIER, &problem));
    }
    let mut values = Vec::new();
    for field in &asked {
        if let Some(text) = option(field) {
            let value = read(field, text).map_err(|problem| refused_value(field.name, &problem))?;
            values.push((field.name, value));
        }
    }
    let identifier = match given {
        Some(given) => given,
        None => loop {
            let prompt = format!("{}: ", label(U::IDENTIFIER));
            let answer = terminal.ask(prompt).await?;
            let answer =
                answer.ok_or_else(|| missing(&[format!("the {}", U::IDENTIFIER)], ENDED))?;
            let identifier = normalize(&answer);
            match identifier_problem::<U>(&identifier, identifier_field).await? {
                Some((_, remark)) => terminal.say(&format!("✗ {remark}")),
                None => break identifier,
            }
        },
    };
    let password = read_password(terminal, stdin, rules, "Password").await?;
    for field in &asked {
        if option(field).is_some() {
            continue;
        }
        let prompt = match &field.shape {
            Shape::OneOf(choices) => format!("{} ({}): ", field.name, choices.join(", ")),
            Shape::Bool => format!("{} (true, false): ", field.name),
            _ => format!("{}: ", field.name),
        };
        let value = loop {
            let answer = terminal.ask(prompt.clone()).await?;
            let answer = answer.ok_or_else(|| missing(&[format!("`{}`", field.name)], ENDED))?;
            match read(field, &answer) {
                Ok(value) => break value,
                Err(problem) => terminal.say(&format!("✗ {} {problem}", field.name)),
            }
        };
        values.push((field.name, value));
    }
    let password_hash = crate::hash_password(&password)
        .await
        .map_err(|error| error.event())?;
    let now = DateTime::now();
    let row: Vec<Stored> = fields
        .iter()
        .map(|field| match source(field, U::IDENTIFIER) {
            Source::Id => Id::<U>::new().store(),
            Source::Now => now.store(),
            Source::Identifier => Stored::Text(identifier.clone()),
            Source::Password => Stored::Text(password_hash.clone()),
            Source::Default(default) => default(),
            Source::Empty => Stored::Null,
            Source::Asked => values
                .iter()
                .find(|(name, _)| *name == field.name)
                .map(|(_, value)| value.clone())
                .expect("each field asked has its value"),
        })
        .collect();
    let user = U::from_row(row).map_err(|cause| {
        Event::new(Level::Error, "The account cannot be built").with_cause(cause)
    })?;
    unit(async move {
        let db = <Db as FromTask>::from_task().await?;
        <U as Write>::create(db, Ready(user)).await.map(|_| ())
    })
    .await?;
    let mut message = format!("✓ Account created for {identifier}.");
    if U::IDENTIFIER == "email" {
        message.push_str(" Its email is confirmed: it can sign in now.");
    }
    terminal.done(&message);
    Ok(())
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
