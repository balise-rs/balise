//! Running work outside a request's own path: shared mutable state, blocking work,
//! background tasks, what a shutdown waits for, and, in dev, the watch on tasks that hold
//! the event loop.

use std::future::Future;
use std::ops::{Deref, DerefMut};
use std::panic::Location;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(feature = "dev")]
use std::task::{Context, Poll};
use std::time::Duration;
#[cfg(feature = "dev")]
use std::time::Instant;

use balise_core::error::Error;
#[cfg(feature = "dev")]
use balise_core::error_codes::{PERF0002, PERF0012};
#[cfg(feature = "dev")]
use balise_core::event::{Event, Level};
use balise_core::panic::{self, Catch};
use balise_core::registry;
use balise_core::task::{Task, TaskFuture};
#[cfg(feature = "dev")]
use balise_core::watch::{BaliseWork, Probe, held, in_application, poll_with};
use tokio::sync::{Notify, RwLock, RwLockReadGuard, RwLockWriteGuard};

#[cfg(feature = "dev")]
use crate::current_route_location;
use crate::{REQUEST, current_request};

/// Shared state that changes: `#[balise::state] fn counter() -> Shared<Counter>`, read with
/// `State<Shared<Counter>>`. The lock waits without blocking the server, and a panic while
/// it is held does not break the requests that follow.
#[doc(alias("mutex", "rwlock", "lock", "mutable"))]
pub struct Shared<T>(RwLock<T>);

impl<T> Shared<T> {
    pub fn new(value: T) -> Shared<T> {
        Shared(RwLock::new(value))
    }

    /// Reads the value; several readers at once, never while it is written.
    pub async fn read(&self) -> SharedRead<'_, T> {
        SharedRead(self.0.read().await)
    }

    /// Changes the value; one writer at a time. Keep the guard for the change only.
    pub async fn write(&self) -> SharedWrite<'_, T> {
        SharedWrite(self.0.write().await)
    }
}

/// A read of a [`Shared`] value, used like a `&T`.
pub struct SharedRead<'a, T>(RwLockReadGuard<'a, T>);

/// A write to a [`Shared`] value, used like a `&mut T`.
pub struct SharedWrite<'a, T>(RwLockWriteGuard<'a, T>);

impl<T> Deref for SharedRead<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> Deref for SharedWrite<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> DerefMut for SharedWrite<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

/// Runs CPU-heavy or blocking work on a pool made for it, so the server keeps answering.
/// Logs from inside keep the request they belong to.
#[doc(alias("cpu", "thread", "spawn_blocking"))]
pub async fn blocking<F, T>(work: F) -> T
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    let context = REQUEST.try_with(Clone::clone).ok();
    let task = tokio::task::spawn_blocking(move || {
        panic::catching(move || match context {
            Some(context) => REQUEST.sync_scope(context, work),
            None => work(),
        })
    });
    match task.await {
        Ok(Ok(value)) => value,
        // The panic continues in the caller, with its report, as if the work had run there.
        Ok(Err((report, payload))) => panic::rethrow(report, payload),
        Err(error) => std::panic::resume_unwind(error.into_panic()),
    }
}

/// Pauses a task.
///
/// Waits for `duration` without holding a thread, then continues.
///
/// ```ignore
/// balise::spawn(async move |http: Http| {
///     for url in urls {
///         http.get(url).text().await?;
///         balise::sleep(Duration::from_secs(3)).await;
///     }
///     Ok(())
/// });
/// ```
///
/// Pace calls to an outside site, or wait before a retry, in a `balise::spawn` task. In a
/// handler, the wait keeps the request and its transaction open and counts against
/// `limits.timeout`. It is a real wait, in tests too: `send()` already waits for the tasks a
/// request spawned, so a test has nothing else to wait for. Never wait with
/// `balise::blocking(|| std::thread::sleep(…))`, which holds a thread of the pool.
#[doc(alias("delay", "wait", "pause", "throttle", "backoff", "rate limit"))]
pub async fn sleep(duration: Duration) {
    tokio::time::sleep(duration).await;
}

/// Starts a background task: an `async move` closure whose parameters are services, and whose
/// body returns a `Result`, so that `?` works in it.
///
/// ```ignore
/// let product_id = product.id;
/// balise::spawn(async move |prices: State<PriceCache>| {
///     prices.refresh(product_id).await?;
///     balise::log::info!(product_id = product_id, "Prices refreshed");
///     Ok(())
/// });
/// ```
///
/// Values from the handler are captured with `move`; services come as parameters, and a task
/// that needs none has none: `balise::spawn(async move || { … Ok(()) })`. Called by a request,
/// it starts once the request has committed and answered without an error, so it reads what
/// the request wrote; called by a task, once that task returns `Ok`. A request or a task that
/// fails starts nothing, and a route never waits for its tasks: they start after it answers.
/// It then runs to the end even after the request that started it has answered, and a
/// shutdown waits for it. Its logs carry that request's ID. An error or a panic is logged
/// with the line of this call.
#[doc(alias("background", "job", "task"))]
#[track_caller]
pub fn spawn<Params>(task: impl Task<Params>) {
    let spawned_at = Location::caller();
    let context = REQUEST.try_with(Clone::clone).ok();
    let running = TASKS.enter();
    // What it publishes goes once it returns `Ok`.
    let future = Catch(watch(as_task(task.into_future()), "a task"));
    let run = async move {
        let _running = running;
        let outcome = match future.await {
            Ok(result) => result,
            Err(report) => {
                let what = match current_request() {
                    Some(context) => format!("A task started by `{}`", context.handler),
                    None => "A task".to_string(),
                };
                Err(Error::panicked(&what, report))
            }
        };
        if let Err(error) = outcome {
            let mut event = error.event();
            let at = format!("{}:{}", spawned_at.file(), spawned_at.line());
            event
                .fields
                .push(("spawned_at".into(), balise_core::json::Value::Text(at)));
            if let Some(context) = current_request() {
                event.request_id = Some(context.request_id);
                event.handler = Some(context.handler);
            }
            event.emit();
        }
    };
    // In a test, the request that started it returns once it is done.
    #[cfg(feature = "test")]
    let run = {
        let tracked = crate::testing::track(spawned_at);
        async move {
            match tracked {
                Some((tracker, counted)) => {
                    crate::testing::tracked(tracker, run).await;
                    drop(counted);
                }
                None => run.await,
            }
        }
    };
    // A task spawned by a test reads the test's states.
    let run: Pin<Box<dyn Future<Output = ()> + Send>> = match balise_core::state::scoped() {
        Some(store) => Box::pin(balise_core::state::with_store(store, run)),
        None => Box::pin(run),
    };
    // Inside a request, it starts once the request has committed and answered without an
    // error; inside a task, once that task returns `Ok`. A failure starts nothing: what the
    // task would have read is rolled back. Outside both, at once.
    balise_core::after::on_success(move || {
        match context {
            Some(context) => tokio::spawn(REQUEST.scope(context, run)),
            None => tokio::spawn(run),
        };
    });
}

/// `work` as a task runs it: inside the scopes of the modules, so that its transaction
/// commits when it returns `Ok`, and with what it spawned, published and put off to after
/// the commit done then, or dropped when it fails.
#[doc(hidden)]
pub fn as_task(work: TaskFuture) -> impl Future<Output = Result<(), Error>> + Send {
    let scoped = registry::task_scoped(work);
    let scoped = balise_realtime::deferred(scoped, Result::is_ok);
    balise_core::after::scoped(scoped, Result::is_ok)
}

/// Returns once the tasks spawned so far are done.
pub(crate) async fn tasks_done() {
    TASKS.idle().await;
}

/// Runs one attempt of a durable job as `spawn` runs a task: inside the scopes of the
/// modules, so that its transaction commits when the job returns `Ok`, together with what it
/// spawned, published and enqueued. An error or a panic rolls all of it back and is
/// returned, a panic with its report kept. A shutdown waits for it like for a task. Used by
/// the `jobs` module, which decides what the outcome means.
#[doc(hidden)]
pub async fn run_job(job: balise_core::task::TaskFuture, name: &str) -> Result<(), Error> {
    let _running = TASKS.enter();
    match Catch(watch(as_task(job), "a task")).await {
        Ok(result) => result,
        Err(report) => Err(Error::panicked(&format!("The job `{name}`"), report)),
    }
}

/// What is in progress, for a shutdown to wait for it.
pub(crate) struct Counter {
    count: AtomicUsize,
    idle: Notify,
}

/// Requests being handled, and background tasks running.
pub(crate) static REQUESTS: Counter = Counter::new();
pub(crate) static TASKS: Counter = Counter::new();

impl Counter {
    const fn new() -> Counter {
        Counter {
            count: AtomicUsize::new(0),
            idle: Notify::const_new(),
        }
    }

    /// Counts one more until the guard is dropped, cancelled or panicked included.
    pub(crate) fn enter(&'static self) -> Entered {
        self.count.fetch_add(1, Ordering::SeqCst);
        Entered(self)
    }

    pub(crate) fn get(&self) -> usize {
        self.count.load(Ordering::SeqCst)
    }

    /// Returns once nothing is in progress.
    pub(crate) async fn idle(&self) {
        loop {
            let notified = self.idle.notified();
            if self.get() == 0 {
                return;
            }
            notified.await;
        }
    }
}

pub(crate) struct Entered(&'static Counter);

impl Drop for Entered {
    fn drop(&mut self) {
        if self.0.count.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.idle.notify_waiters();
        }
    }
}

/// Past this, a step of a task holds the event loop for too long.
#[cfg(feature = "dev")]
pub const BLOCKING_THRESHOLD: Duration = Duration::from_millis(10);

/// In dev, times every step of `future` and warns when one holds the event loop. Elsewhere,
/// the future as it is.
#[cfg(feature = "dev")]
pub(crate) fn watch<F: Future + Send + 'static>(
    future: F,
    what: &'static str,
) -> Pin<Box<dyn Future<Output = F::Output> + Send>> {
    Box::pin(Watched {
        future: Box::pin(future),
        what,
        clock: probe,
        report: |what, elapsed, balise| blocked_event(what, elapsed, balise).emit(),
    })
}

/// Outside dev, nothing of the watcher is compiled into the future.
#[cfg(not(feature = "dev"))]
pub(crate) fn watch<F: Future + Send + 'static>(
    future: F,
    _what: &'static str,
) -> Pin<Box<dyn Future<Output = F::Output> + Send>> {
    Box::pin(future)
}

/// A future timed at every poll.
#[cfg(feature = "dev")]
pub(crate) struct Watched<F> {
    pub(crate) future: Pin<Box<F>>,
    pub(crate) what: &'static str,
    pub(crate) clock: fn() -> Probe,
    pub(crate) report: fn(&'static str, Duration, Option<BaliseWork>),
}

#[cfg(all(feature = "dev", target_os = "linux"))]
pub(crate) fn probe() -> Probe {
    let wall = Instant::now();
    // SAFETY: `getrusage` only writes into the zeroed struct it is given.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_THREAD, &mut usage) != 0 {
            return Probe {
                wall,
                cpu: Duration::ZERO,
                preempted: 0,
            };
        }
        usage
    };
    let time =
        |t: libc::timeval| Duration::new(t.tv_sec.max(0) as u64, (t.tv_usec.max(0) as u32) * 1000);
    Probe {
        wall,
        cpu: time(usage.ru_utime) + time(usage.ru_stime),
        preempted: usage.ru_nivcsw.max(0) as u64,
    }
}

/// Elsewhere, the wall clock alone: nothing says whether the system ran something else.
#[cfg(all(feature = "dev", not(target_os = "linux")))]
pub(crate) fn probe() -> Probe {
    Probe {
        wall: Instant::now(),
        cpu: Duration::ZERO,
        preempted: 0,
    }
}

#[cfg(feature = "dev")]
impl<F: Future> Future for Watched<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let before = (self.clock)();
        let (poll, balise) = poll_with(self.clock, || self.future.as_mut().poll(cx));
        let elapsed = held(&before, &(self.clock)());
        if elapsed > BLOCKING_THRESHOLD {
            let balise = balise.filter(|work| work.total.saturating_mul(2) > elapsed);
            (self.report)(self.what, elapsed, balise);
        }
        poll
    }
}

/// `PERF0002` when application code held the event loop, or `PERF0012` when most of the
/// held step ran inside Balise's own work.
#[cfg(feature = "dev")]
fn blocked_event(what: &'static str, elapsed: Duration, balise: Option<BaliseWork>) -> Event {
    let context = current_request();
    let task = match (&context, what) {
        (Some(context), "a handler") => format!("`{}`", context.handler),
        (Some(context), _) => format!("A task started by `{}`", context.handler),
        (None, _) => "A task".to_string(),
    };
    let duration = format!("{} ms", elapsed.as_millis());
    let mut event = match balise {
        None => Event::coded(
            Level::Warn,
            PERF0002,
            &[("task", &capitalized(&task)), ("duration", &duration)],
        ),
        Some(work) => {
            let call = work.call.describe();
            let mut event = Event::coded(
                Level::Warn,
                PERF0012,
                &[
                    ("task", &capitalized(&task)),
                    ("duration", &duration),
                    ("call", &call),
                ],
            );
            event.location = work
                .at
                .filter(|at| in_application(at.file()))
                .map(|at| format!("{}:{}", at.file(), at.line()))
                .or_else(|| (what == "a handler").then(current_route_location).flatten());
            event
        }
    };
    if let Some(context) = context {
        event.request_id = Some(context.request_id);
        event.handler = Some(context.handler);
    }
    event
}

#[cfg(feature = "dev")]
fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The watcher, which only the dev build has.
#[cfg(all(test, feature = "dev"))]
mod watch_tests {
    use super::*;
    use balise_core::watch;
    use std::cell::Cell;

    thread_local! {
        /// The probes the fake clock gives, in order.
        static PROBES: Cell<(Option<Probe>, Option<Probe>)> = const { Cell::new((None, None)) };
        static REPORTED: Cell<Option<Duration>> = const { Cell::new(None) };
    }

    fn at(wall_ms: u64, cpu_ms: u64, preempted: u64, base: Instant) -> Probe {
        Probe {
            wall: base + Duration::from_millis(wall_ms),
            cpu: Duration::from_millis(cpu_ms),
            preempted,
        }
    }

    fn fake() -> Probe {
        PROBES.with(|probes| {
            let (first, second) = probes.get();
            match first {
                Some(first) => {
                    probes.set((None, second));
                    first
                }
                None => second.expect("two probes"),
            }
        })
    }

    /// Polls a ready future between the probes `first` and `second`; what was reported.
    fn reported_for(first: Probe, second: Probe) -> Option<Duration> {
        PROBES.with(|probes| probes.set((Some(first), Some(second))));
        REPORTED.with(|reported| reported.set(None));
        let mut watched = Box::pin(Watched {
            future: Box::pin(async {}),
            what: "a handler",
            clock: fake,
            report: |_, elapsed, _| REPORTED.with(|reported| reported.set(Some(elapsed))),
        });
        let mut cx = Context::from_waker(std::task::Waker::noop());
        assert!(watched.as_mut().poll(&mut cx).is_ready());
        REPORTED.with(Cell::get)
    }

    thread_local! {
        /// The clock the steps of `events_of` move: wall and CPU milliseconds, preemptions.
        static CLOCK: Cell<(u64, u64, u64)> = const { Cell::new((0, 0, 0)) };
        static EVENTS: std::cell::RefCell<Vec<Event>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    fn stepped() -> Probe {
        thread_local! {
            static BASE: Instant = Instant::now();
        }
        let (wall, cpu, preempted) = CLOCK.with(Cell::get);
        at(wall, cpu, preempted, BASE.with(|base| *base))
    }

    /// The thread computes for `ms`.
    fn work(ms: u64) {
        CLOCK.with(|c| {
            let (wall, cpu, preempted) = c.get();
            c.set((wall + ms, cpu + ms, preempted));
        });
    }

    /// The system takes the thread off its core for `ms`.
    fn preempt(ms: u64) {
        CLOCK.with(|c| {
            let (wall, cpu, preempted) = c.get();
            c.set((wall + ms, cpu, preempted + 1));
        });
    }

    /// Runs `future` to its end under the watcher, a poll after another; what it reported.
    fn events_of(future: impl Future<Output = ()>) -> Vec<Event> {
        EVENTS.with(|events| events.borrow_mut().clear());
        let mut watched = Watched {
            future: Box::pin(future),
            what: "a task",
            clock: stepped,
            report: |what, elapsed, balise| {
                let event = blocked_event(what, elapsed, balise);
                EVENTS.with(|events| events.borrow_mut().push(event));
            },
        };
        let mut watched = std::pin::Pin::new(&mut watched);
        let mut cx = Context::from_waker(std::task::Waker::noop());
        while watched.as_mut().poll(&mut cx).is_pending() {
            // What it waits for comes much later.
            CLOCK.with(|c| {
                let (wall, cpu, preempted) = c.get();
                c.set((wall + 1_000, cpu, preempted));
            });
        }
        EVENTS.with(|events| events.take())
    }

    fn balise(method: &'static str) -> watch::Guard {
        watch::enter(
            watch::Call::Method("Order", method),
            Some(Location::caller()),
        )
    }

    fn codes(events: &[Event]) -> Vec<&'static str> {
        events
            .iter()
            .filter_map(|e| e.code.map(|c| c.code()))
            .collect()
    }

    #[test]
    fn a_step_of_the_app_is_perf0002_without_a_location() {
        let events = events_of(async { work(20) });
        assert_eq!(codes(&events), ["PERF0002"]);
        assert_eq!(
            events[0].message,
            "A task held the event loop for 20 ms without yielding"
        );
        assert_eq!(events[0].fix, Some(PERF0002.format_fix(&[])));
        assert_eq!(events[0].location, None);
    }

    #[test]
    fn a_step_spent_in_balise_is_perf0012_and_names_the_call() {
        let events = events_of(async {
            work(2);
            let _guard = balise("create_many");
            work(18);
        });
        assert_eq!(codes(&events), ["PERF0012"]);
        assert_eq!(
            events[0].message,
            "A task held the event loop for 20 ms inside Balise (`Order::create_many`)"
        );
        assert_eq!(events[0].fix, Some(PERF0012.format_fix(&[])));
    }

    #[test]
    fn the_call_that_took_most_of_the_step_is_named() {
        let events = events_of(async {
            {
                let _guard = balise("get");
                work(4);
            }
            let _guard = balise("create_many");
            work(16);
        });
        assert!(events[0].message.ends_with("(`Order::create_many`)"));
    }

    #[test]
    fn a_short_call_of_balise_does_not_take_the_blame_of_the_apps_work() {
        let events = events_of(async {
            {
                let _guard = balise("get");
                work(1);
            }
            work(20);
        });
        assert_eq!(codes(&events), ["PERF0002"]);
    }

    #[test]
    fn a_preemption_during_a_call_of_balise_is_not_balises() {
        let events = events_of(async {
            {
                let _guard = balise("get");
                work(1);
                preempt(24);
            }
            work(15);
        });
        assert_eq!(codes(&events), ["PERF0002"]);
    }

    /// What a channel's source, or a job held by its limit, does: it waits.
    #[test]
    fn waiting_inside_a_call_of_balise_is_not_reported() {
        let mut waited = false;
        let wait = std::future::poll_fn(move |_| {
            work(2);
            match std::mem::replace(&mut waited, true) {
                false => Poll::Pending,
                true => Poll::Ready(()),
            }
        });
        let call = watch::Call::Method("Order", "create_many");
        let events = events_of(watch::future(call, None, wait));
        assert!(events.is_empty(), "{:?}", codes(&events));
    }

    #[test]
    fn a_slow_poll_after_a_wait_is_reported() {
        let mut waited = false;
        let slow = std::future::poll_fn(move |_| match std::mem::replace(&mut waited, true) {
            false => Poll::Pending,
            true => {
                work(15);
                Poll::Ready(())
            }
        });
        let call = watch::Call::Method("Order", "query().all");
        let events = events_of(watch::future(call, None, slow));
        assert_eq!(codes(&events), ["PERF0012"]);
    }

    #[test]
    fn a_step_that_blocks_without_being_preempted_is_reported() {
        // `std::thread::sleep` or a blocking read: long on the clock, almost no CPU.
        let base = Instant::now();
        let reported = reported_for(at(0, 0, 3, base), at(30, 1, 3, base));
        assert_eq!(reported, Some(Duration::from_millis(30)));
    }

    #[test]
    fn a_step_that_computes_past_the_threshold_is_reported() {
        let base = Instant::now();
        let reported = reported_for(at(0, 0, 3, base), at(30, 30, 5, base));
        assert_eq!(reported, Some(Duration::from_millis(30)));
    }

    #[test]
    fn a_step_the_system_delayed_is_not_reported() {
        // 30 ms on the clock, 4 ms of them on the core: the rest was another process's.
        let base = Instant::now();
        assert_eq!(reported_for(at(0, 0, 3, base), at(30, 4, 5, base)), None);
    }

    #[test]
    fn a_short_step_is_not_reported() {
        let base = Instant::now();
        assert_eq!(reported_for(at(0, 0, 3, base), at(5, 5, 3, base)), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn shared_values_are_read_and_written() {
        let counter = Shared::new(0);
        *counter.write().await += 2;
        assert_eq!(*counter.read().await, 2);
    }

    #[tokio::test]
    async fn blocking_work_returns_its_value() {
        assert_eq!(blocking(|| 6 * 7).await, 42);
    }

    #[tokio::test]
    async fn a_panic_in_blocking_work_keeps_its_report_in_the_caller() {
        let caught = Catch(Box::pin(blocking(|| -> u32 { panic!("heavy") }))).await;
        assert_eq!(caught.unwrap_err().message, "heavy");
    }

    fn started(flag: &Arc<AtomicUsize>) -> impl Future<Output = Result<(), ()>> + Send + 'static {
        let flag = flag.clone();
        async move {
            // Nothing is spawned before the request or task that spawns it has ended.
            balise_core::after::scoped(
                async move {
                    let seen = flag.clone();
                    spawn(async move || {
                        seen.fetch_add(1, Ordering::SeqCst);
                        Ok(())
                    });
                    tokio::task::yield_now().await;
                    assert_eq!(flag.load(Ordering::SeqCst), 0);
                    Ok(())
                },
                Result::is_ok,
            )
            .await
        }
    }

    #[tokio::test]
    async fn a_task_starts_once_the_request_that_spawned_it_has_succeeded() {
        let count = Arc::new(AtomicUsize::new(0));
        started(&count).await.unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_task_of_a_failed_request_never_starts() {
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        let result = balise_core::after::scoped(
            async move {
                spawn(async move || {
                    seen.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                });
                Err::<(), ()>(())
            },
            Result::is_ok,
        )
        .await;
        assert!(result.is_err());
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(count.load(Ordering::SeqCst), 0);
        // What it counted for the shutdown is released.
        TASKS.idle().await;
    }

    #[tokio::test]
    async fn a_task_spawned_outside_a_request_starts_at_once() {
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        spawn(async move || {
            seen.fetch_add(1, Ordering::SeqCst);
            Ok(())
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_job_in_progress_is_counted_for_the_shutdown_and_rolled_back_by_its_error() {
        let (started, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        let (signal, wait) = (started.clone(), release.clone());
        let running = tokio::spawn(run_job(
            Box::pin(async move {
                signal.notify_one();
                wait.notified().await;
                Err(Error::coded(500, balise_core::error_codes::JOB0001, &[]))
            }),
            "a_job",
        ));
        started.notified().await;
        // A shutdown would wait for it.
        let waiting = tokio::time::timeout(Duration::from_millis(50), TASKS.idle()).await;
        assert!(waiting.is_err());
        release.notify_one();
        let result = running.await.unwrap();
        assert_eq!(result.unwrap_err().code(), "JOB0001");
        // Other tests spawn tasks too: wait for them as well.
        tokio::time::timeout(Duration::from_secs(5), TASKS.idle())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_job_that_panics_comes_back_as_an_error_with_its_report() {
        let result = run_job(Box::pin(async { panic!("job boom") }), "a_job").await;
        let error = result.unwrap_err();
        assert!(error.message().contains("job boom"), "{}", error.message());
        assert!(error.message().contains("`a_job`"));
    }

    #[tokio::test]
    async fn a_counter_is_idle_once_every_guard_is_dropped() {
        static COUNTER: Counter = Counter::new();
        let entered = COUNTER.enter();
        let idle = tokio::spawn(COUNTER.idle());
        tokio::task::yield_now().await;
        assert!(!idle.is_finished());
        drop(entered);
        idle.await.unwrap();
    }
}
