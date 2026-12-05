//! The database goes down while the app runs: `POST /orders` answers `DB0003` at the line of
//! the handler's write, as `crates/balise-core/tests/outputs/1-server-error/` shows it. The reference handler
//! needs `CurrentUser`: this one writes the same way, without it.

use std::sync::{Arc, Mutex};

use balise::__private::orm::test_database_unopened;
use balise::__private::routes;
use balise::prelude::*;
use balise_core::config::Config;
use balise_core::event::Level;
use balise_core::json;
use balise_core::log::{self, Format, Logger, Sink};
use balise_core::router::Router;
use balise_engine::Server;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

#[derive(Model)]
#[model(public)]
pub struct Order {
    pub id: OrderId,
    pub quantity: u32,
}

#[derive(Output)]
#[output(from = Order)]
pub struct OrderView {
    pub id: OrderId,
    pub quantity: u32,
}

/// The line of the write, which the error points to.
const WRITE_LINE: u32 = line!() + 4;

#[post("/orders")]
async fn create(db: Db) -> Result<Created<OrderView>> {
    let order = Order::create(db, NewOrder { quantity: 1 }).await?;
    Ok(Created(order.into()))
}

/// The reference file, with what changes from a run to the next replaced.
fn expected(file: &str) -> String {
    let path = format!(
        "{}/../balise-core/tests/outputs/1-server-error/{file}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(path).unwrap()
}

/// What changes from a run to the next, and what the reference project has another way:
/// the address of its database and the file of its handler.
fn normalize(text: &str) -> String {
    let here = format!("crates/balise/tests/unreachable.rs:{WRITE_LINE}");
    let text = text
        .replace("127.0.0.1:1", "db:5432")
        .replace(&here, "src/orders/mod.rs:31")
        .replace("unreachable::create", "orders::create");
    // Request ids, times and durations.
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(start) = rest.find("req_") {
        out.push_str(&rest[..start]);
        out.push_str("<req>");
        rest = rest[start + 4..].trim_start_matches(|c: char| c.is_ascii_alphanumeric());
    }
    out.push_str(rest);
    out.lines()
        .map(|line| match line.get(..8) {
            Some(time)
                if time.as_bytes().get(2) == Some(&b':')
                    && time.as_bytes().get(5) == Some(&b':') =>
            {
                format!("<time>{}", &line[8..])
            }
            _ => line.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_down_answers_db0003_at_the_write() {
    let lines = Arc::new(Mutex::new(Vec::new()));
    log::install(Logger {
        format: Format::Text,
        min_level: Level::Info,
        color: false,
        sink: Sink::Memory(lines.clone()),
    });
    // Nothing listens on port 1: the connection is refused.
    test_database_unopened("postgres://app:secret@127.0.0.1:1/app");
    let config = Config {
        error_details: true,
        ..Config::default()
    };
    let server = Server::new(
        Router::build(routes(), &config.api_base()).unwrap(),
        &config,
    );
    let listener = balise_engine::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(balise_engine::serve(
        listener,
        Arc::new(server),
        std::future::pending(),
    ));

    let mut stream = TcpStream::connect(address).await.unwrap();
    let raw =
        "POST /api/orders HTTP/1.1\r\nHost: test\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";
    stream.write_all(raw.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 500"), "{response}");
    assert!(!response.contains("secret"), "{response}");

    let body = &response[response.find("\r\n\r\n").unwrap() + 4..];
    let body = json::parse(normalize(body).as_bytes()).unwrap();
    let file = json::parse(normalize(&expected("response-dev.json")).as_bytes()).unwrap();
    assert_eq!(body, file);

    // The error event, then the request line, which counts no query yet.
    let logged = normalize(&lines.lock().unwrap().join("\n"));
    let file = normalize(&expected("dev.txt"));
    let event: Vec<&str> = file.lines().skip(1).take(5).collect();
    assert!(
        logged.contains(&event.join("\n")),
        "{logged}\n---\n{}",
        event.join("\n")
    );
    assert!(
        logged
            .contains("<time>  POST /api/orders → request <req> (orders::create returned 500 in "),
        "{logged}"
    );
}
