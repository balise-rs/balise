//! `Headers`: a guard that checks a secret token sent as `Authorization: Bearer`, and a
//! handler that reads another header; the route description lists the service and the
//! generated client ignores it.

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

#[derive(AppError)]
enum CronError {
    #[error(
        status = 401,
        code = "CRN0001",
        message = "The token is missing or wrong",
        fix = "Send `Authorization: Bearer <token>`."
    )]
    Unauthorized,
}

#[balise::guard]
async fn cron_only(headers: Headers) -> Result<()> {
    match headers.bearer_is("s3cret") {
        true => Ok(()),
        false => Err(CronError::Unauthorized.into()),
    }
}

#[post("/cron/run")]
async fn run(headers: Headers) -> Text {
    Text {
        text: headers.get("x-job").unwrap_or("none").to_string(),
    }
}

async fn request(address: std::net::SocketAddr, extra: &str) -> String {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let raw = format!(
        "POST /api/cron/run HTTP/1.1\r\nHost: test\r\nConnection: close\r\nContent-Length: 0\r\n{extra}\r\n"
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

#[tokio::test(flavor = "multi_thread")]
async fn a_guard_checks_the_bearer_token_before_the_handler() {
    let address = start().await;
    for extra in [
        "",
        "Authorization: Bearer wrong\r\n",
        "Authorization: Basic s3cret\r\n",
    ] {
        let response = request(address, extra).await;
        assert!(response.starts_with("HTTP/1.1 401"), "{extra}: {response}");
    }
    let response = request(
        address,
        "Authorization: Bearer s3cret\r\nX-Job: nightly\r\n",
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(response.ends_with(r#"{"text":"nightly"}"#), "{response}");
}

#[test]
fn headers_are_a_service_in_the_description() {
    let route = routes().iter().find(|r| r.function == "run").unwrap();
    let mut types = balise_core::describe::Types::default();
    let described = balise_core::describe::route(route, &mut types).unwrap();
    let params: Vec<(String, &str)> = described
        .params
        .iter()
        .map(|p| (p.name.clone(), p.place.as_str()))
        .collect();
    assert_eq!(params, [("Headers".to_string(), "service")]);
}
