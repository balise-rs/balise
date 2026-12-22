//! The database of each test when a model holds a place: the migration creates PostGIS, the
//! template carries it, and a copy emptied for the next test keeps the tables of PostGIS.
//! PostgreSQL with PostGIS only (`just test-postgres`), skipped without it. In a test binary
//! of its own: the models of a binary are its tables.

use balise::__private::orm::Engine;
use balise::prelude::*;
use balise_core::config::load::Files;
use balise_core::config::{Config, Environment, Migration};
use balise_orm::testing::TestDatabase;

#[derive(Model, Debug)]
#[model(public)]
pub struct Sale {
    pub id: SaleId,
    pub location: Point,
}

fn files() -> Files {
    use balise_orm::{diff, migration, snapshot::Snapshot, sql, tables};
    let empty = Snapshot::empty(Engine::Postgres);
    let models = Snapshot::of(Engine::Postgres, &tables(Engine::Postgres).unwrap());
    let changes = diff::diff(&empty, &models, &[]).unwrap().changes;
    let steps = sql::steps(&changes, &empty, &models);
    let sql = migration::render(
        &["The models of the test."],
        &[],
        false,
        &steps,
        &migration::Parsed::default(),
    );
    assert!(
        sql.contains("CREATE EXTENSION IF NOT EXISTS postgis;"),
        "{sql}"
    );
    assert!(sql.contains("USING GIST (location)"), "{sql}");
    let migration = Migration {
        name: "0001_create",
        sql: Box::leak(sql.into_boxed_str()),
        schema: Box::leak(models.to_json().into_boxed_str()),
    };
    Files {
        config: "",
        budgets: "",
        crate_name: "test_databases_geo",
        version: "0.1.0",
        commit: None,
        root: env!("CARGO_MANIFEST_DIR"),
        migrations: Box::leak(Box::new([migration])),
        assets: &[],
    }
}

#[derive(Row)]
struct Count {
    n: i64,
}

#[tokio::test(flavor = "current_thread")]
async fn a_copy_of_the_template_has_postgis_and_is_emptied_without_breaking_it() {
    let Ok(url) = std::env::var("TEST_BALISE_POSTGRES") else {
        eprintln!("PostgreSQL skipped: set TEST_BALISE_POSTGRES, or run `just test-postgres`");
        return;
    };
    let mut config = Config::defaults(Environment::Test);
    config.set_module(balise_orm::ENGINE, "postgres".to_string());
    config.set_module(balise_orm::URL, url);
    let files = files();
    for _ in 0..3 {
        let test = TestDatabase::open(&config, &files).await.unwrap();
        let db = test.db();
        assert_eq!(Sale::query().count(db).await.unwrap(), 0);
        Sale::fake().create_many(db, 5).await.unwrap();
        let known: Vec<Count> = db
            .sql(
                "SELECT count(*)::bigint AS n FROM spatial_ref_sys WHERE srid = 4326",
                (),
            )
            .await
            .unwrap();
        assert_eq!(known[0].n, 1);
        test.close().await;
    }
}
