//! The types of PostgreSQL only: arrays and `sql_type`, on the database `TEST_BALISE_POSTGRES`
//! names (`just test-postgres`), skipped without it. SQLite refuses them when the app starts.
//! In a test binary of its own: the models of a binary are its tables.

use balise::__private::orm::{Engine, test_database};
use balise::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
pub enum Day {
    Monday,
    Friday,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct Device {
    pub id: DeviceId,
    #[field(length(max = 3))]
    pub tags: Vec<String>,
    pub scores: Vec<u32>,
    pub days: Vec<Day>,
    pub seen: Vec<Date>,
    #[field(sql_type = "inet")]
    pub address: String,
    #[field(sql_type = "macaddr")]
    pub hardware: Option<String>,
}

#[derive(Row, Debug, PartialEq)]
struct Tagged {
    id: DeviceId,
}

fn device(address: &str, tags: &[&str]) -> NewDevice {
    NewDevice {
        tags: tags.iter().map(|t| t.to_string()).collect(),
        scores: vec![3, 1],
        days: vec![Day::Friday],
        seen: vec!["2026-10-21".parse().unwrap()],
        address: address.into(),
        hardware: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn arrays_and_named_types_round_trip() {
    let Ok(url) = std::env::var("TEST_BALISE_POSTGRES") else {
        eprintln!("PostgreSQL skipped: set TEST_BALISE_POSTGRES, or run `just test-postgres`");
        return;
    };
    let db = test_database(Engine::Postgres, &url).await.unwrap();
    let first = Device::create(db, device("10.0.0.1", &["blue", "new"]))
        .await
        .unwrap();
    let empty = Device::create(db, device("10.0.0.2", &[])).await.unwrap();
    assert_eq!(first.tags, ["blue", "new"]);
    assert_eq!(
        (first.scores.as_slice(), first.days.as_slice()),
        (&[3, 1][..], &[Day::Friday][..])
    );
    assert!(empty.tags.is_empty());

    // A named type is read and written as text, as PostgreSQL writes it, compared as itself.
    assert_eq!(first.address, "10.0.0.1/32");
    let found = Device::query()
        .filter(|d| d.address.eq("10.0.0.2"))
        .one(db)
        .await
        .unwrap();
    assert_eq!(found.id, empty.id);
    assert_eq!(
        Device::query()
            .filter(|d| d.address.starts_with("10.0."))
            .count(db)
            .await
            .unwrap(),
        2
    );
    let id = first.id;
    let updated = db
        .transaction(async move |db| {
            Device::get(db, id)
                .for_update()
                .await?
                .update(db, |d| d.hardware = Some("08:00:2b:01:02:03".into()))
                .await
        })
        .await
        .unwrap();
    assert_eq!(updated.hardware.as_deref(), Some("08:00:2b:01:02:03"));
    Device::query()
        .filter(|d| d.id.eq(id))
        .update(db, |d| d.address.set("192.168.1.9"))
        .await
        .unwrap();
    assert_eq!(Device::get(db, id).await.unwrap().address, "192.168.1.9/32");

    // A list as one parameter of raw SQL.
    let tagged: Vec<Tagged> = db
        .sql(
            "SELECT id FROM devices WHERE id = ANY($1) AND 'blue' = ANY(tags)",
            (vec![first.id, empty.id],),
        )
        .await
        .unwrap();
    assert_eq!(tagged, [Tagged { id: first.id }]);

    // The checks of an array hold every item.
    let error = Device::create(db, device("10.0.0.3", &["a", "b", "c", "d"]))
        .await
        .unwrap_err();
    assert_eq!(error.code(), "DB0030");
}

#[test]
fn arrays_are_postgresql_types_only() {
    use balise_orm::tables;
    let postgres = tables(Engine::Postgres).unwrap();
    let devices = postgres
        .iter()
        .find(|table| table.name == "devices")
        .unwrap();
    let column = |name: &str| devices.columns.iter().find(|c| c.name == name).unwrap();
    assert_eq!(column("tags").sql, "text[]");
    assert_eq!(
        column("tags").check.as_deref(),
        Some("cardinality(tags) <= 3")
    );
    assert_eq!(column("scores").sql, "bigint[]");
    assert_eq!(column("scores").check.as_deref(), Some("0 <= ALL(scores)"));
    assert_eq!(
        column("days").check.as_deref(),
        Some("days <@ ARRAY['monday', 'friday']::text[]")
    );
    assert_eq!(column("address").sql, "inet");

    let refused = tables(Engine::Sqlite).unwrap_err();
    assert_eq!(refused.code.map(|c| c.code()), Some("RUN0010"));
    assert!(
        refused.message.contains("SQLite has no arrays"),
        "{}",
        refused.message
    );
}
