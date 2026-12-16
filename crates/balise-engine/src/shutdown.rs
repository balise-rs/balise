//! Graceful shutdown: on `SIGTERM` or Ctrl-C, stop accepting, then wait for the requests and
//! tasks in progress, for `shutdown.timeout` at most.

use std::future::{Future, poll_fn};
use std::pin::pin;
use std::task::Poll;
use std::time::Duration;

use balise_core::error_codes::RUN0008;
use balise_core::event::{Event, Level};
use balise_core::text::format_duration;
use hyper::body::Incoming;
use hyper::server::conn::http1::UpgradeableConnection;
use hyper::service::HttpService;
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;
use tokio::sync::watch;

use crate::tasks::{REQUESTS, TASKS};

/// Whether the app is shutting down: set when it stops accepting requests.
static STOPPING: std::sync::LazyLock<watch::Sender<bool>> =
    std::sync::LazyLock::new(|| watch::Sender::new(false));

/// Whether the app is shutting down. A worker of an optional module stops taking work then.
pub fn stopping() -> bool {
    *STOPPING.borrow()
}

/// Returns once the app starts shutting down.
pub async fn stopped() {
    let mut watching = STOPPING.subscribe();
    let _ = watching.wait_for(|stop| *stop).await;
}

/// Resolves on `SIGTERM`, what orchestrators send, or on Ctrl-C. A signal that cannot be
/// listened to is ignored: the other one still works, and `SIGKILL` always does.
pub async fn signal() {
    let mut ctrl_c = pin!(tokio::signal::ctrl_c());
    let mut ctrl_c_works = true;
    #[cfg(unix)]
    let mut terminate =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
    poll_fn(|cx| {
        if ctrl_c_works && let Poll::Ready(result) = ctrl_c.as_mut().poll(cx) {
            match result {
                Ok(()) => return Poll::Ready(()),
                Err(_) => ctrl_c_works = false,
            }
        }
        #[cfg(unix)]
        if let Some(terminate) = terminate.as_mut()
            && terminate.poll_recv(cx).is_ready()
        {
            return Poll::Ready(());
        }
        Poll::Pending
    })
    .await
}

/// Serves `connection` until it ends, or once `stopping` says so, until its request in
/// progress is answered. A connection upgraded to another protocol ends here: what it
/// became is not waited for.
pub(crate) async fn graceful<S>(
    connection: UpgradeableConnection<TokioIo<TcpStream>, S>,
    mut stopping: watch::Receiver<bool>,
) -> hyper::Result<()>
where
    S: HttpService<Incoming, ResBody = crate::Body>,
    S::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let mut connection = pin!(connection);
    let mut stop = pin!(stopping.wait_for(|stop| *stop));
    let mut asked = false;
    poll_fn(|cx| {
        if !asked && stop.as_mut().poll(cx).is_ready() {
            asked = true;
            connection.as_mut().graceful_shutdown();
        }
        connection.as_mut().poll(cx)
    })
    .await
}

/// Waits for the connections, requests and tasks in progress, for `timeout` at most.
/// `connections` tells the connections to close: each holds one of its receivers.
pub(crate) async fn drain(timeout: Duration, connections: watch::Sender<bool>) {
    let (requests, tasks) = (REQUESTS.get(), TASKS.get());
    let message = match (requests, tasks) {
        (0, 0) => "Shutting down".to_string(),
        _ => format!(
            "Shutting down: {} and {} in progress",
            count(requests, "request"),
            count(tasks, "task")
        ),
    };
    Event::new(Level::Info, message).emit();
    STOPPING.send_replace(true);
    connections.send_replace(true);
    let finished = async {
        connections.closed().await;
        REQUESTS.idle().await;
        TASKS.idle().await;
    };
    match tokio::time::timeout(timeout, finished).await {
        Ok(()) => Event::new(Level::Info, "Stopped").emit(),
        Err(_) => Event::coded(
            Level::Warn,
            RUN0008,
            &[
                ("timeout", &format_duration(timeout)),
                ("requests", &REQUESTS.get().to_string()),
                ("tasks", &TASKS.get().to_string()),
            ],
        )
        .emit(),
    }
}

/// `1 request`, `3 tasks`.
fn count(n: usize, noun: &str) -> String {
    match n {
        1 => format!("1 {noun}"),
        n => format!("{n} {noun}s"),
    }
}
