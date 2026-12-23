//! `./app user create` and `./app user password`, in the production binary: what they take, and
//! what they open before they run for the app's user model, which `#[auth::user]` registers.

// A command runs once: the size of an `Event` costs nothing there.
#![allow(clippy::result_large_err)]

use std::future::Future;
use std::pin::Pin;

use balise_core::command::{Arg, Args};
use balise_core::config::{Config, Files};
use balise_core::error_codes::AUTH0012;
use balise_core::event::{Event, Level};
use balise_core::registry::{BinaryCommand, BinaryRun};
use balise_core::terminal::{Terminal, Tty};

use crate::accounts::{self, Delays};
use crate::user::AuthUser;

/// A command run for one user model.
pub type UserCommand = for<'a> fn(
    Args,
    Delays,
    &'a mut dyn Terminal,
) -> Pin<Box<dyn Future<Output = Result<(), Event>> + Send + 'a>>;

/// The app's user model, as the commands of accounts know it.
pub struct UserModel {
    pub table: &'static str,
    /// `email` or `username`.
    pub identifier: &'static str,
    pub create: UserCommand,
    pub password: UserCommand,
}

impl UserModel {
    pub const fn of<U: AuthUser>() -> UserModel {
        UserModel {
            table: U::TABLE,
            identifier: U::IDENTIFIER,
            create: |args, _, terminal| Box::pin(accounts::create_user::<U>(args, terminal)),
            password: |args, delays, terminal| {
                Box::pin(accounts::change_password::<U>(args, delays, terminal))
            },
        }
    }
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static USER_MODELS: [UserModel];

/// Registers the user model of the commands of accounts. Used by `#[auth::user]`, never
/// written by hand.
#[doc(hidden)]
#[macro_export]
macro_rules! __register_user_model {
    ($model:ty) => {
        const _: () = {
            #[$crate::__linkme::distributed_slice($crate::USER_MODELS)]
            #[linkme(crate = $crate::__linkme)]
            static MODEL: $crate::UserModel = $crate::UserModel::of::<$model>();
        };
    };
}

/// The one user model the commands are for: `AUTH0012` with none, or several.
fn user_model() -> Result<&'static UserModel, Event> {
    match &*USER_MODELS {
        [model] => Ok(model),
        models => Err(Event::coded(
            Level::Error,
            AUTH0012,
            &[("count", &models.len().to_string())],
        )),
    }
}

/// `[email]`, from the user model when there is one.
fn identifier_arg() -> Arg {
    let identifier = match user_model() {
        Ok(model) => model.identifier,
        Err(_) => "email",
    };
    let mut arg = Arg::positional(identifier, "who signs in with it");
    arg.value_name = identifier.to_string();
    arg
}

fn stdin_arg() -> Arg {
    Arg::flag(
        "password-stdin",
        "the password is the first line of stdin, for a script; typed twice otherwise",
    )
}

fn password_args() -> Vec<Arg> {
    vec![identifier_arg(), stdin_arg()]
}

fn create_args() -> Vec<Arg> {
    let mut args = vec![identifier_arg()];
    if let Ok(model) = user_model() {
        args.extend(accounts::field_options(model.table, model.identifier));
    }
    args.push(stdin_arg());
    args
}

/// The database as the app has it, without applying a migration: a command run while a
/// deploy is under way changes nothing of the schema.
async fn open(config: &Config, files: &Files) -> Result<Delays, Event> {
    balise_orm::open_applied(config, files).await?;
    let channels = balise_core::registry::routes().iter().any(|r| r.channel);
    Ok(Delays {
        recheck: channels.then_some(config.realtime.recheck),
    })
}

/// Runs `command` for the app's user model, on its database, at its terminal.
async fn run(
    command: fn(&UserModel) -> UserCommand,
    config: &Config,
    files: &Files,
    args: Args,
) -> Result<(), Event> {
    let model = user_model()?;
    let delays = open(config, files).await?;
    let mut terminal = Tty::new()?;
    command(model)(args, delays, &mut terminal).await
}

const CREATE: BinaryRun =
    |config, files, args| Box::pin(run(|model| model.create, config, files, args));

const PASSWORD: BinaryRun =
    |config, files, args| Box::pin(run(|model| model.password, config, files, args));

balise_core::__register_binary_command!(
    CREATE_COMMAND,
    BinaryCommand {
        name: "user create",
        about: "Creates an account, confirmed, even when sign-up is closed.",
        args: create_args,
        for_people: true,
        run: CREATE,
    }
);

balise_core::__register_binary_command!(
    PASSWORD_COMMAND,
    BinaryCommand {
        name: "user password",
        about: "Changes the password of an account: its sessions end, and the wait after failed sign-ins is lifted.",
        args: password_args,
        for_people: true,
        run: PASSWORD,
    }
);
