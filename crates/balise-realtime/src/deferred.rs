//! Publishing deferred until what publishes succeeds: a request, once its response is not an
//! error (its transaction committed), or a task, once it returns `Ok`. Outside both, an
//! event is published at once.

use std::cell::RefCell;
use std::future::Future;

tokio::task_local! {
    static PENDING: RefCell<Vec<(String, String)>>;
}

/// Runs `future`, keeping what it publishes; publishes it once it ends, when `kept` says
/// its result succeeded, and drops it otherwise.
pub async fn deferred<T>(future: impl Future<Output = T>, kept: impl FnOnce(&T) -> bool) -> T {
    let (result, pending) = PENDING
        .scope(RefCell::new(Vec::new()), async {
            let result = future.await;
            let pending = PENDING.with(|pending| std::mem::take(&mut *pending.borrow_mut()));
            (result, pending)
        })
        .await;
    if kept(&result) {
        for (key, json) in pending {
            crate::hub::publish(&key, json);
        }
    }
    result
}

/// Publishes `json` on `key`, at the end of the request or task it is published in.
pub(crate) fn publish(key: String, json: String) {
    let mut event = Some((key, json));
    let _ = PENDING.try_with(|pending| pending.borrow_mut().extend(event.take()));
    if let Some((key, json)) = event {
        crate::hub::publish(&key, json);
    }
}
