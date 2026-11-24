//! Production findings kept in the database, which every instance adds to, and what
//! `./app report` says of them and of the database: on SQLite, and on PostgreSQL when
//! `BALISE_TEST_POSTGRES` holds a URL (`just test-postgres`). In a test binary of its own: the
//! models of a binary are its tables.

use balise::__private::orm::Engine;
use balise::prelude::*;
use balise_core::config::load::Files;
use balise_core::config::{Config, Environment, Migration};
use balise_core::findings::Finding;
use balise_core::json::{Number, Value};
use balise_core::registry;

#[derive(Model, Debug)]
#[model(public, expected_rows = "1M")]
pub struct Shop {
    pub id: ShopId,
    #[field(length(max = 40))]
    pub name: String,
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
        &Default::default(),
    );
    let migration = Migration {
        name: "0001_create",
        sql: Box::leak(sql.into_boxed_str()),
        schema: Box::leak(models.to_json().into_boxed_str()),
    };
    Files {
        config: "",
        budgets: "",
        crate_name: "report",
        root: env!("CARGO_MANIFEST_DIR"),
        version: "0.1.0",
        commit: None,
        migrations: Box::leak(Box::new([migration])),
        assets: &[],
    }
}

/// A fresh database of each engine: a SQLite file, and a database of its own on the server of
/// `BALISE_TEST_POSTGRES`.
async fn configs() -> Vec<(Engine, Config)> {
    let config = |engine: Engine, url: String| {
        let mut config = Config::defaults(Environment::Test);
        let name = match engine {
            Engine::Postgres => "postgres",
            Engine::Sqlite => "sqlite",
        };
        config.set_module(balise_orm::ENGINE, name.to_string());
        config.set_module(balise_orm::URL, url);
        config
    };
    let file = std::env::temp_dir().join("balise-report-test.sqlite3");
    let _ = std::fs::remove_file(&file);
    let mut configs = vec![(
        Engine::Sqlite,
        config(Engine::Sqlite, format!("sqlite://{}", file.display())),
    )];
    match std::env::var("BALISE_TEST_POSTGRES") {
        Ok(server) => {
            let admin = config(Engine::Postgres, server.clone());
            balise_orm::testing::batch(
                &admin,
                "DROP DATABASE IF EXISTS balise_report_test WITH (FORCE)",
            )
            .await
            .unwrap();
            balise_orm::testing::batch(&admin, "CREATE DATABASE balise_report_test")
                .await
                .unwrap();
            let (base, query) = server.split_once('?').unwrap_or((&server, ""));
            let host = base.rsplit_once('/').map_or(base, |(host, _)| host);
            let url = match query {
                "" => format!("{host}/balise_report_test"),
                query => format!("{host}/balise_report_test?{query}"),
            };
            configs.push((Engine::Postgres, config(Engine::Postgres, url)));
        }
        Err(_) => {
            eprintln!("PostgreSQL skipped: set BALISE_TEST_POSTGRES, or run `just test-postgres`")
        }
    }
    configs
}

fn finding(code: &str, count: u64, at: u64) -> Finding {
    Finding {
        code: code.into(),
        place: "src/shops.rs:12".into(),
        query: String::new(),
        count,
        first_ms: at,
        last_ms: at,
        example: format!(r#"{{"code":"{code}","time_ms":{at}}}"#),
    }
}

fn get<'a>(value: &'a Value, name: &str) -> &'a Value {
    match value {
        Value::Object(fields) => fields
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("no `{name}`")),
        _ => panic!("not an object"),
    }
}

#[tokio::test(flavor = "current_thread")]
async fn the_report_holds_every_instance_s_findings_and_the_database() {
    for (engine, config) in configs().await {
        let files = files(engine);
        for task in registry::startup_tasks() {
            task(&config, &files).await.unwrap();
        }
        let id = match engine {
            Engine::Postgres => "gen_random_uuid()",
            Engine::Sqlite => "randomblob(16)",
        };
        let insert = format!("INSERT INTO shops (id, name) VALUES ({id}, 'Corner');");
        balise_orm::testing::batch(&config, &insert.repeat(3))
            .await
            .unwrap();
        if engine == Engine::Postgres {
            // Kept when the server preloads it.
            let extension = "CREATE EXTENSION pg_stat_statements";
            let _ = balise_orm::testing::batch(&config, extension).await;
        }

        // Two instances save what they counted.
        let store = registry::findings_store().unwrap();
        store(vec![
            finding("DB0019", 2, 1_000),
            finding("RUN0006", 1, 1_000),
        ])
        .await
        .unwrap();
        store(vec![finding("DB0019", 3, 2_000)]).await.unwrap();

        let section = registry::report_sections()[0];
        let parts: Vec<(String, Value)> = section(&config, &files).await.unwrap();
        let report = Value::Object(parts);
        let Value::Array(findings) = get(&report, "findings") else {
            panic!("findings");
        };
        assert_eq!(findings.len(), 2, "{engine:?}");
        assert_eq!(get(&findings[0], "code"), &Value::String("DB0019".into()));
        let n = |n: u64| Value::Number(Number::Unsigned(n));
        assert_eq!(get(&findings[0], "count"), &n(5), "{engine:?}");
        // The last example, as its log line was parsed.
        assert_eq!(
            get(get(&findings[0], "example"), "time_ms"),
            &Value::Number(Number::Integer(2000))
        );

        let database = get(&report, "database");
        let Value::Array(tables) = get(database, "tables") else {
            panic!("tables");
        };
        let shops = tables
            .iter()
            .find(|table| get(table, "name") == &Value::String("shops".into()))
            .unwrap_or_else(|| panic!("{engine:?}: no `shops` in {tables:?}"));
        assert_eq!(get(shops, "expected_rows"), &n(1_000_000));
        // PostgreSQL's count is the estimate of its statistics, updated later.
        if engine == Engine::Sqlite {
            assert_eq!(get(shops, "rows"), &n(3));
        }
        if engine == Engine::Postgres {
            let indexes = get(database, "indexes");
            assert!(
                matches!(get(indexes, "unused"), Value::Array(_)),
                "{indexes:?}"
            );
            assert!(matches!(get(indexes, "statistics_since"), Value::String(s) if !s.is_empty()));
            let queries = get(database, "queries");
            match queries {
                Value::Object(fields) if fields.iter().any(|(k, _)| k == "note") => {
                    eprintln!("`pg_stat_statements` skipped: `just test-postgres` preloads it")
                }
                _ => assert!(
                    matches!(get(queries, "most_expensive"), Value::Array(q) if !q.is_empty()),
                    "{queries:?}"
                ),
            }
        }
    }
}
