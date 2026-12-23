//! Balise, a Rust web framework designed for AI coding agents.
//!
//! Each public name is under a `// Section: <name>.` line, its section of
//! `balise explain api`: `http`, `realtime`, `files`, `app`, `commands`, `calls`, `tasks`, `data`,
//! `query` or `test`. The index of the API
//! refuses a name without one.

// Section: http.

/// Everything a resource needs: `use balise::prelude::*;`.
pub mod prelude {
    #[cfg(feature = "auth")]
    pub use crate::auth;
    #[cfg(feature = "auth")]
    pub use balise_auth::Sessions;
    pub use balise_core::document::Json;
    pub use balise_core::error::{Error, Result};
    pub use balise_core::extract::{Body, Headers, Path, Query, RequestId};
    pub use balise_core::file::{File, StoredFile};
    pub use balise_core::geo::{Point, Polygon};
    pub use balise_core::index::IndexBy as _;
    pub use balise_core::input::{Input, Patch};
    pub use balise_core::json::Value as JsonValue;
    pub use balise_core::map::Map;
    pub use balise_core::page::{NumberedPage, Page, PageParams};
    pub use balise_core::response::{Created, NoContent, Redirect};
    pub use balise_core::settings::Secret;
    pub use balise_core::state::State;
    pub use balise_core::time::{Date, DateTime, Time};
    pub use balise_engine::Shared;
    pub use balise_macros::CommandArgs;
    // What moves a `DateTime`: `DateTime::now() + Duration::from_hours(1)`, `from_mins`, `from_secs`.
    #[cfg(feature = "http")]
    pub use balise_http::{Http, HttpEvent, HttpEvents, HttpRequest, HttpResponse};
    #[cfg(feature = "jobs")]
    pub use balise_jobs::{FailedJob, Jobs};
    #[cfg(feature = "jobs")]
    pub use balise_macros::JobArgs;
    pub use balise_macros::{
        AppError, Enum, Input, Output, Settings, channel, delete, get, patch, post, put,
    };
    #[cfg(feature = "orm")]
    pub use balise_macros::{Model, Row};
    #[cfg(feature = "mail")]
    pub use balise_mail::{Mail, Mailer};
    #[cfg(feature = "orm")]
    pub use balise_orm::{BelongsTo, Db, HasMany, Id, Owner};
    pub use std::time::Duration;
    // The findings a query may accept: `.accept(PERF0007, "reason")`.
    #[cfg(feature = "orm")]
    pub use balise_orm::accept::{PERF0001, PERF0003, PERF0005, PERF0007, PERF0008, PERF0009};
    pub use balise_realtime::{Channel, Channels};
    // How a model reads and writes its rows: `Shop::get(db, id)`,
    // `Order::owned_by(owner).query()`, `Order::create(db, NewOrder { … })`.
    #[cfg(feature = "orm")]
    pub use balise_orm::{PageIds as _, Read as _, Write as _};
}

// Section: http. Routes, what they read and answer, their errors, pages and files.
pub use balise_core::document::Json;
pub use balise_core::error::{Error, Result};
pub use balise_core::extract::{Body, Headers, Path, Query, RequestId};
pub use balise_core::input::{Input, Patch};
pub use balise_core::map::Map;
pub use balise_core::page::{NumberedPage, Page, PageParams};
pub use balise_core::response::{Created, NoContent, Redirect};
pub use balise_macros::guard;
pub use balise_macros::{AppError, Enum, Input, Output, delete, get, patch, post, put};

// Section: realtime. Channels pages subscribe to, publishing on them, and their sources.
pub use balise_macros::channel;
pub use balise_realtime::{Channel, Channels, Topic};

// Section: files. Files received by a route, kept in storage and sent back.
pub use balise_core::file::{File, StoredFile};

// Section: app. What runs around the routes: state, time, sessions, mails, calls to other
// services.
#[cfg(feature = "auth")]
pub use balise_auth::Sessions;
pub use balise_core::json::Value as JsonValue;
pub use balise_core::state::State;
pub use balise_core::time::{Date, DateTime, Time};
pub use balise_macros::{seed, state};
#[cfg(feature = "mail")]
pub use balise_mail::{Mail, Mailer};

// Section: commands. A command of the app's binary, run by hand or by a script: its
// arguments, its output and its questions.
pub use balise_core::console::Console;
pub use balise_macros::{CommandArgs, command};

// Section: calls. Calls to other services, their answers and their event streams.
#[cfg(feature = "http")]
pub use balise_http::{Http, HttpEvent, HttpEvents, HttpRequest, HttpResponse};

// Section: settings. The app's own settings and secrets, read from `balise.toml` and variables.
pub use balise_core::settings::Secret;
pub use balise_macros::Settings;

// Section: tasks. Background tasks, startup functions, blocking work.
pub use balise_engine::{Shared, SharedRead, SharedWrite, blocking, sleep, spawn};
#[cfg(feature = "jobs")]
pub use balise_jobs::{FailedJob, Jobs};
pub use balise_macros::startup;
#[cfg(feature = "jobs")]
pub use balise_macros::{JobArgs, job};

// Section: data. Models, the database, relations and owners.
pub use balise_core::geo::{Point, Polygon};
#[cfg(feature = "orm")]
pub use balise_macros::{Model, Row};
#[cfg(feature = "orm")]
pub use balise_orm::{BelongsTo, Db, HasMany, Id, Owner};

// Section: query. Data loaded in bulk for a page, then taken by key: `.index_by(key)`, `.group_by(key)`; `take` needs `let mut`.
pub use balise_core::index::{Grouped, IndexBy, Indexed};

// Section: test.
pub use balise_macros::test;

// Section: app.

/// The `auth` module: `#[auth::user]` on the app's user model, which gives it
/// `User::authenticate` and `CurrentUser`, and by email, `user.link(db, Purpose::…)` and
/// `User::redeem(db, purpose, token)` for the links of mails; `hash_password` for sign-up
/// and password resets; `normalize` for an identifier as sign-in compares it.
#[doc(alias("token", "reset_token", "confirmation_token", "magic_link"))]
#[cfg(feature = "auth")]
pub mod auth {
    pub use balise_auth::{Current, Purpose, hash_password, normalize, password_at_sign_up};
    pub use balise_macros::auth_user as user;
}

// Section: query.

/// Queries and writes of the `orm` module: what `Shop::query()`, `Shop::get(db, id)`,
/// `Order::owned_by(owner)`, `.for_update()` and the relations of `.with(…)` return, and what
/// their closures receive.
/// Rarely named in a handler: the methods return them.
#[cfg(feature = "orm")]
pub mod query {
    pub use balise_orm::accept::Acceptable;
    pub use balise_orm::{
        Bounded, Calc, Calculable, Column, Comparable, Condition, First, ForUpdate, Get, GetMany,
        GetPage, HasOwners, IsBounded, Load, Mix, Mixed, One, Operand, Ordered, PageIds, Params,
        Public, Query, RawUnscoped, Read, Row, Rows, Sort, Summable, Unbounded, Whole,
    };
    // Section: data. The relations a query loads and the relation of a sort, `.order_by(|p| p.visits.min(…).asc())`, in the same module: `balise::query::ToMany`.
    pub use balise_orm::{Extreme, Related, Through, ToMany, ToOne};
    // Section: geo. The filters and sorts of `Point` and `Polygon` columns, in the same module.
    pub use balise_orm::{Areal, Distance, Measured, Measuring, Placed};
    // Section: write. The writes of rows, in the same module: `balise::query::Locked`.
    pub use balise_orm::{
        Assignments, Independent, Key, Locked, NewRow, Number, Set, Stamped, Writable, Write,
    };
}

// Section: test.

/// Test tooling, for `use balise::test::*;`: the app a test calls, `TestApp`, what it
/// answers, the files of a form, `TestFile`, and `json!` for a body the app must refuse; the factories of the models,
/// `Order::fake()`. The value of `json!` is a `balise::JsonValue`: a helper returns it, and a
/// test changes it with `body["key"] = json!(…)` or `body.remove("key")`.
/// Dev and test builds only; the tests themselves are `#[balise::test]`.
#[cfg(any(feature = "dev", feature = "test"))]
pub mod test {
    #[cfg(feature = "orm")]
    pub use balise_orm::Fake;

    #[cfg(feature = "test")]
    pub use crate::__json as json;
    #[cfg(feature = "test")]
    pub use crate::testing::{
        TestApp, TestError, TestEvent, TestField, TestFile, TestRequest, TestResponse,
        TestSubscription,
    };
    // Section: tasks. The jobs a test reads and runs, `app.jobs()`, in the same module:
    // `balise::test::TestJobs`.
    #[cfg(all(
        feature = "test",
        feature = "jobs",
        any(feature = "postgres", feature = "sqlite")
    ))]
    pub use crate::testing::{TestJob, TestJobs};
    // Section: commands. A command run by a test, `app.command(…)`, and what it did, in the
    // same module: `balise::test::TestRun`.
    #[cfg(feature = "test")]
    pub use crate::testing::{TestCommand, TestRun};
    // Section: fakes. Fake services, and the mails and calls recorded in a test, in the same
    // module: `balise::test::FakeHttp`.
    #[cfg(all(feature = "test", feature = "mail"))]
    pub use crate::testing::TestMail;
    #[cfg(all(feature = "test", feature = "http"))]
    pub use balise_http::testing::{FakeEvent, FakeEvents, FakeHttp, HttpCall};
}

/// A JSON value written as JSON: `json!({ "quantity": 0, "tags": ["a", "b"], "note": null })`.
/// Keys are strings; a value is `null`, an object, a list, or an expression. For a body the
/// app must refuse; a valid body is an `Input`, `CreateOrder::fake()`.
///
/// The value is a [`JsonValue`](crate::JsonValue), with its object keys in alphabetical order
/// (a key given twice keeps the last value), so a helper returns one and a test changes it,
/// by key and index, or takes a field out:
///
/// ```ignore
/// fn base() -> JsonValue {
///     json!({ "quantity": 1, "contact": "ann@example.com" })
/// }
///
/// let mut wrong = base();
/// wrong["quantity"] = json!(0);
///
/// let mut incomplete = base();
/// incomplete.remove("contact");
/// ```
#[doc(hidden)]
#[macro_export]
#[cfg(feature = "test")]
macro_rules! __json {
    (null) => {
        $crate::__private::Value::Null
    };
    ([ $($items:tt)* ]) => {
        $crate::__private::Value::Array($crate::__json_items!([] $($items)*))
    };
    ({ $($fields:tt)* }) => {
        $crate::__private::Value::object($crate::__json_fields!([] $($fields)*))
    };
    ($value:expr) => {
        $crate::__private::wire::to_value($value)
    };
}

#[doc(hidden)]
#[macro_export]
#[cfg(feature = "test")]
macro_rules! __json_items {
    ([$($done:expr,)*]) => { ::std::vec![$($done,)*] };
    ([$($done:expr,)*] null $(, $($rest:tt)*)?) => {
        $crate::__json_items!([$($done,)* $crate::__json!(null),] $($($rest)*)?)
    };
    ([$($done:expr,)*] [$($inner:tt)*] $(, $($rest:tt)*)?) => {
        $crate::__json_items!([$($done,)* $crate::__json!([$($inner)*]),] $($($rest)*)?)
    };
    ([$($done:expr,)*] {$($inner:tt)*} $(, $($rest:tt)*)?) => {
        $crate::__json_items!([$($done,)* $crate::__json!({$($inner)*}),] $($($rest)*)?)
    };
    ([$($done:expr,)*] $value:expr $(, $($rest:tt)*)?) => {
        $crate::__json_items!([$($done,)* $crate::__json!($value),] $($($rest)*)?)
    };
}

#[doc(hidden)]
#[macro_export]
#[cfg(feature = "test")]
macro_rules! __json_fields {
    ([$($done:expr,)*]) => { ::std::vec![$($done,)*] };
    ([$($done:expr,)*] $key:literal : null $(, $($rest:tt)*)?) => {
        $crate::__json_fields!([$($done,)* (::std::string::String::from($key), $crate::__json!(null)),] $($($rest)*)?)
    };
    ([$($done:expr,)*] $key:literal : [$($inner:tt)*] $(, $($rest:tt)*)?) => {
        $crate::__json_fields!([$($done,)* (::std::string::String::from($key), $crate::__json!([$($inner)*])),] $($($rest)*)?)
    };
    ([$($done:expr,)*] $key:literal : {$($inner:tt)*} $(, $($rest:tt)*)?) => {
        $crate::__json_fields!([$($done,)* (::std::string::String::from($key), $crate::__json!({$($inner)*})),] $($($rest)*)?)
    };
    ([$($done:expr,)*] $key:literal : $value:expr $(, $($rest:tt)*)?) => {
        $crate::__json_fields!([$($done,)* (::std::string::String::from($key), $crate::__json!($value)),] $($($rest)*)?)
    };
}

#[doc(hidden)]
#[cfg(feature = "test")]
pub mod testing;

/// What derives write for dev and test builds only: factories. Dropped from other builds.
#[doc(hidden)]
#[macro_export]
#[cfg(any(feature = "dev", feature = "test"))]
macro_rules! __fakes {
    ($($item:item)*) => { $($item)* };
}

#[doc(hidden)]
#[macro_export]
#[cfg(not(any(feature = "dev", feature = "test")))]
macro_rules! __fakes {
    // Tokens, not items: dropped without being parsed.
    ($($tokens:tt)*) => {};
}

/// What macros write for dev builds only: the descriptions of the routes and types that
/// `balise introspect` reads. Dropped from other builds.
#[doc(hidden)]
#[macro_export]
#[cfg(feature = "dev")]
macro_rules! __dev {
    ($($item:item)*) => { $($item)* };
}

#[doc(hidden)]
#[macro_export]
#[cfg(not(feature = "dev"))]
macro_rules! __dev {
    // Tokens, not items: dropped without being parsed.
    ($($tokens:tt)*) => {};
}

/// The migrations of the project's files: embedded, or in dev builds read from `migrations/`
/// when the app starts, so that the draft `balise dev` rewrites needs no new build.
#[doc(hidden)]
#[macro_export]
#[cfg(feature = "dev")]
macro_rules! __migrations {
    // Tokens, not expressions: the embedded files are never read.
    ($root:expr; $($embedded:tt)*) => {
        $crate::__private::migrations_in($root)
    };
}

#[doc(hidden)]
#[macro_export]
#[cfg(not(feature = "dev"))]
macro_rules! __migrations {
    ($root:expr; $($embedded:expr),*) => {
        &[$($embedded),*]
    };
}

/// The migrations of `migrations/` at `root`, read once: frozen ones in order, then the
/// draft. Only complete ones, as `balise::run!()` embeds them.
#[doc(hidden)]
#[cfg(feature = "dev")]
pub fn migrations_in(root: &str) -> &'static [balise_core::config::Migration] {
    static READ: std::sync::OnceLock<Vec<balise_core::config::Migration>> =
        std::sync::OnceLock::new();
    READ.get_or_init(|| {
        let dir = std::path::Path::new(root).join("migrations");
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_dir())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| !name.starts_with('.'))
            .collect();
        names.sort_by_key(|name| (name == "draft", name.clone()));
        let leaked = |text: String| -> &'static str { Box::leak(text.into_boxed_str()) };
        names
            .into_iter()
            .filter_map(|name| {
                let sql = std::fs::read_to_string(dir.join(&name).join("up.sql")).ok()?;
                let schema = std::fs::read_to_string(dir.join(&name).join("schema.json")).ok()?;
                Some(balise_core::config::Migration {
                    name: leaked(name),
                    sql: leaked(sql),
                    schema: leaked(schema),
                })
            })
            .collect()
    })
}

/// What `#[balise::test]` runs; without Balise's test tooling, the error it gives
/// (`CMP0043`).
#[doc(hidden)]
#[macro_export]
#[cfg(feature = "test")]
macro_rules! __run_test {
    ($error:literal; $name:expr, $body:expr) => {
        $crate::__private::test::run($name, $body)
    };
    ($error:literal; $files:expr, $name:expr, $app:expr, $body:expr) => {
        $crate::__private::test::run_with($files, $name, $app, $body)
    };
}

#[doc(hidden)]
#[macro_export]
#[cfg(not(feature = "test"))]
macro_rules! __run_test {
    ($error:literal; $($args:tt)*) => {
        ::core::compile_error!($error)
    };
}

// Section: app.

/// Starts the app: the server listens and serves until the process stops. The whole of
/// `main.rs`, after the module declarations:
///
/// ```ignore
/// fn main() {
///     balise::run!();
/// }
/// ```
///
/// It embeds the project's configuration (`balise.toml`) and its budgets (`budgets.toml`),
/// both required next to `Cargo.toml`, in the binary, so that a deployment needs nothing
/// else; environment variables override the configuration. It never returns: if the app cannot start (an invalid setting, the port is taken…), the error is
/// reported with its code and the process exits.
///
/// The binary also answers `config check [--env NAME]`, which checks the configuration of an
/// environment with the strictest rules and exits.
#[doc(alias("main", "server", "start"))]
#[macro_export]
macro_rules! run {
    () => {
        $crate::__private::__run!()
    };
}

/// Logs from application code, in the same format as Balise's own events, with the
/// request's ID and handler when it runs inside a request.
///
/// ```no_run
/// # let id = 7;
/// balise::log::info!(order_id = id, "Order {id} cancelled");
/// balise::log::warn!("Stock is low");
/// ```
///
/// Fields come first, as `name = value`, then the message, written like `format!`. Fields
/// whose name contains `password`, `token` or `secret` are written `***`.
#[doc(alias("logging", "tracing", "print"))]
pub mod log {
    pub use crate::{
        __log_debug as debug, __log_error as error, __log_info as info, __log_warn as warn,
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __log {
    ($level:ident, [$($fields:tt)*] $name:ident = $value:expr, $($rest:tt)+) => {
        $crate::__log!($level, [$($fields)* ($name, $value)] $($rest)+)
    };
    ($level:ident, [$(($name:ident, $value:expr))*] $($message:tt)+) => {
        $crate::__private::log_app(
            $crate::__private::Level::$level,
            ::core::file!(),
            ::core::line!(),
            ::std::format!($($message)+),
            ::std::vec![$((
                ::core::stringify!($name),
                $crate::__private::LogValue::to_log_value(&$value),
            )),*],
        )
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __log_debug {
    ($($args:tt)+) => { $crate::__log!(Debug, [] $($args)+) };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __log_info {
    ($($args:tt)+) => { $crate::__log!(Info, [] $($args)+) };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __log_warn {
    ($($args:tt)+) => { $crate::__log!(Warn, [] $($args)+) };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __log_error {
    ($($args:tt)+) => { $crate::__log!(Error, [] $($args)+) };
}

/// The allocator of the static binaries `balise build` makes: musl's own is slow when many
/// threads allocate, as a server's do.
#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Used by the code that Balise's macros generate. Not part of the API: never use it directly.
#[doc(hidden)]
pub mod __private {
    #[cfg(feature = "dev")]
    pub use crate::migrations_in;
    #[cfg(feature = "test")]
    pub use crate::testing as test;
    pub use crate::{
        __dev as dev, __fakes as fakes, __migrations as migrations, __run_test as run_test,
    };
    pub use balise_core::__register_state;
    pub use balise_core::body::RequestBody;
    pub use balise_core::command::{Arg, Args, CommandArgs, CommandValue};
    pub use balise_core::config::Files;
    pub use balise_core::config::{Asset, Migration};
    pub use balise_core::config::{Config, Kind, Setting};
    pub use balise_core::console::from_command;
    #[cfg(feature = "dev")]
    pub use balise_core::describe;
    pub use balise_core::enums::{self, Enum};
    pub use balise_core::error::Error;
    pub use balise_core::error_codes::ErrorCode;
    pub use balise_core::event::Level;
    pub use balise_core::extract::{FieldError, FieldErrors, FromParam, PathValue};
    pub use balise_core::file::FileSpec;
    pub use balise_core::handler::{
        Answers, AnswersOf, FromRequest, IntoResponse, KnownAnswers, Method, Request, Response,
        ResponseFuture, UnknownAnswers, extract, guarded, respond,
    };
    pub use balise_core::input::{
        FieldLinks, FieldRules, Fields, FileField, Input, InputField, InputLink, InputValue,
        LinkProbe, Match, ModelRules, NoFieldLinks, Problem, Rule, apply_patch, inherited,
        join_path, read_text, rules,
    };
    pub use balise_core::job::{
        JobArgs, JobField, JobOf, Reading as JobReading, write as job_write,
    };
    pub use balise_core::json::{Number, Value, write_string};
    pub use balise_core::log::{LogValue, app as log_app};
    pub use balise_core::output::{
        AModelIsNeverAnOutput, Output, OutputField, OutputValue, PlainField, computed, write_field,
    };
    #[cfg(not(feature = "orm"))]
    pub use balise_core::output::{RelationField, RelationId};
    pub use balise_core::page::PageDeclared;
    pub use balise_core::registry::{Command, Guard, LinkedInput, Route, routes};
    pub use balise_core::registry::{Job, JobRate, Seed, Startup};
    pub use balise_core::settings;
    pub use balise_core::shape::{Shape, Shaped, Stored};
    pub use balise_core::state::{StateFuture, StateInit, StateKey, StateValue, erase};
    pub use balise_core::task::FromTask;
    pub use balise_core::task::task_future;
    pub use balise_core::time::DateTime;
    pub use balise_core::{
        __register_app_code, __register_app_settings, __register_command, __register_config_check,
        __register_guard, __register_job, __register_linked_input, __register_route,
        __register_seed, __register_setting, __register_startup, __register_startup_task,
    };
    #[cfg(feature = "dev")]
    pub use balise_core::{
        __register_app_errors, __register_dev_sign_in, __register_guard_description,
        __register_route_description,
    };
    #[cfg(any(feature = "dev", feature = "test"))]
    pub use balise_core::{fake, wire};
    pub use balise_macros::__run;
    #[cfg(feature = "orm")]
    pub use balise_orm::{RelationField, RelationId};
    pub use balise_realtime::Topic;

    /// What the current user is read from: the id of its session.
    #[cfg(feature = "auth")]
    pub use balise_auth::SessionUser;

    /// What `#[auth::user]` writes names.
    #[cfg(feature = "auth")]
    pub mod auth {
        #[cfg(feature = "dev")]
        pub use balise_auth::dev_sign_in;
        pub use balise_auth::{
            __register_user_model, AuthUser, Delays, USER_MODELS, UserModel, authenticate,
            invalid_link, link, link_requirements, redeem,
        };
    }

    /// What `#[derive(Model)]` writes names.
    #[cfg(feature = "orm")]
    pub mod orm {
        #[cfg(feature = "postgres")]
        pub use balise_orm::test_database_unopened;
        pub use balise_orm::{
            __register_filler, __register_model, BelongsTo, Column, Condition, Db, FieldInfo, Free,
            HasMany, HasOwners, Id, IndexInfo, Key, KeyColumn, KeyCondition, KeyValue, Locked,
            Model, ModelInfo, NewRow, Owned, Owner, Ownership, Parent, Public, Read, Related,
            Relation, Row, Stamped, ToMany, ToOne, Unbounded, Unscoped, Via, field, owned,
            row_column,
        };
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        pub use balise_orm::{Engine, test_database};
        #[cfg(any(feature = "dev", feature = "test"))]
        pub use balise_orm::{Fake, FakeModel};
    }

    /// Starts the app, in the environment this build is for unless `BALISE_ENV` says otherwise.
    pub fn start(files: Files) -> ! {
        use balise_core::config::Environment;
        let build = if cfg!(feature = "dev") {
            Environment::Dev
        } else if cfg!(feature = "test") {
            Environment::Test
        } else {
            Environment::Prod
        };
        balise_engine::start(files, build)
    }
}
