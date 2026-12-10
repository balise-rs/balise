//! Calls to another service: a route reads the JSON of a service on this machine as an
//! `Input`, and a service that fails is an error with its code, `502` or `504`, the body
//! generic in production. `Input::from_json_text` and `Map<T>` read and write what the
//! service sends.

use std::sync::Arc;

use balise::__private::routes;
use balise::prelude::*;
use balise_core::config::Config;
use balise_core::router::Router;
use balise_engine::Server;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// What the service answers; it holds more than the route reads, and a value that breaks the
/// rules of the route's own `Input` (`base` is longer than 2).
#[derive(Input)]
struct Rates {
    #[input(length(max = 2))]
    base: String,
    rates: Map<f64>,
}

#[derive(Output)]
struct RatesView {
    base: String,
    rates: Map<f64>,
}

#[get("/rates/{port}")]
async fn rates(port: Path<u16>, http: Http) -> Result<RatesView> {
    let rates: Rates = http
        .get(&format!("http://127.0.0.1:{}/v1/latest", port))
        .query("base", "EUR")
        .bearer("a-key")
        .json()
        .await?;
    Ok(RatesView {
        base: rates.base,
        rates: rates.rates,
    })
}

#[get("/slow/{port}")]
async fn slow(port: Path<u16>, http: Http) -> Result<RatesView> {
    let _: Rates = http
        .get(&format!("http://127.0.0.1:{}/v1/latest", port))
        .timeout(std::time::Duration::from_millis(100))
        .json()
        .await?;
    unreachable!()
}

#[derive(Input)]
struct Line {
    sku: String,
    #[input(min = 1)]
    quantity: u32,
}

#[derive(Input)]
struct Order {
    lines: Map<Line>,
}

#[post("/orders")]
async fn order(body: Body<Order>) -> Result<RatesView> {
    let total: f64 = body.lines.values().map(|l| f64::from(l.quantity)).sum();
    Ok(RatesView {
        base: "EUR".into(),
        rates: [("total".to_string(), total)].into_iter().collect(),
    })
}

/// A service that answers `answer` to its first connection, or never.
async fn service(answer: &'static str) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0u8; 4096];
        let n = stream.read(&mut request).await.unwrap();
        let request = String::from_utf8_lossy(&request[..n]).to_ascii_lowercase();
        if answer == "hang" {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            return;
        }
        // The route sends its key, and the query it declared.
        assert!(request.contains("authorization: bearer a-key"), "{request}");
        assert!(
            request.starts_with("get /v1/latest?base=eur http/1.1"),
            "{request}"
        );
        stream.write_all(answer.as_bytes()).await.unwrap();
        let _ = stream.shutdown().await;
    });
    port
}

async fn start(error_details: bool) -> std::net::SocketAddr {
    let config = Config {
        error_details,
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
    address
}

async fn request(address: std::net::SocketAddr, method: &str, path: &str, body: &str) -> String {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let raw = format!(
        "{method} /api{path} HTTP/1.1\r\nHost: test\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(raw.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    response
}

fn json(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_route_reads_the_json_of_a_service_as_an_input_without_its_rules_or_extra_fields() {
    let body: &'static str = Box::leak(
        json(r#"{"amount":1,"base":"EUR","date":"2026-12-03","rates":{"USD":1.08,"GBP":0.85}}"#)
            .into_boxed_str(),
    );
    let port = service(body).await;
    let address = start(false).await;
    let response = request(address, "GET", &format!("/rates/{port}"), "").await;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(
        response.ends_with(r#"{"base":"EUR","rates":{"GBP":0.85,"USD":1.08}}"#),
        "{response}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_service_that_fails_is_a_502_with_its_code_in_dev_and_a_generic_body_in_prod() {
    let down = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n";
    let port = service(down).await;
    let response = request(start(false).await, "GET", &format!("/rates/{port}"), "").await;
    assert!(response.starts_with("HTTP/1.1 502"), "{response}");
    assert!(response.contains(r#""code":"HTTP0500""#), "{response}");
    assert!(!response.contains("127.0.0.1"), "{response}");

    let port = service(down).await;
    let response = request(start(true).await, "GET", &format!("/rates/{port}"), "").await;
    assert!(response.starts_with("HTTP/1.1 502"), "{response}");
    assert!(response.contains(r#""code":"UPS0002""#), "{response}");
    assert!(response.contains("answered 503"), "{response}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_redirect_that_is_not_followed_is_a_502_that_names_the_setting_in_dev() {
    let redirect = "HTTP/1.1 302 Found\r\nLocation: /elsewhere\r\nContent-Length: 0\r\n\r\n";
    let port = service(redirect).await;
    let response = request(start(true).await, "GET", &format!("/rates/{port}"), "").await;
    assert!(response.starts_with("HTTP/1.1 502"), "{response}");
    assert!(response.contains(r#""code":"UPS0009""#), "{response}");
    assert!(response.contains("answered 302"), "{response}");
    assert!(response.contains("http.max_redirects"), "{response}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_does_not_fit_is_a_502_that_lists_what_is_wrong() {
    let body: &'static str =
        Box::leak(json(r#"{"base":"EUR","rates":{"USD":"high"}}"#).into_boxed_str());
    let port = service(body).await;
    let response = request(start(true).await, "GET", &format!("/rates/{port}"), "").await;
    assert!(response.starts_with("HTTP/1.1 502"), "{response}");
    assert!(response.contains(r#""code":"UPS0004""#), "{response}");
    assert!(response.contains("rates"), "{response}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_service_too_slow_is_a_504() {
    let port = service("hang").await;
    let response = request(start(true).await, "GET", &format!("/slow/{port}"), "").await;
    assert!(response.starts_with("HTTP/1.1 504"), "{response}");
    assert!(response.contains(r#""code":"UPS0003""#), "{response}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_map_of_inputs_is_read_from_a_body_and_its_errors_name_the_key() {
    let address = start(false).await;
    let ok = r#"{"lines":{"a":{"sku":"x","quantity":2},"b":{"sku":"y","quantity":3}}}"#;
    let response = request(address, "POST", "/orders", ok).await;
    assert!(
        response.ends_with(r#"{"base":"EUR","rates":{"total":5}}"#),
        "{response}"
    );

    let bad = r#"{"lines":{"a":{"sku":"x","quantity":0}}}"#;
    let response = request(address, "POST", "/orders", bad).await;
    assert!(response.starts_with("HTTP/1.1 422"), "{response}");
    assert!(response.contains("lines.a.quantity"), "{response}");
}

#[test]
fn json_text_is_read_as_an_input_with_its_rules() {
    let line = Line::from_json_text(r#"{"sku":"x","quantity":2}"#).unwrap();
    assert_eq!((line.sku.as_str(), line.quantity), ("x", 2));

    let error = Line::from_json_text(r#"{"sku":"x","quantity":0}"#)
        .err()
        .unwrap();
    assert_eq!((error.status(), error.code()), (422, "VAL0001"));
    let error = Line::from_json_text("[1]").err().unwrap();
    assert_eq!((error.status(), error.code()), (422, "VAL0008"));
    let error = Line::from_json_text("{").err().unwrap();
    assert_eq!((error.status(), error.code()), (422, "VAL0008"));
}
