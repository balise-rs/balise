//! `JsonValue`: any JSON, as a field of an `Input` and an `Output`, and as what `.json()` reads
//! from a service, whatever its root; `.json::<Vec<T>>()` reads a root list of `Input`s, and
//! `.json::<Option<T>>()` an empty body or a `null` as `None`.

use std::sync::Arc;

use balise::__private::wire::{ReadJson, SendJson};
use balise::__private::{Fields, Input, Output, OutputValue, routes};
use balise::prelude::*;
use balise_core::config::Config;
use balise_core::input::read_upstream;
use balise_core::router::Router;
use balise_engine::Server;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Input)]
struct Parcel {
    id: String,
    geometry: JsonValue,
    note: Option<JsonValue>,
}

#[derive(Output, Debug, PartialEq)]
struct ParcelView {
    id: String,
    kind: String,
    geometry: JsonValue,
}

#[derive(Output)]
struct Raw {
    raw: JsonValue,
}

#[derive(Input)]
struct Building {
    id: String,
    #[input(min = 1)]
    floors: u32,
}

#[derive(Output)]
struct Buildings {
    count: usize,
    ids: Vec<String>,
}

#[get("/parcel/{port}")]
async fn parcel(port: Path<u16>, http: Http) -> Result<ParcelView> {
    let parcel: Parcel = http
        .get(&format!("http://127.0.0.1:{port}/parcel"))
        .json()
        .await?;
    Ok(ParcelView {
        kind: parcel.geometry["type"].as_str().unwrap_or("none").into(),
        id: parcel.id,
        geometry: parcel.geometry,
    })
}

#[get("/any/{port}")]
async fn any(port: Path<u16>, http: Http) -> Result<Raw> {
    let raw: JsonValue = http
        .get(&format!("http://127.0.0.1:{port}/any"))
        .json()
        .await?;
    Ok(Raw { raw })
}

#[get("/rows/{port}")]
async fn rows(port: Path<u16>, http: Http) -> Result<Buildings> {
    let rows: Vec<Building> = http
        .get(&format!("http://127.0.0.1:{port}/rows"))
        .json()
        .await?;
    Ok(Buildings {
        count: rows.len(),
        ids: rows.into_iter().map(|b| b.id).collect(),
    })
}

#[derive(Output)]
struct RawAndTyped {
    raw: String,
    id: String,
}

#[get("/both/{port}")]
async fn both(port: Path<u16>, http: Http) -> Result<RawAndTyped> {
    let response = http
        .get(&format!("http://127.0.0.1:{port}/both"))
        .header("Accept", "application/json")
        .send()
        .await?;
    let raw = response.text()?;
    let building = response.json::<Building>()?;
    Ok(RawAndTyped {
        raw,
        id: building.id,
    })
}

async fn service(body: &'static str) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0u8; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        let answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(answer.as_bytes()).await.unwrap();
        let _ = stream.shutdown().await;
    });
    port
}

async fn get(path: String) -> String {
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
    let raw = format!("GET /api{path} HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n");
    stream.write_all(raw.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    response
}

fn body(response: &str) -> &str {
    response.split("\r\n\r\n").nth(1).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_geometry_of_any_depth_is_read_kept_and_written_as_it_is() {
    let port = service(
        r#"{"id":"p1","extra":true,"geometry":{"type":"MultiPolygon","coordinates":[[[[2.3,48.8],[2.4,48.8],[2.4,48.9],[2.3,48.8]]]]}}"#,
    )
    .await;
    let response = get(format!("/parcel/{port}")).await;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert_eq!(
        body(&response),
        r#"{"id":"p1","kind":"MultiPolygon","geometry":{"coordinates":[[[[2.3,48.8],[2.4,48.8],[2.4,48.9],[2.3,48.8]]]],"type":"MultiPolygon"}}"#
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_field_that_is_null_or_missing_is_missing_unless_it_is_an_option() {
    let port = service(r#"{"id":"p1","geometry":null}"#).await;
    let response = get(format!("/parcel/{port}")).await;
    assert!(response.starts_with("HTTP/1.1 502"), "{response}");
    assert!(response.contains(r#""code":"UPS0004""#), "{response}");
    assert!(response.contains("`geometry`"), "{response}");
}

#[tokio::test(flavor = "multi_thread")]
async fn json_value_reads_any_root() {
    for (answer, written) in [
        (r#"[{"a":1},[2],"x"]"#, r#"[{"a":1},[2],"x"]"#),
        (r#"{"b":1,"a":[]}"#, r#"{"a":[],"b":1}"#),
        ("42", "42"),
        (r#""text""#, r#""text""#),
        ("null", "null"),
    ] {
        let port = service(answer).await;
        let response = get(format!("/any/{port}")).await;
        assert!(response.starts_with("HTTP/1.1 200"), "{answer}: {response}");
        assert_eq!(
            body(&response),
            format!(r#"{{"raw":{written}}}"#),
            "{answer}"
        );
    }
    let port = service("<html>Bad gateway</html>").await;
    let response = get(format!("/any/{port}")).await;
    assert!(response.starts_with("HTTP/1.1 502"), "{response}");
    assert!(response.contains(r#""code":"UPS0004""#), "{response}");
    assert!(response.contains("not valid JSON"), "{response}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_root_list_of_inputs_is_read_tolerating_undeclared_fields_and_rules() {
    // `floors` of 0 breaks `min = 1`, and `extra` is not declared: neither is the service's
    // contract to enforce.
    let port = service(r#"[{"id":"b1","floors":3,"extra":1},{"id":"b2","floors":0}]"#).await;
    let response = get(format!("/rows/{port}")).await;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert_eq!(body(&response), r#"{"count":2,"ids":["b1","b2"]}"#);
    let port = service("[]").await;
    let response = get(format!("/rows/{port}")).await;
    assert_eq!(body(&response), r#"{"count":0,"ids":[]}"#);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_send_gives_both_the_text_and_the_typed_fields() {
    // `extra` is not declared by `Building`, and the spacing and order are the service's.
    let port = service(r#"{ "floors": 2, "extra": [1], "id": "b1" }"#).await;
    let response = get(format!("/both/{port}")).await;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert_eq!(
        body(&response),
        r#"{"raw":"{ \"floors\": 2, \"extra\": [1], \"id\": \"b1\" }","id":"b1"}"#
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_root_object_where_a_list_is_expected_is_ups0004_with_its_cause() {
    let port = service(r#"{"items":[]}"#).await;
    let response = get(format!("/rows/{port}")).await;
    assert!(response.starts_with("HTTP/1.1 502"), "{response}");
    assert!(response.contains(r#""code":"UPS0004""#), "{response}");
    assert!(
        response.contains("expected a JSON list, found an object"),
        "{response}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_item_that_does_not_fit_is_ups0004_and_names_the_item() {
    let port =
        service(r#"[{"id":"b1","floors":3},{"id":"b2","floors":"many"},{"floors":1}]"#).await;
    let response = get(format!("/rows/{port}")).await;
    assert!(response.starts_with("HTTP/1.1 502"), "{response}");
    assert!(response.contains(r#""code":"UPS0004""#), "{response}");
    assert!(response.contains("item 1: `floors`"), "{response}");

    let port = service(r#"[{"id":"b1","floors":3},7]"#).await;
    let response = get(format!("/rows/{port}")).await;
    assert!(
        response.contains("item 1: expected a JSON object, found a number"),
        "{response}"
    );

    let port = service("not json").await;
    let response = get(format!("/rows/{port}")).await;
    assert!(response.contains(r#""code":"UPS0004""#), "{response}");
    assert!(response.contains("not valid JSON"), "{response}");
}

#[test]
fn a_body_reads_json_value_fields_and_tests_send_and_read_them() {
    let read = |text: &str| {
        let value = balise_core::json::parse(text.as_bytes()).unwrap();
        Parcel::from_fields(Fields::from_json(value).unwrap())
    };
    let parcel = read(r#"{"id":"p","geometry":[1,[2]],"note":null}"#)
        .ok()
        .unwrap();
    assert_eq!(parcel.geometry.to_string(), "[1,[2]]");
    assert!(parcel.note.is_none());
    let errors = read(r#"{"id":"p"}"#).err().unwrap();
    assert_eq!(errors[0].field, "geometry");
    assert_eq!(errors[0].code.code(), "VAL0004");

    let view = ParcelView {
        id: "p".into(),
        kind: "x".into(),
        geometry: JsonValue::object([("k".to_string(), JsonValue::from(1))]),
    };
    let mut text = String::new();
    Output::write_json(&view, &mut text);
    assert_eq!(text, r#"{"id":"p","kind":"x","geometry":{"k":1}}"#);

    let mut sent = String::new();
    view.geometry.write_sent(&mut sent);
    assert_eq!(sent, r#"{"k":1}"#);
    let back = <JsonValue as ReadJson>::read_json(JsonValue::parse(&sent).unwrap()).unwrap();
    assert_eq!(back, view.geometry);

    // `Json<JsonValue>` and the containers work too.
    let mut text = String::new();
    Json(JsonValue::from(true)).write_json(&mut text);
    assert_eq!(text, "true");
}

#[derive(Input)]
struct Holder {
    list: Vec<JsonValue>,
    map: Map<JsonValue>,
    wrapped: Json<JsonValue>,
    maybe: Option<JsonValue>,
    patch: Patch<JsonValue>,
}

#[test]
fn json_values_are_held_by_lists_maps_and_documents_and_described_as_json() {
    let value = balise_core::json::parse(
        br#"{"list":[1,null,"a",[2]],"map":{"k":{"x":[]}},"wrapped":[true],"maybe":null}"#,
    )
    .unwrap();
    let holder = Holder::from_fields(Fields::from_json(value).unwrap())
        .ok()
        .unwrap();
    assert_eq!(holder.list.len(), 4);
    assert!(holder.list[1].is_null());
    assert_eq!(
        holder.map.get("k").unwrap()["x"]
            .as_array()
            .map(<[JsonValue]>::len),
        Some(0)
    );
    assert_eq!(holder.wrapped.0.to_string(), "[true]");
    assert!(holder.maybe.is_none());
    assert_eq!(holder.patch, Patch::Unchanged);

    use balise::__private::describe::{DescribeInput, DescribeOutput, Type, Types};
    let mut types = Types::default();
    assert_eq!(
        <JsonValue as DescribeInput>::describe(&mut types),
        Type::Json
    );
    assert_eq!(
        <JsonValue as DescribeOutput>::describe(&mut types),
        Type::Json
    );
    assert_eq!(
        <Json<JsonValue> as DescribeInput>::describe(&mut types).rust(),
        "JsonValue"
    );
    assert_eq!(
        <Vec<JsonValue> as DescribeOutput>::describe(&mut types).rust(),
        "Vec<JsonValue>"
    );
    assert_eq!(Type::Json.to_value().to_string(), r#"{"kind":"json"}"#);
}

#[test]
fn an_option_reads_an_empty_body_or_null_as_none_and_the_others_do_not() {
    for body in ["", " \r\n\t", "null", " null\n"] {
        let body = body.as_bytes();
        assert_eq!(read_upstream::<Option<JsonValue>>(body), Ok(None));
        assert!(matches!(read_upstream::<Option<Building>>(body), Ok(None)));
        assert!(matches!(
            read_upstream::<Option<Vec<Building>>>(body),
            Ok(None)
        ));
    }
    for body in ["", " \n"] {
        let empty = Some("the answer is empty".to_string());
        let body = body.as_bytes();
        assert_eq!(read_upstream::<JsonValue>(body).err(), empty);
        assert_eq!(read_upstream::<Building>(body).err(), empty);
        assert_eq!(read_upstream::<Vec<Building>>(body).err(), empty);
    }
    let one = read_upstream::<Option<Building>>(br#"{"id":"b1","floors":2}"#).unwrap();
    assert_eq!(one.map(|b| b.id), Some("b1".to_string()));
    let list = read_upstream::<Option<Vec<Building>>>(b"[]").unwrap();
    assert_eq!(list.map(|l| l.len()), Some(0));
    assert!(read_upstream::<Option<Building>>(b"{}").is_err());
    assert!(read_upstream::<Option<JsonValue>>(b"<html>").is_err());
}

/// What a project's test writes: helpers that return and change the value of `json!`.
mod test_helpers {
    use balise::prelude::*;
    use balise::test::*;

    fn base() -> JsonValue {
        json!({ "quantity": 1, "lines": [{ "sku": "a" }], "contact": "ann@example.com" })
    }

    fn with_quantity(body: &mut JsonValue, quantity: i64) {
        body["quantity"] = json!(quantity);
    }

    #[test]
    fn a_helper_returns_and_changes_the_value_of_json() {
        let mut body = base();
        with_quantity(&mut body, 0);
        body["lines"][0]["sku"] = json!("b");
        body["note"] = json!(null);
        assert_eq!(body.remove("contact"), Some(json!("ann@example.com")));
        assert_eq!(body.remove("contact"), None);
        assert_eq!(
            body.to_string(),
            r#"{"lines":[{"sku":"b"}],"note":null,"quantity":0}"#
        );
    }

    #[test]
    fn json_sorts_keys_and_keeps_the_last_duplicate_as_parsing_does() {
        let written = json!({ "b": 1, "a": { "d": 1, "c": [{ "f": 1, "e": 2 }] }, "b": 2 });
        let text = r#"{"b":1,"a":{"d":1,"c":[{"f":1,"e":2}]},"b":2}"#;
        assert_eq!(written, JsonValue::parse(text).unwrap());
    }
}
