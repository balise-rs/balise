//! The load: requests sent over HTTP/1.1 connections kept open, in three ways.
//!
//! - **Alone**: one connection, one request at a time: the time a visitor waits on a server
//!   with nothing else to do.
//! - **At a rate**: requests started at a fixed rate whatever the answers, each time
//!   counted from when it was due, so that a slow answer delaying the next ones counts in
//!   theirs (no coordinated omission).
//! - **At most**: connections sending as fast as they are answered: the throughput.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::client::conn::http1::{self, SendRequest};
use hyper_util::rt::TokioIo;

/// One request of a scenario.
pub struct Request {
    pub method: &'static str,
    pub path: String,
    pub body: Option<String>,
    /// The status it must answer.
    pub expect: u16,
}

/// The requests of a scenario, the `n`-th one by `n`.
pub type Requests = Arc<dyn Fn(u64) -> Request + Send + Sync>;

/// What every request carries: the session's cookie, the encodings a browser accepts.
#[derive(Clone)]
pub struct Client {
    pub port: u16,
    pub cookie: String,
}

/// The durations of the requests answered, in microseconds, and the requests that failed or
/// answered another status.
pub struct Measured {
    pub micros: Vec<u32>,
    pub failed: u64,
    pub elapsed: Duration,
}

impl Measured {
    /// The duration under which a share `q` of the requests were answered, in milliseconds.
    pub fn percentile(&mut self, q: f64) -> f64 {
        if self.micros.is_empty() {
            return 0.0;
        }
        self.micros.sort_unstable();
        let index = ((self.micros.len() as f64 * q) as usize).min(self.micros.len() - 1);
        f64::from(self.micros[index]) / 1000.0
    }

    pub fn per_second(&self) -> f64 {
        self.micros.len() as f64 / self.elapsed.as_secs_f64()
    }

    fn merge(parts: Vec<Measured>, elapsed: Duration) -> Measured {
        let mut all = Measured {
            micros: Vec::new(),
            failed: 0,
            elapsed,
        };
        for part in parts {
            all.micros.extend(part.micros);
            all.failed += part.failed;
        }
        all
    }
}

/// `count` requests, one at a time, on one connection.
pub async fn alone(client: &Client, requests: &Requests, count: u64) -> Result<Measured, String> {
    let mut sender = connect(client.port).await?;
    let mut measured = Measured {
        micros: Vec::with_capacity(count as usize),
        failed: 0,
        elapsed: Duration::ZERO,
    };
    let start = Instant::now();
    for _ in 0..count {
        let request = requests(next());
        let sent = Instant::now();
        match send(&mut sender, client, &request).await {
            Ok(status) if status == request.expect => measured.micros.push(micros(sent)),
            Ok(_) => measured.failed += 1,
            Err(_) => {
                measured.failed += 1;
                sender = connect(client.port).await?;
            }
        }
    }
    measured.elapsed = start.elapsed();
    Ok(measured)
}

/// Requests started at `rate` per second for `duration`, over `connections` connections:
/// each one sends its share, one after another, each counted from when it was due.
pub async fn at_rate(
    client: &Client,
    requests: &Requests,
    rate: u64,
    duration: Duration,
    connections: u64,
) -> Result<Measured, String> {
    let start = tokio::time::Instant::now() + Duration::from_millis(50);
    let every = Duration::from_secs_f64(connections as f64 / rate as f64);
    let mut tasks = Vec::new();
    for k in 0..connections {
        let (client, requests) = (client.clone(), requests.clone());
        let first = start + Duration::from_secs_f64(k as f64 / rate as f64);
        tasks.push(tokio::spawn(async move {
            let mut sender = connect(client.port).await?;
            let mut measured = Measured {
                micros: Vec::new(),
                failed: 0,
                elapsed: Duration::ZERO,
            };
            let mut due = first;
            while due < start + duration {
                // Late because the answer before came late: counted from when it was due.
                // Otherwise from when it is sent, the timer waking up to a millisecond late.
                let late = tokio::time::Instant::now() > due;
                tokio::time::sleep_until(due).await;
                let sent = match late {
                    true => due.into_std(),
                    false => Instant::now(),
                };
                let request = requests(next());
                match send(&mut sender, &client, &request).await {
                    Ok(status) if status == request.expect => measured.micros.push(micros(sent)),
                    Ok(_) => measured.failed += 1,
                    Err(_) => {
                        measured.failed += 1;
                        sender = connect(client.port).await?;
                    }
                }
                due += every;
            }
            Ok::<Measured, String>(measured)
        }));
    }
    let parts = joined(tasks).await?;
    Ok(Measured::merge(parts, duration))
}

/// `connections` connections, each sending its next request once answered, for `duration`.
pub async fn at_most(
    client: &Client,
    requests: &Requests,
    duration: Duration,
    connections: u64,
) -> Result<Measured, String> {
    let start = Instant::now();
    let mut tasks = Vec::new();
    for _ in 0..connections {
        let (client, requests) = (client.clone(), requests.clone());
        tasks.push(tokio::spawn(async move {
            let mut sender = connect(client.port).await?;
            let mut measured = Measured {
                micros: Vec::new(),
                failed: 0,
                elapsed: Duration::ZERO,
            };
            while start.elapsed() < duration {
                let request = requests(next());
                let sent = Instant::now();
                match send(&mut sender, &client, &request).await {
                    Ok(status) if status == request.expect => measured.micros.push(micros(sent)),
                    Ok(_) => measured.failed += 1,
                    Err(_) => {
                        measured.failed += 1;
                        sender = connect(client.port).await?;
                    }
                }
            }
            Ok::<Measured, String>(measured)
        }));
    }
    let parts = joined(tasks).await?;
    Ok(Measured::merge(parts, start.elapsed()))
}

/// One request, outside a measure: what a scenario prepares.
pub async fn once(client: &Client, request: &Request) -> Result<(u16, String), String> {
    let mut sender = connect(client.port).await?;
    let response = sender
        .send_request(build(client, request)?)
        .await
        .map_err(|e| format!("{} {}: {e}", request.method, request.path))?;
    let status = response.status().as_u16();
    let body = response
        .into_body()
        .collect()
        .await
        .map_err(|e| e.to_string())?
        .to_bytes();
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

/// Signs in: the status, and the cookie of the session the answer starts.
pub async fn session(client: &Client, request: &Request) -> Result<(u16, String), String> {
    let mut sender = connect(client.port).await?;
    let response = sender
        .send_request(build(client, request)?)
        .await
        .map_err(|e| format!("{} {}: {e}", request.method, request.path))?;
    let status = response.status().as_u16();
    let cookie = response
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .filter_map(|value| value.split(';').next())
        .collect::<Vec<_>>()
        .join("; ");
    if status != request.expect || cookie.is_empty() {
        return Err(format!(
            "{} {}: {status}, no session",
            request.method, request.path
        ));
    }
    Ok((status, cookie))
}

/// The number of the next request, shared by every connection: each scenario draws its
/// rows in turn.
fn next() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn micros(since: Instant) -> u32 {
    since.elapsed().as_micros().min(u128::from(u32::MAX)) as u32
}

async fn joined(
    tasks: Vec<tokio::task::JoinHandle<Result<Measured, String>>>,
) -> Result<Vec<Measured>, String> {
    let mut parts = Vec::new();
    for task in tasks {
        parts.push(task.await.map_err(|e| e.to_string())??);
    }
    Ok(parts)
}

async fn connect(port: u16) -> Result<SendRequest<Full<Bytes>>, String> {
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .map_err(|e| format!("connecting to port {port}: {e}"))?;
    stream.set_nodelay(true).map_err(|e| e.to_string())?;
    let (sender, connection) = http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|e| e.to_string())?;
    tokio::spawn(connection);
    Ok(sender)
}

fn build(client: &Client, request: &Request) -> Result<hyper::Request<Full<Bytes>>, String> {
    let mut builder = hyper::Request::builder()
        .method(request.method)
        .uri(&request.path)
        .header("host", format!("localhost:{}", client.port))
        .header("accept-encoding", "br, gzip")
        // What a browser sends on a request of the app's own pages.
        .header("sec-fetch-site", "same-origin");
    if !client.cookie.is_empty() {
        builder = builder.header("cookie", &client.cookie);
    }
    let body = match &request.body {
        Some(body) => {
            builder = builder.header("content-type", "application/json");
            Bytes::from(body.clone())
        }
        None => Bytes::new(),
    };
    builder.body(Full::new(body)).map_err(|e| e.to_string())
}

/// Sends the request and reads the whole answer: its status.
async fn send(
    sender: &mut SendRequest<Full<Bytes>>,
    client: &Client,
    request: &Request,
) -> Result<u16, String> {
    sender.ready().await.map_err(|e| e.to_string())?;
    let response = sender
        .send_request(build(client, request)?)
        .await
        .map_err(|e| e.to_string())?;
    let status = response.status().as_u16();
    response
        .into_body()
        .collect()
        .await
        .map_err(|e| e.to_string())?;
    Ok(status)
}
