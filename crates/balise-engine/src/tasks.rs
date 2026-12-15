//! Running work outside a request's own path: shared mutable state, blocking work,
//! background tasks, what a shutdown waits for, and, in dev, the watch on tasks that hold
//! the event loop.

use std::future::Future;
use std::ops::{Deref, DerefMut};
use std::panic::Location;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use balise_core::error::Error;
use balise_core::error_codes::PERF0002;
use balise_core::event::{Event, Level};
use balise_core::panic::{self, Catch};
use balise_core::registry;
use balise_core::task::Task;
use tokio::sync::{Notify, RwLock, RwLockReadGuard, RwLockWriteGuard};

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
    let scoped = registry::task_scoped(task.into_future());
    let scoped = balise_realtime::deferred(scoped, Result::is_ok);
    let scoped = balise_core::after::scoped(scoped, Result::is_ok);
    let future = Catch(watch(scoped, "a task"));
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
                .push(("spawned_at".into(), balise_core::json::Value::String(at)));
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

/// Runs one attempt of a durable job as `spawn` runs a task: inside the scopes of the
/// modules, so that its transaction commits when the job returns `Ok`, together with what it
/// spawned, published and enqueued. An error or a panic rolls all of it back and is
/// returned, a panic with its report kept. A shutdown waits for it like for a task. Used by
/// the `jobs` module, which decides what the outcome means.
#[doc(hidden)]
pub async fn run_job(job: balise_core::task::TaskFuture, name: &str) -> Result<(), Error> {
    let _running = TASKS.enter();
    let scoped = registry::task_scoped(job);
    let scoped = balise_realtime::deferred(scoped, Result::is_ok);
    let scoped = balise_core::after::scoped(scoped, Result::is_ok);
    match Catch(watch(scoped, "a task")).await {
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
pub const BLOCKING_THRESHOLD: Duration = Duration::from_millis(10);

/// In dev, times every step of `future` and warns when one holds the event loop. Elsewhere,
/// the future as it is.
pub(crate) fn watch<F: Future + Send + 'static>(
    future: F,
    what: &'static str,
) -> Pin<Box<dyn Future<Output = F::Output> + Send>> {
    if cfg!(feature = "dev") {
        Box::pin(Watched {
            future: Box::pin(future),
            what,
            clock: probe,
            report: |what, elapsed| blocked_event(what, elapsed).emit(),
        })
    } else {
        Box::pin(future)
    }
}

/// A future timed at every poll.
pub(crate) struct Watched<F> {
    pub(crate) future: Pin<Box<F>>,
    pub(crate) what: &'static str,
    pub(crate) clock: fn() -> Probe,
    pub(crate) report: fn(&'static str, Duration),
}

/// What the clocks said at one moment: the wall clock, and, where the system tells it, the
/// time the thread ran and how many times the system took it off its core.
#[derive(Clone, Copy)]
pub(crate) struct Probe {
    pub(crate) wall: Instant,
    pub(crate) cpu: Duration,
    pub(crate) preempted: u64,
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
#[cfg(not(all(feature = "dev", target_os = "linux")))]
pub(crate) fn probe() -> Probe {
    Probe {
        wall: Instant::now(),
        cpu: Duration::ZERO,
        preempted: 0,
    }
}

/// How long a step held the event loop, between two probes of the same thread.
///
/// The time the step took on the clock, unless the system took the thread off its core
/// during it: then the time it ran, so that a busy machine, which delays any step, is not
/// reported as code that blocks. Without a preemption the wall time is the step's own, a
/// blocking read or `std::thread::sleep` included, which use almost no CPU.
///
/// What it misses: a step that blocks and is also preempted is counted by its CPU time
/// alone, and is not reported. This is accepted: a missed report, never a false one (a
/// warning must not fire on correct code). A CPU quota (cgroup throttling) or a virtual
/// machine whose host takes the core (steal) may delay a step without the thread counting a
/// preemption; such a step is still reported by its wall time. Where the probe has no CPU
/// time (not Linux, or not dev), it is the wall time.
pub(crate) fn held(before: &Probe, after: &Probe) -> Duration {
    let wall = after.wall.saturating_duration_since(before.wall);
    if after.preempted > before.preempted {
        after.cpu.saturating_sub(before.cpu).min(wall)
    } else {
        wall
    }
}

impl<F: Future> Future for Watched<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let before = (self.clock)();
        let poll = self.future.as_mut().poll(cx);
        let elapsed = held(&before, &(self.clock)());
        if elapsed > BLOCKING_THRESHOLD {
            (self.report)(self.what, elapsed);
        }
        poll
    }
}

/// `PERF0002`, for the current request's handler or task.
fn blocked_event(what: &'static str, elapsed: Duration) -> Event {
    let context = current_request();
    let task = match (&context, what) {
        (Some(context), "a handler") => format!("`{}`", context.handler),
        (Some(context), _) => format!("A task started by `{}`", context.handler),
        (None, _) => "A task".to_string(),
    };
    let duration = format!("{} ms", elapsed.as_millis());
    let mut event = Event::coded(
        Level::Warn,
        PERF0002,
        &[("task", &capitalized(&task)), ("duration", &duration)],
    );
    if let Some(context) = context {
        event.request_id = Some(context.request_id);
        event.handler = Some(context.handler);
    }
    event
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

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
            report: |_, elapsed| REPORTED.with(|reported| reported.set(Some(elapsed))),
        });
        let mut cx = Context::from_waker(std::task::Waker::noop());
        assert!(watched.as_mut().poll(&mut cx).is_ready());
        REPORTED.with(Cell::get)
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
