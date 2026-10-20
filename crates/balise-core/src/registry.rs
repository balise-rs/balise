//! The routes of the application, collected at compile time.
//!
//! Each route attribute adds one [`Route`] through [`__register_route!`](crate::__register_route).
//! The mechanism is delegated to `linkme` (a static array filled by the linker, nothing runs
//! before `main`), and only this module knows it: replacing it changes nothing elsewhere.

use std::future::Future;
use std::pin::Pin;

use crate::config::load::Files;
use crate::config::{Config, Setting};
use crate::event::Event;
use crate::file::FileSpec;
use crate::handler::{HandlerFn, Method, ResponseFuture};
use crate::json::Value;
use crate::page::PageDeclared;
use crate::state::StateKey;
use crate::task::TaskFuture;

#[doc(hidden)]
pub use linkme as __linkme;

/// One route, as declared by its attribute.
#[derive(Debug)]
pub struct Route {
    pub method: Method,
    /// The path as written in the attribute, without the API base: `/orders/{id}`.
    pub path: &'static str,
    /// `module_path!()` where the handler is defined.
    pub module: &'static str,
    /// The handler function's name.
    pub function: &'static str,
    pub file: &'static str,
    pub line: u32,
    pub invoke: HandlerFn,
    /// The shared state the handler reads with `State<T>`, checked at startup.
    pub states: &'static [fn() -> StateKey],
    /// The `File` fields of its `Body`, which set its body limit and timeout.
    pub files: &'static [FileSpec],
    /// Its page sizes, when it reads `PageParams`.
    pub page: Option<PageDeclared>,
}

impl Route {
    /// The handler's name as logs and errors show it: `orders::create`.
    pub fn handler_name(&self) -> String {
        let module = self.module.rsplit("::").next().unwrap_or(self.module);
        format!("{module}::{}", self.function)
    }

    /// Where the handler is: `src/orders/mod.rs:29`.
    pub fn location(&self) -> String {
        format!("{}:{}", self.file, self.line)
    }
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static ROUTES: [Route];

/// Every route of the application.
pub fn routes() -> &'static [Route] {
    &ROUTES
}

/// Registers a route. Used by the route attributes, never written by hand.
#[doc(hidden)]
#[macro_export]
macro_rules! __register_route {
    ($name:ident, $route:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::ROUTES)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::registry::Route = $route;
    };
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static MODULE_SETTINGS: [Setting];

/// The settings of the optional modules built in: `database` with the ORM.
pub fn module_settings() -> &'static [Setting] {
    &MODULE_SETTINGS
}

/// Registers a setting of an optional module. Used by the modules, never written by hand.
#[doc(hidden)]
#[macro_export]
macro_rules! __register_setting {
    ($name:ident, $setting:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::MODULE_SETTINGS)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::config::Setting = $setting;
    };
}

/// A check of the whole application by an optional module, run at startup: an error stops
/// it, as two `AppError` codes alike do.
pub type StartupCheck = fn() -> Result<(), Event>;

#[doc(hidden)]
#[linkme::distributed_slice]
pub static STARTUP_CHECKS: [StartupCheck];

/// The startup checks of the optional modules built in.
pub fn startup_checks() -> &'static [StartupCheck] {
    &STARTUP_CHECKS
}

/// Work of an optional module before the app serves, in the runtime: the ORM connects to the
/// database and applies the migrations. An error stops the startup.
pub type StartupTask = for<'a> fn(
    &'a Config,
    &'a Files,
) -> Pin<Box<dyn Future<Output = Result<(), Event>> + Send + 'a>>;

#[doc(hidden)]
#[linkme::distributed_slice]
pub static STARTUP_TASKS: [StartupTask];

/// The startup tasks of the optional modules built in.
pub fn startup_tasks() -> &'static [StartupTask] {
    &STARTUP_TASKS
}

/// What an optional module does around each handler and each task: the ORM gives them a
/// transaction, opened at their first write and committed when they succeed.
pub struct Scope {
    pub request: fn(ResponseFuture, Answering) -> ResponseFuture,
    pub task: fn(TaskFuture) -> TaskFuture,
}

/// What a scope needs to answer with an error of its own: a commit that failed.
#[derive(Debug, Clone)]
pub struct Answering {
    pub request_id: String,
    pub error_details: bool,
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static SCOPES: [Scope];

/// A handler's future inside the scopes of the optional modules built in.
pub fn request_scoped(handler: ResponseFuture, answering: &Answering) -> ResponseFuture {
    SCOPES.iter().fold(handler, |future, scope| {
        (scope.request)(future, answering.clone())
    })
}

/// A task's future inside the scopes of the optional modules built in.
pub fn task_scoped(task: TaskFuture) -> TaskFuture {
    SCOPES
        .iter()
        .fold(task, |future, scope| (scope.task)(future))
}

/// A command of a dev build added by an optional module, for the CLI: `schema`. It answers
/// in JSON, or with the event that stops it.
pub struct AppCommand {
    pub name: &'static str,
    pub run: fn(&Config) -> Result<Value, Event>,
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static APP_COMMANDS: [AppCommand];

/// The commands of the optional modules built in.
pub fn app_commands() -> &'static [AppCommand] {
    &APP_COMMANDS
}

/// Registers a startup check or an app command of an optional module. Used by the modules,
/// never written by hand.
#[doc(hidden)]
#[macro_export]
macro_rules! __register_startup_check {
    ($name:ident, $check:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::STARTUP_CHECKS)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::registry::StartupCheck = $check;
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __register_startup_task {
    ($name:ident, $task:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::STARTUP_TASKS)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::registry::StartupTask = $task;
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __register_scope {
    ($name:ident, $scope:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::SCOPES)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::registry::Scope = $scope;
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __register_app_command {
    ($name:ident, $command:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::APP_COMMANDS)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::registry::AppCommand = $command;
    };
}
