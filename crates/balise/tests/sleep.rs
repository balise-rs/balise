//! `balise::sleep` waits without a thread, in a task or anywhere else.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[tokio::test]
async fn sleep_waits_at_least_the_duration() {
    let start = Instant::now();
    balise::sleep(Duration::from_millis(50)).await;
    assert!(start.elapsed() >= Duration::from_millis(50));
}

#[tokio::test]
async fn a_task_can_sleep_before_it_acts() {
    let done = Arc::new(AtomicBool::new(false));
    let flag = done.clone();
    let start = Instant::now();
    balise::spawn(async move || {
        balise::sleep(Duration::from_millis(30)).await;
        flag.store(true, Ordering::SeqCst);
        Ok(())
    });
    // The task sleeps first, so it has not acted yet.
    assert!(!done.load(Ordering::SeqCst));
    // A loaded machine may be slow to run it: wait for it, with a generous deadline.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done.load(Ordering::SeqCst) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(done.load(Ordering::SeqCst), "the task never ran");
    assert!(start.elapsed() >= Duration::from_millis(30));
}
