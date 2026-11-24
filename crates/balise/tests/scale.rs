//! The template of `balise audit --scale`: each table filled through its model's factory, to
//! its declared size or to the number given, its references drawn unevenly from the rows of
//! their tables. On SQLite, and on PostgreSQL when `BALISE_TEST_POSTGRES` holds the URL of a
//! database the tests may empty.

use balise::__private::orm::{Engine, test_database};
use balise::prelude::*;
use balise_core::config::load::Files;
use balise_core::config::{Config, Environment, Migration};
use balise_core::json::{Number, Value};
use balise_orm::testing::TestDatabase;

#[derive(Model)]
#[model(public)]
pub struct User {
    pub id: UserId,
    #[field(email, unique)]
    pub email: String,
}

#[derive(Model)]
#[model(public, expected_rows = "40")]
pub struct Shop {
    pub id: ShopId,
    pub name: String,
}

#[derive(Model)]
#[model(public, expected_rows = "400")]
pub struct Order {
    pub id: OrderId,
    pub shop: BelongsTo<Shop>,
    pub user: BelongsTo<User>,
    pub coupon: Option<BelongsTo<Order>>,
    pub quantity: u32,
}

fn databases() -> Vec<(Engine, String)> {
    let path = std::env::temp_dir().join("balise-scale.sqlite3");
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

fn number(record: &Value, key: &str) -> u64 {
    match record {
        Value::Object(fields) => fields
            .iter()
            .find_map(|(k, v)| match (k == key, v) {
                (true, Value::Number(Number::Unsigned(n))) => Some(*n),
                _ => None,
            })
            .unwrap_or(0),
        _ => 0,
    }
}

#[tokio::test]
async fn tables_are_filled_to_their_size_with_uneven_references() {
    for (engine, url) in databases() {
        let db = test_database(engine, &url).await.unwrap();
        let filled = balise_orm::fill(db, 30).await.unwrap();
        let rows: Vec<(String, u64)> = filled
            .iter()
            .map(|record| {
                let table = match record {
                    Value::Object(fields) => fields
                        .iter()
                        .find_map(|(k, v)| match (k.as_str(), v) {
                            ("table", Value::String(table)) => Some(table.clone()),
                            _ => None,
                        })
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                (table, number(record, "rows"))
            })
            .collect();
        // Each table to the size it declares, the others to the number given; parents first.
        assert_eq!(
            rows.last(),
            Some(&("orders".to_string(), 400)),
            "{engine:?}"
        );
        let mut rows = rows;
        rows.sort();
        assert_eq!(
            rows,
            [
                ("orders".to_string(), 400),
                ("shops".to_string(), 40),
                ("users".to_string(), 30)
            ],
            "{engine:?}"
        );
        assert_eq!(User::query().count(db).await.unwrap(), 30);
        assert_eq!(Order::query().count(db).await.unwrap(), 400);
        // A few shops hold most orders, many hold a few.
        let orders = Order::query()
            .unbounded("every order")
            .all(db)
            .await
            .unwrap();
        let mut per_shop: Vec<usize> = Vec::new();
        for shop in Shop::query().unbounded("every shop").all(db).await.unwrap() {
            per_shop.push(orders.iter().filter(|o| o.shop.id() == shop.id).count());
        }
        per_shop.sort_unstable();
        let average = 400 / 40;
        assert!(per_shop[39] > 6 * average, "{engine:?}: {per_shop:?}");
        assert!(per_shop[20] < average, "{engine:?}: {per_shop:?}");
        // A reference to its own table stays empty: its rows are not written yet.
        assert!(orders.iter().all(|o| o.coupon.is_none()), "{engine:?}");
    }
}

/// The project's files, with one migration made from the models.
fn files(engine: Engine) -> Files {
    use balise_orm::{diff, migration, snapshot::Snapshot, sql, tables};
    let empty = Snapshot::empty(engine);
    let models = Snapshot::of(engine, &tables(engine).unwrap());
    let changes = diff::diff(&empty, &models, &[]).unwrap().changes;
    let steps = sql::steps(&changes, &empty, &models);
    let sql = migration::render(
        &["The models of the test."],
        &[],
        false,
        &steps,
        &migration::Parsed::default(),
    );
    let migration = Migration {
        name: "0001_create",
        sql: Box::leak(sql.into_boxed_str()),
        schema: Box::leak(models.to_json().into_boxed_str()),
    };
    Files {
        config: "",
        budgets: "",
        crate_name: "scale",
        version: "0.1.0",
        commit: None,
        root: env!("CARGO_MANIFEST_DIR"),
        migrations: Box::leak(Box::new([migration])),
        assets: &[],
    }
}

fn config(engine: Engine, url: Option<&str>) -> Config {
    let mut config = Config::defaults(Environment::Test);
    let name = match engine {
        Engine::Postgres => "postgres",
        Engine::Sqlite => "sqlite",
    };
    config.set_module(balise_orm::ENGINE, name.to_string());
    if let Some(url) = url {
        config.set_module(balise_orm::URL, url.to_string());
    }
    config
}

/// With `BALISE_AUDIT_SCALE`, the template of the run is filled once, and each test gets a
/// copy of it, its writes its own.
#[tokio::test(flavor = "current_thread")]
async fn the_tests_of_an_audit_at_scale_copy_a_filled_template() {
    // SAFETY: no other test of this binary reads the environment.
    unsafe { std::env::set_var(balise_core::journal::AUDIT_SCALE, "20") };
    let mut engines = vec![(Engine::Sqlite, None)];
    if let Ok(url) = std::env::var("BALISE_TEST_POSTGRES") {
        engines.push((Engine::Postgres, Some(url)));
    }
    for (engine, url) in engines {
        let (config, files) = (config(engine, url.as_deref()), files(engine));
        let (first, second) = tokio::join!(
            TestDatabase::open(&config, &files),
            TestDatabase::open(&config, &files)
        );
        let (first, second) = (first.unwrap(), second.unwrap());
        let count = async |db| {
            (
                User::query().count(db).await.unwrap(),
                Shop::query().count(db).await.unwrap(),
                Order::query().count(db).await.unwrap(),
            )
        };
        assert_eq!(count(first.db()).await, (20, 40, 400), "{engine:?}");
        Shop::fake().create(first.db()).await.unwrap();
        assert_eq!(count(first.db()).await, (20, 41, 400), "{engine:?}");
        assert_eq!(count(second.db()).await, (20, 40, 400), "{engine:?}");
        first.close().await;
        second.close().await;
    }
}
