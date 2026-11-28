//! The SSE transport of subscriptions: one response that never ends, which carries the
//! frames of every channel the connection subscribed to, each a `data:` line of JSON. What
//! WebSocket will share with it is in [`crate::subscriptions`] and `balise-realtime`.

use std::convert::Infallible;
use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::task::{Context, Poll};

use balise_core::error_codes::RT0004;
use balise_realtime::{Frame, Session};
use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::body::{Frame as BodyFrame, Incoming};
use hyper::{Request, Response};
use tokio::sync::mpsc;

use crate::{Body, Server, subscriptions};

/// How long a client waits before it connects again, as SSE tells it.
const RETRY_MS: u32 = 2000;

/// Subscribes to `channels` with the headers of `request`, then streams their frames until
/// the client leaves, the session closes (`RT0001`, `RT0004`), or the server stops.
pub async fn open(
    server: Arc<Server>,
    channels: Vec<String>,
    request: &Request<Incoming>,
) -> Response<Body> {
    let headers = subscriptions::headers(request);
    let (session, mut frames) = Session::new(server.realtime.buffer);
    // Closed with the session of its cookies, when it ends (`RT0006`).
    for tag in balise_core::registry::connection_tags(&headers) {
        session.tag(tag);
    }
    subscriptions::subscribe_all(&server, &session, &channels, &headers).await;
    let (body, out) = mpsc::channel::<Bytes>(16);
    let mut stopping = server.stopping.subscribe();
    tokio::spawn(async move {
        let mut heartbeat = tokio::time::interval(server.realtime.heartbeat);
        let mut recheck = tokio::time::interval(server.realtime.recheck);
        heartbeat.tick().await;
        recheck.tick().await;
        if body
            .send(Bytes::from(format!("retry: {RETRY_MS}\n\n")))
            .await
            .is_err()
        {
            return;
        }
        loop {
            let next = {
                let mut frame = pin!(frames.recv());
                let mut closed = pin!(session.closed());
                // It only ever becomes `true`.
                let mut stops = pin!(stopping.changed());
                let mut gone = pin!(body.closed());
                poll_fn(|cx| {
                    if let Poll::Ready(frame) = frame.as_mut().poll(cx) {
                        return Poll::Ready(Next::Frame(frame));
                    }
                    if let Poll::Ready(frame) = closed.as_mut().poll(cx) {
                        return Poll::Ready(Next::Closed(frame));
                    }
                    if stops.as_mut().poll(cx).is_ready() {
                        let message = RT0004.format_message(&[]);
                        let frame = Frame::Closed {
                            code: RT0004.code(),
                            message,
                        };
                        return Poll::Ready(Next::Closed(frame));
                    }
                    if gone.as_mut().poll(cx).is_ready() {
                        return Poll::Ready(Next::Gone);
                    }
                    if heartbeat.poll_tick(cx).is_ready() {
                        return Poll::Ready(Next::Heartbeat);
                    }
                    if recheck.poll_tick(cx).is_ready() {
                        return Poll::Ready(Next::Recheck);
                    }
                    Poll::Pending
                })
                .await
            };
            let chunk = match next {
                Next::Frame(Some(frame)) => data(&frame),
                Next::Frame(None) | Next::Gone => break,
                Next::Closed(frame) => {
                    let _ = body.send(data(&frame)).await;
                    break;
                }
                Next::Heartbeat => Bytes::from_static(b": \n\n"),
                Next::Recheck => {
                    subscriptions::recheck(&server, &session, &headers).await;
                    continue;
                }
            };
            if body.send(chunk).await.is_err() {
                break;
            }
        }
        // Dropped: its subscriptions end with it.
        drop(session);
    });
    let mut response = Response::new(Stream(out).boxed());
    let headers = response.headers_mut();
    for (name, value) in [
        ("content-type", "text/event-stream"),
        ("cache-control", "no-cache"),
        // Proxies such as nginx would hold the events back to send them together.
        ("x-accel-buffering", "no"),
    ] {
        headers.insert(name, hyper::header::HeaderValue::from_static(value));
    }
    response
}

/// What the session's task does next.
enum Next {
    Frame(Option<Frame>),
    Closed(Frame),
    Gone,
    Heartbeat,
    Recheck,
}

/// A frame as SSE writes it.
fn data(frame: &Frame) -> Bytes {
    Bytes::from(format!("data: {}\n\n", frame.to_json()))
}

/// A body sent as it comes: the frames of an SSE session, or a file read from the disk.
pub(crate) struct Stream(mpsc::Receiver<Bytes>);

impl Stream {
    /// The file at `path`, read on the blocking pool a chunk at a time, so that it is never
    /// held in memory. A read that fails ends the body early: the client sees a response
    /// shorter than its `content-length`, and drops it.
    pub(crate) fn from_file(path: std::path::PathBuf) -> Stream {
        let (chunks, out) = mpsc::channel(4);
        tokio::task::spawn_blocking(move || {
            use std::io::Read;
            let Ok(mut file) = std::fs::File::open(path) else {
                return;
            };
            loop {
                let mut chunk = vec![0; 64 * 1024];
                match file.read(&mut chunk) {
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        chunk.truncate(read);
                        // The client is gone.
                        if chunks.blocking_send(Bytes::from(chunk)).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Stream(out)
    }
}

impl hyper::body::Body for Stream {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<BodyFrame<Bytes>, Infallible>>> {
        self.0
            .poll_recv(cx)
            .map(|chunk| chunk.map(|bytes| Ok(BodyFrame::data(bytes))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_one_data_line() {
        let frame = Frame::Subscribed {
            channel: "/live".into(),
        };
        assert_eq!(
            data(&frame),
            Bytes::from("data: {\"channel\":\"/live\",\"subscribed\":true}\n\n")
        );
    }
}
