//! The hub: for each instance of a channel, the sessions subscribed to it; and the session of
//! one connection, whatever its transport, with its bounded buffer of frames.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use balise_core::error_codes::{ErrorCode, RT0001, RT0006};
use balise_core::event::{Event, Level};
use balise_core::json::{self, Value};
use tokio::sync::{Notify, mpsc};

/// What a session sends its client, whatever the transport: each one JSON object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// A channel is subscribed: its path, as the client gave it.
    Subscribed { channel: String },
    /// An event published on a channel: its path, the event as JSON, and its number: the
    /// process's epoch and a sequence number that only grows within it, which lets a client
    /// holding two connections for a moment drop an event it already has.
    Event {
        channel: String,
        event: Arc<str>,
        epoch: &'static str,
        seq: u64,
    },
    /// A channel is refused, or closed: its path, the status its handler answered, and its
    /// error as the API writes one.
    Refused {
        channel: String,
        status: u16,
        error: String,
    },
    /// The connection is closed, every channel with it: why.
    Closed { code: &'static str, message: String },
}

impl Frame {
    /// The frame as the client reads it: `{"channel":"/shops/shop_1/orders","event":{…}}`.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        let text = |key: &str, value: &str, out: &mut String| {
            json::write_string(out, key);
            out.push(':');
            json::write_string(out, value);
        };
        out.push('{');
        match self {
            Frame::Subscribed { channel } => {
                text("channel", channel, &mut out);
                out.push_str(",\"subscribed\":true");
            }
            Frame::Event {
                channel,
                event,
                epoch,
                seq,
            } => {
                text("channel", channel, &mut out);
                out.push_str(",\"event\":");
                out.push_str(event);
                out.push(',');
                text("epoch", epoch, &mut out);
                out.push_str(&format!(",\"seq\":{seq}"));
            }
            Frame::Refused {
                channel,
                status,
                error,
            } => {
                text("channel", channel, &mut out);
                out.push_str(&format!(",\"status\":{status},\"error\":"));
                out.push_str(error);
            }
            Frame::Closed { code, message } => {
                out.push_str("\"closed\":{");
                text("code", code, &mut out);
                out.push(',');
                text("message", message, &mut out);
                out.push('}');
            }
        }
        out.push('}');
        out
    }
}

/// A session subscribed to an instance of a channel, under the path its client gave.
struct Subscriber {
    session: Arc<Inner>,
    channel: String,
}

/// By instance of a channel, its subscribers.
static HUB: LazyLock<Mutex<HashMap<String, Vec<Subscriber>>>> = LazyLock::new(Default::default);

/// By what an optional module knows a connection by (the `auth` module, its session), the
/// sessions of those connections.
static TAGGED: LazyLock<Mutex<HashMap<String, Vec<Arc<Inner>>>>> = LazyLock::new(Default::default);

static NEXT: AtomicU64 = AtomicU64::new(1);

/// The sequence number of the next event: one for the process, so that within an epoch the
/// events of a channel are numbered in the order they are delivered.
static SEQ: AtomicU64 = AtomicU64::new(1);

/// Names this run of the process: a restart numbers events from 1 again, which a client
/// tells from the epoch and never takes for events it already has.
pub fn epoch() -> &'static str {
    static EPOCH: LazyLock<String> = LazyLock::new(|| {
        use std::hash::{BuildHasher, Hasher};
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u64(now);
        hasher.write_u32(std::process::id());
        format!("{:016x}", hasher.finish())
    });
    EPOCH.as_str()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Hands `json` to each session subscribed to the instance `key`. A session whose buffer is
/// full is closed: its client is too slow (`RT0001`).
pub fn publish(key: &str, json: String) {
    let event: Arc<str> = Arc::from(json);
    let mut slow: Vec<Arc<Inner>> = Vec::new();
    {
        // The number is taken and the frames queued under the lock, so that two events
        // of a channel reach every session in the order of their numbers.
        let hub = lock(&HUB);
        let Some(subscribers) = hub.get(key) else {
            return;
        };
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        for subscriber in subscribers {
            let frame = Frame::Event {
                channel: subscriber.channel.clone(),
                event: event.clone(),
                epoch: epoch(),
                seq,
            };
            if let Err(mpsc::error::TrySendError::Full(_)) =
                subscriber.session.sender.try_send(frame)
            {
                slow.push(subscriber.session.clone());
            }
        }
    }
    // Closing takes the lock again.
    for session in slow {
        let buffer = format!("{} events", session.buffer);
        Event::coded(Level::Warn, RT0001, &[("buffer", &buffer)]).emit();
        session.close(RT0001, RT0001.format_message(&[("buffer", &buffer)]));
    }
}

/// Closes the sessions of the connections known by `tag`: their session ended (`RT0006`).
pub fn close_tagged(tag: &str) {
    let sessions = lock(&TAGGED).remove(tag).unwrap_or_default();
    for session in sessions {
        session.close(RT0006, RT0006.format_message(&[]));
    }
}

struct Inner {
    id: u64,
    buffer: usize,
    sender: mpsc::Sender<Frame>,
    /// Why it closed, once it did.
    closed: Mutex<Option<Frame>>,
    closing: Notify,
}

impl Inner {
    /// Stops its subscriptions, and tells its transport why.
    fn close(&self, code: &'static ErrorCode, message: String) {
        let mut closed = lock(&self.closed);
        if closed.is_some() {
            return;
        }
        *closed = Some(Frame::Closed {
            code: code.code(),
            message,
        });
        drop(closed);
        unsubscribe(self.id, None);
        self.closing.notify_one();
    }
}

/// Removes the subscriptions of session `id`: all of them, or that to `channel`.
fn unsubscribe(id: u64, channel: Option<&str>) {
    let mut hub = lock(&HUB);
    hub.retain(|_, subscribers| {
        subscribers.retain(|s| s.session.id != id || channel.is_some_and(|c| s.channel != c));
        !subscribers.is_empty()
    });
}

/// The frames of a session, in order, for its transport to send.
pub struct Frames(mpsc::Receiver<Frame>);

impl Frames {
    /// The next frame; `None` once the session is gone.
    pub async fn recv(&mut self) -> Option<Frame> {
        self.0.recv().await
    }

    /// The next frame, waiting `wait` at most: `None` when none came.
    pub async fn within(&mut self, wait: std::time::Duration) -> Option<Frame> {
        tokio::time::timeout(wait, self.0.recv())
            .await
            .ok()
            .flatten()
    }

    #[cfg(test)]
    fn try_recv(&mut self) -> Result<Frame, mpsc::error::TryRecvError> {
        self.0.try_recv()
    }
}

/// The subscriptions of one connection, whatever its transport: it receives the frames of
/// its channels in the [`Frames`] it is created with, at most `buffer` waiting.
pub struct Session {
    inner: Arc<Inner>,
    /// Its channels: the path its client gave, and the instance.
    channels: Mutex<Vec<(String, String)>>,
}

impl Session {
    pub fn new(buffer: usize) -> (Session, Frames) {
        let buffer = buffer.max(1);
        let (sender, receiver) = mpsc::channel(buffer);
        let inner = Arc::new(Inner {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            buffer,
            sender,
            closed: Mutex::new(None),
            closing: Notify::new(),
        });
        let session = Session {
            inner,
            channels: Mutex::new(Vec::new()),
        };
        (session, Frames(receiver))
    }

    /// Subscribes to the instance `key`, as `channel`: the path its client gave.
    pub fn subscribe(&self, key: String, channel: String) {
        if lock(&self.inner.closed).is_some() {
            return;
        }
        lock(&HUB).entry(key.clone()).or_default().push(Subscriber {
            session: self.inner.clone(),
            channel: channel.clone(),
        });
        lock(&self.channels).push((channel.clone(), key));
        let _ = self.inner.sender.try_send(Frame::Subscribed { channel });
    }

    /// Knows its connection by `tag` too: [`close_tagged`] closes it.
    pub fn tag(&self, tag: String) {
        lock(&TAGGED)
            .entry(tag)
            .or_default()
            .push(self.inner.clone());
    }

    /// Refuses `channel`, or closes it when it was subscribed: with the status and the error
    /// its handler answered.
    pub fn refuse(&self, channel: &str, status: u16, error: String) {
        unsubscribe(self.inner.id, Some(channel));
        lock(&self.channels).retain(|(c, _)| c != channel);
        let _ = self.inner.sender.try_send(Frame::Refused {
            channel: channel.to_string(),
            status,
            error,
        });
    }

    /// The paths of its channels, as its client gave them.
    pub fn channels(&self) -> Vec<String> {
        lock(&self.channels)
            .iter()
            .map(|(c, _)| c.clone())
            .collect()
    }

    /// Resolves once it is closed, with the frame that says why.
    pub async fn closed(&self) -> Frame {
        loop {
            let notified = self.inner.closing.notified();
            if let Some(frame) = lock(&self.inner.closed).clone() {
                return frame;
            }
            notified.await;
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsubscribe(self.inner.id, None);
        let id = self.inner.id;
        lock(&TAGGED).retain(|_, sessions| {
            sessions.retain(|session| session.id != id);
            !sessions.is_empty()
        });
    }
}

/// The error object of an error response's body, `{"error":{…}}`: what a refused channel
/// carries.
pub fn error_of(body: &[u8]) -> String {
    let error = json::parse(body)
        .ok()
        .and_then(|value| match value {
            Value::Object(fields) => fields
                .into_iter()
                .find(|(k, _)| k == "error")
                .map(|(_, v)| v),
            _ => None,
        })
        .unwrap_or(Value::Null);
    let mut out = String::new();
    json::write_value(&mut out, &error);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_sessions_of_a_tag_are_closed_together() {
        let (one, _first) = Session::new(4);
        let (other, _second) = Session::new(4);
        one.tag("session-a".into());
        other.tag("session-b".into());
        close_tagged("session-a");
        assert_eq!(
            one.closed().await.to_json(),
            r#"{"closed":{"code":"RT0006","message":"The session of this connection ended: its subscriptions are closed"}}"#
        );
        assert!(lock(&other.inner.closed).is_none());
        drop(other);
        assert!(lock(&TAGGED).get("session-b").is_none());
    }

    #[tokio::test]
    async fn an_event_reaches_the_sessions_of_its_instance_only() {
        let (one, mut first) = Session::new(4);
        let (other, mut second) = Session::new(4);
        one.subscribe("/a\0x".into(), "/a/x".into());
        other.subscribe("/a\0y".into(), "/a/y".into());
        assert_eq!(
            first.recv().await,
            Some(Frame::Subscribed {
                channel: "/a/x".into()
            })
        );
        assert!(second.recv().await.is_some());
        publish("/a\0x", "{\"n\":1}".into());
        let frame = first.recv().await.unwrap();
        let Frame::Event { seq, .. } = frame else {
            panic!("{frame:?}")
        };
        assert_eq!(
            frame.to_json(),
            format!(
                r#"{{"channel":"/a/x","event":{{"n":1}},"epoch":"{}","seq":{seq}}}"#,
                epoch()
            )
        );
        assert!(second.try_recv().is_err());
        drop(one);
        publish("/a\0x", "{}".into());
        assert!(lock(&HUB).get("/a\0x").is_none());
    }

    #[tokio::test]
    async fn a_session_too_slow_is_closed() {
        let (session, _frames) = Session::new(2);
        session.subscribe("/slow".into(), "/slow".into());
        for n in 0..3 {
            publish("/slow", n.to_string());
        }
        let frame = session.closed().await;
        assert!(
            frame
                .to_json()
                .starts_with(r#"{"closed":{"code":"RT0001","message":"A client did not read"#),
            "{frame:?}"
        );
        assert!(lock(&HUB).get("/slow").is_none());
    }

    #[tokio::test]
    async fn a_refused_channel_carries_its_error() {
        let (session, mut frames) = Session::new(4);
        let error = error_of(br#"{"error":{"code":"HTTP0010","message":"no"}}"#);
        session.refuse("/b", 404, error);
        assert_eq!(
            frames.recv().await.unwrap().to_json(),
            r#"{"channel":"/b","status":404,"error":{"code":"HTTP0010","message":"no"}}"#
        );
    }

    #[tokio::test]
    async fn events_of_a_channel_are_numbered_in_the_order_they_come() {
        let (one, mut first) = Session::new(512);
        let (two, mut second) = Session::new(512);
        one.subscribe("/n".into(), "/n".into());
        two.subscribe("/n".into(), "/n".into());
        let publishers: Vec<_> = (0..4)
            .map(|_| {
                std::thread::spawn(|| {
                    for n in 0..50 {
                        publish("/n", n.to_string());
                    }
                })
            })
            .collect();
        for publisher in publishers {
            publisher.join().unwrap();
        }
        let mut seen = Vec::new();
        for frames in [&mut first, &mut second] {
            let mut numbers = Vec::new();
            while let Ok(frame) = frames.try_recv() {
                if let Frame::Event { epoch: e, seq, .. } = frame {
                    assert_eq!(e, epoch());
                    numbers.push(seq);
                }
            }
            assert_eq!(numbers.len(), 200);
            assert!(numbers.windows(2).all(|w| w[0] < w[1]), "{numbers:?}");
            seen.push(numbers);
        }
        // Two sessions of the same channel get an event under the same number.
        assert_eq!(seen[0], seen[1]);
    }
}
