//! Work deferred until what asks for it succeeds: a request, once its response is not an
//! error (its transaction committed), or a task, once it returns `Ok`; dropped when it
//! fails. Outside both, done at once. The `mail` module sends this way without a database,
//! and wakes its worker once the outbox is committed.

use std::cell::RefCell;
use std::future::Future;

type Work = Box<dyn FnOnce() + Send>;

tokio::task_local! {
    static PENDING: RefCell<Vec<Work>>;
}

/// Runs `future`, keeping the work it defers; does it once `future` ends, when `kept` says
/// its result succeeded, and drops it otherwise.
pub async fn scoped<T>(future: impl Future<Output = T>, kept: impl FnOnce(&T) -> bool) -> T {
    let (result, pending) = PENDING
        .scope(RefCell::new(Vec::new()), async {
            let result = future.await;
            let pending = PENDING.with(|pending| std::mem::take(&mut *pending.borrow_mut()));
            (result, pending)
        })
        .await;
    if kept(&result) {
        for work in pending {
            work();
        }
    }
    result
}

/// Whether a request or a task is running, which defers what it asks to do: `false` outside
/// of both, where `on_success` does its work at once.
pub fn deferring() -> bool {
    PENDING.try_with(|_| ()).is_ok()
}

/// Does `work` once the request or task running succeeds; outside both, at once.
pub fn on_success(work: impl FnOnce() + Send + 'static) {
    let mut work: Option<Work> = Some(Box::new(work));
    let _ = PENDING.try_with(|pending| pending.borrow_mut().extend(work.take()));
    if let Some(work) = work {
        work();
    }
}

/// What runs apart from whoever asked for it, and is counted: without the `orm` module, a
/// mail sent from memory, a file removed.
static DETACHED: std::sync::LazyLock<tokio::sync::watch::Sender<usize>> =
    std::sync::LazyLock::new(|| tokio::sync::watch::Sender::new(0));

/// Counts one more detached, until dropped.
struct Detached;

impl Drop for Detached {
    fn drop(&mut self) {
        DETACHED.send_modify(|running| *running -= 1);
    }
}

/// Runs `work` in a task of its own, which [`detached_done`] waits for: a command of the
/// app's binary would otherwise exit before it has run.
pub fn detach(work: impl Future<Output = ()> + Send + 'static) {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    DETACHED.send_modify(|running| *running += 1);
    let counted = Detached;
    runtime.spawn(async move {
        let _counted = counted;
        work.await;
    });
}

/// Returns once everything [`detach`]ed is done.
pub async fn detached_done() {
    let _ = DETACHED.subscribe().wait_for(|running| *running == 0).await;
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    #[tokio::test]
    async fn work_is_done_once_its_future_succeeds_only() {
        let done = Arc::new(AtomicU32::new(0));
        let add = |done: &Arc<AtomicU32>| {
            let done = done.clone();
            move || {
                done.fetch_add(1, Ordering::SeqCst);
            }
        };
        let deferred = add(&done);
        scoped(
            async {
                on_success(deferred);
                assert_eq!(done.load(Ordering::SeqCst), 0);
                Ok::<(), ()>(())
            },
            Result::is_ok,
        )
        .await
        .unwrap();
        assert_eq!(done.load(Ordering::SeqCst), 1);
        let dropped = add(&done);
        let _ = scoped(
            async {
                on_success(dropped);
                Err::<(), ()>(())
            },
            Result::is_ok,
        )
        .await;
        assert_eq!(done.load(Ordering::SeqCst), 1);
        on_success(add(&done));
        assert_eq!(done.load(Ordering::SeqCst), 2, "outside a scope, at once");
    }
}
