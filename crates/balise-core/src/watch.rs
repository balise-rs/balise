//! Dev-only attribution of time spent inside Balise during a single `Future::poll` step.
//!
//! `balise-engine`'s `Watched::poll` brackets each poll with [`poll_with`]. Balise's own
//! synchronous work (ORM row building/decoding, query/body extraction, response
//! serialization, upstream JSON parsing) brackets itself with [`enter`] or [`future`].
//! Without the `dev` feature, both compile to zero-sized no-ops and nothing of the tracker
//! enters the binary.

#[cfg(not(feature = "dev"))]
use std::future::Future;
#[cfg(not(feature = "dev"))]
use std::panic::Location;

/// A Balise operation whose synchronous work may hold the event loop during a poll.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Call {
    /// A model or query method: `Order::create_many`, `Order::query().all`.
    Method(&'static str, &'static str),
    /// A free or service method: `Db::sql`, `Http::json`, `HttpResponse::json`.
    Named(&'static str),
    /// Reading and validating `Body<T>` (holds `std::any::type_name::<T>()`).
    Body(&'static str),
    /// Reading and validating `Query<T>` (holds `std::any::type_name::<T>()`).
    Query(&'static str),
    /// Turning a handler's return value into a response.
    Response,
}

#[cfg(feature = "dev")]
mod dev {
    use std::cell::RefCell;
    use std::future::Future;
    use std::marker::PhantomData;
    use std::panic::Location;
    use std::path::Path;
    use std::pin::Pin;
    use std::task::{Context, Poll};
    use std::time::{Duration, Instant};

    use super::Call;

    /// Fixed inline capacity for distinct `(Call, Location)` spans within a single poll.
    /// Avoids heap allocation on every dev poll.
    const MAX_SPANS: usize = 8;

    /// What the clocks said at one moment: the wall clock, and, where the system tells it,
    /// the time the thread ran and how many times the system took it off its core.
    #[derive(Debug, Clone, Copy)]
    pub struct Probe {
        pub wall: Instant,
        pub cpu: Duration,
        pub preempted: u64,
    }

    /// How long a step held the event loop, between two probes of the same thread.
    ///
    /// The time the step took on the clock, unless the system took the thread off its core
    /// during it: then the time it ran, so that a busy machine, which delays any step, is
    /// not reported as code that blocks. Without a preemption the wall time is the step's
    /// own, a blocking read or `std::thread::sleep` included, which use almost no CPU.
    ///
    /// What it misses: a step that blocks and is also preempted is counted by its CPU time
    /// alone, and is not reported. This is accepted: a missed report, never a false one (a
    /// warning must not fire on correct code). A CPU quota (cgroup throttling) or a virtual
    /// machine whose host takes the core (steal) may delay a step without the thread
    /// counting a preemption; such a step is still reported by its wall time. Where the
    /// probe has no CPU time (not Linux, or not dev), it is the wall time.
    pub fn held(before: &Probe, after: &Probe) -> Duration {
        let wall = after.wall.saturating_duration_since(before.wall);
        if after.preempted > before.preempted {
            after.cpu.saturating_sub(before.cpu).min(wall)
        } else {
            wall
        }
    }

    /// Whether `file` is the application's: Balise and the other dependencies are compiled
    /// with absolute paths, and Balise's crates, in its own workspace, under
    /// `crates/balise*/src/`.
    pub fn in_application(file: &str) -> bool {
        let balise = file.starts_with("crates/balise") && file.contains("/src/");
        !(Path::new(file).is_absolute() || balise)
    }

    impl Call {
        /// How `PERF0012` names the call in its message. Only allocated when reporting.
        pub fn describe(&self) -> String {
            match *self {
                Call::Method(target, method) => format!("`{target}::{method}`"),
                Call::Named(name) => format!("`{name}`"),
                Call::Body(name) => format!("reading `Body<{}>`", short_type(name)),
                Call::Query(name) => format!("reading `Query<{}>`", short_type(name)),
                Call::Response => "serializing the response".to_string(),
            }
        }
    }

    /// Strips module paths from a `std::any::type_name::<T>()` string:
    /// `app::orders::api::CreateOrder` → `CreateOrder`.
    fn short_type(name: &str) -> String {
        let mut out = String::with_capacity(name.len());
        let mut segment_start = 0;
        let bytes = name.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'<' | b'>' | b',' | b' ' | b'(' | b')' | b'[' | b']' => {
                    let segment = &name[segment_start..i];
                    out.push_str(segment.rsplit("::").next().unwrap_or(segment));
                    out.push(bytes[i] as char);
                    segment_start = i + 1;
                }
                _ => {}
            }
            i += 1;
        }
        let tail = &name[segment_start..];
        out.push_str(tail.rsplit("::").next().unwrap_or(tail));
        out
    }

    /// Summary of Balise's own work measured during a single `poll_with` step.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct BaliseWork {
        /// Total time spent inside Balise during this poll.
        pub total: Duration,
        /// The call that accounted for the largest share of `total`.
        pub call: Call,
        /// Call site in application code, when known.
        pub at: Option<&'static Location<'static>>,
        /// Time spent in `call` (at `at`) during this poll.
        pub call_elapsed: Duration,
    }

    #[derive(Clone, Copy)]
    struct Span {
        call: Call,
        at: Option<&'static Location<'static>>,
        elapsed: Duration,
    }

    struct Step {
        clock: fn() -> Probe,
        depth: u32,
        total: Duration,
        spans: [Option<Span>; MAX_SPANS],
        len: usize,
    }

    impl Step {
        fn new(clock: fn() -> Probe) -> Step {
            Step {
                clock,
                depth: 0,
                total: Duration::ZERO,
                spans: [None; MAX_SPANS],
                len: 0,
            }
        }

        fn record(
            &mut self,
            call: Call,
            at: Option<&'static Location<'static>>,
            elapsed: Duration,
        ) {
            self.total = self.total.saturating_add(elapsed);
            for span in self.spans[..self.len].iter_mut().flatten() {
                if span.call == call && same_location(span.at, at) {
                    span.elapsed = span.elapsed.saturating_add(elapsed);
                    return;
                }
            }
            if self.len < MAX_SPANS {
                self.spans[self.len] = Some(Span { call, at, elapsed });
                self.len += 1;
            } else if let Some(min) = self.spans.iter_mut().flatten().min_by_key(|s| s.elapsed)
                && elapsed > min.elapsed
            {
                *min = Span { call, at, elapsed };
            }
        }

        fn finish(self) -> Option<BaliseWork> {
            let mut best: Option<Span> = None;
            for span in self.spans[..self.len].iter().flatten().copied() {
                if best.is_none_or(|current| span.elapsed > current.elapsed) {
                    best = Some(span);
                }
            }
            let dominant = best?;
            Some(BaliseWork {
                total: self.total,
                call: dominant.call,
                at: dominant.at,
                call_elapsed: dominant.elapsed,
            })
        }
    }

    fn same_location(
        a: Option<&'static Location<'static>>,
        b: Option<&'static Location<'static>>,
    ) -> bool {
        match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => a.file() == b.file() && a.line() == b.line(),
            _ => false,
        }
    }

    thread_local! {
        static STEP: RefCell<Option<Step>> = const { RefCell::new(None) };
    }

    /// Restores the previous `Step` even if `f` panics.
    struct Restore(Option<Step>);

    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = STEP.try_with(|cell| {
                *cell.borrow_mut() = self.0.take();
            });
        }
    }

    /// Runs `f` as one watched poll step using `clock`, returning its result and a summary of
    /// any Balise work entered during the step.
    pub fn poll_with<R>(clock: fn() -> Probe, f: impl FnOnce() -> R) -> (R, Option<BaliseWork>) {
        let previous = STEP.with(|cell| cell.borrow_mut().replace(Step::new(clock)));
        let mut restore = Restore(previous);
        let result = f();
        let finished = STEP.with(|cell| {
            let mut slot = cell.borrow_mut();
            std::mem::replace(&mut *slot, restore.0.take())
        });
        std::mem::forget(restore);
        (result, finished.and_then(Step::finish))
    }

    enum GuardState {
        Inactive,
        Nested,
        Outer(Probe),
    }

    /// Marks synchronous Balise work until dropped. `!Send` so it cannot cross an `.await`.
    pub struct Guard {
        call: Call,
        at: Option<&'static Location<'static>>,
        state: GuardState,
        _not_send: PhantomData<*const ()>,
    }

    /// Enters a Balise span for the duration of the returned [`Guard`].
    ///
    /// A no-op outside [`poll_with`]. Nested calls only bump depth so the outermost
    /// user-facing call and its location own the time.
    pub fn enter(call: Call, at: Option<&'static Location<'static>>) -> Guard {
        let state = STEP.with(|cell| {
            let mut slot = cell.borrow_mut();
            let Some(step) = slot.as_mut() else {
                return GuardState::Inactive;
            };
            let depth = step.depth;
            step.depth += 1;
            if depth == 0 {
                let clock = step.clock;
                drop(slot);
                GuardState::Outer(clock())
            } else {
                GuardState::Nested
            }
        });
        Guard {
            call,
            at,
            state,
            _not_send: PhantomData,
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            match self.state {
                GuardState::Inactive => {}
                GuardState::Nested => {
                    let _ = STEP.try_with(|cell| {
                        if let Some(step) = cell.borrow_mut().as_mut() {
                            step.depth = step.depth.saturating_sub(1);
                        }
                    });
                }
                GuardState::Outer(before) => {
                    let clock = STEP
                        .try_with(|cell| cell.borrow().as_ref().map(|step| step.clock))
                        .ok()
                        .flatten();
                    let Some(clock) = clock else {
                        return;
                    };
                    let after = clock();
                    let elapsed = held(&before, &after);
                    let _ = STEP.try_with(|cell| {
                        if let Some(step) = cell.borrow_mut().as_mut() {
                            step.depth = step.depth.saturating_sub(1);
                            step.record(self.call, self.at, elapsed);
                        }
                    });
                }
            }
        }
    }

    /// Zero-allocation future wrapper that enters a Balise span on each poll and drops it
    /// before returning `Poll::Pending` or `Poll::Ready`.
    pub struct WatchedFuture<F> {
        call: Call,
        at: Option<&'static Location<'static>>,
        future: F,
    }

    impl<F: Future> Future for WatchedFuture<F> {
        type Output = F::Output;

        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            let call = self.call;
            let at = self.at;
            let _guard = enter(call, at);
            // SAFETY: `future` is structurally pinned: `WatchedFuture` never moves `future`
            // out, has no `Drop` impl, and is `Unpin` only when `F: Unpin`.
            let future = unsafe { self.map_unchecked_mut(|this| &mut this.future) };
            future.poll(cx)
        }
    }

    /// Wraps `future` so each poll (never its `.await` wait time) is attributed to `call`.
    pub fn future<F: Future>(
        call: Call,
        at: Option<&'static Location<'static>>,
        future: F,
    ) -> WatchedFuture<F> {
        WatchedFuture { call, at, future }
    }

    #[cfg(test)]
    mod tests {
        use std::cell::Cell;
        use std::sync::atomic::{AtomicU64, Ordering};

        use super::*;

        thread_local! {
            static NOW_MS: Cell<u64> = const { Cell::new(0) };
            static BASE: Instant = Instant::now();
        }

        fn fake_clock() -> Probe {
            let ms = NOW_MS.with(Cell::get);
            let wall = BASE.with(|base| *base + Duration::from_millis(ms));
            Probe {
                wall,
                cpu: Duration::from_millis(ms),
                preempted: 0,
            }
        }

        fn advance(ms: u64) {
            NOW_MS.with(|now| now.set(now.get() + ms));
        }

        fn reset() {
            NOW_MS.with(|now| now.set(0));
        }

        #[track_caller]
        fn here() -> &'static Location<'static> {
            Location::caller()
        }

        #[test]
        fn enter_outside_poll_with_is_a_noop() {
            let _guard = enter(Call::Response, None);
            // No panic and no leaked TLS state.
            reset();
            let ((), work) = poll_with(fake_clock, || {});
            assert_eq!(work, None);
        }

        #[test]
        fn nested_enter_keeps_outermost_call_and_location_without_double_counting() {
            reset();
            let outer_at = here();
            let inner_at = here();
            let ((), work) = poll_with(fake_clock, || {
                let _outer = enter(Call::Method("Order", "create_many"), Some(outer_at));
                advance(4);
                {
                    let _inner = enter(Call::Named("Db::sql"), Some(inner_at));
                    advance(10);
                }
                advance(6);
            });
            let work = work.expect("work recorded");
            assert_eq!(work.total, Duration::from_millis(20));
            assert_eq!(work.call, Call::Method("Order", "create_many"));
            assert_eq!(work.at.unwrap().line(), outer_at.line());
            assert_eq!(work.call_elapsed, Duration::from_millis(20));
        }

        #[test]
        fn repeated_entries_of_same_call_aggregate_and_dominant_call_wins() {
            reset();
            let at_a = here();
            let at_b = here();
            let ((), work) = poll_with(fake_clock, || {
                {
                    let _g = enter(Call::Method("Order", "create_many"), Some(at_a));
                    advance(7);
                }
                {
                    let _g = enter(Call::Method("User", "get"), Some(at_b));
                    advance(10);
                }
                {
                    let _g = enter(Call::Method("Order", "create_many"), Some(at_a));
                    advance(8);
                }
            });
            let work = work.expect("work recorded");
            assert_eq!(work.total, Duration::from_millis(25));
            assert_eq!(work.call, Call::Method("Order", "create_many"));
            assert_eq!(work.at.unwrap().line(), at_a.line());
            assert_eq!(work.call_elapsed, Duration::from_millis(15));
        }

        #[test]
        fn panic_inside_poll_with_restores_tls_cleanly() {
            reset();
            let at = here();
            let outer = std::panic::catch_unwind(|| {
                poll_with(fake_clock, || {
                    let _outer_guard = enter(Call::Response, None);
                    advance(3);
                    let _ = std::panic::catch_unwind(|| {
                        poll_with(fake_clock, || {
                            let _g = enter(Call::Named("Db::sql"), Some(at));
                            advance(5);
                            panic!("boom");
                        });
                    });
                    advance(4);
                })
            });
            let ((), work) = outer.expect("outer poll survived inner panic");
            let work = work.expect("outer work recorded");
            assert_eq!(work.call, Call::Response);
            assert_eq!(work.total, Duration::from_millis(12));
            // TLS is completely empty again.
            STEP.with(|cell| assert!(cell.borrow().is_none()));
        }

        #[test]
        fn call_describe_formats_each_variant() {
            assert_eq!(
                Call::Method("Order", "create_many").describe(),
                "`Order::create_many`"
            );
            assert_eq!(
                Call::Method("Order", "query().all").describe(),
                "`Order::query().all`"
            );
            assert_eq!(Call::Named("Db::sql").describe(), "`Db::sql`");
            assert_eq!(
                Call::Body("my_app::orders::api::CreateOrder").describe(),
                "reading `Body<CreateOrder>`"
            );
            assert_eq!(
                Call::Query("my_app::orders::api::ListOrders").describe(),
                "reading `Query<ListOrders>`"
            );
            assert_eq!(Call::Response.describe(), "serializing the response");
        }

        #[test]
        fn in_application_filters_framework_and_absolute_paths() {
            assert!(in_application("src/orders/mod.rs"));
            assert!(in_application("crates/balise/tests/perf.rs"));
            assert!(!in_application("crates/balise-orm/src/write.rs"));
            assert!(!in_application("crates/balise-core/src/extract.rs"));
            assert!(!in_application(
                "/usr/local/cargo/registry/src/balise-orm/src/write.rs"
            ));
        }

        #[test]
        fn watched_future_does_not_count_time_spent_waiting_between_polls() {
            static POLLS: AtomicU64 = AtomicU64::new(0);
            struct YieldOnce(bool);
            impl Future for YieldOnce {
                type Output = ();
                fn poll(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
                    let count = POLLS.fetch_add(1, Ordering::Relaxed);
                    if !self.0 {
                        self.0 = true;
                        advance(2);
                        Poll::Pending
                    } else {
                        assert!(count >= 1);
                        advance(15);
                        Poll::Ready(())
                    }
                }
            }

            reset();
            let at = here();
            let mut fut = std::pin::pin!(future(
                Call::Method("Order", "create_many"),
                Some(at),
                YieldOnce(false),
            ));
            let mut cx = Context::from_waker(std::task::Waker::noop());
            let (poll1, work1) = poll_with(fake_clock, || fut.as_mut().poll(&mut cx));
            assert!(poll1.is_pending());
            assert_eq!(work1.unwrap().total, Duration::from_millis(2));

            // 100 ms elapse while the future is pending (waiting on I/O): not counted.
            advance(100);

            let (poll2, work2) = poll_with(fake_clock, || fut.as_mut().poll(&mut cx));
            assert!(poll2.is_ready());
            let work2 = work2.unwrap();
            assert_eq!(work2.total, Duration::from_millis(15));
            assert_eq!(work2.call, Call::Method("Order", "create_many"));
        }
    }
}

#[cfg(feature = "dev")]
pub use dev::{
    BaliseWork, Guard, Probe, WatchedFuture, enter, future, held, in_application, poll_with,
};

/// Zero-sized no-op guard in production builds.
#[cfg(not(feature = "dev"))]
pub struct Guard(());

/// No-op in production builds.
#[cfg(not(feature = "dev"))]
#[inline(always)]
pub fn enter(_call: Call, _at: Option<&'static Location<'static>>) -> Guard {
    Guard(())
}

/// No-op in production builds.
#[cfg(not(feature = "dev"))]
#[inline(always)]
pub fn future<F: Future>(_call: Call, _at: Option<&'static Location<'static>>, future: F) -> F {
    future
}
