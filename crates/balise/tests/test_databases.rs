//! The database of each test: a copy of a template built once from the migrations, on SQLite
//! in the temporary folder, and on PostgreSQL when `TEST_BALISE_POSTGRES` holds a URL (`just
//! test-postgres`). In a test binary of its own: the models of a binary are its tables.

use balise::__private::orm::Engine;
use balise::prelude::*;
use balise_core::config::load::Files;
use balise_core::config::{Config, Environment, Migration};
use balise_orm::testing::{TestDatabase, check_draft, rehearse};

#[derive(Model, Debug)]
#[model(public)]
pub struct Shop {
    pub id: ShopId,
    #[field(length(max = 40))]
    pub name: String,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct Order {
    pub id: OrderId,
    pub shop: BelongsTo<Shop>,
    #[field(min = 1)]
    pub quantity: u32,
}

/// The project's files, with one migration made from the models, as `balise migrate` makes
/// it.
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
        crate_name: "test_databases",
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

fn engines() -> Vec<(Engine, Option<String>)> {
    let mut engines = vec![(Engine::Sqlite, None)];
    match std::env::var("TEST_BALISE_POSTGRES") {
        Ok(url) => engines.push((Engine::Postgres, Some(url))),
        Err(_) => {
            eprintln!("PostgreSQL skipped: set TEST_BALISE_POSTGRES, or run `just test-postgres`")
        }
    }
    engines
}

#[tokio::test(flavor = "current_thread")]
async fn each_test_has_a_database_of_its_own() {
    for (engine, url) in engines() {
        let (config, files) = (config(engine, url.as_deref()), files(engine));
        let started = std::time::Instant::now();
        let first = TestDatabase::open(&config, &files).await.unwrap();
        let built = started.elapsed();
        let started = std::time::Instant::now();
        let (second, third) = tokio::join!(
            TestDatabase::open(&config, &files),
            TestDatabase::open(&config, &files)
        );
        let (second, third) = (second.unwrap(), third.unwrap());
        eprintln!(
            "{engine:?}: the template and a copy in {} ms, two copies more in {} ms",
            built.as_millis(),
            started.elapsed().as_millis()
        );

        // What one writes, the others do not see.
        Order::fake().create_many(first.db(), 3).await.unwrap();
        Shop::fake().create(second.db()).await.unwrap();
        let count = async |db| {
            (
                Shop::query().count(db).await.unwrap(),
                Order::query().count(db).await.unwrap(),
            )
        };
        assert_eq!(count(first.db()).await, (3, 3), "{engine:?}");
        assert_eq!(count(second.db()).await, (1, 0));
        assert_eq!(count(third.db()).await, (0, 0));

        // A closed database is gone, or emptied for the next test.
        first.close().await;
        second.close().await;
        third.close().await;
        let fourth = TestDatabase::open(&config, &files).await.unwrap();
        assert_eq!(count(fourth.db()).await, (0, 0));
        fourth.close().await;
    }
}

/// Outside a test's requests and tasks, no database: not the driver's fault, `DB0048`.
#[tokio::test(flavor = "current_thread")]
async fn code_outside_a_test_s_requests_has_no_database() {
    use balise_core::task::FromTask;
    let (config, files) = (config(Engine::Sqlite, None), files(Engine::Sqlite));
    let test = TestDatabase::open(&config, &files).await.unwrap();
    let outside = <Db as FromTask>::from_task().await.unwrap_err();
    assert_eq!(outside.code(), "DB0048");
    test.close().await;
}

#[derive(Row)]
struct Count {
    n: i64,
}

#[tokio::test(flavor = "current_thread")]
async fn a_database_whose_tables_a_test_changed_is_not_kept() {
    let Ok(url) = std::env::var("TEST_BALISE_POSTGRES") else {
        return;
    };
    let (config, files) = (
        config(Engine::Postgres, Some(&url)),
        files(Engine::Postgres),
    );
    let changed = TestDatabase::open(&config, &files).await.unwrap();
    changed
        .db()
        .execute("CREATE TABLE extra (a integer)", ())
        .await
        .unwrap();
    changed.close().await;
    // Taken by this test or another one beside it, none has the table.
    let databases: Vec<TestDatabase> = four(&config, &files).await;
    for database in databases {
        let count = database
            .db()
            .sql::<Count>(
                "SELECT COUNT(*) AS n FROM pg_tables WHERE tablename = 'extra'",
                (),
            )
            .await
            .unwrap();
        assert_eq!(count[0].n, 0);
        database.close().await;
    }
}

/// Four databases open at once: more than the tests beside leave emptied.
async fn four(config: &Config, files: &Files) -> Vec<TestDatabase> {
    let (a, b, c, d) = tokio::join!(
        TestDatabase::open(config, files),
        TestDatabase::open(config, files),
        TestDatabase::open(config, files),
        TestDatabase::open(config, files)
    );
    vec![a.unwrap(), b.unwrap(), c.unwrap(), d.unwrap()]
}

#[tokio::test(flavor = "current_thread")]
async fn tests_need_the_url_of_a_server() {
    let error = TestDatabase::open(&config(Engine::Postgres, None), &files(Engine::Postgres))
        .await
        .err()
        .unwrap();
    assert_eq!(error.code.map(|c| c.code()), Some("DB0034"));
}

#[tokio::test(flavor = "current_thread")]
async fn the_sql_written_in_a_draft_is_run_without_rows() {
    for (engine, url) in engines() {
        let config = config(engine, url.as_deref());
        let mut files = files(engine);
        let draft = |step: &str| {
            Migration {
            name: "draft",
            sql: Box::leak(
                format!("-- Draft.\n\n-- generated\nALTER TABLE shops ADD COLUMN city text;\n\n-- data: shops.city\n{step}\n")
                    .into_boxed_str(),
            ),
            schema: files.migrations[0].schema,
        }
        };
        let first = &files.migrations[0];
        let frozen = || Migration {
            name: first.name,
            sql: first.sql,
            schema: first.schema,
        };
        files.migrations = Box::leak(Box::new([frozen(), draft("UPDATE shops SET city = nam;")]));
        let error = check_draft(&config, &files).await.unwrap_err();
        assert_eq!(error.code.map(|c| c.code()), Some("DB0014"), "{engine:?}");
        assert_eq!(
            error.location.as_deref(),
            Some(match engine {
                Engine::Sqlite => "migrations/draft/up.sql:7",
                Engine::Postgres => "migrations/draft/up.sql:6",
            })
        );
        assert!(error.message.contains("nam"), "{}", error.message);
        files.migrations = Box::leak(Box::new([frozen(), draft("UPDATE shops SET city = name;")]));
        check_draft(&config, &files).await.unwrap();
    }
}

/// The draft that makes `shops.city` required, with its data step and the SQL written by hand,
/// rendered as `balise migrate` renders it.
fn required_city(engine: Engine, step: &str, by_hand: Option<&str>) -> Migration {
    use balise_orm::snapshot::{Snapshot, SnapshotColumn};
    use balise_orm::{diff, migration, sql, tables};
    let before = Snapshot::of(engine, &tables(engine).unwrap());
    let mut after = before.clone();
    let shops = after.tables.iter_mut().find(|t| t.name == "shops").unwrap();
    shops.columns.push(SnapshotColumn {
        name: "city".into(),
        sql: match engine {
            Engine::Postgres => "text".into(),
            Engine::Sqlite => "TEXT".into(),
        },
        nullable: false,
        check: None,
        constraint: None,
        default: None,
        references: None,
        on_delete: None,
    });
    let changes = diff::diff(&before, &after, &[]).unwrap().changes;
    let steps = sql::steps(&changes, &before, &after);
    let parsed = migration::Parsed {
        data: vec![("shops.city".into(), format!("{step}\n"))],
        sql: by_hand.map(|sql| format!("{sql}\n")),
        ..Default::default()
    };
    let text = migration::render(&["Draft."], &[], false, &steps, &parsed);
    Migration {
        name: "draft",
        sql: Box::leak(text.into_boxed_str()),
        schema: Box::leak(after.to_json().into_boxed_str()),
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_draft_is_rehearsed_on_rows_before_it_is_frozen() {
    for (engine, url) in engines() {
        let config = config(engine, url.as_deref());
        let mut files = files(engine);
        let first = &files.migrations[0];
        let frozen = || Migration {
            name: first.name,
            sql: first.sql,
            schema: first.schema,
        };
        // A data step that leaves a row out: an empty database lets it through.
        let partial = required_city(
            engine,
            "UPDATE shops SET city = name WHERE name = 'none';",
            None,
        );
        files.migrations = Box::leak(Box::new([frozen(), partial]));
        check_draft(&config, &files).await.unwrap();
        let error = rehearse(&config, &files).await.unwrap_err();
        assert_eq!(
            error.code.map(|c| c.code()),
            Some("DB0047"),
            "{engine:?}: {error:?}"
        );
        assert!(
            error.message.contains("a not null constraint refuses them"),
            "{}",
            error.message
        );
        assert!(
            error
                .location
                .as_deref()
                .is_some_and(|l| l.starts_with("migrations/draft/up.sql:")),
            "{error:?}"
        );

        // A unique key on values the data step makes the same.
        let same = required_city(
            engine,
            "UPDATE shops SET city = 'Paris';",
            Some("CREATE UNIQUE INDEX shops_city_key ON shops (city);"),
        );
        files.migrations = Box::leak(Box::new([frozen(), same]));
        let error = rehearse(&config, &files).await.unwrap_err();
        assert!(
            error.message.contains("a unique constraint"),
            "{engine:?}: {}",
            error.message
        );

        // Every table filled, Balise's among them: two rows each.
        let filled = required_city(engine, "UPDATE shops SET city = name;", None);
        files.migrations = Box::leak(Box::new([frozen(), filled]));
        let rehearsal = rehearse(&config, &files).await.unwrap();
        assert!(rehearsal.ran, "{engine:?}");
        assert_eq!(
            rehearsal.rows,
            2 * balise_orm::tables(engine).unwrap().len(),
            "{engine:?}: {rehearsal:?}"
        );
        assert!(
            rehearsal.fewer.is_empty() && rehearsal.stopped.is_none(),
            "{rehearsal:?}"
        );

        // Without a frozen migration, nothing has rows to keep.
        files.migrations = Box::leak(Box::new([required_city(
            engine,
            "UPDATE shops SET city = name;",
            None,
        )]));
        assert!(!rehearse(&config, &files).await.unwrap().ran);
    }
}

/// A backfill that no column change asks for, in the part for SQL written by hand, after a
/// `CHECK` that the generated part changes to accept its rows.
#[tokio::test(flavor = "current_thread")]
async fn a_backfill_in_the_sql_part_is_checked_and_rehearsed() {
    for (engine, url) in engines() {
        let config = config(engine, url.as_deref());
        let mut files = files(engine);
        let first = &files.migrations[0];
        let frozen = || Migration {
            name: first.name,
            sql: first.sql,
            schema: first.schema,
        };
        // The name of a shop copied to a second row: an `INSERT … SELECT` on the rows.
        let backfill = |column: &str| {
            required_city(
                engine,
                "UPDATE shops SET city = name;",
                Some(&format!(
                    "CREATE TABLE cities (name text NOT NULL);\nINSERT INTO cities (name) SELECT {column} FROM shops;"
                )),
            )
        };
        files.migrations = Box::leak(Box::new([frozen(), backfill("nam")]));
        let error = check_draft(&config, &files).await.unwrap_err();
        assert_eq!(error.code.map(|c| c.code()), Some("DB0014"), "{engine:?}");
        files.migrations = Box::leak(Box::new([frozen(), backfill("city")]));
        check_draft(&config, &files).await.unwrap();
        let rehearsal = rehearse(&config, &files).await.unwrap();
        assert!(
            rehearsal.ran && rehearsal.stopped.is_none(),
            "{engine:?}: {rehearsal:?}"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn rehearsal_reports_fewer_rows_only_for_tables_the_draft_touches() {
    use balise_orm::snapshot::{Snapshot, SnapshotColumn, SnapshotTable};
    use balise_orm::{diff, migration, sql};

    for (engine, url) in engines() {
        let id_sql = match engine {
            Engine::Postgres => "uuid",
            Engine::Sqlite => "BLOB",
        };
        let text_sql = match engine {
            Engine::Postgres => "text",
            Engine::Sqlite => "TEXT",
        };
        let col = |name: &str, sql_type: &str, nullable: bool| SnapshotColumn {
            name: name.into(),
            sql: sql_type.into(),
            nullable,
            check: None,
            constraint: None,
            default: None,
            references: None,
            on_delete: None,
        };
        let render = |name: &'static str, before: &Snapshot, after: &Snapshot| -> Migration {
            let changes = diff::diff(before, after, &[]).unwrap().changes;
            let steps = sql::steps(&changes, before, after);
            let text = migration::render(
                &["Rehearsal test."],
                &[],
                false,
                &steps,
                &migration::Parsed::default(),
            );
            Migration {
                name,
                sql: Box::leak(text.into_boxed_str()),
                schema: Box::leak(after.to_json().into_boxed_str()),
            }
        };

        let mut constrained = col("name", text_sql, false);
        constrained.check = Some("name = 'real_only'".into());
        let mut booking_fk = col("booking_id", id_sql, false);
        booking_fk.references = Some("bookings".into());

        let base = Snapshot {
            engine,
            tables: vec![
                SnapshotTable {
                    name: "booking_items".into(),
                    columns: vec![col("id", id_sql, false), booking_fk],
                    indexes: Vec::new(),
                },
                SnapshotTable {
                    name: "bookings".into(),
                    columns: vec![col("id", id_sql, false), constrained],
                    indexes: Vec::new(),
                },
                SnapshotTable {
                    name: "notes".into(),
                    columns: vec![col("id", id_sql, false), col("body", text_sql, false)],
                    indexes: Vec::new(),
                },
            ],
        };
        let frozen = render("0001_create", &Snapshot::empty(engine), &base);
        let config = config(engine, url.as_deref());
        let add_column = |table: &str, column_name: &str| {
            let mut after = base.clone();
            after
                .tables
                .iter_mut()
                .find(|t| t.name == table)
                .unwrap()
                .columns
                .push(col(column_name, text_sql, true));
            let draft = render("draft", &base, &after);
            Files {
                config: "",
                budgets: "",
                crate_name: "test_databases",
                version: "0.1.0",
                commit: None,
                root: env!("CARGO_MANIFEST_DIR"),
                migrations: Box::leak(Box::new([
                    Migration {
                        name: frozen.name,
                        sql: frozen.sql,
                        schema: frozen.schema,
                    },
                    draft,
                ])),
                assets: &[],
            }
        };

        // Altering only the unrelated table hides the untouched constrained tables.
        let unrelated = rehearse(&config, &add_column("notes", "tag"))
            .await
            .unwrap();
        assert!(unrelated.ran, "{engine:?}");
        assert_eq!(unrelated.rows, 2, "{engine:?}: {unrelated:?}");
        assert!(unrelated.fewer.is_empty(), "{engine:?}: {unrelated:?}");
        assert!(unrelated.stopped.is_none(), "{engine:?}: {unrelated:?}");

        // Altering the constrained table reports it.
        let parent = rehearse(&config, &add_column("bookings", "note"))
            .await
            .unwrap();
        let tables: Vec<&str> = parent.fewer.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(tables, ["bookings"], "{engine:?}: {parent:?}");

        // Altering the child table reports both the child and the empty parent that blocked it.
        let child = rehearse(&config, &add_column("booking_items", "label"))
            .await
            .unwrap();
        let tables: Vec<&str> = child.fewer.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(
            tables,
            ["bookings", "booking_items"],
            "{engine:?}: {child:?}"
        );
    }
}
