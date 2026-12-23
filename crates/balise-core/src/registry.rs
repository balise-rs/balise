//! The routes of the application, collected at compile time.
//!
//! Each route attribute adds one [`Route`] through [`__register_route!`](crate::__register_route).
//! The mechanism is delegated to `linkme` (a static array filled by the linker, nothing runs
//! before `main`), and only this module knows it: replacing it changes nothing elsewhere.

use std::future::Future;
use std::pin::Pin;

use crate::config::load::Files;
use crate::config::{Config, Requirement, Setting};
use crate::error::Error;
use crate::event::Event;
use crate::file::FileSpec;
use crate::handler::{Answers, HandlerFn, Method, Request, Response, ResponseFuture};
use crate::input::FieldRules;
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
    /// Whether it is a channel, `#[channel]`: subscribed to, never answered as a request.
    pub channel: bool,
    /// What it answers, from its return type: what its default budgets depend on.
    pub answers: fn() -> Answers,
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

/// A guard once its parameters are erased: the response that refuses the request, if it
/// does.
pub type GuardFn =
    for<'a> fn(&'a mut Request) -> Pin<Box<dyn Future<Output = Option<Response>> + Send + 'a>>;

/// A guard, `#[balise::guard]`: run before every route and channel of its module and of the
/// modules under it, as if each handler took its parameters.
pub struct Guard {
    /// `module_path!()` where it is defined: the routes it guards are there and below.
    pub module: &'static str,
    pub function: &'static str,
    pub file: &'static str,
    pub line: u32,
    pub check: GuardFn,
}

impl Guard {
    /// Its name as `balise routes` shows it: `admin::admins_only`.
    pub fn name(&self) -> String {
        let module = self.module.rsplit("::").next().unwrap_or(self.module);
        format!("{module}::{}", self.function)
    }

    /// Whether it guards the routes of `module`.
    pub fn guards(&self, module: &str) -> bool {
        module == self.module
            || module
                .strip_prefix(self.module)
                .is_some_and(|rest| rest.starts_with("::"))
    }
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static GUARDS: [Guard];

/// The guards of the routes of `module`, the outermost first, then in the order of their
/// lines.
pub fn guards_of(module: &str) -> Vec<&'static Guard> {
    let mut guards: Vec<&'static Guard> = GUARDS.iter().filter(|g| g.guards(module)).collect();
    guards.sort_by_key(|g| (g.module.len(), g.file, g.line));
    guards
}

/// Registers a guard. Used by `#[balise::guard]`, never written by hand.
#[doc(hidden)]
#[macro_export]
macro_rules! __register_guard {
    ($name:ident, $guard:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::GUARDS)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::registry::Guard = $guard;
    };
}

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

/// Whether the transaction of the task running holds a write or a lock.
pub async fn holds_writes() -> bool {
    for holds in SCOPES.iter().filter_map(|scope| scope.holds_writes) {
        if holds().await {
            return true;
        }
    }
    false
}

/// What an optional module prepares before a command of the app runs, without the work of a
/// startup: the ORM connects to the database, and applies no migration.
#[doc(hidden)]
#[linkme::distributed_slice]
pub static COMMAND_TASKS: [StartupTask];

/// The preparations of the optional modules built in.
pub fn command_tasks() -> &'static [StartupTask] {
    &COMMAND_TASKS
}

/// The requirements of an optional module for `config`, empty when it has all of them.
#[doc(hidden)]
pub type ConfigCheck = fn(&Config) -> Vec<Requirement>;

#[doc(hidden)]
#[linkme::distributed_slice]
pub static CONFIG_CHECKS: [ConfigCheck];

/// What the optional modules built in need of the configuration.
#[doc(hidden)]
pub fn config_checks() -> &'static [ConfigCheck] {
    &CONFIG_CHECKS
}

/// Answers whether the transaction of the task running holds a write or a lock.
pub type HoldsWrites = fn() -> Pin<Box<dyn Future<Output = bool> + Send>>;

/// What an optional module does around each handler and each task: the ORM gives them a
/// transaction, opened at their first write and committed when they succeed.
pub struct Scope {
    pub request: fn(ResponseFuture, Answering) -> ResponseFuture,
    pub task: fn(TaskFuture) -> TaskFuture,
    /// Around a channel's source, which lasts: no transaction, only what a test gives it.
    pub source: fn(TaskFuture) -> TaskFuture,
    /// Whether the transaction of the task running holds a write or a lock: a command asks
    /// no one anything while others wait for it.
    pub holds_writes: Option<HoldsWrites>,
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

/// A channel's source inside what the optional modules give it.
pub fn source_scoped(work: TaskFuture) -> TaskFuture {
    SCOPES
        .iter()
        .fold(work, |future, scope| (scope.source)(future))
}

/// Keeps the file of a row deleted, or of `StoredFile::delete`, until the transaction of the
/// request or task commits: the ORM writes its path to `balise_file_trash` in it, and a
/// worker removes the file after the commit. `None` when it has no transaction to write in,
/// outside a request or a task; the core then removes the file itself.
pub type FileTrash = fn(String) -> Pin<Box<dyn Future<Output = Option<Result<(), Error>>> + Send>>;

#[doc(hidden)]
#[linkme::distributed_slice]
pub static FILE_TRASHES: [FileTrash];

/// Asks the optional modules built in to keep `path` for removal after the commit: whether
/// one did, or the error of its write.
pub async fn trash_file(path: &str) -> Option<Result<(), Error>> {
    for trash in FILE_TRASHES.iter() {
        if let Some(done) = trash(path.to_string()).await {
            return Some(done);
        }
    }
    None
}

/// What an optional module reads of the configuration the server runs with, when it is
/// built, in the app as in tests: the `auth` module, its sessions' lifetimes.
pub type Configure = fn(&Config);

#[doc(hidden)]
#[linkme::distributed_slice]
pub static CONFIGURES: [Configure];

/// Gives `config` to the optional modules built in.
pub fn configure(config: &Config) {
    for configure in CONFIGURES.iter() {
        configure(config);
    }
}

/// What an optional module knows a connection by, from its headers: the `auth` module, its
/// session, so that the subscriptions of a session ended are closed.
pub type ConnectionTag = fn(&[(String, String)]) -> Option<String>;

#[doc(hidden)]
#[linkme::distributed_slice]
pub static CONNECTION_TAGS: [ConnectionTag];

/// What the optional modules built in know a connection by.
pub fn connection_tags(headers: &[(String, String)]) -> Vec<String> {
    CONNECTION_TAGS
        .iter()
        .filter_map(|tag| tag(headers))
        .collect()
}

/// An input linked to a model with `#[input(model = …)]`: its own rules and its model's, so
/// that the app refuses to start when the input loosens one.
pub struct LinkedInput {
    pub name: &'static str,
    pub model: &'static str,
    pub model_rules: fn() -> &'static [FieldRules],
    pub rules: &'static [FieldRules],
    pub file: &'static str,
    pub line: u32,
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static LINKED_INPUTS: [LinkedInput];

#[doc(hidden)]
#[macro_export]
macro_rules! __register_linked_input {
    ($name:ident, $input:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::LINKED_INPUTS)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::registry::LinkedInput = $input;
    };
}

/// An input rule looser than its model's (`RUN0011`): the model's applies, and the input's
/// misleads whoever reads it.
#[allow(clippy::result_large_err)] // at startup only: the size costs nothing
pub fn check_linked_inputs() -> Result<(), Event> {
    check_inputs(&LINKED_INPUTS)
}

#[allow(clippy::result_large_err)]
fn check_inputs(inputs: &[LinkedInput]) -> Result<(), Event> {
    for input in inputs {
        let model = (input.model_rules)();
        for field in input.rules {
            let Some(inherited) = model.iter().find(|m| m.field == field.field) else {
                continue;
            };
            for rule in field.rules {
                if let Some(looser) = inherited.rules.iter().find(|m| rule.looser_than(m)) {
                    let mut event = Event::coded(
                        crate::event::Level::Error,
                        crate::error_codes::RUN0011,
                        &[
                            ("input", input.name),
                            ("field", field.field),
                            ("rule", &rule.declared()),
                            ("model", input.model),
                            ("model_rule", &looser.declared()),
                        ],
                    );
                    event.location = Some(format!("{}:{}", input.file, input.line));
                    return Err(event);
                }
            }
        }
    }
    Ok(())
}

/// A command of a dev build added by an optional module, for the CLI: `schema`. It answers
/// in JSON, or with the event that stops it.
pub struct AppCommand {
    pub name: &'static str,
    /// Given the configuration, the app's files, and the arguments after the name.
    pub run: fn(&Config, &Files, &[String]) -> Result<Value, Event>,
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static APP_COMMANDS: [AppCommand];

/// The commands of the optional modules built in.
pub fn app_commands() -> &'static [AppCommand] {
    &APP_COMMANDS
}

/// A command of the app's binary added by an optional module, in every build: `migrate`, for
/// a step of the deploy, `user create`. It runs in the runtime, and its error stops it with
/// the exit code `1`.
pub struct BinaryCommand {
    /// One word, `migrate`, or two, `user create`: the first is then shared by the commands
    /// of a group.
    pub name: &'static str,
    /// What it does, for its `--help`.
    pub about: &'static str,
    /// What it takes: a function, since it may follow the app's models.
    pub args: fn() -> Vec<crate::command::Arg>,
    /// Its errors are for a person or a script that reads them: written as text, never to the
    /// logs, since they may repeat what was typed.
    pub for_people: bool,
    pub run: BinaryRun,
}

/// What a [`BinaryCommand`] runs, given its arguments.
pub type BinaryRun = for<'a> fn(
    &'a Config,
    &'a Files,
    crate::command::Args,
) -> Pin<Box<dyn Future<Output = Result<(), Event>> + Send + 'a>>;

#[doc(hidden)]
#[linkme::distributed_slice]
pub static BINARY_COMMANDS: [BinaryCommand];

/// The binary's commands of the optional modules built in.
pub fn binary_commands() -> &'static [BinaryCommand] {
    &BINARY_COMMANDS
}

/// A command of the app, `#[balise::command] async fn import_prices(args: ImportPrices, …)`:
/// run by its binary, `./app import-prices`.
pub struct Command {
    /// The function's name in kebab-case.
    pub name: &'static str,
    /// Its doc comment.
    pub about: &'static str,
    pub args: fn() -> Vec<crate::command::Arg>,
    /// Reads its arguments and gives the future that runs it, or why they cannot be read.
    pub run: fn(&crate::command::Args) -> Result<TaskFuture, String>,
    pub file: &'static str,
    pub line: u32,
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static COMMANDS: [Command];

/// The commands of the app, by name.
pub fn commands() -> Vec<&'static Command> {
    let mut all: Vec<&'static Command> = COMMANDS.iter().collect();
    all.sort_by_key(|command| (command.name, command.file, command.line));
    all
}

/// Two commands of the app with one name: `RUN0014`.
#[allow(clippy::result_large_err)] // at startup only: the size costs nothing
pub fn check_commands() -> Result<(), Event> {
    check_names(&commands())
}

#[allow(clippy::result_large_err)]
fn check_names(sorted: &[&Command]) -> Result<(), Event> {
    let Some(pair) = sorted.windows(2).find(|pair| pair[0].name == pair[1].name) else {
        return Ok(());
    };
    let at = |command: &Command| format!("{}:{}", command.file, command.line);
    let mut event = Event::coded(
        crate::event::Level::Error,
        crate::error_codes::RUN0014,
        &[("name", pair[0].name), ("first", &at(pair[0]))],
    );
    event.location = Some(at(pair[1]));
    Err(event)
}

#[doc(hidden)]
#[macro_export]
macro_rules! __register_command {
    ($name:ident, $command:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::COMMANDS)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::registry::Command = $command;
    };
}

/// What `balise page --as` opens in a dev build: a session of the user whose identifier this
/// is, or, without one, the end of the browser's session. The `auth` module registers it
/// for the app's user model. It gives the `Set-Cookie` value that carries it.
#[cfg(feature = "dev")]
pub struct DevSignIn {
    pub run: fn(Option<String>) -> DevSignInFuture,
}

#[cfg(feature = "dev")]
pub type DevSignInFuture =
    Pin<Box<dyn Future<Output = Result<DevSession, crate::error::Error>> + Send>>;

/// What `--as` opened: the `Set-Cookie` value that carries the session, and notes for the
/// agent about what this session is not (for example, one that a real sign-in refuses).
#[cfg(feature = "dev")]
#[derive(Debug)]
pub struct DevSession {
    pub cookie: String,
    pub notes: Vec<String>,
}

#[doc(hidden)]
#[cfg(feature = "dev")]
#[linkme::distributed_slice]
pub static DEV_SIGN_INS: [DevSignIn];

/// The sign-in of the app's user model, when the app has one.
#[cfg(feature = "dev")]
pub fn dev_sign_in() -> Option<&'static DevSignIn> {
    DEV_SIGN_INS.first()
}

/// Registers the sign-in of `balise page --as`. Used by `#[auth::user]`, never written by hand.
#[doc(hidden)]
#[macro_export]
macro_rules! __register_dev_sign_in {
    ($run:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::DEV_SIGN_INS)]
        #[linkme(crate = $crate::registry::__linkme)]
        static __BALISE_DEV_SIGN_IN: $crate::registry::DevSignIn =
            $crate::registry::DevSignIn { run: $run };
    };
}

/// Where production findings are kept, by an optional module: the ORM's table. Called every
/// minute with what was counted since; on an error, the cause, and they are counted again for
/// the next time.
pub type FindingsStore =
    fn(Vec<crate::findings::Finding>) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;

#[doc(hidden)]
#[linkme::distributed_slice]
pub static FINDINGS_STORES: [FindingsStore];

/// The store of findings of the module built in that has one.
pub fn findings_store() -> Option<&'static FindingsStore> {
    FINDINGS_STORES.first()
}

/// Parts of `./app report` by an optional module, by name: the ORM's `findings` and
/// `database`.
pub type ReportSection = for<'a> fn(&'a Config, &'a Files) -> ReportParts<'a>;

/// What a [`ReportSection`] answers.
pub type ReportParts<'a> =
    Pin<Box<dyn Future<Output = Result<Vec<(String, Value)>, Event>> + Send + 'a>>;

#[doc(hidden)]
#[linkme::distributed_slice]
pub static REPORT_SECTIONS: [ReportSection];

/// The parts of the report of the optional modules built in.
pub fn report_sections() -> &'static [ReportSection] {
    &REPORT_SECTIONS
}

/// A dataset of the dev database: `#[balise::seed] async fn dev(db: Db) -> Result<()>`, in
/// `src/seeds/`. Dev and test builds only, by the declaration of the module.
pub struct Seed {
    pub name: &'static str,
    pub run: fn() -> TaskFuture,
    pub file: &'static str,
    pub line: u32,
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static SEEDS: [Seed];

/// The datasets of the app.
pub fn seeds() -> &'static [Seed] {
    &SEEDS
}

#[doc(hidden)]
#[macro_export]
macro_rules! __register_seed {
    ($name:ident, $seed:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::SEEDS)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::registry::Seed = $seed;
    };
}

/// A function the app runs when it starts: `#[balise::startup] async fn resume(db: Db) ->
/// Result<()>`. Its parameters are those of a task.
pub struct Startup {
    pub name: &'static str,
    pub run: fn() -> TaskFuture,
    pub file: &'static str,
    pub line: u32,
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static STARTUPS: [Startup];

/// The startup functions of the app, in the order they run: by file, then line, so that the
/// order is the same in every build.
pub fn startups() -> Vec<&'static Startup> {
    let mut all: Vec<&'static Startup> = STARTUPS.iter().collect();
    all.sort_by_key(|startup| (startup.file, startup.line));
    all
}

#[doc(hidden)]
#[macro_export]
macro_rules! __register_startup {
    ($name:ident, $startup:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::STARTUPS)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::registry::Startup = $startup;
    };
}

/// The rate limit of a job: at most `count` runs in any rolling `period`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobRate {
    pub count: u32,
    pub period: std::time::Duration,
}

/// A durable background job: `#[balise::job] async fn read_listing(args: ReadListing, db: Db)
/// -> Result<()>`. The queue stores it under its `name`, the module path of the function.
pub struct Job {
    pub name: &'static str,
    /// Reads the payload written by `jobs.enqueue` and gives the future that runs the job,
    /// or why the payload cannot be read.
    pub run: fn(&str) -> Result<TaskFuture, String>,
    /// What the attribute sets for this job; the `[jobs]` settings give the rest.
    pub attempts: Option<u32>,
    pub backoff: Option<std::time::Duration>,
    pub timeout: Option<std::time::Duration>,
    /// The cron schedule of a job that runs by itself, `0 3 * * *`: it has no payload.
    pub schedule: Option<&'static str>,
    /// Whether an equal payload (or a scheduled run) is skipped while one is already pending.
    pub unique: bool,
    /// At most this many runs of this job at once across all instances.
    pub concurrency: Option<u32>,
    /// At most this many runs of this job per rolling period across all instances.
    pub rate: Option<JobRate>,
    pub file: &'static str,
    pub line: u32,
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static JOBS: [Job];

/// The jobs of the app.
pub fn jobs() -> &'static [Job] {
    &JOBS
}

#[doc(hidden)]
#[macro_export]
macro_rules! __register_job {
    ($name:ident, $job:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::JOBS)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::registry::Job = $job;
    };
}

/// What empties the app's data before a dataset is loaded: the ORM deletes every row.
pub type DataReset = fn() -> TaskFuture;

#[doc(hidden)]
#[linkme::distributed_slice]
pub static DATA_RESETS: [DataReset];

/// The resets of the optional modules built in.
pub fn data_resets() -> &'static [DataReset] {
    &DATA_RESETS
}

#[doc(hidden)]
#[macro_export]
macro_rules! __register_data_reset {
    ($name:ident, $reset:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::DATA_RESETS)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::registry::DataReset = $reset;
    };
}

static NEW_DATABASE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The startup created the database, or rebuilt it: it has no rows, and a dev build loads
/// its `dev` dataset.
pub fn mark_new_database() {
    NEW_DATABASE.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the startup created or rebuilt the database.
pub fn new_database() -> bool {
    NEW_DATABASE.load(std::sync::atomic::Ordering::Relaxed)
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
macro_rules! __register_config_check {
    ($name:ident, $check:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::CONFIG_CHECKS)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::registry::ConfigCheck = $check;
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
macro_rules! __register_command_task {
    ($name:ident, $task:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::COMMAND_TASKS)]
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
macro_rules! __register_file_trash {
    ($name:ident, $trash:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::FILE_TRASHES)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::registry::FileTrash = $trash;
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __register_configure {
    ($name:ident, $configure:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::CONFIGURES)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::registry::Configure = $configure;
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __register_connection_tag {
    ($name:ident, $tag:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::CONNECTION_TAGS)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::registry::ConnectionTag = $tag;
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

#[doc(hidden)]
#[macro_export]
macro_rules! __register_findings_store {
    ($name:ident, $store:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::FINDINGS_STORES)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::registry::FindingsStore = $store;
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __register_report_section {
    ($name:ident, $section:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::REPORT_SECTIONS)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::registry::ReportSection = $section;
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __register_binary_command {
    ($name:ident, $command:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::registry::BINARY_COMMANDS)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::registry::BinaryCommand = $command;
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Rule;

    fn model() -> &'static [FieldRules] {
        &[FieldRules {
            field: "quantity",
            rules: &[
                Rule::Min {
                    value: 1.0,
                    shown: "1",
                },
                Rule::Max {
                    value: 100.0,
                    shown: "100",
                },
            ],
        }]
    }

    fn input(rules: &'static [FieldRules]) -> LinkedInput {
        LinkedInput {
            name: "CreateOrder",
            model: "Order",
            model_rules: model,
            rules,
            file: "src/orders/api.rs",
            line: 7,
        }
    }

    #[test]
    fn two_commands_of_one_name_are_refused() {
        let command = |name, line| Command {
            name,
            about: "Does.",
            args: Vec::new,
            run: |_| Err(String::new()),
            file: "src/a.rs",
            line,
        };
        let (import, export, again) = (
            command("import", 1),
            command("export", 5),
            command("import", 9),
        );
        assert!(check_names(&[&export, &import]).is_ok());
        let event = check_names(&[&export, &import, &again]).unwrap_err();
        assert_eq!(event.code, Some(crate::error_codes::RUN0014));
        assert_eq!(event.location.as_deref(), Some("src/a.rs:9"));
    }

    #[test]
    fn an_input_adds_rules_and_never_loosens_its_models() {
        let tighter = input(&[FieldRules {
            field: "quantity",
            rules: &[Rule::Max {
                value: 10.0,
                shown: "10",
            }],
        }]);
        assert!(check_inputs(&[tighter]).is_ok());
        let looser = input(&[FieldRules {
            field: "quantity",
            rules: &[Rule::Min {
                value: 0.0,
                shown: "0",
            }],
        }]);
        let event = check_inputs(&[looser]).unwrap_err();
        assert_eq!(event.code, Some(crate::error_codes::RUN0011));
        assert_eq!(
            event.message,
            "`CreateOrder.quantity` declares `min = 0`, looser than `min = 1` on `Order`"
        );
        assert_eq!(event.location.as_deref(), Some("src/orders/api.rs:7"));
    }
}
