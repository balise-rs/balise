//! The hub: for each instance of a channel, the sessions subscribed to it; and the session of
//! one connection, whatever its transport, with its bounded buffer of frames. An instance fed
//! by a source runs it while it has subscribers.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use balise_core::error_codes::{ErrorCode, RT0001, RT0006};
use balise_core::event::{Event, Level};
use balise_core::json::{self, Value};
use tokio::runtime;
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::JoinHandle;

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

/// An instance of a channel: its subscribers, and its source while it runs.
#[derive(Default)]
struct Instance {
    subscribers: Vec<Subscriber>,
    source: Option<Running>,
}

/// A source running.
struct Running {
    id: u64,
    /// The path its first subscriber gave.
    path: String,
    /// The runtime it runs on, which also runs its linger.
    runtime: runtime::Handle,
    task: JoinHandle<()>,
    linger_for: Duration,
    /// Once nobody is left: the timer that stops it, and its number.
    linger: Option<(u64, JoinHandle<()>)>,
}

#[derive(Default)]
struct Hub {
    instances: HashMap<String, Instance>,
    /// The sources stopped that may not be gone yet, with their runtime.
    ending: Vec<(runtime::Id, JoinHandle<()>)>,
}

impl Hub {
    /// Cancels the source of `key`, and keeps it until it is gone.
    fn stop(&mut self, key: &str) {
        let Some(running) = (self.instances.get_mut(key)).and_then(|i| i.source.take()) else {
            return;
        };
        if let Some((_, timer)) = running.linger {
            timer.abort();
        }
        running.task.abort();
        self.ending.retain(|(_, task)| !task.is_finished());
        self.ending.push((running.runtime.id(), running.task));
    }

    fn forget_empty(&mut self) {
        self.instances
            .retain(|_, i| !i.subscribers.is_empty() || i.source.is_some());
    }
}

/// By instance of a channel, its subscribers and its source.
static HUB: LazyLock<Mutex<Hub>> = LazyLock::new(Default::default);

/// The runtimes of tests, whose instances are their own.
static ISOLATED: LazyLock<Mutex<HashSet<runtime::Id>>> = LazyLock::new(Default::default);

/// Keeps the instances of `runtime` apart from any other's: tests run side by side in one
/// process, each with its database, and would otherwise share a source.
#[doc(hidden)]
pub fn isolate(runtime: &runtime::Handle) {
    lock(&ISOLATED).insert(runtime.id());
}

/// The prefix of the keys of an isolated runtime.
fn prefix() -> Option<String> {
    let id = runtime::Handle::try_current().ok()?.id();
    lock(&ISOLATED).contains(&id).then(|| format!("{id}\0\0"))
}

fn isolated(key: &str) -> String {
    match prefix() {
        Some(prefix) => prefix + key,
        None => key.to_string(),
    }
}

/// Why a source ended, as each of its subscribers is told.
#[doc(hidden)]
pub struct Ending {
    pub status: u16,
    /// Its error, as the API writes one.
    pub error: String,
}

/// The source of an instance, ready to run if none runs yet.
#[doc(hidden)]
pub struct Feed {
    pub work: Pin<Box<dyn Future<Output = Ending> + Send>>,
    /// How long it runs on once its last subscriber has left.
    pub linger: Duration,
    /// Whether its server is stopping: no source starts then.
    pub stopping: watch::Receiver<bool>,
}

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
    let key = isolated(key);
    let event: Arc<str> = Arc::from(json);
    let mut slow: Vec<Arc<Inner>> = Vec::new();
    {
        // The number is taken and the frames queued under the lock, so that two events
        // of a channel reach every session in the order of their numbers.
        let hub = lock(&HUB);
        let Some(instance) = hub.instances.get(&key) else {
            return;
        };
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        for subscriber in &instance.subscribers {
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
    slow.into_iter().for_each(close_slow);
}

fn close_slow(session: Arc<Inner>) {
    let buffer = format!("{} events", session.buffer);
    Event::coded(Level::Warn, RT0001, &[("buffer", &buffer)]).emit();
    session.close(RT0001, RT0001.format_message(&[("buffer", &buffer)]));
}

/// The source `id` of the instance `key` ended by itself: its subscribers are told why.
fn ended(key: &str, id: u64, ending: Ending) {
    let mut slow: Vec<Arc<Inner>> = Vec::new();
    {
        let mut hub = lock(&HUB);
        let current =
            (hub.instances.get(key)).is_some_and(|i| i.source.as_ref().is_some_and(|s| s.id == id));
        if !current {
            return;
        }
        let Some(instance) = hub.instances.remove(key) else {
            return;
        };
        if let Some((_, timer)) = instance.source.and_then(|s| s.linger) {
            timer.abort();
        }
        for subscriber in instance.subscribers {
            lock(&subscriber.session.channels).retain(|(c, _)| *c != subscriber.channel);
            let frame = Frame::Refused {
                channel: subscriber.channel,
                status: ending.status,
                error: ending.error.clone(),
            };
            if let Err(mpsc::error::TrySendError::Full(_)) =
                subscriber.session.sender.try_send(frame)
            {
                slow.push(subscriber.session);
            }
        }
    }
    slow.into_iter().for_each(close_slow);
}

/// The linger `timer` of the source `id` of `key` is over: it stops, unless someone came back.
fn expire(key: &str, id: u64, timer: u64) {
    let mut hub = lock(&HUB);
    let due = hub.instances.get(key).is_some_and(|i| {
        i.subscribers.is_empty()
            && i.source
                .as_ref()
                .is_some_and(|s| s.id == id && s.linger.as_ref().is_some_and(|l| l.0 == timer))
    });
    if due {
        hub.stop(key);
        hub.forget_empty();
    }
}

/// The paths of the channels whose source runs, those of this test in a test.
#[doc(hidden)]
pub fn sources() -> Vec<String> {
    let prefix = prefix();
    let hub = lock(&HUB);
    let mut paths: Vec<String> = hub
        .instances
        .iter()
        .filter(|(key, _)| prefix.as_ref().is_none_or(|p| key.starts_with(p)))
        .filter_map(|(_, instance)| instance.source.as_ref())
        .map(|source| source.path.clone())
        .collect();
    paths.sort();
    paths
}

/// Stops every source of this runtime, and returns once they are gone: the app stops.
#[doc(hidden)]
pub async fn stop_sources() {
    let Ok(current) = runtime::Handle::try_current() else {
        return;
    };
    {
        let mut hub = lock(&HUB);
        let keys: Vec<String> = hub
            .instances
            .iter()
            .filter(|(_, i)| (i.source.as_ref()).is_some_and(|s| s.runtime.id() == current.id()))
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            hub.stop(&key);
        }
        hub.forget_empty();
    }
    stopped_sources().await;
}

/// Returns once the sources of this runtime that were stopped are gone.
#[doc(hidden)]
pub async fn stopped_sources() {
    let Ok(current) = runtime::Handle::try_current() else {
        return;
    };
    let ending: Vec<JoinHandle<()>> = {
        let mut hub = lock(&HUB);
        let (ours, others) = std::mem::take(&mut hub.ending)
            .into_iter()
            .partition(|(id, _)| *id == current.id());
        hub.ending = others;
        let ours: Vec<(runtime::Id, JoinHandle<()>)> = ours;
        ours.into_iter().map(|(_, task)| task).collect()
    };
    for task in ending {
        // Cancelled, or ended just before.
        let _ = task.await;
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
    /// Its channels: the path its client gave, and the instance. Locked after the hub only.
    channels: Mutex<Vec<(String, String)>>,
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
        unsubscribe(self.id, None, true);
        self.closing.notify_one();
    }
}

/// Removes the subscriptions of session `id`: all of them, or that to `channel`. A source
/// left without any subscriber is stopped after its linger when `linger`, else at once.
fn unsubscribe(id: u64, channel: Option<&str>, linger: bool) {
    let mut hub = lock(&HUB);
    let mut stopped = Vec::new();
    for (key, instance) in &mut hub.instances {
        let before = instance.subscribers.len();
        instance
            .subscribers
            .retain(|s| s.session.id != id || channel.is_some_and(|c| s.channel != c));
        if before == instance.subscribers.len() || !instance.subscribers.is_empty() {
            continue;
        }
        let Some(source) = &mut instance.source else {
            continue;
        };
        if !linger || source.linger_for.is_zero() {
            stopped.push(key.clone());
            continue;
        }
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let (key, id, wait) = (key.clone(), source.id, source.linger_for);
        // Its end is counted from now, not from when the timer first runs.
        let end = tokio::time::Instant::now() + wait;
        let timer = source.runtime.spawn(async move {
            tokio::time::sleep_until(end).await;
            expire(&key, id, number);
        });
        if let Some((_, old)) = source.linger.replace((number, timer)) {
            old.abort();
        }
    }
    for key in stopped {
        hub.stop(&key);
    }
    hub.forget_empty();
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
            channels: Mutex::new(Vec::new()),
        });
        let session = Session { inner };
        (session, Frames(receiver))
    }

    /// Subscribes to the instance `key`, as `channel`: the path its client gave.
    pub fn subscribe(&self, key: String, channel: String) {
        self.join(key, channel, None);
    }

    /// The same, for an instance fed by a source, which starts if none runs.
    #[doc(hidden)]
    pub fn subscribe_fed(&self, key: String, channel: String, feed: Feed) {
        self.join(key, channel, Some(feed));
    }

    fn join(&self, key: String, channel: String, feed: Option<Feed>) {
        let key = isolated(&key);
        // Dropped once the lock is released when it does not start.
        let mut feed = feed;
        let mut hub = lock(&HUB);
        // Read under the lock: a session closed after this unsubscribes after it.
        if lock(&self.inner.closed).is_some() {
            return;
        }
        // Queued before the source starts: its events come after.
        let _ = self.inner.sender.try_send(Frame::Subscribed {
            channel: channel.clone(),
        });
        lock(&self.inner.channels).push((channel.clone(), key.clone()));
        let instance = hub.instances.entry(key.clone()).or_default();
        instance.subscribers.push(Subscriber {
            session: self.inner.clone(),
            channel: channel.clone(),
        });
        match &mut instance.source {
            Some(running) => {
                if let Some((_, timer)) = running.linger.take() {
                    timer.abort();
                }
            }
            None => {
                if let Some(feed) = feed.take_if(|feed| !*feed.stopping.borrow()) {
                    let id = NEXT.fetch_add(1, Ordering::Relaxed);
                    let runtime = runtime::Handle::current();
                    let work = feed.work;
                    let task = runtime.spawn(async move {
                        let ending = work.await;
                        ended(&key, id, ending);
                    });
                    instance.source = Some(Running {
                        id,
                        path: channel,
                        runtime,
                        task,
                        linger_for: feed.linger,
                        linger: None,
                    });
                }
            }
        }
        drop(hub);
    }

    /// Leaves every channel: a source left without any subscriber is stopped at once, and
    /// gone when this returns.
    #[doc(hidden)]
    pub async fn leave(&self) {
        unsubscribe(self.inner.id, None, false);
        lock(&self.inner.channels).clear();
        stopped_sources().await;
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
        unsubscribe(self.inner.id, Some(channel), true);
        lock(&self.inner.channels).retain(|(c, _)| c != channel);
        let _ = self.inner.sender.try_send(Frame::Refused {
            channel: channel.to_string(),
            status,
            error,
        });
    }

    /// The paths of its channels, as its client gave them.
    pub fn channels(&self) -> Vec<String> {
        lock(&self.inner.channels)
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
        unsubscribe(self.inner.id, None, true);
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
        assert!(!lock(&HUB).instances.contains_key("/a\0x"));
    }

    /// What a test sees of the sources it feeds a hub with.
    #[derive(Default)]
    struct Sources {
        started: AtomicU64,
        running: AtomicU64,
        /// Ends the source that waits for it.
        end: Notify,
    }

    struct Alive(Arc<Sources>);

    impl Drop for Alive {
        fn drop(&mut self) {
            self.0.running.fetch_sub(1, Ordering::SeqCst);
        }
    }

    const LINGER: Duration = Duration::from_secs(10);
    const TICK: Duration = Duration::from_millis(1);

    impl Sources {
        fn feed(self: &Arc<Sources>, stopping: &watch::Sender<bool>) -> Feed {
            let sources = self.clone();
            Feed {
                work: Box::pin(async move {
                    sources.started.fetch_add(1, Ordering::SeqCst);
                    sources.running.fetch_add(1, Ordering::SeqCst);
                    let _alive = Alive(sources.clone());
                    sources.end.notified().await;
                    Ending {
                        status: 410,
                        error: "null".into(),
                    }
                }),
                linger: LINGER,
                stopping: stopping.subscribe(),
            }
        }

        /// A session subscribed to the fed instance `key`, and what it received so far.
        async fn join(
            self: &Arc<Sources>,
            key: &str,
            stopping: &watch::Sender<bool>,
        ) -> (Session, Frames) {
            let (session, frames) = Session::new(8);
            session.subscribe_fed(key.into(), key.into(), self.feed(stopping));
            settle().await;
            (session, frames)
        }

        fn counts(&self) -> (u64, u64) {
            let started = self.started.load(Ordering::SeqCst);
            (started, self.running.load(Ordering::SeqCst))
        }
    }

    /// Lets the tasks ready to run do so, without moving the clock.
    async fn settle() {
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }

    async fn wait(duration: Duration) {
        tokio::time::sleep(duration).await;
        settle().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_source_runs_from_the_first_subscriber_to_the_end_of_the_linger() {
        let sources = Arc::new(Sources::default());
        let stopping = watch::Sender::new(false);
        let one = sources.join("/fed/linger", &stopping).await;
        let two = sources.join("/fed/linger", &stopping).await;
        assert_eq!(sources.counts(), (1, 1));
        drop(one);
        wait(LINGER * 2).await;
        assert_eq!(sources.counts(), (1, 1), "one subscriber is left");
        drop(two);
        wait(LINGER - TICK).await;
        assert_eq!(sources.counts(), (1, 1));
        wait(TICK * 2).await;
        assert_eq!(sources.counts(), (1, 0));
        assert!(!lock(&HUB).instances.contains_key("/fed/linger"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_subscriber_that_comes_as_the_last_one_leaves_keeps_the_source() {
        let sources = Arc::new(Sources::default());
        let stopping = watch::Sender::new(false);
        let one = sources.join("/fed/swap", &stopping).await;
        drop(one);
        // Before the timer even ran.
        let two = sources.join("/fed/swap", &stopping).await;
        wait(LINGER * 2).await;
        assert_eq!(sources.counts(), (1, 1));
        drop(two);
        wait(LINGER - TICK).await;
        let three = sources.join("/fed/swap", &stopping).await;
        wait(LINGER * 2).await;
        assert_eq!(sources.counts(), (1, 1));
        drop(three);
        // The linger counts from the last one that left.
        wait(LINGER - TICK).await;
        assert_eq!(sources.counts(), (1, 1));
        wait(TICK * 2).await;
        assert_eq!(sources.counts(), (1, 0));
    }

    #[tokio::test(start_paused = true)]
    async fn a_subscription_as_the_linger_ends_has_one_source() {
        let sources = Arc::new(Sources::default());
        let stopping = watch::Sender::new(false);
        drop(sources.join("/fed/edge", &stopping).await);
        tokio::time::sleep(LINGER).await;
        // The timer and this subscription are due at the same instant: whichever goes
        // first, the subscriber has a source, and only one runs.
        let _two = sources.join("/fed/edge", &stopping).await;
        wait(LINGER * 2).await;
        assert_eq!(sources.counts().1, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_source_that_ends_tells_each_subscriber_and_the_next_starts_another() {
        let sources = Arc::new(Sources::default());
        let stopping = watch::Sender::new(false);
        let (one, mut first) = sources.join("/fed/end", &stopping).await;
        sources.end.notify_one();
        // It ends while another subscribes, before the hub has heard of it.
        let (two, mut second) = Session::new(8);
        two.subscribe_fed(
            "/fed/end".into(),
            "/fed/end".into(),
            sources.feed(&stopping),
        );
        settle().await;
        for (session, frames) in [(&one, &mut first), (&two, &mut second)] {
            assert!(matches!(frames.try_recv(), Ok(Frame::Subscribed { .. })));
            assert!(matches!(
                frames.try_recv(),
                Ok(Frame::Refused { status: 410, .. })
            ));
            assert!(session.channels().is_empty());
        }
        assert_eq!(sources.counts(), (1, 0));
        let _three = sources.join("/fed/end", &stopping).await;
        assert_eq!(sources.counts(), (2, 1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_during_the_linger_leaves_no_source_and_starts_none() {
        let sources = Arc::new(Sources::default());
        let stopping = watch::Sender::new(false);
        drop(sources.join("/fed/stop", &stopping).await);
        let before = tokio::time::Instant::now();
        stopping.send_replace(true);
        stop_sources().await;
        assert_eq!(sources.counts(), (1, 0));
        assert_eq!(before.elapsed(), Duration::ZERO);
        let _two = sources.join("/fed/stop", &stopping).await;
        assert_eq!(sources.counts(), (1, 0));
    }

    #[tokio::test(start_paused = true)]
    async fn a_subscriber_that_leaves_on_purpose_does_not_wait_for_the_linger() {
        let sources = Arc::new(Sources::default());
        let stopping = watch::Sender::new(false);
        let (one, _frames) = sources.join("/fed/leave", &stopping).await;
        let before = tokio::time::Instant::now();
        one.leave().await;
        assert_eq!(sources.counts(), (1, 0));
        assert_eq!(before.elapsed(), Duration::ZERO);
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
        assert!(!lock(&HUB).instances.contains_key("/slow"));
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
