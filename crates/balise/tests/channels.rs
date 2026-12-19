//! Channels over SSE: a page subscribes to several on one connection, each allowed by its
//! handler; what a request publishes reaches them once it succeeds, never when it fails;
//! a subscription refused when checked again is closed, and the server closes them all when
//! it stops.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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
