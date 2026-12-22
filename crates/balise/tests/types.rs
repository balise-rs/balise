//! The types of fields on real databases: SQLite in a temporary file, and PostgreSQL when
//! `TEST_BALISE_POSTGRES` holds the URL of a database the tests may empty (`just
//! test-postgres`). In a test binary of its own: the models of a binary are its tables.

mod common;

use balise::__private::orm::{Engine, test_database};
use balise::__private::{Fields, Input, Output};
use balise::prelude::*;

#[derive(Input, Output, Debug, Clone, PartialEq)]
pub struct Address {
    #[input(length(min = 2))]
    pub city: String,
    pub lines: Vec<String>,
}

#[derive(Input, Output, Debug, Clone, PartialEq)]
pub struct Contact {
    pub name: String,
    pub phone: Option<String>,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct Shop {
    pub id: ShopId,
    pub name: String,
    pub opens: Time,
    pub closes: Option<Time>,
    pub address: Json<Address>,
    pub contacts: Json<Vec<Contact>>,
}

/// The raw answer of a service, kept as it came.
#[derive(Model, Debug)]
#[model(public)]
pub struct Capture {
    pub id: CaptureId,
    pub label: String,
    pub raw: JsonValue,
    pub extra: Option<JsonValue>,
    pub typed: Json<Address>,
}

#[derive(Input, Debug)]
pub struct CreateShop {
    pub name: String,
    pub address: Address,
    pub contacts: Vec<Contact>,
}

#[derive(Output)]
#[output(from = Shop)]
pub struct ShopView {
    pub name: String,
    pub opens: Time,
    pub address: Json<Address>,
}

#[derive(Output)]
pub struct Counter {
    pub value: i64,
}

/// The databases to run on: a fresh SQLite file, and PostgreSQL when given. `Db` is the one
/// last opened, so each is opened when its turn comes.
fn databases(test: &str) -> Vec<(Engine, String)> {
    let path = common::temp_sqlite(&format!("types-{test}"));
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    let mut targets = vec![(Engine::Sqlite, format!("sqlite://{}", path.display()))];
    match std::env::var("TEST_BALISE_POSTGRES") {
        Ok(url) => targets.push((Engine::Postgres, url)),
        Err(_) => {
            eprintln!("PostgreSQL skipped: set TEST_BALISE_POSTGRES, or run `just test-postgres`")
        }
    }
    targets
}

/// One test at a time: they share the database of `Db`.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn shop(name: &str, opens: &str) -> NewShop {
    NewShop {
        name: name.into(),
        opens: opens.parse().unwrap(),
        closes: Time::new(19, 30, 0),
        address: Json(Address {
            city: "Lyon".into(),
            lines: vec!["1 rue Neuve".into()],
        }),
        contacts: Json(vec![Contact {
            name: "Ann".into(),
            phone: None,
        }]),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn times_and_documents_round_trip() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("round_trip") {
        let db = test_database(engine, &url).await.unwrap();
        let early = Shop::create(db, shop("Early", "07:15")).await.unwrap();
        Shop::create(db, shop("Late", "10:00:30.5")).await.unwrap();

        let read = Shop::get(db, early.id).await.unwrap();
        assert_eq!(read.opens.to_string(), "07:15:00", "{engine:?}");
        assert_eq!(read.closes, Time::new(19, 30, 0));
        assert_eq!(read.address.city, "Lyon");
        assert_eq!(read.contacts[0].name, "Ann");

        // Times compare and sort, and page with a cursor.
        let before_nine = Shop::query()
            .filter(|s| s.opens.lt(Time::new(9, 0, 0).unwrap()))
            .count(db)
            .await
            .unwrap();
        assert_eq!(before_nine, 1, "{engine:?}");
        let first = Shop::query()
            .order_by(|s| s.opens.desc())
            .page(db, PageParams::from_query("per_page=1").unwrap())
            .await
            .unwrap();
        assert_eq!(first.items[0].name, "Late");
        let cursor = first.next_cursor.unwrap();
        let next = Shop::query()
            .order_by(|s| s.opens.desc())
            .page(
                db,
                PageParams::from_query(&format!("per_page=1&cursor={cursor}")).unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(next.items[0].name, "Early", "{engine:?}");

        // A document is written as it is in a view.
        let mut json = String::new();
        ShopView::from(read).write_json(&mut json);
        assert_eq!(
            json,
            r#"{"name":"Early","opens":"07:15:00","address":{"city":"Lyon","lines":["1 rue Neuve"]}}"#
        );

        // Read back, a document's types are checked, not its rules: `L` is too short for an
        // input, and still read; a missing field is not.
        db.execute(
            "UPDATE shops SET address = $1 WHERE name = 'Late'",
            (Json(Address {
                city: "L".into(),
                lines: Vec::new(),
            }),),
        )
        .await
        .unwrap();
        let late = Shop::query()
            .filter(|s| s.name.eq("Late"))
            .one(db)
            .await
            .unwrap();
        assert_eq!(late.address.city, "L");
        let document = r#"{"lines":[]}"#.to_string();
        let raw = match engine {
            Engine::Postgres => "UPDATE shops SET address = $1::jsonb WHERE name = 'Late'",
            Engine::Sqlite => "UPDATE shops SET address = $1 WHERE name = 'Late'",
        };
        db.execute(raw, (document,)).await.unwrap();
        let error = Shop::query()
            .filter(|s| s.name.eq("Late"))
            .one(db)
            .await
            .unwrap_err();
        assert_eq!(error.code(), "DB0018", "{engine:?}");
        assert!(error.message().contains("`$.city`"), "{}", error.message());
    }
}

#[test]
fn an_input_holds_objects_and_names_their_fields() {
    let read = |json: &str| {
        let value = balise_core::json::parse(json.as_bytes()).unwrap();
        CreateShop::from_fields(Fields::from_json(value).unwrap())
    };
    let shop = read(
        r#"{"name": "Corner", "address": {"city": "Lyon", "lines": []}, "contacts": [{"name": "Ann"}]}"#,
    )
    .unwrap();
    assert_eq!(shop.address.city, "Lyon");
    assert_eq!(shop.contacts[0].phone, None);

    let errors = read(
        r#"{"name": "Corner", "address": {"city": "L", "lines": [], "zip": 1}, "contacts": [{"name": "Ann"}, {"phone": "1"}]}"#,
    )
    .unwrap_err();
    let fields: Vec<&str> = errors.iter().map(|e| e.field.as_str()).collect();
    assert_eq!(fields, ["address.city", "address.zip", "contacts.1.name"]);
    let errors = read(r#"{"name": "Corner", "address": "Lyon", "contacts": []}"#).unwrap_err();
    assert_eq!(errors[0].field, "address");
    assert!(
        errors[0]
            .message
            .contains("an object with the fields of `Address`"),
        "{}",
        errors[0].message
    );
}

#[test]
fn an_integer_beyond_javascript_is_never_written() {
    let mut json = String::new();
    Counter { value: 1 << 53 }.write_json(&mut json);
    assert_eq!(json, r#"{"value":9007199254740992}"#);
    let panic = std::panic::catch_unwind(|| {
        let mut json = String::new();
        Counter {
            value: -(1 << 53) - 1,
        }
        .write_json(&mut json);
    })
    .unwrap_err();
    assert_eq!(
        panic.downcast_ref::<String>().unwrap(),
        "RUN0012: `-9007199254740993` cannot be written in JSON: beyond 2^53, JavaScript rounds it"
    );
}

#[test]
fn the_schema_has_the_types_of_each_engine() {
    use balise_orm::tables;
    for (engine, time, json) in [
        (Engine::Postgres, "time", "jsonb"),
        (Engine::Sqlite, "TEXT", "TEXT"),
    ] {
        let tables = tables(engine).unwrap();
        let shops = tables.iter().find(|t| t.name == "shops").unwrap();
        let column = |name: &str| shops.columns.iter().find(|c| c.name == name).unwrap();
        assert_eq!(column("opens").sql, time);
        assert_eq!(column("address").sql, json);
        let check = column("address").check.clone();
        match engine {
            Engine::Sqlite => assert_eq!(check.as_deref(), Some("json_valid(address)")),
            Engine::Postgres => assert_eq!(check, None),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_json_value_of_any_shape_round_trips_through_a_column() {
    let _one = ONE.lock().await;
    let address = || {
        Json(Address {
            city: "Lyon".into(),
            lines: Vec::new(),
        })
    };
    for (engine, url) in databases("json_value") {
        let db = test_database(engine, &url).await.unwrap();
        for (label, text) in [
            ("array", r#"[{"id":1,"tags":["a","b"]},null,2.5]"#),
            ("object", r#"{"a":{"b":[[1,2],[3]]},"z":true}"#),
            ("scalar", "42"),
            ("null", "null"),
        ] {
            let raw = JsonValue::parse(text).unwrap();
            let created = Capture::create(
                db,
                NewCapture {
                    label: label.into(),
                    raw: raw.clone(),
                    extra: Some(raw.clone()),
                    typed: address(),
                },
            )
            .await
            .unwrap();
            let read = Capture::get(db, created.id).await.unwrap();
            assert_eq!(read.raw, raw, "{engine:?} {label}");
            assert_eq!(read.extra, Some(raw), "{engine:?} {label}");
            assert_eq!(read.raw.to_string(), text, "{engine:?} {label}");
        }
        let unset = Capture::create(
            db,
            NewCapture {
                label: "none".into(),
                raw: JsonValue::array([]),
                extra: None,
                typed: address(),
            },
        )
        .await
        .unwrap();
        assert_eq!(Capture::get(db, unset.id).await.unwrap().extra, None);
    }
}

#[test]
fn a_json_value_column_is_the_column_of_a_document() {
    use balise_orm::tables;
    for (engine, sql) in [(Engine::Postgres, "jsonb"), (Engine::Sqlite, "TEXT")] {
        let tables = tables(engine).unwrap();
        let captures = tables.iter().find(|t| t.name == "captures").unwrap();
        let column = |name: &str| captures.columns.iter().find(|c| c.name == name).unwrap();
        for name in ["raw", "extra"] {
            assert_eq!(column(name).sql, sql, "{engine:?} {name}");
        }
        assert_eq!(column("raw").sql, column("typed").sql);
        assert!(!column("raw").nullable);
        assert!(column("extra").nullable);
        match engine {
            Engine::Sqlite => {
                assert_eq!(column("raw").check.as_deref(), Some("json_valid(raw)"));
                assert_eq!(
                    column("raw").check,
                    column("typed")
                        .check
                        .clone()
                        .map(|c| c.replace("typed", "raw"))
                );
            }
            Engine::Postgres => assert_eq!(column("raw").check, None),
        }
    }
}
