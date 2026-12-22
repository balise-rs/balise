//! Channels over SSE: a page subscribes to several on one connection, each allowed by its
//! handler; what a request publishes reaches them once it succeeds, never when it fails;
//! a subscription refused when checked again is closed, and the server closes them all when
//! it stops.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use balise::__private::routes;
use balise::prelude::*;
use balise_core::config::Config;
use balise_core::router::Router;
use balise_engine::Server;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

#[derive(Output)]
struct OrderEvent {
    id: u32,
    shop: u32,
}

#[derive(AppError)]
enum ShopError {
    #[error(
        status = 403,
        code = "SHP0001",
        message = "This shop is closed to you",
        fix = "Subscribe to a shop of yours."
    )]
    NotYours,
}

/// Shop `9` stops being allowed once this is set: its subscriptions are closed when checked
/// again.
static REVOKED: AtomicBool = AtomicBool::new(false);

/// The orders of a shop, live: shop `0` is no one's.
#[channel("/shops/{shop_id}/orders")]
async fn shop_orders(shop_id: Path<u32>) -> Result<Channel<OrderEvent>> {
    if shop_id == 0 || (shop_id == 9 && REVOKED.load(Ordering::SeqCst)) {
        return Err(ShopError::NotYours.into());
    }
    Ok(Channel::open())
}

#[post("/shops/{shop_id}/orders/{id}")]
async fn create(shop_id: Path<(u32, u32)>, channels: Channels) -> Result<Created<OrderEvent>> {
    let (shop, id) = shop_id;
    channels.publish(shop_orders(shop), OrderEvent { id, shop });
    Ok(Created(OrderEvent { id, shop }))
}

/// Publishes, then fails: nothing goes.
#[post("/shops/{shop_id}/fail")]
async fn fail(shop_id: Path<u32>, channels: Channels) -> Result<NoContent> {
    channels.publish(
        shop_orders(shop_id),
        OrderEvent {
            id: 0,
            shop: shop_id,
        },
    );
    Err(ShopError::NotYours.into())
}

/// What the sources of `feeds` did, by instance: started, then stopped.
static RUNS: Mutex<Vec<(u32, bool)>> = Mutex::new(Vec::new());

/// A source running, until it is dropped.
struct Run(u32);

impl Run {
    fn start(feed: u32) -> Run {
        RUNS.lock().unwrap().push((feed, true));
        Run(feed)
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        RUNS.lock().unwrap().push((self.0, false));
    }
}

/// How many sources of this instance started, and stopped.
fn runs(feed: u32) -> (usize, usize) {
    let runs = RUNS.lock().unwrap();
    let count = |started| runs.iter().filter(|&&run| run == (feed, started)).count();
    (count(true), count(false))
}

/// Waits until the sources of this instance did this, for two seconds at most.
async fn until_runs(feed: u32, expected: (usize, usize)) {
    for _ in 0..200 {
        if runs(feed) == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(runs(feed), expected, "the sources of {feed}");
}

const FAILS: u32 = 100;
const PANICS: u32 = 101;
const ENDS: u32 = 102;
/// Stops being allowed once `REVOKED_FEED` is set.
const REVOCABLE: u32 = 103;
static REVOKED_FEED: AtomicBool = AtomicBool::new(false);

/// A feed with a source: feed `0` is no one's.
#[channel("/feeds/{feed_id}")]
async fn feeds(feed_id: Path<u32>) -> Result<Channel<OrderEvent>> {
    if feed_id == 0 || (feed_id == REVOCABLE && REVOKED_FEED.load(Ordering::SeqCst)) {
        return Err(ShopError::NotYours.into());
    }
    Ok(Channel::fed_by(async move |channels: Channels| {
        let _run = Run::start(feed_id);
        // Long enough for a second subscriber to join.
        if matches!(feed_id, FAILS | PANICS | ENDS) {
            balise::sleep(Duration::from_millis(200)).await;
        }
        match feed_id {
            FAILS => return Err(ShopError::NotYours.into()),
            PANICS => panic!("the source broke"),
            ENDS => return Ok(()),
            _ => {}
        }
        let mut id = 0;
        loop {
            id += 1;
            channels.publish(feeds(feed_id), OrderEvent { id, shop: feed_id });
            balise::sleep(Duration::from_millis(20)).await;
        }
    }))
}

/// Publishes on a fed channel, then fails: nothing goes.
#[post("/feeds/{feed_id}/fail")]
async fn fail_on_feed(feed_id: Path<u32>, channels: Channels) -> Result<NoContent> {
    channels.publish(
        feeds(feed_id),
        OrderEvent {
            id: 0,
            shop: feed_id,
        },
    );
    Err(ShopError::NotYours.into())
}

async fn start(recheck: Duration) -> (std::net::SocketAddr, tokio::sync::oneshot::Sender<()>) {
    let mut config = Config::default();
    config.realtime.recheck = recheck;
    start_with(config).await
}

async fn start_with(config: Config) -> (std::net::SocketAddr, tokio::sync::oneshot::Sender<()>) {
    let server = Server::new(
        Router::build(routes(), &config.api_base()).unwrap(),
        &config,
    );
    let listener = balise_engine::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(balise_engine::serve(listener, Arc::new(server), async {
        let _ = stopped.await;
    }));
    (address, stop)
}

/// A connection subscribed to the channels of `path`, read frame by frame.
struct Subscription(BufReader<TcpStream>);

impl Subscription {
    async fn open(address: std::net::SocketAddr, path: &str) -> (Subscription, String) {
        let mut stream = TcpStream::connect(address).await.unwrap();
        let raw = format!("GET /api{path} HTTP/1.1\r\nHost: test\r\n\r\n");
        stream.write_all(raw.as_bytes()).await.unwrap();
        let mut reader = BufReader::new(stream);
        let mut head = String::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            if line == "\r\n" {
                break;
            }
            head.push_str(&line);
        }
        (Subscription(reader), head)
    }

    /// The JSON of the next frame, or `None` when none comes within a moment, or the
    /// connection ends.
    async fn next(&mut self) -> Option<String> {
        loop {
            let mut line = String::new();
            let read =
                tokio::time::timeout(Duration::from_millis(500), self.0.read_line(&mut line));
            match read.await {
                Ok(Ok(0)) | Err(_) => return None,
                Ok(Ok(_)) => {}
                Ok(Err(error)) => panic!("{error}"),
            }
            if let Some(data) = line.trim_end().strip_prefix("data: ") {
                return Some(data.to_string());
            }
        }
    }
}

/// The epoch and the number of an event frame that starts with `start`.
fn numbered(frame: &str, start: &str) -> (String, u64) {
    let rest = frame
        .strip_prefix(start)
        .unwrap_or_else(|| panic!("{frame}"));
    let rest = rest
        .strip_prefix(r#"},"epoch":""#)
        .unwrap_or_else(|| panic!("{frame}"));
    let (epoch, rest) = rest.split_once('"').unwrap();
    let seq = rest
        .strip_prefix(r#","seq":"#)
        .and_then(|n| n.strip_suffix('}'))
        .unwrap_or_else(|| panic!("{frame}"));
    (epoch.to_string(), seq.parse().unwrap())
}

/// Every event frame a connection brings until it is quiet: `(epoch, seq, order id)`.
async fn events(mut live: Subscription) -> Vec<(String, u64, u32)> {
    let mut out = Vec::new();
    while let Some(frame) = live.next().await {
        if !frame.contains(r#""event":"#) {
            continue;
        }
        let id = frame.split(r#""id":"#).nth(1).unwrap();
        let id: u32 = id
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let (epoch, seq) = numbered(&frame, &frame[..frame.find(r#"},"epoch""#).unwrap()]);
        out.push((epoch, seq, id));
    }
    out
}

async fn post(address: std::net::SocketAddr, path: &str) -> String {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let raw = format!(
        "POST /api{path} HTTP/1.1\r\nHost: test\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
    );
    stream.write_all(raw.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    response
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_subscribes_to_its_channels_on_one_connection() {
    let (address, _stop) = start(Duration::from_secs(60)).await;
    let (mut live, head) = Subscription::open(
        address,
        "/_channels?c=/shops/1/orders&c=/shops/0/orders&c=%2Fnothing",
    )
    .await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert!(head.contains("content-type: text/event-stream"), "{head}");
    assert_eq!(
        live.next().await.as_deref(),
        Some(r#"{"channel":"/shops/1/orders","subscribed":true}"#)
    );
    let refused = live.next().await.unwrap();
    assert!(
        refused.starts_with(r#"{"channel":"/shops/0/orders","status":403,"error":{"code":"SHP0001","message":"This shop is closed to you""#),
        "{refused}"
    );
    let unknown = live.next().await.unwrap();
    assert!(
        unknown.starts_with(r#"{"channel":"/nothing","status":404,"error":{"code":"RT0002""#),
        "{unknown}"
    );

    // What a request publishes reaches the subscribers of that shop, once it succeeds.
    assert!(
        post(address, "/shops/1/orders/7")
            .await
            .starts_with("HTTP/1.1 201")
    );
    let first = live.next().await.unwrap();
    let (epoch, seq) = numbered(
        &first,
        r#"{"channel":"/shops/1/orders","event":{"id":7,"shop":1"#,
    );
    assert!(
        post(address, "/shops/1/fail")
            .await
            .starts_with("HTTP/1.1 403")
    );
    assert!(
        post(address, "/shops/2/orders/8")
            .await
            .starts_with("HTTP/1.1 201")
    );
    assert!(
        post(address, "/shops/1/orders/9")
            .await
            .starts_with("HTTP/1.1 201")
    );
    // The numbers of a channel grow, within the epoch.
    let second = live.next().await.unwrap();
    let (same, later) = numbered(
        &second,
        r#"{"channel":"/shops/1/orders","event":{"id":9,"shop":1"#,
    );
    assert_eq!(same, epoch);
    assert!(later > seq, "{seq} {later}");

    // A channel's own path is a subscription to it alone.
    let (mut alone, _) = Subscription::open(address, "/shops/2/orders").await;
    assert_eq!(
        alone.next().await.as_deref(),
        Some(r#"{"channel":"/shops/2/orders","subscribed":true}"#)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subscription_refused_when_checked_again_is_closed() {
    let (address, _stop) = start(Duration::from_millis(100)).await;
    let (mut live, _) = Subscription::open(address, "/_channels?c=/shops/9/orders").await;
    assert!(live.next().await.unwrap().contains("\"subscribed\":true"));
    REVOKED.store(true, Ordering::SeqCst);
    let closed = live.next().await.unwrap();
    assert!(
        closed
            .starts_with(r#"{"channel":"/shops/9/orders","status":403,"error":{"code":"SHP0001""#),
        "{closed}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn subscriptions_are_closed_when_the_server_stops() {
    let (address, stop) = start(Duration::from_secs(60)).await;
    let (mut live, _) = Subscription::open(address, "/_channels?c=/shops/3/orders").await;
    assert!(live.next().await.unwrap().contains("\"subscribed\":true"));
    stop.send(()).unwrap();
    let closed = live.next().await.unwrap();
    assert!(
        closed.starts_with(r#"{"closed":{"code":"RT0004","message":"The server is stopping"#),
        "{closed}"
    );
    assert_eq!(live.next().await, None, "the connection ends");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_has_its_channels_limited_and_its_heartbeat_set() {
    let mut config = Config::default();
    config.realtime.max_channels = 2;
    config.realtime.heartbeat = Duration::from_millis(50);
    let (address, _stop) = start_with(config).await;
    let (mut live, _) = Subscription::open(
        address,
        "/_channels?c=/shops/4/orders&c=/shops/4/orders&c=/shops/5/orders&c=/shops/6/orders",
    )
    .await;
    assert!(
        live.next()
            .await
            .unwrap()
            .starts_with(r#"{"channel":"/shops/4/orders","subscribed""#)
    );
    assert!(
        live.next()
            .await
            .unwrap()
            .starts_with(r#"{"channel":"/shops/5/orders","subscribed""#)
    );
    let refused = live.next().await.unwrap();
    assert!(
        refused.starts_with(r#"{"channel":"/shops/6/orders","status":400,"error":{"code":"RT0005","message":"The channel `/shops/6/orders` is refused: a connection subscribes to 2 channels at most""#),
        "{refused}"
    );
    // A comment line comes while nothing is published.
    let mut line = String::new();
    loop {
        line.clear();
        let read = tokio::time::timeout(Duration::from_secs(1), live.0.read_line(&mut line));
        read.await.expect("a heartbeat").unwrap();
        if line == ": \n" {
            break;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_channel_kept_across_a_change_misses_no_event_and_gets_none_twice() {
    let (address, _stop) = start(Duration::from_secs(60)).await;
    let (mut old, _) = Subscription::open(address, "/_channels?c=/shops/11/orders").await;
    assert!(old.next().await.unwrap().contains("\"subscribed\":true"));
    // Orders come all along, while the page's channels change: the new connection opens with
    // the kept channel and a new one, before the old is closed.
    let publisher = tokio::spawn(async move {
        for id in 1..=80 {
            post(address, &format!("/shops/11/orders/{id}")).await;
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    });
    tokio::time::sleep(Duration::from_millis(40)).await;
    let (mut new, _) =
        Subscription::open(address, "/_channels?c=/shops/11/orders&c=/shops/12/orders").await;
    let old = tokio::spawn(events(old));
    // Until the new connection says it is subscribed to both, the old one is needed.
    let mut from_new = Vec::new();
    let mut subscribed = 0;
    while subscribed < 2 {
        let frame = new.next().await.unwrap();
        if frame.contains(r#""subscribed":true"#) {
            subscribed += 1;
        } else {
            from_new.push(frame);
        }
    }
    publisher.await.unwrap();
    let from_old = old.await.unwrap();
    let mut rest = events(new).await;
    for frame in from_new {
        let id = frame.split(r#""id":"#).nth(1).unwrap();
        let id: u32 = id
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let (epoch, seq) = numbered(&frame, &frame[..frame.find(r#"},"epoch""#).unwrap()]);
        rest.push((epoch, seq, id));
    }
    // One number, one event; dropping the numbers already seen leaves every order once.
    let mut seen = std::collections::BTreeMap::new();
    for (epoch, seq, id) in from_old.into_iter().chain(rest) {
        assert_eq!(epoch, balise_realtime::epoch());
        if let Some(known) = seen.insert(seq, id) {
            assert_eq!(known, id, "one number, one event");
        }
    }
    assert_eq!(
        seen.values().copied().collect::<Vec<_>>(),
        (1..=80).collect::<Vec<_>>()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn head_on_a_channel_is_not_allowed() {
    let (address, _stop) = start(Duration::from_secs(60)).await;
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream
        .write_all(b"HEAD /api/shops/1/orders HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 405"), "{response}");
    assert!(response.contains("allow: GET\r\n"), "{response}");
    assert!(!response.contains("text/event-stream"), "{response}");
    assert!(response.ends_with("\r\n\r\n"), "{response}");
}

fn lingering(linger: Duration) -> Config {
    let mut config = Config::default();
    config.realtime.source_linger = linger;
    config
}

/// A connection subscribed to one feed, its `subscribed` frame read.
async fn follow(address: std::net::SocketAddr, feed: u32) -> Subscription {
    let (mut live, _) = Subscription::open(address, &format!("/feeds/{feed}")).await;
    assert!(live.next().await.unwrap().contains("\"subscribed\":true"));
    live
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_is_shared_by_an_instance_and_stops_after_the_last_subscriber() {
    let (address, _stop) = start_with(lingering(Duration::from_millis(500))).await;
    assert_eq!(runs(1), (0, 0), "nobody subscribed");
    let mut one = follow(address, 1).await;
    // Each event goes as it is sent, while the source runs.
    for id in 1..=2 {
        let frame = one.next().await.unwrap();
        assert!(frame.contains(&format!(r#""id":{id},"shop":1"#)), "{frame}");
    }
    // A request that fails publishes nothing there, as anywhere.
    assert!(
        post(address, "/feeds/1/fail")
            .await
            .starts_with("HTTP/1.1 403")
    );
    for _ in 0..10 {
        let frame = one.next().await.unwrap();
        assert!(!frame.contains(r#""id":0,"#), "{frame}");
    }
    let mut two = follow(address, 1).await;
    assert!(two.next().await.unwrap().contains(r#""shop":1"#));
    let other = follow(address, 2).await;
    until_runs(2, (1, 0)).await;
    assert_eq!(runs(1), (1, 0), "shared by both pages");
    drop(one);
    drop(two);
    // Back within the linger, as a page reloaded: the same source.
    let again = follow(address, 1).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(runs(1), (1, 0));
    drop(again);
    until_runs(1, (1, 1)).await;
    drop(other);
    until_runs(2, (1, 1)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_that_fails_or_ends_tells_every_subscriber() {
    let (address, _stop) = start(Duration::from_secs(60)).await;
    for (feed, status, code) in [
        (FAILS, 403, "SHP0001"),
        (PANICS, 500, "HTTP0500"),
        (ENDS, 410, "RT0007"),
    ] {
        let mut one = follow(address, feed).await;
        let mut two = follow(address, feed).await;
        for live in [&mut one, &mut two] {
            let closed = live.next().await.unwrap();
            let expected = format!(
                r#"{{"channel":"/feeds/{feed}","status":{status},"error":{{"code":"{code}""#
            );
            assert!(closed.starts_with(&expected), "{closed}");
        }
        assert_eq!(runs(feed), (1, 1), "not started again by Balise");
        let _three = follow(address, feed).await;
        until_runs(feed, (2, 1)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_runs_for_allowed_subscribers_only() {
    let mut config = lingering(Duration::from_millis(100));
    config.realtime.recheck = Duration::from_millis(100);
    let (address, _stop) = start_with(config).await;
    let (mut refused, _) = Subscription::open(address, "/feeds/0").await;
    assert!(refused.next().await.unwrap().contains(r#""status":403"#));
    assert_eq!(runs(0), (0, 0));

    let mut live = follow(address, REVOCABLE).await;
    until_runs(REVOCABLE, (1, 0)).await;
    REVOKED_FEED.store(true, Ordering::SeqCst);
    let closed = loop {
        let frame = live.next().await.expect("closed by the recheck");
        if !frame.contains(r#""event":"#) {
            break frame;
        }
    };
    assert!(closed.contains(r#""code":"SHP0001""#), "{closed}");
    until_runs(REVOCABLE, (1, 1)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_stops_its_sources_without_waiting() {
    let mut config = lingering(Duration::from_secs(60));
    config.shutdown_timeout = Duration::from_secs(60);
    let server = Server::new(
        Router::build(routes(), &config.api_base()).unwrap(),
        &config,
    );
    let listener = balise_engine::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let serving = tokio::spawn(balise_engine::serve(listener, Arc::new(server), async {
        let _ = stopped.await;
    }));
    let mut live = follow(address, 3).await;
    until_runs(3, (1, 0)).await;
    stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), serving)
        .await
        .expect("the server stops well before `shutdown.timeout`")
        .unwrap();
    assert_eq!(runs(3), (1, 1));
    while live.next().await.is_some() {}
}
