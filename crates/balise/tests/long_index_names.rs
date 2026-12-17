//! A key whose name goes beyond the 63 bytes PostgreSQL keeps: a violation still finds it, and
//! a database that holds it under its old, long name is renamed by a non-breaking migration.
//! SQLite in a temporary file, and PostgreSQL when `BALISE_TEST_POSTGRES` holds the URL of a
//! database the tests may empty (`just test-postgres`). In a test binary of its own: the
//! models of a binary are its tables.

use balise::prelude::*;
use balise::{__private::orm::Engine, __private::orm::test_database};

/// Its key, `shipment_line_allocations_warehouse_reference_delivery_window_code_key`, is 79 bytes.
#[derive(Model, Debug)]
#[model(public)]
#[unique(warehouse_reference, delivery_window_code)]
pub struct ShipmentLineAllocation {
    pub id: ShipmentLineAllocationId,
    pub warehouse_reference: String,
    pub delivery_window_code: String,
}

fn databases() -> Vec<(Engine, String)> {
    let path = std::env::temp_dir().join("balise-long-index-names.sqlite3");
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

fn allocation() -> NewShipmentLineAllocation {
    NewShipmentLineAllocation {
        warehouse_reference: "W-1".into(),
        delivery_window_code: "AM".into(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_violation_of_a_long_key_is_found() {
    for (engine, url) in databases() {
        let db = test_database(engine, &url).await.unwrap();
        ShipmentLineAllocation::create(db, allocation())
            .await
            .unwrap();
        let error = ShipmentLineAllocation::create(db, allocation())
            .await
            .unwrap_err();
        assert_eq!(
            (error.status(), error.code()),
            (409, "DB0027"),
            "{engine:?}"
        );
        let body = String::from_utf8(error.into_response("r", true).body).unwrap();
        assert!(
            body.contains(r#""fields":["warehouse_reference","delivery_window_code"]"#),
            "{engine:?}: {body}"
        );
    }
}

/// A database made before the names were cut holds the key under the long name, which PostgreSQL
/// has cut to 63 bytes: the migration renames it, and applies where rows exist.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_under_its_old_long_name_is_renamed() {
    use balise_orm::{
        diff::{Change, diff},
        snapshot::Snapshot,
        sql::{Step, steps},
        tables,
    };
    let Ok(url) = std::env::var("BALISE_TEST_POSTGRES") else {
        eprintln!("PostgreSQL skipped: set BALISE_TEST_POSTGRES, or run `just test-postgres`");
        return;
    };
    let db = test_database(Engine::Postgres, &url).await.unwrap();
    ShipmentLineAllocation::create(db, allocation())
        .await
        .unwrap();

    let new = Snapshot::of(Engine::Postgres, &tables(Engine::Postgres).unwrap());
    let mut old = new.clone();
    let table = old
        .tables
        .iter_mut()
        .find(|t| t.name == "shipment_line_allocations")
        .unwrap();
    let short = table.indexes[0].name.clone();
    let long = "shipment_line_allocations_warehouse_reference_delivery_window_code_key";
    assert!(short.len() <= 63 && long.len() > 63, "{short}");
    table.indexes[0].name = long.into();

    // The database as it was: the long name, which PostgreSQL stores cut.
    let cut = &long[..63];
    let put_back: &'static str =
        Box::leak(format!("ALTER INDEX \"{short}\" RENAME TO \"{long}\"").into_boxed_str());
    db.execute(put_back, ()).await.unwrap();
    let held: Vec<Name> = db
        .sql(
            "SELECT indexname AS name FROM pg_indexes WHERE tablename = 'shipment_line_allocations' AND indexname <> 'shipment_line_allocations_pkey'",
            (),
        )
        .await
        .unwrap();
    assert_eq!(
        held.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(),
        [cut]
    );

    let changes = diff(&old, &new, &[]).unwrap().changes;
    assert!(
        matches!(changes.as_slice(), [Change::RenameIndex { .. }]),
        "{changes:?}"
    );
    assert!(!changes.iter().any(Change::breaking));
    for step in steps(&changes, &old, &new) {
        if let Step::Generated(statements) = step {
            for statement in statements {
                let statement: &'static str = Box::leak(statement.into_boxed_str());
                db.execute(statement, ()).await.unwrap();
            }
        }
    }
    let held: Vec<Name> = db
        .sql(
            "SELECT indexname AS name FROM pg_indexes WHERE tablename = 'shipment_line_allocations' AND indexname <> 'shipment_line_allocations_pkey'",
            (),
        )
        .await
        .unwrap();
    assert_eq!(
        held.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(),
        [short.as_str()]
    );
    let error = ShipmentLineAllocation::create(db, allocation())
        .await
        .unwrap_err();
    assert_eq!(error.code(), "DB0027");
}

#[derive(Row)]
struct Name {
    name: String,
}
