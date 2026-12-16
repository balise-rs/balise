//! Routes declared with attributes are collected, matched and called with their extractors.

use std::sync::Arc;

use balise::__private::routes;
use balise::prelude::*;
use balise_core::config::Config;
use balise_core::router::Router;
use balise_engine::Server;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

#[derive(Output)]
struct Text {
    text: String,
}

/// `{"note": "…"}`, or `?note=…`.
#[derive(Input)]
struct Note {
    note: String,
}

#[get("/orders/{id}")]
async fn get(id: Path<u32>) -> Text {
    // `id` is the value itself: a `u32`, not a `Path<u32>`.
    Text {
        text: format!("order {}", id + 1),
    }
}

#[get("/shops/{shop_id}/orders/{id}")]
async fn get_in_shop((shop_id, id): Path<(String, u32)>) -> Text {
    Text {
        text: format!("order {id} in {shop_id}"),
    }
}

#[get("/orders")]
async fn list(filters: Query<Note>, request_id: RequestId) -> Text {
    Text {
        text: format!(
            "{} {}",
            filters.note,
            request_id.as_str().starts_with("req_")
        ),
    }
}

#[post("/orders")]
async fn create(input: Body<Note>) -> Text {
    let note: String = input.note; // moved out: no `into_inner()`, no `.clone()`
    Text { text: note }
}

/// A service that refuses every request, as `CurrentUser` does without a session.
struct Refuses;

impl balise::__private::FromRequest for Refuses {
    async fn from_request(
        _request: &mut balise::__private::Request,
    ) -> Result<Self, balise_core::error::Error> {
        Err(balise_core::error::Error::coded(
            401,
            balise_core::error_codes::AUTH0004,
            &[],
        ))
    }
}

#[get("/refused/{shop_id}/{id}")]
async fn refused(
    (shop_id, id): Path<(String, u32)>,
    _refuses: Refuses,
    filters: Query<Note>,
) -> Text {
    Text {
        text: format!("{shop_id} {id} {}", filters.note),
    }
}

/// Two paths in two parameters: each reads the next value, in the order of the signature.
#[get("/pairs/{first}/{second}")]
async fn pairs(first: Path<String>, request_id: RequestId, second: Path<u32>) -> Text {
    Text {
        text: format!(
            "{first} {second} {}",
            request_id.as_str().starts_with("req_")
        ),
    }
}

async fn request(address: std::net::SocketAddr, raw_head: &str, body: &str) -> String {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let raw = format!(
        "{raw_head}\r\nHost: test\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(raw.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    response
}

async fn start() -> std::net::SocketAddr {
    let config = Config::default();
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

#[test]
fn attributes_register_their_routes() {
    let mut names: Vec<String> = routes().iter().map(|r| r.handler_name()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "routes::create",
            "routes::get",
            "routes::get_in_shop",
            "routes::list",
            "routes::pairs",
            "routes::refused"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn path_values_arrive_unwrapped_and_typed() {
    let address = start().await;

    let response = request(address, "GET /api/orders/41 HTTP/1.1", "").await;
    assert!(response.ends_with(r#"{"text":"order 42"}"#), "{response}");

    let response = request(address, "GET /api/shops/sho_1/orders/7 HTTP/1.1", "").await;
    assert!(
        response.ends_with(r#"{"text":"order 7 in sho_1"}"#),
        "{response}"
    );

    let response = request(address, "GET /api/orders/abc HTTP/1.1", "").await;
    assert!(response.starts_with("HTTP/1.1 404"), "{response}");
    assert!(response.contains(r#""code":"HTTP0010""#), "{response}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_service_refuses_before_the_path_and_the_query_are_read() {
    let address = start().await;

    // A malformed id and a missing query field: the service's `401` comes first.
    let response = request(address, "GET /api/refused/shop/abc HTTP/1.1", "").await;
    assert!(response.starts_with("HTTP/1.1 401"), "{response}");
    assert!(response.contains(r#""code":"AUTH0004""#), "{response}");
}

#[tokio::test(flavor = "multi_thread")]
async fn several_path_values_keep_their_order_whatever_runs_between() {
    let address = start().await;

    let response = request(address, "GET /api/pairs/a/7 HTTP/1.1", "").await;
    assert!(response.ends_with(r#"{"text":"a 7 true"}"#), "{response}");
    let response = request(address, "GET /api/pairs/a/b HTTP/1.1", "").await;
    assert!(response.starts_with("HTTP/1.1 404"), "{response}");
}

#[tokio::test(flavor = "multi_thread")]
async fn query_and_body_are_read_into_inputs() {
    let address = start().await;

    let response = request(address, "GET /api/orders?note=a+b HTTP/1.1", "").await;
    assert!(response.ends_with(r#"{"text":"a b true"}"#), "{response}");

    let response = request(address, "GET /api/orders HTTP/1.1", "").await;
    assert!(response.starts_with("HTTP/1.1 422"), "{response}");
    assert!(
        response.contains(
            r#""message":"Invalid fields: note","fields":{"note":{"code":"VAL0004","rule":"required","params":{},"message":"is required"}}"#
        ),
        "{response}"
    );

    let json = "POST /api/orders HTTP/1.1\r\nContent-Type: application/json";
    let response = request(address, json, r#"{"note": "hello"}"#).await;
    assert!(response.ends_with(r#"{"text":"hello"}"#), "{response}");

    let response = request(address, json, r#"{"note": 3}"#).await;
    assert!(
        response.contains(r#"{"code":"VAL0005","rule":"type","params":{"expected":"text","found":"integer"},"message":"must be text, not `3`"}"#),
        "{response}"
    );

    let response = request(address, json, r#"{"note": "#).await;
    assert!(response.starts_with("HTTP/1.1 400"), "{response}");
    assert!(response.contains(r#""code":"VAL0002""#), "{response}");

    let form = "POST /api/orders HTTP/1.1\r\nContent-Type: text/plain";
    let response = request(address, form, "hello").await;
    assert!(response.starts_with("HTTP/1.1 415"), "{response}");
    assert!(response.contains(r#""code":"VAL0003""#), "{response}");

    let large = "x".repeat(Config::default().body_size + 1);
    let response = request(address, json, &large).await;
    assert!(response.starts_with("HTTP/1.1 413"), "{response}");
    let limit = balise_core::text::format_size(Config::default().body_size);
    assert!(
        response.contains(&format!(
            r#""code":"HTTP0011","message":"The request body is larger than this route's limit of {limit}""#
        )),
        "{response}"
    );
}
