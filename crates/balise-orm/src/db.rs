//! `Db`, the database as a handler's parameter, and what every query goes through: one
//! connection for the time of a statement, an error with a code and the line of the call.

use std::future::Future;
use std::panic::Location;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
use std::sync::{Arc, RwLock};

use balise_core::error::Error;
use balise_core::error_codes::{DB0020, DB0021};
use balise_core::handler::{FromRequest, Request};
use balise_core::shape::{Shaped, Stored};
use balise_core::task::FromTask;
use balise_core::watch;

#[cfg(any(feature = "postgres", feature = "sqlite"))]
use balise_core::error_codes::{DB0003, DB0018, DB0019, DB0022, DB0023, DB0025};

#[cfg(any(feature = "postgres", feature = "sqlite"))]
pub use crate::codec::Rows;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
use crate::database::{Failure, Link};
use crate::schema::Engine;
#[cfg(any(feature = "postgres", feature = "sqlite"))]
use crate::scope::{self, Held, Transaction};

/// The app's database, as a handler reads it: `db: Db`. Every method that reads or writes
/// takes it, so a query is seen where it runs: `Shop::get(db, id)`. It is `Copy`: pass it
/// as many times as needed. With the driver of the project's engine (feature `postgres` or
/// `sqlite`).
///
/// A request's writes form one transaction, opened at its first write and committed when
/// the handler returns `Ok`; an error rolls them back. A task (`balise::spawn`) has its own
/// `db`, with the same rules.
///
/// ```ignore
/// #[get("/shops/{id}")]
/// async fn get(id: Path<ShopId>, db: Db) -> Result<ShopView> {
///     Ok(Shop::get(db, id).await?.into())
/// }
/// ```
#[doc(alias(
    "database",
    "connection",
    "pool",
    "repository",
    "session",
    "transaction",
    "begin",
    "commit"
))]
#[derive(Debug, Clone, Copy)]
// Without a driver, nothing runs: its scope and its database are never read.
#[cfg_attr(not(any(feature = "postgres", feature = "sqlite")), allow(dead_code))]
pub struct Db {
    /// Its request, task or transaction; `0` for none, where each write commits at once.
    scope: u64,
    /// Its database: `0` for the app's, another for a test's.
    database: u32,
}

#[cfg(not(any(feature = "postgres", feature = "sqlite")))]
pub struct Rows {
    pub names: Vec<String>,
    pub rows: Vec<Vec<Stored>>,
}

/// The connections of the app, set once the migrations are applied.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
pub(crate) enum Database {
    #[cfg(feature = "postgres")]
    Postgres(crate::pool::Pool<crate::database::PgConnection>),
    /// One writer, held by a transaction, and readers, which read while it writes.
    #[cfg(feature = "sqlite")]
    Sqlite {
        writer: crate::pool::Pool<crate::database::SqliteConnection>,
        readers: crate::pool::Pool<crate::database::SqliteConnection>,
    },
}

/// The databases, by number: the app's first, then those of the tests running.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
static DATABASES: RwLock<Vec<Option<Arc<Database>>>> = RwLock::new(Vec::new());

/// Sets the app's database: at startup, and by tests.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
pub(crate) fn set(database: Database) {
    let mut databases = DATABASES.write().unwrap_or_else(|e| e.into_inner());
    if databases.is_empty() {
        databases.push(None);
    }
    databases[0] = Some(Arc::new(database));
}

/// Adds the database of a test: the `db` that uses it.
#[cfg(all(feature = "fake", any(feature = "postgres", feature = "sqlite")))]
pub(crate) fn add(database: Database) -> Db {
    let mut databases = DATABASES.write().unwrap_or_else(|e| e.into_inner());
    if databases.is_empty() {
        databases.push(None);
    }
    let free = databases.iter().skip(1).position(Option::is_none);
    let number = match free {
        Some(index) => index + 1,
        None => {
            databases.push(None);
            databases.len() - 1
        }
    };
    databases[number] = Some(Arc::new(database));
    Db {
        scope: 0,
        database: number as u32,
    }
}

/// Runs `work`, a request of a test, on the database of `db`.
#[cfg(all(feature = "fake", any(feature = "postgres", feature = "sqlite")))]
pub fn on_database<F: Future>(db: Db, work: F) -> impl Future<Output = F::Output> {
    scope::bound(db.database, work)
}

/// Removes the database of a test; its connections close once nothing holds them.
#[cfg(all(feature = "fake", any(feature = "postgres", feature = "sqlite")))]
pub(crate) fn remove(db: Db) -> Option<Arc<Database>> {
    let mut databases = DATABASES.write().unwrap_or_else(|e| e.into_inner());
    databases.get_mut(db.database as usize)?.take()
}

#[cfg(any(feature = "postgres", feature = "sqlite"))]
fn current(database: u32) -> Option<Arc<Database>> {
    let databases = DATABASES.read().unwrap_or_else(|e| e.into_inner());
    databases.get(database as usize)?.clone()
}

/// The `db` of the request or task running.
fn scoped() -> Result<Db, Error> {
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    {
        let scope = scope::current();
        // Outside any scope, a test's source still has its database.
        let database = scope::inherited();
        if current(database).is_some() {
            return Ok(Db { scope, database });
        }
    }
    Err(missing())
}

/// No database where one is read: the app has none (`DB0021`), or, in a test, the code runs
/// outside the test's requests and tasks (`DB0048`).
fn missing() -> Error {
    #[cfg(all(feature = "fake", any(feature = "postgres", feature = "sqlite")))]
    {
        let databases = DATABASES.read().unwrap_or_else(|e| e.into_inner());
        let app = databases.first().is_some_and(Option::is_some);
        if !app && databases.iter().skip(1).any(Option::is_some) {
            return Error::coded(500, balise_core::error_codes::DB0048, &[]);
        }
    }
    Error::coded(500, DB0021, &[])
}

impl FromRequest for Db {
    async fn from_request(_: &mut Request) -> Result<Db, Error> {
        scoped()
    }
}

/// What a handler that reads and writes may answer: a row it reads that does not exist, a
/// write the database refuses, a pool with no connection free. Whether the handler reads or
/// writes is not in its type: every route with a `Db` lists them all.
#[cfg(feature = "dev")]
impl balise_core::describe::DescribeParam for Db {
    fn describe(route: &mut balise_core::describe::RouteBuilder) {
        use balise_core::error_codes::{DB0019, DB0027, DB0028, DB0029, DB0030, DB0042, DB0049};
        route.param(balise_core::describe::Place::Service, "Db", None);
        for (status, code) in [
            (404, DB0042),
            (409, DB0027),
            (422, DB0028),
            (409, DB0029),
            (422, DB0030),
            (409, DB0049),
            (503, DB0019),
        ] {
            route.raises(status, code, "Db");
        }
    }
}

impl FromTask for Db {
    async fn from_task() -> Result<Db, Error> {
        scoped()
    }
}

/// What a statement does, which says where it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    /// A read: on the transaction once it is open, on any connection before.
    Read,
    /// A write: it opens the transaction.
    Write,
    /// A read that locks its rows: it opens the transaction, and needs one.
    Lock,
}

#[cfg(any(feature = "postgres", feature = "sqlite"))]
enum Statement<'a> {
    Fetch(&'a str, &'a [Stored]),
    Execute(&'a str, &'a [Stored]),
}

#[cfg(any(feature = "postgres", feature = "sqlite"))]
enum Outcome {
    Rows(Rows),
    Count(u64),
}

#[cfg(any(feature = "postgres", feature = "sqlite"))]
impl Statement<'_> {
    /// Runs on `link`; a failure is the error of the call at `at`, naming the field of the
    /// constraint it broke.
    async fn on(&self, link: Link<'_>, at: &'static Location<'static>) -> Result<Outcome, Error> {
        let (sql, params) = match self {
            Statement::Fetch(sql, params) | Statement::Execute(sql, params) => (*sql, *params),
        };
        // The request's summary counts what reaches the database.
        balise_core::log::note(|notes| *notes.queries.get_or_insert(0) += 1);
        let result = match self {
            Statement::Fetch(..) => link.fetch(sql, params).await.map(Outcome::Rows),
            Statement::Execute(..) => link.execute(sql, params).await.map(Outcome::Count),
        };
        #[allow(unused_mut)]
        let mut failure = match result {
            Ok(outcome) => return Ok(outcome),
            Err(failure) => failure,
        };
        // SQLite does not say which foreign key: found by reading, on the same connection.
        #[cfg(feature = "sqlite")]
        if let (
            Link::Sqlite(_),
            Some(crate::violation::Violation::ForeignKey {
                constraint: None, ..
            }),
        ) = (link, &failure.violation)
            && let Some(found) = crate::violation::find_foreign_key(link, sql, params).await
        {
            failure.violation = Some(found);
        }
        // A `CHECK` names no value: the `refuse` rules read it from the statement.
        if let Some(crate::violation::Violation::Check { written, .. }) = &mut failure.violation {
            *written = crate::violation::written_texts(sql, params);
        }
        Err(failed(failure, link, at))
    }
}

impl Db {
    /// A `db` outside any request or task: each write commits at once.
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    pub(crate) fn free() -> Db {
        Db {
            scope: 0,
            database: 0,
        }
    }

    /// The same database, outside of its request, task or transaction.
    pub(crate) fn unscoped(self) -> Db {
        Db { scope: 0, ..self }
    }

    /// Its database: `0` for the app's.
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    pub(crate) fn database(self) -> u32 {
        self.database
    }

    /// Whether it is the `db` of a request, a task or a transaction, which commits later.
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    pub(crate) fn in_request(self) -> bool {
        self.scope != 0
    }

    /// The engine of the app's database, which SQL is written for: for the modules that
    /// write their own, as the `mail` module's outbox.
    #[doc(hidden)]
    pub fn engine(self) -> Engine {
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        if let Some(database) = current(self.database) {
            return match database.as_ref() {
                #[cfg(feature = "postgres")]
                Database::Postgres(_) => Engine::Postgres,
                #[cfg(feature = "sqlite")]
                Database::Sqlite { .. } => Engine::Sqlite,
            };
        }
        Engine::Postgres
    }

    /// The rows of a statement, or the error of the call at `at`.
    pub(crate) async fn fetch(
        self,
        access: Access,
        sql: &str,
        params: &[Stored],
        at: &'static Location<'static>,
    ) -> Result<Rows, Error> {
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        {
            match self
                .statement(access, Statement::Fetch(sql, params), at)
                .await?
            {
                Outcome::Rows(rows) => Ok(rows),
                Outcome::Count(_) => unreachable!("a fetch gives rows"),
            }
        }
        #[cfg(not(any(feature = "postgres", feature = "sqlite")))]
        {
            let _ = (access, sql, params);
            Err(no_database(at))
        }
    }

    /// Runs a statement without rows; how many rows it changed.
    pub(crate) async fn run(
        self,
        sql: &str,
        params: &[Stored],
        at: &'static Location<'static>,
    ) -> Result<u64, Error> {
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        {
            match self
                .statement(Access::Write, Statement::Execute(sql, params), at)
                .await?
            {
                Outcome::Count(count) => Ok(count),
                Outcome::Rows(_) => unreachable!("an execute gives a count"),
            }
        }
        #[cfg(not(any(feature = "postgres", feature = "sqlite")))]
        {
            let _ = (sql, params);
            Err(no_database(at))
        }
    }

    /// Runs a statement where it belongs, and in dev, keeps it for what the request did.
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    async fn statement(
        self,
        access: Access,
        statement: Statement<'_>,
        at: &'static Location<'static>,
    ) -> Result<Outcome, Error> {
        let database = current(self.database).ok_or_else(|| no_database(at))?;
        #[cfg(feature = "dev")]
        let started = std::time::Instant::now();
        let outcome = self.placed(&database, access, &statement, at).await?;
        #[cfg(feature = "dev")]
        {
            let (Statement::Fetch(sql, params) | Statement::Execute(sql, params)) = statement;
            let elapsed = started.elapsed();
            crate::instrument::ran(
                &database,
                self.scope,
                sql,
                params,
                at,
                elapsed,
                access == Access::Lock,
            )
            .await;
        }
        Ok(outcome)
    }

    /// Runs a statement on the transaction of its scope, opened by a write or a lock, or on a
    /// connection of a pool.
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    async fn placed(
        self,
        database: &Database,
        access: Access,
        statement: &Statement<'_>,
        at: &'static Location<'static>,
    ) -> Result<Outcome, Error> {
        if self.scope == 0 {
            if access == Access::Lock {
                return Err(located(Error::coded(500, DB0023, &[]), at));
            }
            return free(database, access, statement, at).await;
        }
        let scope = scope::get(self.scope).ok_or_else(|| ended(at))?;
        // The `db` of a request or a task, in another one: a task that captured it.
        let running = scope::current();
        if scope.what != "this transaction" && running != 0 && running != self.scope {
            return Err(ended(at));
        }
        let mut state = scope.state.lock().await;
        if state.transaction.is_none() && access != Access::Read {
            state.transaction = Some(begin(database, true, at).await?);
        }
        #[cfg(feature = "dev")]
        if state.transaction.is_some() {
            crate::instrument::resumed(&mut state.quiet, scope.what, Some(at));
        }
        let outcome = match &mut state.transaction {
            Some(transaction) => {
                let pending = std::mem::take(&mut transaction.pending);
                let link = transaction.link();
                #[cfg(feature = "postgres")]
                if access == Access::Lock
                    && let Some(pid) = link.pid()
                {
                    scope::locks::record(pid, at);
                }
                match pending {
                    // Sent together, answered together: `BEGIN` runs first. It fails only
                    // with its connection, which the statement then cannot reach either.
                    true => {
                        let (begun, outcome) =
                            both(link.batch("BEGIN"), statement.on(link, at)).await;
                        begun.map_err(|failure| not_begun(failure, at))?;
                        outcome
                    }
                    false => statement.on(link, at).await,
                }
            }
            None => free(database, access, statement, at).await,
        };
        #[cfg(feature = "dev")]
        if state.transaction.is_some() {
            crate::instrument::paused(&mut state.quiet, at);
        }
        outcome
    }

    /// Opens the scope's write transaction now (`BEGIN IMMEDIATE` on SQLite, `BEGIN` on
    /// PostgreSQL), so reads that follow run inside the serialized transaction: for internal
    /// modules that check state before writing.
    #[doc(hidden)]
    #[track_caller]
    pub fn begin_write(self) -> impl Future<Output = Result<(), Error>> + Send {
        let at = Location::caller();
        async move {
            #[cfg(any(feature = "postgres", feature = "sqlite"))]
            {
                if self.scope == 0 {
                    return Ok(());
                }
                let database = current(self.database).ok_or_else(|| no_database(at))?;
                let scope = scope::get(self.scope).ok_or_else(|| ended(at))?;
                let mut state = scope.state.lock().await;
                if state.transaction.is_none() {
                    state.transaction = Some(begin(&database, false, at).await?);
                    #[cfg(feature = "dev")]
                    {
                        crate::instrument::resumed(&mut state.quiet, scope.what, Some(at));
                        crate::instrument::paused(&mut state.quiet, at);
                    }
                }
                Ok(())
            }
            #[cfg(not(any(feature = "postgres", feature = "sqlite")))]
            {
                Err(no_database(at))
            }
        }
    }

    /// Runs `work` in a transaction of its own: committed if it returns `Ok`, rolled back
    /// otherwise. For a test; handlers, tasks and `#[balise::startup]` functions have one already, and
    /// inside them it is a savepoint: an error rolls back what `work` wrote, and only that.
    ///
    /// ```ignore
    /// db.transaction(async move |db| {
    ///     let order = Order::all_owners("test").get(db, id).for_update().await?;
    ///     order.update(db, |o| o.quantity = 2).await?;
    ///     Ok(())
    /// })
    /// .await?;
    /// ```
    #[doc(alias("begin", "commit", "rollback", "savepoint", "atomic"))]
    #[track_caller]
    pub fn transaction<T, F, Fut>(self, work: F) -> impl Future<Output = Result<T, Error>> + Send
    where
        F: FnOnce(Db) -> Fut + Send,
        Fut: Future<Output = Result<T, Error>> + Send,
        T: Send,
    {
        let at = Location::caller();
        async move {
            #[cfg(any(feature = "postgres", feature = "sqlite"))]
            {
                if self.scope == 0 {
                    let id = scope::open("this transaction", self.database);
                    let _guard = scope::Guard(id);
                    let result = work(Db { scope: id, ..self }).await;
                    let ended = scope::finish(id, result.is_ok()).await;
                    return result.and_then(|value| ended.map(|()| value));
                }
                let savepoint = self.savepoint(at).await?;
                let result = work(self).await;
                self.release(savepoint, result.is_ok(), at).await?;
                result
            }
            #[cfg(not(any(feature = "postgres", feature = "sqlite")))]
            {
                let _ = work;
                Err(no_database(at))
            }
        }
    }

    /// Opens a savepoint in the transaction of the scope, opened if needed: its name.
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    async fn savepoint(self, at: &'static Location<'static>) -> Result<String, Error> {
        let database = current(self.database).ok_or_else(|| no_database(at))?;
        let scope = scope::get(self.scope).ok_or_else(|| ended(at))?;
        let mut state = scope.state.lock().await;
        if state.transaction.is_none() {
            state.transaction = Some(begin(&database, false, at).await?);
        }
        state.savepoints += 1;
        let name = format!("balise_{}", state.savepoints);
        #[cfg(feature = "dev")]
        crate::instrument::resumed(&mut state.quiet, scope.what, Some(at));
        let link = state.transaction.as_ref().expect("opened above").link();
        link.batch(&format!("SAVEPOINT {name}"))
            .await
            .map_err(|failure| failed(failure, link, at))?;
        #[cfg(feature = "dev")]
        scope.mark_on_commit();
        #[cfg(feature = "dev")]
        crate::instrument::paused(&mut state.quiet, at);
        Ok(name)
    }

    /// Ends a savepoint: kept if `ok`, rolled back otherwise.
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    async fn release(
        self,
        name: String,
        ok: bool,
        at: &'static Location<'static>,
    ) -> Result<(), Error> {
        let scope = scope::get(self.scope).ok_or_else(|| ended(at))?;
        let mut state = scope.state.lock().await;
        state.savepoints = state.savepoints.saturating_sub(1);
        #[cfg(feature = "dev")]
        scope.end_on_commit_mark(ok);
        let Some(transaction) = &state.transaction else {
            return Ok(());
        };
        let sql = match ok {
            true => format!("RELEASE SAVEPOINT {name}"),
            false => format!("ROLLBACK TO SAVEPOINT {name}; RELEASE SAVEPOINT {name}"),
        };
        let link = transaction.link();
        let result = link
            .batch(&sql)
            .await
            .map_err(|failure| failed(failure, link, at));
        #[cfg(feature = "dev")]
        {
            crate::instrument::resumed(&mut state.quiet, scope.what, Some(at));
            crate::instrument::paused(&mut state.quiet, at);
        }
        result
    }

    /// Commits what the task, job or startup function wrote so far, and goes on: the next
    /// write starts a new transaction. A long import commits a batch at a time, so progress
    /// is visible to requests and a failure keeps the earlier batches.
    ///
    /// ```ignore
    /// for batch in rows.chunks(500) {
    ///     Product::create_many(db, batch).await?;
    ///     db.commit().await?;
    /// }
    /// ```
    ///
    /// Refused in a request (`DB0055`) and inside `db.transaction` (`DB0056`); outside a
    /// scope, where every write already commits at once, it does nothing. `after_commit`
    /// work given so far runs now; `balise::spawn` children and realtime messages still wait
    /// for the task's `Ok`. A row locked before the commit is no longer locked after it.
    #[doc(alias("checkpoint", "flush", "batch", "progress"))]
    #[track_caller]
    pub fn commit(self) -> impl Future<Output = Result<(), Error>> + Send {
        let at = Location::caller();
        async move {
            #[cfg(any(feature = "postgres", feature = "sqlite"))]
            {
                if self.scope == 0 {
                    return Ok(());
                }
                let Some(scope) = scope::get(self.scope) else {
                    return Ok(());
                };
                if scope.what == "this request" {
                    return Err(Error::coded(
                        500,
                        balise_core::error_codes::DB0055,
                        &[("what", scope.what)],
                    ));
                }
                let inside =
                    scope.what == "this transaction" || scope.state.lock().await.savepoints > 0;
                if inside {
                    return Err(Error::coded(500, balise_core::error_codes::DB0056, &[]));
                }
                scope::checkpoint(self.scope, at).await
            }
            #[cfg(not(any(feature = "postgres", feature = "sqlite")))]
            {
                let _ = at;
                Ok(())
            }
        }
    }

    /// Runs `work` right after the transaction commits, before the `after_commit` work, and
    /// drops it on a rollback, of the transaction or of a savepoint around this call; outside
    /// a request or task, at once. For what the dev build of a module says of its writes.
    #[cfg(feature = "dev")]
    #[doc(hidden)]
    pub fn __on_commit(self, work: impl FnOnce() + Send + 'static) {
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        if self.scope != 0 {
            if let Some(scope) = scope::get(self.scope) {
                scope.on_commit(Box::new(work));
            }
            return;
        }
        work();
    }

    /// Runs `work` once the transaction of the request or task commits: a message to send, a
    /// cache to clear. It is dropped if the request fails, and runs at the end of the request
    /// if it wrote nothing. Its error is logged with this line.
    ///
    /// ```ignore
    /// db.after_commit(async move {
    ///     prices.refresh(product_id).await?;
    ///     Ok(())
    /// });
    /// ```
    #[doc(alias("on_commit", "after_save", "callback", "hook"))]
    #[track_caller]
    pub fn after_commit(self, work: impl Future<Output = Result<(), Error>> + Send + 'static) {
        let at = Location::caller();
        #[cfg(any(feature = "postgres", feature = "sqlite"))]
        {
            let work = Box::pin(work);
            if self.scope == 0 {
                // On the database of its `db`: a task it spawns is that of a test too.
                tokio::spawn(scope::bound(self.database, async move {
                    if let Err(error) = work.await {
                        scope::report(error, "after_commit_at", at);
                    }
                }));
                return;
            }
            match scope::get(self.scope) {
                Some(scope) => scope.after_commit((work, at)),
                None => ended(at).event().emit(),
            }
        }
        #[cfg(not(any(feature = "postgres", feature = "sqlite")))]
        {
            drop(work);
            no_database(at).event().emit();
        }
    }

    /// A `db` whose inserts are kept even if the request fails: sign-in attempts, an audit
    /// log. On PostgreSQL, they use a second connection and commit at once; on SQLite, they
    /// wait for the end of the request's transaction, committed or not.
    ///
    /// ```ignore
    /// db.independent().create(NewSignInAttempt { email, at: DateTime::now() }).await?;
    /// ```
    #[doc(alias("autonomous", "outside_transaction", "audit"))]
    pub fn independent(self) -> crate::write::Independent {
        crate::write::Independent::new(self)
    }

    /// Where the inserts of `db.independent()` go: at once, or after the transaction of the
    /// scope on SQLite, when it holds the writer.
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    pub(crate) async fn must_queue(self) -> Option<Arc<scope::Scope>> {
        let sqlite = match current(self.database)?.as_ref() {
            #[cfg(feature = "sqlite")]
            Database::Sqlite { .. } => true,
            #[allow(unreachable_patterns)]
            _ => false,
        };
        if !sqlite {
            return None;
        }
        let scope = scope::get(self.scope)?;
        let open = scope.state.lock().await.transaction.is_some();
        open.then_some(scope)
    }

    /// Rows of raw SQL, each read into `T` by column name: for what a query cannot say.
    /// Parameters are `$1`, `$2`… in the SQL, and a tuple of values: `(since,)`, `()`.
    /// Only on tables without owners: `balise check` refuses it on a table whose rows have
    /// an owner, which takes [`Db::raw_unscoped`].
    ///
    /// ```ignore
    /// #[derive(Row)]
    /// struct CategoryStock { category: String, stock: i64 }
    ///
    /// let stock: Vec<CategoryStock> = db
    ///     .sql("SELECT category, SUM(stock)::bigint AS stock FROM products WHERE created_at > $1 GROUP BY category", (since,))
    ///     .await?;
    /// ```
    #[doc(alias("raw", "query_as", "sql_query", "execute_raw", "query!"))]
    #[track_caller]
    pub fn sql<T: Row>(
        self,
        sql: &'static str,
        params: impl Params,
    ) -> impl Future<Output = Result<Vec<T>, Error>> + Send {
        let at = Location::caller();
        let call = watch::Call::Named("Db::sql");
        let params = {
            let _guard = watch::enter(call, Some(at));
            params.values()
        };
        watch::future(call, Some(at), async move {
            let sql = placeholders(sql, self.engine());
            let rows = self.fetch(Access::Read, &sql, &params, at).await?;
            rows.rows
                .into_iter()
                .map(|values| {
                    T::from_row(&rows.names, values).map_err(|reason| {
                        let row = std::any::type_name::<T>()
                            .rsplit("::")
                            .next()
                            .unwrap_or_default();
                        located(
                            Error::coded(500, DB0020, &[("row", row), ("reason", &reason)]),
                            at,
                        )
                    })
                })
                .collect()
        })
    }

    /// Raw SQL that returns no rows, such as an `UPDATE`: how many rows it changed.
    /// Parameters as for [`Db::sql`].
    #[track_caller]
    pub fn execute(
        self,
        sql: &'static str,
        params: impl Params,
    ) -> impl Future<Output = Result<u64, Error>> + Send {
        let at = Location::caller();
        let call = watch::Call::Named("Db::execute");
        let params = {
            let _guard = watch::enter(call, Some(at));
            params.values()
        };
        watch::future(call, Some(at), async move {
            let sql = placeholders(sql, self.engine());
            self.run(&sql, &params, at).await
        })
    }

    /// Raw SQL on a table whose rows have an owner, deliberately: the SQL says whose rows
    /// itself, if anyone's. The reason says why, and the audit lists it. `balise check`
    /// refuses `db.sql` and `db.execute` on such a table.
    ///
    /// ```ignore
    /// let stats: Vec<UserStats> = db
    ///     .raw_unscoped("admin dashboard: orders per user")
    ///     .sql("SELECT user_id, count(*) AS orders FROM orders GROUP BY user_id", ())
    ///     .await?;
    /// ```
    #[doc(alias("unsafe_sql", "bypass"))]
    pub fn raw_unscoped(self, reason: &'static str) -> RawUnscoped {
        let _ = reason;
        RawUnscoped { db: self }
    }
}

/// Raw SQL on a table whose rows have an owner: `db.raw_unscoped(reason)`, then `.sql(…)` or
/// `.execute(…)`, as on `Db`.
#[derive(Debug, Clone, Copy)]
pub struct RawUnscoped {
    db: Db,
}

impl RawUnscoped {
    /// Rows of raw SQL, as [`Db::sql`] reads them.
    #[track_caller]
    pub fn sql<T: Row>(
        self,
        sql: &'static str,
        params: impl Params,
    ) -> impl Future<Output = Result<Vec<T>, Error>> + Send {
        self.db.sql(sql, params)
    }

    /// Raw SQL that returns no rows, as [`Db::execute`] runs it.
    #[track_caller]
    pub fn execute(
        self,
        sql: &'static str,
        params: impl Params,
    ) -> impl Future<Output = Result<u64, Error>> + Send {
        self.db.execute(sql, params)
    }
}

/// `$1` as SQLite writes it, `?1`, outside quoted text.
pub(crate) fn placeholders(sql: &str, engine: Engine) -> String {
    if engine == Engine::Postgres {
        return sql.to_string();
    }
    let mut out = String::with_capacity(sql.len());
    let mut quoted = false;
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\'' {
            quoted = !quoted;
        }
        if c == '$' && !quoted && chars.peek().is_some_and(char::is_ascii_digit) {
            out.push('?');
        } else {
            out.push(c);
        }
    }
    out
}

/// A struct that `db.sql` reads rows into: `#[derive(Row)]`, one field per column.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a row of raw SQL",
    label = "it does not derive `Row`",
    note = "fix: Add `#[derive(Row)]` to it, with one field per column of the `SELECT`."
)]
pub trait Row: Sized {
    /// Reads a row: `names` are the columns of the statement, `values` this row's.
    fn from_row(names: &[String], values: Vec<Stored>) -> Result<Self, String>;
}

/// The value of the column `name`, for a field of a `Row`. Used by `#[derive(Row)]`.
#[doc(hidden)]
pub fn row_column<T: Shaped>(
    names: &[String],
    values: &mut [Stored],
    name: &str,
) -> Result<T, String> {
    let index = names
        .iter()
        .position(|column| column == name)
        .ok_or_else(|| format!("no column `{name}`; the columns are {}", names.join(", ")))?;
    let value = std::mem::replace(&mut values[index], Stored::Null);
    T::load(value).map_err(|reason| format!("the column `{name}` is {reason}"))
}

/// The parameters of raw SQL: a tuple of values, `()` for none.
pub trait Params {
    fn values(self) -> Vec<Stored>;
}

impl Params for () {
    fn values(self) -> Vec<Stored> {
        Vec::new()
    }
}

macro_rules! params {
    ($($name:ident),+) => {
        impl<$($name: Shaped),+> Params for ($($name,)+) {
            #[allow(non_snake_case)]
            fn values(self) -> Vec<Stored> {
                let ($($name,)+) = self;
                vec![$($name.store()),+]
            }
        }
    };
}

params!(A);
params!(A, B);
params!(A, B, C);
params!(A, B, C, D);
params!(A, B, C, D, E);
params!(A, B, C, D, E, F);
params!(A, B, C, D, E, F, G);
params!(A, B, C, D, E, F, G, H);

/// An error raised at the line of the application's call.
pub(crate) fn located(error: Error, at: &'static Location<'static>) -> Error {
    error.at(at.file(), at.line())
}

fn no_database(at: &'static Location<'static>) -> Error {
    located(missing(), at)
}

#[cfg(any(feature = "postgres", feature = "sqlite"))]
fn ended(at: &'static Location<'static>) -> Error {
    located(Error::coded(500, DB0022, &[]), at)
}

/// Runs a statement on a connection of a pool: a write commits at once.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
async fn free(
    database: &Database,
    access: Access,
    statement: &Statement<'_>,
    at: &'static Location<'static>,
) -> Result<Outcome, Error> {
    match database {
        #[cfg(feature = "postgres")]
        Database::Postgres(pool) => {
            // One pool: reads and writes alike.
            let _ = access;
            let lease = pool.get().await.map_err(|why| unavailable(why, at))?;
            statement.on(Link::Postgres(&lease), at).await
        }
        #[cfg(feature = "sqlite")]
        Database::Sqlite { writer, readers } => {
            let pool = match access {
                Access::Read => readers,
                Access::Write | Access::Lock => writer,
            };
            let lease = pool.get().await.map_err(|why| unavailable(why, at))?;
            statement.on(Link::Sqlite(&lease), at).await
        }
    }
}

/// Runs the statements `sql` writes for the engine, in one transaction, on the app's database
/// outside any request: the store of findings. Rolled back on a failure, so that the
/// connection goes back to the pool clean.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
pub(crate) async fn write_batch(sql: impl Fn(Engine) -> String) -> Result<(), String> {
    let database = current(0).ok_or("the database is not connected")?;
    let busy = |_| "no connection was free".to_string();
    let run = async |link: Link<'_>| {
        let sql = format!("BEGIN;\n{}COMMIT;", sql(link.engine()));
        let ran = link.batch(&sql).await.map_err(|failure| failure.cause);
        if ran.is_err() {
            let _ = link.batch("ROLLBACK;").await;
        }
        ran
    };
    match &*database {
        #[cfg(feature = "postgres")]
        Database::Postgres(pool) => {
            let lease = pool.get().await.map_err(busy)?;
            run(Link::Postgres(&lease)).await
        }
        #[cfg(feature = "sqlite")]
        Database::Sqlite { writer, .. } => {
            let lease = writer.get().await.map_err(busy)?;
            run(Link::Sqlite(&lease)).await
        }
    }
}

/// Opens a transaction on a connection of its own: the writer on SQLite. `with_first`: its
/// `BEGIN` goes with the statement that follows, on PostgreSQL.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
async fn begin(
    database: &Database,
    with_first: bool,
    at: &'static Location<'static>,
) -> Result<Transaction, Error> {
    let held = match database {
        #[cfg(feature = "postgres")]
        Database::Postgres(pool) => {
            Held::Postgres(pool.get().await.map_err(|why| unavailable(why, at))?)
        }
        #[cfg(feature = "sqlite")]
        Database::Sqlite { writer, .. } => {
            Held::Sqlite(writer.get().await.map_err(|why| unavailable(why, at))?)
        }
    };
    let begun = match with_first {
        true => Transaction::begin_with_first(held).await,
        false => Transaction::begin(held).await,
    };
    begun.map_err(|failure| not_begun(failure, at))
}

#[cfg(any(feature = "postgres", feature = "sqlite"))]
fn not_begun(failure: Failure, at: &'static Location<'static>) -> Error {
    let fix = "Read the cause: the database names what it could not run.";
    located(
        Error::coded(500, DB0018, &[("cause", &failure.cause), ("fix", fix)]),
        at,
    )
    .with_cause(failure.cause)
}

/// Runs two futures together, each to its end: requests sent on one connection one after
/// the other, without waiting for the first's answer.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
async fn both<A: Future, B: Future>(first: A, second: B) -> (A::Output, B::Output) {
    use std::task::Poll;
    let (mut first, mut second) = (std::pin::pin!(first), std::pin::pin!(second));
    let (mut a, mut b) = (None, None);
    std::future::poll_fn(|cx| {
        if a.is_none()
            && let Poll::Ready(value) = first.as_mut().poll(cx)
        {
            a = Some(value);
        }
        if b.is_none()
            && let Poll::Ready(value) = second.as_mut().poll(cx)
        {
            b = Some(value);
        }
        match (a.take(), b.take()) {
            (Some(a), Some(b)) => Poll::Ready((a, b)),
            (one, other) => {
                (a, b) = (one, other);
                Poll::Pending
            }
        }
    })
    .await
}

/// Runs the inserts of `db.independent()` that waited for a transaction to end.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
pub(crate) async fn run_queued(queued: Vec<scope::Queued>) {
    for insert in queued {
        let db = Db {
            scope: 0,
            database: insert.database,
        };
        if let Err(error) = db.run(&insert.sql, &insert.params, insert.at).await {
            error.event().emit();
        }
    }
}

#[cfg(any(feature = "postgres", feature = "sqlite"))]
fn failed(failure: Failure, link: Link<'_>, at: &'static Location<'static>) -> Error {
    if let Some(detail) = &failure.deadlock {
        #[cfg(feature = "postgres")]
        let other = link.pid().and_then(|pid| scope::locks::others(detail, pid));
        #[cfg(not(feature = "postgres"))]
        let other: Option<String> = {
            let _ = (detail, link);
            None
        };
        let other = other.unwrap_or_else(|| "another transaction".to_string());
        return located(Error::coded(500, DB0025, &[("other", &other)]), at)
            .with_cause(failure.cause);
    }
    if let Some(error) = failure
        .violation
        .as_ref()
        .and_then(|violation| crate::violation::error(violation, link.engine(), at))
    {
        return error.with_cause(failure.cause);
    }
    let fix = "Read the cause: the database names what it could not run.";
    located(
        Error::coded(500, DB0018, &[("cause", &failure.cause), ("fix", fix)]),
        at,
    )
    .with_cause(failure.cause)
}

#[cfg(any(feature = "postgres", feature = "sqlite"))]
fn unavailable(why: crate::pool::Unavailable, at: &'static Location<'static>) -> Error {
    match why {
        crate::pool::Unavailable::Busy(wait) => {
            let wait = balise_core::text::format_duration(wait);
            located(Error::coded(503, DB0019, &[("wait", &wait)]), at)
        }
        crate::pool::Unavailable::Unreachable(event) => {
            let address = event
                .message
                .rsplit_once(" at ")
                .map(|(_, address)| address.to_string())
                .unwrap_or_default();
            let mut error = located(Error::coded(500, DB0003, &[("address", &address)]), at);
            if let Some(cause) = event.cause {
                error = error.with_cause(cause);
            }
            error
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_numbers_its_parameters_with_a_question_mark() {
        assert_eq!(
            placeholders("SELECT $1, '$2' FROM t WHERE a = $2", Engine::Sqlite),
            "SELECT ?1, '$2' FROM t WHERE a = ?2"
        );
    }
}
