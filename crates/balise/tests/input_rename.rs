//! `#[input(rename = "…")]`: reads a field under another key in JSON, query strings,
//! multipart bodies and upstream responses, while links to models stay on the Rust field name.

use std::sync::Arc;

use balise::__private::describe::{self, Types};
use balise::__private::orm::{Engine, test_database};
use balise::__private::wire::{ReadJson, SendJson};
use balise::__private::{FieldErrors, Fields, Input, routes};
use balise::prelude::*;
use balise::test::json;
use balise_core::config::{Config, Environment};
use balise_core::handler::Response;
use balise_core::json::Value;
use balise_core::limits::RouteLimits;
use balise_core::router::Router;
use balise_engine::{Call, CallBody, Server};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

#[derive(Model, Debug)]
#[model(public)]
pub struct Listing {
    pub id: ListingId,
    #[field(unique, length(min = 3, max = 32))]
    pub ban_id: String,
    #[field(min = 1, max = 100)]
    pub seat_count: u32,
    #[field(email)]
    pub email: String,
    #[field(check = "length(label) > 0", constraint = "listings_label_not_empty")]
    pub label: String,
}

#[derive(Debug, PartialEq, Input)]
#[input(model = Listing)]
pub struct CreateListing {
    #[input(rename = "banId")]
    pub ban_id: String,
    #[input(rename = "seatCount", max = 50)]
    pub seat_count: u32,
    #[input(rename = "contactEmail")]
    pub email: String,
    #[input(rename = "display-label")]
    pub label: String,
}

#[derive(Debug, PartialEq, Input)]
#[input(model = Listing)]
pub struct UpdateListing {
    #[input(rename = "banId")]
    pub ban_id: Patch<String>,
    #[input(rename = "seatCount")]
    pub seat_count: Patch<u32>,
    #[input(rename = "display-label")]
    pub label: Patch<String>,
}

#[derive(Debug, PartialEq, Input)]
pub struct CreateBundle {
    #[input(rename = "bundle-name")]
    pub name: String,
    #[input(rename = "mainListing")]
    pub listing: CreateListing,
}

#[derive(Debug, PartialEq, Input)]
pub struct RenamedItem {
    #[input(rename = "itemCode", length(min = 2))]
    pub item_code: String,
    #[input(rename = "@type")]
    pub kind: String,
}

#[derive(Debug, PartialEq, Input)]
pub struct ExternalPayload {
    #[input(rename = "banId", default = "ban_default")]
    pub ban_id: String,
    #[input(rename = "ban-id")]
    pub hyphen_id: String,
    #[input(rename = "@type")]
    pub kind: String,
    #[input(rename = "apiKey", secret)]
    pub api_key: String,
    #[input(rename = "pw")]
    pub password: String,
    #[input(rename = "nestedItem")]
    pub nested: RenamedItem,
    #[input(rename = "lineItems")]
    pub lines: Vec<RenamedItem>,
}

#[derive(Debug, PartialEq, Input)]
pub struct RenamedQuery {
    #[input(rename = "banId")]
    pub ban_id: String,
    #[input(rename = "per-page", default = 20)]
    pub per_page: u32,
}

#[derive(Input)]
pub struct RenamedUpload {
    #[input(rename = "displayName")]
    pub display_name: String,
    #[input(rename = "avatar-file", max_size = "1KB", types("image/png"))]
    pub photo: File,
}

#[derive(Debug, PartialEq, Output)]
#[output(from = Listing)]
pub struct ListingView {
    pub id: ListingId,
    pub ban_id: String,
    pub seat_count: u32,
    pub email: String,
    pub label: String,
}

#[derive(Output)]
struct UploadEcho {
    display_name: String,
    size: u64,
}

#[post("/listings")]
async fn create_listing(db: Db, input: Body<CreateListing>) -> Result<Created<ListingView>> {
    let row = Listing::create(
        db,
        NewListing {
            ban_id: input.ban_id,
            seat_count: input.seat_count,
            email: input.email,
            label: input.label,
        },
    )
    .await?;
    Ok(Created(row.into()))
}

#[patch("/listings/{id}")]
async fn update_listing(
    db: Db,
    id: Path<ListingId>,
    input: Body<UpdateListing>,
) -> Result<ListingView> {
    let locked = Listing::get(db, id).for_update().await?;
    let updated = locked.update(db, |row| input.apply_to(row)).await?;
    Ok(updated.into())
}

#[post("/bundles")]
async fn create_bundle(db: Db, input: Body<CreateBundle>) -> Result<Created<ListingView>> {
    let _ = input.name;
    let row = Listing::create(
        db,
        NewListing {
            ban_id: input.listing.ban_id,
            seat_count: input.listing.seat_count,
            email: input.listing.email,
            label: input.listing.label,
        },
    )
    .await?;
    Ok(Created(row.into()))
}

#[post("/uploads")]
async fn upload(input: Body<RenamedUpload>) -> Result<Created<UploadEcho>> {
    Ok(Created(UploadEcho {
        display_name: input.display_name,
        size: input.photo.size(),
    }))
}

fn from_json<T: Input>(json: &str) -> Result<T, FieldErrors> {
    let value = balise_core::json::parse(json.as_bytes()).unwrap();
    T::from_fields(Fields::from_json(value).unwrap())
}

fn errors(result: Result<impl std::fmt::Debug, FieldErrors>) -> Vec<String> {
    result
        .unwrap_err()
        .into_iter()
        .map(|e| format!("{} {} {}", e.field, e.code.code(), e.message))
        .collect()
}

/// The databases to run on: a fresh SQLite file, and PostgreSQL when given.
fn databases(test: &str) -> Vec<(Engine, String)> {
    let path = std::env::temp_dir().join(format!("balise-input-rename-{test}.sqlite3"));
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    let mut targets = vec![(Engine::Sqlite, format!("sqlite://{}", path.display()))];
    match std::env::var("BALISE_TEST_POSTGRES") {
        Ok(url) => targets.push((Engine::Postgres, url)),
        Err(_) => {
            eprintln!("PostgreSQL skipped: set BALISE_TEST_POSTGRES, or run `just test-postgres`")
        }
    }
    targets
}

/// One test at a time: they share the database of `Db`.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn test_server() -> Arc<Server> {
    let config = Config::defaults(Environment::Test);
    let router = Router::build(routes(), &config.api_base()).unwrap();
    Arc::new(Server::new(router, &config))
}

/// Sends a JSON body through `SendJson` (the same path `TestApp::body` uses).
async fn call(server: &Arc<Server>, method: &str, path: &str, body: impl SendJson) -> Response {
    let mut text = String::new();
    body.write_sent(&mut text);
    let call = Call {
        method: method.to_string(),
        path: format!("/api{path}"),
        query: String::new(),
        headers: vec![("content-type".to_string(), "application/json".to_string())],
        body: CallBody::Bytes(text.into_bytes()),
    };
    balise_engine::answer(server.clone(), call, false).await
}

fn read_json<T: ReadJson>(response: &Response) -> T {
    let value = balise_core::json::parse(&response.body).unwrap();
    T::read_json(value).unwrap()
}

/// The `(code, fields)` of an error response, as `(field, code)` pairs.
fn error_summary(response: &Response) -> (String, Vec<(String, String)>) {
    let Value::Object(root) = balise_core::json::parse(&response.body).unwrap() else {
        panic!("expected JSON object");
    };
    let Some((_, Value::Object(error))) = root.into_iter().find(|(k, _)| k == "error") else {
        panic!("expected `error` object");
    };
    let mut code = String::new();
    let mut fields = Vec::new();
    for (k, v) in error {
        match (k.as_str(), v) {
            ("code", Value::String(c)) => code = c,
            ("fields", Value::Object(entries)) => {
                for (name, detail) in entries {
                    if let Value::Object(parts) = detail
                        && let Some((_, Value::String(fc))) =
                            parts.into_iter().find(|(pk, _)| pk == "code")
                    {
                        fields.push((name, fc));
                    }
                }
            }
            _ => {}
        }
    }
    (code, fields)
}

#[test]
fn body_query_upstream_and_nested_error_keys_use_the_wire_name() {
    let ok = ExternalPayload::from_json_text(
        r#"{
            "ban-id": "h1",
            "@type": "Address",
            "apiKey": "k",
            "pw": "p",
            "nestedItem": { "itemCode": "ab", "@type": "Sub" },
            "lineItems": [{ "itemCode": "cd", "@type": "Row" }]
        }"#,
    )
    .unwrap();
    assert_eq!(ok.ban_id, "ban_default");
    assert_eq!(ok.hyphen_id, "h1");
    assert_eq!(ok.kind, "Address");
    assert_eq!(ok.nested.item_code, "ab");
    assert_eq!(ok.lines[0].kind, "Row");

    // Errors, nested and listed, plus VAL0007 suggestions and secret redaction.
    let err = from_json::<ExternalPayload>(
        r#"{
            "ban_id": "wrong-key",
            "ban-id": 42,
            "apiKey": 12345,
            "pw": 99999,
            "nestedItem": { "itemCode": "x" },
            "lineItems": [{ "itemCode": "ok", "@type": "Row" }, { "itemCode": "y", "@type": 7 }]
        }"#,
    );
    assert_eq!(
        errors(err),
        [
            "ban-id VAL0005 must be text, not `42`",
            "@type VAL0004 is required",
            "apiKey VAL0005 must be text, not ***",
            "pw VAL0005 must be text, not ***",
            "nestedItem.itemCode VAL0006 must have at least 2 characters",
            "nestedItem.@type VAL0004 is required",
            "lineItems.1.itemCode VAL0006 must have at least 2 characters",
            "lineItems.1.@type VAL0005 must be text, not `7`",
            "ban_id VAL0007 is not a field of this input; did you mean `banId`?",
        ]
    );

    // Query strings read under the wire name.
    let pairs = [("banId", "b_42"), ("per-page", "50")]
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .to_vec();
    let query = RenamedQuery::from_fields(Fields::from_query(pairs)).unwrap();
    assert_eq!(
        query,
        RenamedQuery {
            ban_id: "b_42".into(),
            per_page: 50,
        }
    );

    // `read_upstream` reads wire names, skips rules and unknown fields, and names errors by wire name.
    let upstream: RenamedItem =
        balise_core::input::read_upstream(br#"{"itemCode": "x", "@type": "Place", "extra": true}"#)
            .unwrap();
    assert_eq!(
        upstream,
        RenamedItem {
            item_code: "x".into(),
            kind: "Place".into(),
        }
    );
    let upstream_err =
        balise_core::input::read_upstream::<RenamedItem>(br#"{"itemCode": 1}"#).unwrap_err();
    assert!(upstream_err.contains("`itemCode`"), "{upstream_err}");
    assert!(upstream_err.contains("`@type`"), "{upstream_err}");
}

#[test]
fn inherited_rules_fakes_and_descriptions_keep_the_model_link() {
    // Inherited model rules (`length(min = 3)` on `ban_id`, `min = 1` on `seat_count`, `email`)
    // plus the input's own `max = 50` report under the wire names.
    let err = from_json::<CreateListing>(
        r#"{"banId": "ab", "seatCount": 0, "contactEmail": "not-an-email", "display-label": "ok"}"#,
    );
    assert_eq!(
        errors(err),
        [
            "banId VAL0006 must have from 3 to 32 characters",
            "seatCount VAL0006 must be at least 1",
            "contactEmail VAL0006 must be an email address",
        ]
    );
    let err = from_json::<CreateListing>(
        r#"{"banId": "abc", "seatCount": 75, "contactEmail": "a@example.com", "display-label": "ok"}"#,
    );
    assert_eq!(errors(err), ["seatCount VAL0006 must be at most 50"]);

    // `fake()` uses the Rust field name for model hints (unique numbering, email domain, bounds)
    // and `SendJson` writes the wire names.
    let first = CreateListing::fake();
    let second = CreateListing::fake();
    assert_ne!(first.ban_id, second.ban_id);
    assert!(first.email.contains('@'), "{}", first.email);
    assert!((1..=50).contains(&first.seat_count), "{}", first.seat_count);
    let mut sent = String::new();
    first.write_sent(&mut sent);
    assert!(sent.contains(r#""banId":"#), "{sent}");
    assert!(sent.contains(r#""seatCount":"#), "{sent}");
    assert!(sent.contains(r#""contactEmail":"#), "{sent}");
    assert!(sent.contains(r#""display-label":"#), "{sent}");
    assert!(!sent.contains(r#""ban_id":"#), "{sent}");

    // `DescribeInput` names fields by wire name and still attaches inherited model rules.
    let mut types = Types::default();
    let route = routes()
        .iter()
        .find(|r| r.function == "create_listing")
        .unwrap();
    describe::route(route, &mut types).unwrap();
    let described = types
        .named()
        .iter()
        .find(|t| describe::name_of(t.declared.path) == "CreateListing")
        .unwrap();
    let (_, fields) = described.input.as_ref().unwrap();
    let names: Vec<&str> = fields.iter().map(|f| f.name).collect();
    assert_eq!(
        names,
        ["banId", "seatCount", "contactEmail", "display-label"]
    );
    assert!(!fields[0].inherited.is_empty(), "ban_id inherited rules");
    assert!(
        !fields[1].inherited.is_empty(),
        "seat_count inherited rules"
    );
    assert!(!fields[2].inherited.is_empty(), "email inherited rules");
}

#[tokio::test(flavor = "multi_thread")]
async fn test_app_patch_and_database_errors_use_the_wire_name() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("patch_and_db_errors") {
        let _db = test_database(engine, &url).await.unwrap();
        let server = test_server();

        // `TestApp` (`SendJson`) sends `CreateListing` under its wire names.
        let created = call(
            &server,
            "POST",
            "/listings",
            CreateListing {
                ban_id: "ban_001".into(),
                seat_count: 10,
                email: "host@example.com".into(),
                label: "Main".into(),
            },
        )
        .await;
        assert_eq!(created.status, 201, "{engine:?}");
        let view: ListingView = read_json(&created);
        assert_eq!(view.ban_id, "ban_001");
        assert_eq!(view.seat_count, 10);

        // `Patch` with a model link: `SendJson` sends renamed keys, `apply_to` updates the row.
        let patched = call(
            &server,
            "PATCH",
            &format!("/listings/{}", view.id),
            UpdateListing {
                ban_id: Patch::Unchanged,
                seat_count: Patch::Set(25),
                label: Patch::Set("Updated".into()),
            },
        )
        .await;
        assert_eq!(patched.status, 200, "{engine:?}");
        let updated: ListingView = read_json(&patched);
        assert_eq!(updated.ban_id, "ban_001");
        assert_eq!(updated.seat_count, 25);
        assert_eq!(updated.label, "Updated");

        // Database unique violation at the root is keyed by the wire name (`banId`), not `ban_id`.
        let dup = call(
            &server,
            "POST",
            "/listings",
            CreateListing {
                ban_id: "ban_001".into(),
                seat_count: 5,
                email: "other@example.com".into(),
                label: "Dup".into(),
            },
        )
        .await;
        assert_eq!(dup.status, 409, "{engine:?}");
        assert_eq!(
            error_summary(&dup),
            ("DB0027".into(), vec![("banId".into(), "DB0027".into())]),
            "{engine:?}"
        );

        // Database check violation at the root is keyed by the wire name (`display-label`).
        let empty_label = call(
            &server,
            "POST",
            "/listings",
            json!({
                "banId": "ban_002",
                "seatCount": 5,
                "contactEmail": "other@example.com",
                "display-label": ""
            }),
        )
        .await;
        assert_eq!(empty_label.status, 422, "{engine:?}");
        assert_eq!(
            error_summary(&empty_label),
            (
                "DB0030".into(),
                vec![("display-label".into(), "VAL0006".into())]
            ),
            "{engine:?}"
        );

        // Database errors on a nested renamed input are keyed by both renamed segments.
        let nested_dup = call(
            &server,
            "POST",
            "/bundles",
            CreateBundle {
                name: "Pack".into(),
                listing: CreateListing {
                    ban_id: "ban_001".into(),
                    seat_count: 5,
                    email: "nested@example.com".into(),
                    label: "Nested".into(),
                },
            },
        )
        .await;
        assert_eq!(nested_dup.status, 409, "{engine:?}");
        assert_eq!(
            error_summary(&nested_dup),
            (
                "DB0027".into(),
                vec![("mainListing.banId".into(), "DB0027".into())]
            ),
            "{engine:?}"
        );

        let nested_check = call(
            &server,
            "POST",
            "/bundles",
            json!({
                "bundle-name": "Pack",
                "mainListing": {
                    "banId": "ban_003",
                    "seatCount": 5,
                    "contactEmail": "nested@example.com",
                    "display-label": ""
                }
            }),
        )
        .await;
        assert_eq!(nested_check.status, 422, "{engine:?}");
        assert_eq!(
            error_summary(&nested_check),
            (
                "DB0030".into(),
                vec![("mainListing.display-label".into(), "VAL0006".into())]
            ),
            "{engine:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn multipart_reads_renamed_text_and_file_parts() {
    let storage = std::env::temp_dir().join("balise-input-rename-uploads");
    balise_core::file::set_storage(&storage.display().to_string());
    let config = Config::defaults(Environment::Dev);
    let limits = RouteLimits::resolve(routes(), &config, "").unwrap();
    let router = Router::build(routes(), &config.api_base()).unwrap();
    let server = Server::with_limits(router, &config, limits);
    let listener = balise_engine::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(balise_engine::serve(
        listener,
        Arc::new(server),
        std::future::pending(),
    ));

    let form = |parts: &[(&str, Option<&str>, &[u8])]| -> Vec<u8> {
        let mut out = Vec::new();
        for (name, filename, content) in parts {
            out.extend_from_slice(b"--b\r\nContent-Disposition: form-data; name=\"");
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(b"\"");
            if let Some(filename) = filename {
                out.extend_from_slice(b"; filename=\"");
                out.extend_from_slice(filename.as_bytes());
                out.extend_from_slice(b"\"");
            }
            out.extend_from_slice(b"\r\n\r\n");
            out.extend_from_slice(content);
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(b"--b--\r\n");
        out
    };
    let send = async |body: &[u8]| -> String {
        let mut stream = TcpStream::connect(address).await.unwrap();
        let head = format!(
            "POST /api/uploads HTTP/1.1\r\nHost: test\r\nConnection: close\r\nContent-Type: multipart/form-data; boundary=b\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        response
    };

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
    let ok = send(&form(&[
        ("displayName", None, b"Ada"),
        ("avatar-file", Some("ada.png"), PNG),
    ]))
    .await;
    assert!(ok.starts_with("HTTP/1.1 201"), "{ok}");
    assert!(
        ok.contains(&format!(r#"{{"display_name":"Ada","size":{}}}"#, PNG.len())),
        "{ok}"
    );

    // Wrong file content type names the wire part name.
    let bad_type = send(&form(&[
        ("displayName", None, b"Ada"),
        ("avatar-file", Some("ada.png"), b"%PDF-1.7"),
    ]))
    .await;
    assert!(bad_type.starts_with("HTTP/1.1 415"), "{bad_type}");
    assert!(bad_type.contains("`avatar-file`"), "{bad_type}");

    // Missing file part names the wire part name.
    let missing = send(&form(&[("displayName", None, b"Ada")])).await;
    assert!(missing.starts_with("HTTP/1.1 422"), "{missing}");
    assert!(
        missing.contains(r#""avatar-file":{"code":"VAL0004","rule":"required","params":{},"message":"is required"}"#),
        "{missing}"
    );
}
