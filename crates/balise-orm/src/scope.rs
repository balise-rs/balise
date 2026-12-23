//! The transaction of a request or a task. It opens at the first write or lock, holds its
//! connection until the end, and commits when the handler or the task returns `Ok`; an
//! `Err`, a timeout or a panic rolls it back. A request that only reads never opens one.
//!
//! The core knows none of this: it runs every handler and every task inside the scopes the
//! modules register, and this one is the ORM's.

use std::collections::HashMap;
use std::future::Future;
use std::panic::Location;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use balise_core::error::Error;
use balise_core::error_codes::DB0024;
use balise_core::handler::ResponseFuture;
use balise_core::json::Value;
use balise_core::registry::{Answering, Scope as Hooks};
use balise_core::shape::Stored;
use balise_core::task::TaskFuture;
use balise_core::watch;

use crate::database::{Failure, Link};
use crate::pool::Lease;

/// What runs after the commit: `db.after_commit(async { … })`, with where it was given.
pub(crate) type AfterCommit = (
    Pin<Box<dyn Future<Output = Result<(), Error>> + Send>>,
    &'static Location<'static>,
);

/// In dev, what runs right after the `COMMIT`: `Db::__on_commit`.
#[cfg(feature = "dev")]
#[derive(Default)]
pub(crate) struct OnCommit {
    work: Vec<Box<dyn FnOnce() + Send>>,
    /// How much `work` held when each open savepoint began.
    marks: Vec<usize>,
}

/// An insert of `db.independent()` that waits for the end of the transaction, on SQLite.
pub(crate) struct Queued {
    pub sql: String,
    pub params: Vec<Stored>,
    pub at: &'static Location<'static>,
    pub database: u32,
}

/// A request's, a task's, or one of `db.transaction`.
pub(crate) struct Scope {
    /// As errors name it: `this request`.
    pub what: &'static str,
    /// The database of its `db`: `0` for the app's.
    pub database: u32,
    pub state: tokio::sync::Mutex<State>,
    after_commit: Mutex<Vec<AfterCommit>>,
    queued: Mutex<Vec<Queued>>,
    /// In dev, the queries it ran, for what they tell once it ends.
    #[cfg(feature = "dev")]
    records: Mutex<Vec<crate::instrument::Record>>,
    #[cfg(feature = "dev")]
    on_commit: Mutex<OnCommit>,
}

pub(crate) struct State {
    pub transaction: Option<Transaction>,
    /// How many savepoints of `db.transaction` are open inside it.
    pub savepoints: u32,
    /// In dev, since when its transaction runs no query.
    #[cfg(feature = "dev")]
    pub quiet: crate::instrument::Quiet,
}

/// An open transaction and its connection. Dropped before its end, it rolls back.
pub(crate) struct Transaction {
    held: Option<Held>,
    /// On PostgreSQL, `BEGIN` is not sent yet: it goes with the first statement, in its
    /// round trip.
    pub pending: bool,
}

pub(crate) enum Held {
    #[cfg(feature = "postgres")]
    Postgres(Lease<crate::database::PgConnection>),
    #[cfg(feature = "sqlite")]
    Sqlite(Lease<crate::database::SqliteConnection>),
}

impl Held {
    fn link(&self) -> Link<'_> {
        match self {
            #[cfg(feature = "postgres")]
            Held::Postgres(lease) => Link::Postgres(lease),
            #[cfg(feature = "sqlite")]
            Held::Sqlite(lease) => Link::Sqlite(lease),
        }
    }

    /// Its locks ended with its transaction.
    fn forget_locks(&self) {
        match self {
            #[cfg(feature = "postgres")]
            Held::Postgres(lease) => locks::forget(lease.pid),
            #[cfg(feature = "sqlite")]
            Held::Sqlite(_) => {}
        }
    }

    /// Ends what is left of a transaction at once: a PostgreSQL connection is closed, which
    /// rolls it back; SQLite rolls back, then gives its writer back.
    fn abort(self) {
        match self {
            #[cfg(feature = "postgres")]
            Held::Postgres(lease) => {
                locks::forget(lease.pid);
                lease.discard();
            }
            #[cfg(feature = "sqlite")]
            Held::Sqlite(lease) => lease.now("ROLLBACK"),
        }
    }
}

impl Transaction {
    /// Begins a transaction on `held`.
    pub async fn begin(held: Held) -> Result<Transaction, Failure> {
        let sql = match &held {
            #[cfg(feature = "postgres")]
            Held::Postgres(_) => "BEGIN",
            // The writer is taken at once: a transaction that would wait for it at its
            // first write could deadlock with another one.
            #[cfg(feature = "sqlite")]
            Held::Sqlite(_) => "BEGIN IMMEDIATE",
        };
        held.link().batch(sql).await?;
        Ok(Transaction {
            held: Some(held),
            pending: false,
        })
    }

    /// A transaction whose `BEGIN` goes with its first statement: on PostgreSQL, a round
    /// trip less for each request that writes. SQLite, in the process, begins at once.
    pub async fn begin_with_first(held: Held) -> Result<Transaction, Failure> {
        match held {
            #[cfg(feature = "postgres")]
            Held::Postgres(_) => Ok(Transaction {
                held: Some(held),
                pending: true,
            }),
            #[allow(unreachable_patterns)]
            held => Transaction::begin(held).await,
        }
    }

    pub fn link(&self) -> Link<'_> {
        self.held.as_ref().expect("held until it ends").link()
    }

    /// Commits, or rolls back; the connection goes back to its pool.
    pub async fn end(mut self, commit: bool) -> Result<(), Failure> {
        let held = self.held.take().expect("held until it ends");
        let sql = if commit { "COMMIT" } else { "ROLLBACK" };
        let result = held.link().batch(sql).await;
        match result {
            Ok(()) => held.forget_locks(),
            Err(_) => held.abort(),
        }
        result
    }
}

impl Drop for Transaction {
    fn drop(&mut self) {
        if let Some(held) = self.held.take() {
            held.abort();
        }
    }
}

impl Scope {
    /// Runs `work` after the commit; dropped if the transaction rolls back.
    pub fn after_commit(&self, work: AfterCommit) {
        self.after_commit
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(work);
    }

    /// Runs `work` right after the commit, before the `after_commit` work, in dev.
    #[cfg(feature = "dev")]
    pub fn on_commit(&self, work: Box<dyn FnOnce() + Send>) {
        self.hooks().work.push(work);
    }

    #[cfg(feature = "dev")]
    fn hooks(&self) -> std::sync::MutexGuard<'_, OnCommit> {
        self.on_commit.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A savepoint begins: what is registered from here goes if it is rolled back.
    #[cfg(feature = "dev")]
    pub fn mark_on_commit(&self) {
        let mut hooks = self.hooks();
        let mark = hooks.work.len();
        hooks.marks.push(mark);
    }

    /// The savepoint ends, kept or rolled back.
    #[cfg(feature = "dev")]
    pub fn end_on_commit_mark(&self, kept: bool) {
        let mut hooks = self.hooks();
        if let Some(mark) = hooks.marks.pop()
            && !kept
        {
            hooks.work.truncate(mark);
        }
    }

    /// Takes what waits for the commit, to run or to drop.
    #[cfg(feature = "dev")]
    fn take_on_commit(&self) -> Vec<Box<dyn FnOnce() + Send>> {
        std::mem::take(&mut self.hooks().work)
    }

    /// Runs an insert once the transaction ends, committed or not.
    pub fn queue(&self, insert: Queued) {
        self.queued
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(insert);
    }

    /// Keeps a query it ran, in dev.
    #[cfg(feature = "dev")]
    pub fn record(&self, record: crate::instrument::Record) {
        self.records
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(record);
    }
}

impl Drop for Scope {
    /// A scope dropped before its end, by a timeout or a panic, still runs its queued inserts.
    /// In dev, its queries are read for what they did, however it ended.
    fn drop(&mut self) {
        #[cfg(feature = "dev")]
        crate::instrument::findings(
            self.what == TASK,
            self.records.get_mut().unwrap_or_else(|e| e.into_inner()),
        );
        let queued = std::mem::take(self.queued.get_mut().unwrap_or_else(|e| e.into_inner()));
        if !queued.is_empty()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(crate::db::run_queued(queued));
        }
    }
}

static SCOPES: Mutex<Option<HashMap<u64, Arc<Scope>>>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(1);

tokio::task_local! {
    /// The scope of the request or task running.
    static CURRENT: u64;
    /// The database of a test's requests, outside any scope.
    static BOUND: u32;
}

/// Runs `work`, a test's request, on the database of `db`.
pub(crate) fn bound<F: Future>(database: u32, work: F) -> impl Future<Output = F::Output> {
    BOUND.scope(database, work)
}

/// The database a new request or task uses: that of the scope it starts from, or of the test
/// that calls it; the app's otherwise.
pub(crate) fn inherited() -> u32 {
    match current() {
        0 => BOUND.try_with(|database| *database).unwrap_or(0),
        scope => database_of(scope),
    }
}

/// Opens a scope: its id, which a `Db` carries.
/// What a scope is, when it is a request's.
pub(crate) const REQUEST: &str = "this request";
/// What a scope is, when it is a task's.
pub(crate) const TASK: &str = "this task";

pub(crate) fn open(what: &'static str, database: u32) -> u64 {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let scope = Arc::new(Scope {
        what,
        database,
        state: tokio::sync::Mutex::new(State {
            transaction: None,
            savepoints: 0,
            #[cfg(feature = "dev")]
            quiet: None,
        }),
        after_commit: Mutex::new(Vec::new()),
        queued: Mutex::new(Vec::new()),
        #[cfg(feature = "dev")]
        records: Mutex::new(Vec::new()),
        #[cfg(feature = "dev")]
        on_commit: Mutex::new(OnCommit::default()),
    });
    let mut scopes = SCOPES.lock().unwrap_or_else(|e| e.into_inner());
    scopes.get_or_insert_with(HashMap::new).insert(id, scope);
    id
}

/// The scope `id`, while it runs.
pub(crate) fn get(id: u64) -> Option<Arc<Scope>> {
    let scopes = SCOPES.lock().unwrap_or_else(|e| e.into_inner());
    scopes.as_ref()?.get(&id).cloned()
}

fn close(id: u64) -> Option<Arc<Scope>> {
    let mut scopes = SCOPES.lock().unwrap_or_else(|e| e.into_inner());
    scopes.as_mut()?.remove(&id)
}

/// The scope of the request or task running, `0` outside of one.
pub(crate) fn current() -> u64 {
    CURRENT.try_with(|id| *id).unwrap_or(0)
}

/// The database of the scope `id`: that of the request or task that opened it, `0` for the
/// app's.
pub(crate) fn database_of(id: u64) -> u32 {
    get(id).map_or(0, |scope| scope.database)
}

/// Closes the scope when dropped: a request cancelled by its timeout rolls back.
pub(crate) struct Guard(pub u64);

impl Drop for Guard {
    fn drop(&mut self) {
        close(self.0);
    }
}

/// Ends the scope `id`: commits its transaction if `ok`, rolls it back otherwise, then runs
/// what waited for the commit. A commit that fails is `DB0024`, and nothing waits for it.
pub(crate) async fn finish(id: u64, ok: bool) -> Result<(), Error> {
    let Some(scope) = close(id) else {
        return Ok(());
    };
    let transaction = {
        let mut state = scope.state.lock().await;
        #[cfg(feature = "dev")]
        crate::instrument::resumed(&mut state.quiet, scope.what, None);
        state.transaction.take()
    };
    let mut result = Ok(());
    let committed = match transaction {
        Some(transaction) => match transaction.end(ok).await {
            Ok(()) => ok,
            Err(failure) => {
                if ok {
                    result = Err(Error::coded(500, DB0024, &[("what", scope.what)])
                        .with_cause(failure.cause));
                }
                false
            }
        },
        None => ok,
    };
    #[cfg(feature = "dev")]
    if committed {
        scope.take_on_commit().into_iter().for_each(|work| work());
    }
    let after_commit =
        std::mem::take(&mut *scope.after_commit.lock().unwrap_or_else(|e| e.into_inner()));
    if committed {
        for (work, at) in after_commit {
            if let Err(error) = work.await {
                report(error, "after_commit_at", at);
            }
        }
    }
    let queued = std::mem::take(&mut *scope.queued.lock().unwrap_or_else(|e| e.into_inner()));
    crate::db::run_queued(queued).await;
    result
}

/// Commits what the scope `id` wrote so far and goes on: what waited for the commit runs now,
/// and the next write begins a new transaction. A commit that fails is `DB0024`.
pub(crate) async fn checkpoint(id: u64, at: &'static Location<'static>) -> Result<(), Error> {
    let Some(scope) = get(id) else {
        return Ok(());
    };
    let call = watch::Call::Named("Db::commit");
    // The state stays locked until the COMMIT is done: a concurrent write of the same scope
    // (two futures joined on one `db`) waits for it, then begins its own transaction. Taken and
    // released before, it could begin one while this one still holds SQLite's only writer.
    let committed = watch::future(call, Some(at), async {
        let mut state = scope.state.lock().await;
        #[cfg(feature = "dev")]
        crate::instrument::resumed(&mut state.quiet, scope.what, None);
        #[cfg(feature = "dev")]
        scope.record(crate::instrument::commit_marker(at));
        let committed = match state.transaction.take() {
            Some(transaction) => match transaction.end(true).await {
                Ok(()) => true,
                Err(failure) => {
                    // What it wrote is gone: a later commit must not announce it.
                    #[cfg(feature = "dev")]
                    drop(scope.take_on_commit());
                    return Err(Error::coded(500, DB0024, &[("what", scope.what)])
                        .with_cause(failure.cause));
                }
            },
            None => true,
        };
        #[cfg(feature = "dev")]
        crate::instrument::paused(&mut state.quiet, at);
        // Under the state's lock: what a later write registers waits for its own commit.
        #[cfg(feature = "dev")]
        scope.take_on_commit().into_iter().for_each(|work| work());
        Ok(committed)
    })
    .await?;
    // User `after_commit` futures run outside the Balise guard so their own stalls are
    // attributed to the app (or whatever Balise calls they make).
    let after_commit =
        std::mem::take(&mut *scope.after_commit.lock().unwrap_or_else(|e| e.into_inner()));
    if committed {
        for (work, at) in after_commit {
            if let Err(error) = work.await {
                report(error, "after_commit_at", at);
            }
        }
    }
    let queued = std::mem::take(&mut *scope.queued.lock().unwrap_or_else(|e| e.into_inner()));
    watch::future(call, Some(at), crate::db::run_queued(queued)).await;
    Ok(())
}

/// Logs the error of work the application gave, with where it gave it.
pub(crate) fn report(error: Error, field: &str, at: &'static Location<'static>) {
    let mut event = error.event();
    let at = format!("{}:{}", at.file(), at.line());
    event.fields.push((field.into(), Value::Text(at)));
    event.emit();
}

fn request(handler: ResponseFuture, answering: Answering) -> ResponseFuture {
    let database = inherited();
    Box::pin(async move {
        // Its summary counts its queries, none so far.
        balise_core::log::note(|notes| {
            notes.queries.get_or_insert(0);
        });
        let id = open(REQUEST, database);
        let _guard = Guard(id);
        let response = CURRENT.scope(id, handler).await;
        match finish(id, response.error.is_none()).await {
            Ok(()) => response,
            Err(error) => error.into_response(&answering.request_id, answering.error_details),
        }
    })
}

fn task(task: TaskFuture) -> TaskFuture {
    // A task spawned by a request or a task writes in the same database.
    let database = inherited();
    Box::pin(async move {
        let id = open(TASK, database);
        let _guard = Guard(id);
        let result = CURRENT.scope(id, task).await;
        let ended = finish(id, result.is_ok()).await;
        result.and(ended)
    })
}

/// Whether the scope running has opened its transaction, which its first write or lock does.
fn holds_writes() -> Pin<Box<dyn Future<Output = bool> + Send>> {
    let scope = get(current());
    Box::pin(async move {
        match scope {
            Some(scope) => scope.state.lock().await.transaction.is_some(),
            None => false,
        }
    })
}

/// A channel's source lasts: no scope, so each statement commits on its own, on the database
/// of the test that subscribed.
fn source(work: TaskFuture) -> TaskFuture {
    Box::pin(bound(inherited(), work))
}

balise_core::__register_scope!(
    TRANSACTIONS,
    Hooks {
        request,
        task,
        source,
        holds_writes: Some(holds_writes)
    }
);

/// The rows each PostgreSQL process locked last, to name the other side of a deadlock.
#[cfg(feature = "postgres")]
pub(crate) mod locks {
    use super::*;

    static LOCKS: Mutex<Option<HashMap<i32, &'static Location<'static>>>> = Mutex::new(None);

    /// The process `pid` locked rows at `at`.
    pub fn record(pid: i32, at: &'static Location<'static>) {
        let mut locks = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
        locks.get_or_insert_with(HashMap::new).insert(pid, at);
    }

    pub fn forget(pid: i32) {
        let mut locks = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(locks) = locks.as_mut() {
            locks.remove(&pid);
        }
    }

    /// Where the other processes of a deadlock locked rows, from the detail PostgreSQL gives:
    /// `Process 12 waits for ShareLock on transaction 9; blocked by process 13.`
    pub fn others(detail: &str, own: i32) -> Option<String> {
        let locks = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
        let locks = locks.as_ref()?;
        detail
            .to_lowercase()
            .split("process ")
            .skip(1)
            .filter_map(|rest| {
                let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
                digits.parse::<i32>().ok()
            })
            .filter(|pid| *pid != own)
            .find_map(|pid| locks.get(&pid))
            .map(|at| format!("`.for_update()` at {}:{}", at.file(), at.line()))
    }
}
