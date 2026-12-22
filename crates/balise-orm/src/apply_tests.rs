//! Migrations applied on real databases: SQLite in a temporary file, and PostgreSQL when
//! `TEST_BALISE_POSTGRES` holds the URL of a database the tests may empty.

use super::*;
use crate::database::Address;
use crate::migration::{Parsed, render};
use crate::schema::Index;
use crate::snapshot::{SnapshotColumn, SnapshotTable};

/// A migration made as `balise migrate` makes it, from `from` to `to`, with the SQL of each
/// data step, and leaked: embedded migrations live as long as the program.
fn made(
    name: &str,
    from: &Snapshot,
    to: &Snapshot,
    decisions: &[Decision],
    data: &[(&str, &str)],
) -> &'static Migration {
    let changes = diff(from, to, decisions).unwrap().changes;
    let steps = sql::steps(&changes, from, to);
    let kept = Parsed {
        data: data
            .iter()
            .map(|(c, sql)| (c.to_string(), sql.to_string()))
            .collect(),
        ..Parsed::default()
    };
    let sql = render(
        &["A migration of the tests."],
        decisions,
        false,
        &steps,
        &kept,
    );
    Box::leak(Box::new(Migration {
        name: Box::leak(name.to_string().into_boxed_str()),
        sql: Box::leak(sql.into_boxed_str()),
        schema: Box::leak(to.to_json().into_boxed_str()),
    }))
}

fn migrations(list: &[&'static Migration]) -> Migrations {
    let list: Vec<Migration> = list
        .iter()
        .map(|m| Migration {
            name: m.name,
            sql: m.sql,
            schema: m.schema,
        })
        .collect();
    Migrations::read(Box::leak(list.into_boxed_slice())).unwrap()
}

fn column(name: &str, sql: &str, nullable: bool) -> SnapshotColumn {
    SnapshotColumn {
        name: name.into(),
        sql: sql.into(),
        nullable,
        check: None,
        constraint: None,
        default: None,
        references: None,
        on_delete: None,
    }
}

/// `shops` with `id` and the columns given, as `engine` types them.
fn shops(engine: Engine, columns: &[(&str, bool)]) -> Snapshot {
    let (id, text) = match engine {
        Engine::Postgres => ("uuid", "text"),
        Engine::Sqlite => ("BLOB", "TEXT"),
    };
    let mut all = vec![column("id", id, false)];
    all.extend(
        columns
            .iter()
            .map(|(name, nullable)| column(name, text, *nullable)),
    );
    Snapshot {
        engine,
        tables: vec![SnapshotTable {
            name: "shops".into(),
            columns: all,
            indexes: Vec::new(),
        }],
    }
}

async fn names(db: &Connection) -> Vec<String> {
    db.rows("SELECT name FROM shops ORDER BY name")
        .await
        .unwrap()
        .into_iter()
        .map(|row| row[0].clone().unwrap_or_default())
        .collect()
}

/// The databases to run on: a fresh SQLite file, and PostgreSQL emptied when given.
async fn databases(test: &str) -> Vec<Connection> {
    let dir = std::env::temp_dir().join("balise-orm-tests");
    let path = dir.join(format!("{test}.sqlite3"));
    let _ = std::fs::remove_file(&path);
    let sqlite = Address::Sqlite(path.display().to_string());
    let mut databases = vec![Connection::open(&sqlite, Engine::Sqlite).await.unwrap()];
    match std::env::var("TEST_BALISE_POSTGRES") {
        Ok(url) => {
            let db = Connection::open(&Address::Postgres(url), Engine::Postgres)
                .await
                .unwrap();
            db.batch("DROP SCHEMA public CASCADE; CREATE SCHEMA public;")
                .await
                .unwrap();
            databases.push(db);
        }
        Err(_) => {
            eprintln!("PostgreSQL skipped: set TEST_BALISE_POSTGRES, or run `just test-postgres`")
        }
    }
    databases
}

fn insert(engine: Engine, name: &str) -> String {
    let id = match engine {
        Engine::Postgres => "gen_random_uuid()".to_string(),
        Engine::Sqlite => "randomblob(16)".to_string(),
    };
    format!("INSERT INTO shops (id, name) VALUES ({id}, '{name}');")
}

// The tests that share PostgreSQL run one after the other.
static POSTGRES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test]
async fn production_applies_frozen_migrations_as_written() {
    let _postgres = POSTGRES.lock().await;
    for db in databases("production").await {
        let engine = db.engine();
        let empty = Snapshot::empty(engine);
        let v1 = shops(engine, &[("name", false)]);
        let v2 = shops(engine, &[("name", false), ("city", true)]);
        let first = made("0001_create_shops", &empty, &v1, &[], &[]);
        migrate(&db, &migrations(&[first]), false).await.unwrap();
        db.batch(&insert(engine, "Corner")).await.unwrap();

        let second = made("0002_add_shops_city", &v1, &v2, &[], &[]);
        migrate(&db, &migrations(&[first, second]), false)
            .await
            .unwrap();
        assert_eq!(names(&db).await, ["Corner"]);
        // Started again: nothing left to apply.
        migrate(&db, &migrations(&[first, second]), false)
            .await
            .unwrap();

        // A frozen migration edited afterwards stops the startup.
        let edited = Box::leak(Box::new(Migration {
            sql: Box::leak(format!("{}\n-- edited", second.sql).into_boxed_str()),
            ..*second
        }));
        let error = migrate(&db, &migrations(&[first, edited]), false)
            .await
            .unwrap_err();
        assert_eq!(error.code, Some(DB0012), "{engine:?}");
        // So does a draft, in a build without `dev`.
        let draft = made(
            "draft",
            &v2,
            &v1,
            &[Decision::Drop("shops.city".into())],
            &[],
        );
        let error = migrate(&db, &migrations(&[first, second, draft]), false)
            .await
            .unwrap_err();
        assert_eq!(error.code, Some(DB0011), "{engine:?}");
        // A version that does not know the last migration still starts, during a deploy.
        migrate(&db, &migrations(&[first]), false).await.unwrap();
    }
}

#[tokio::test]
async fn migrations_applied_apart_are_checked_at_startup() {
    let _postgres = POSTGRES.lock().await;
    for db in databases("apart").await {
        let engine = db.engine();
        let empty = Snapshot::empty(engine);
        let v1 = shops(engine, &[("name", false)]);
        let v2 = shops(engine, &[("name", false), ("city", true)]);
        let first = made("0001_create_shops", &empty, &v1, &[], &[]);
        let second = made("0002_add_shops_city", &v1, &v2, &[], &[]);

        // A new database: everything is pending, and nothing was written.
        let error = check_applied(&db, &migrations(&[first, second]))
            .await
            .unwrap_err();
        assert_eq!(error.code, Some(DB0043), "{engine:?}");
        assert!(
            error
                .message
                .contains("the migrations `0001_create_shops`, `0002_add_shops_city`"),
            "{}",
            error.message
        );
        assert!(db.rows("SELECT 1 FROM shops").await.is_err(), "{engine:?}");

        // `./app migrate` of the previous version, then of this one.
        migrate(&db, &migrations(&[first]), false).await.unwrap();
        let error = check_applied(&db, &migrations(&[first, second]))
            .await
            .unwrap_err();
        assert!(
            error
                .message
                .contains("the migration `0002_add_shops_city`"),
            "{}",
            error.message
        );
        migrate(&db, &migrations(&[first, second]), false)
            .await
            .unwrap();
        check_applied(&db, &migrations(&[first, second]))
            .await
            .unwrap();
        // The previous version still starts during the deploy.
        check_applied(&db, &migrations(&[first])).await.unwrap();
        // A history of its own still stops it.
        let other = made("0001_create_shops_again", &empty, &v1, &[], &[]);
        let error = check_applied(&db, &migrations(&[other])).await.unwrap_err();
        assert_eq!(error.code, Some(DB0013), "{engine:?}");
    }
}

#[tokio::test]
async fn the_dev_database_moves_forward_with_its_rows() {
    let _postgres = POSTGRES.lock().await;
    for db in databases("forward").await {
        let engine = db.engine();
        let empty = Snapshot::empty(engine);
        let v1 = shops(engine, &[("name", false)]);
        let frozen = made("0001_create_shops", &empty, &v1, &[], &[]);
        migrate(&db, &migrations(&[frozen]), true).await.unwrap();
        db.batch(&insert(engine, "Corner")).await.unwrap();

        // A draft that adds an optional column, then the same draft with a required one.
        let optional = shops(engine, &[("name", false), ("note", true)]);
        let draft = made("draft", &v1, &optional, &[], &[]);
        migrate(&db, &migrations(&[frozen, draft]), true)
            .await
            .unwrap();
        let required = shops(engine, &[("name", false), ("note", true), ("city", false)]);
        let unwritten = made("draft", &v1, &required, &[], &[]);
        let error = migrate(&db, &migrations(&[frozen, unwritten]), true)
            .await
            .unwrap_err();
        assert_eq!(error.code, Some(DB0007), "{engine:?}");
        let written = made(
            "draft",
            &v1,
            &required,
            &[],
            &[("shops.city", "UPDATE shops SET city = 'Paris';")],
        );
        migrate(&db, &migrations(&[frozen, written]), true)
            .await
            .unwrap();
        assert_eq!(names(&db).await, ["Corner"], "{engine:?}");
        let cities = db.rows("SELECT city FROM shops").await.unwrap();
        assert_eq!(cities[0][0].as_deref(), Some("Paris"));

        // A data step that fails leaves the database as it was.
        let failing = made(
            "draft",
            &v1,
            &shops(
                engine,
                &[
                    ("name", false),
                    ("note", true),
                    ("city", false),
                    ("street", false),
                ],
            ),
            &[],
            &[("shops.street", "UPDATE shops SET street = NULL;")],
        );
        let error = migrate(&db, &migrations(&[frozen, failing]), true)
            .await
            .unwrap_err();
        assert_eq!(error.code, Some(DB0014), "{engine:?}");
        assert_eq!(names(&db).await, ["Corner"], "{engine:?}");

        // Frozen, the draft becomes a migration the database already has.
        let second = Box::leak(Box::new(Migration {
            name: "0002_add_shops_note",
            ..*written
        }));
        migrate(&db, &migrations(&[frozen, second]), true)
            .await
            .unwrap();
        let applied = db
            .rows("SELECT name FROM balise_migrations ORDER BY name")
            .await
            .unwrap();
        assert_eq!(applied.len(), 2, "{engine:?}");
        assert_eq!(names(&db).await, ["Corner"], "{engine:?}");

        // Another history: rebuilt, and its rows are lost.
        let other = made("0001_create_shops_again", &empty, &v1, &[], &[]);
        migrate(&db, &migrations(&[other]), true).await.unwrap();
        assert!(names(&db).await.is_empty(), "{engine:?}");
    }
}

#[tokio::test]
async fn a_required_column_of_a_table_the_draft_creates_rebuilds_the_dev_database() {
    let _postgres = POSTGRES.lock().await;
    for db in databases("created").await {
        let engine = db.engine();
        let empty = Snapshot::empty(engine);
        let v1 = shops(engine, &[("name", false)]);
        let draft = made("draft", &empty, &v1, &[], &[]);
        migrate(&db, &migrations(&[draft]), true).await.unwrap();
        db.batch(&insert(engine, "Corner")).await.unwrap();

        // The draft creates `shops`: it has no step to fill `city` on the dev rows.
        let required = shops(engine, &[("name", false), ("city", false)]);
        let draft = made("draft", &empty, &required, &[], &[]);
        migrate(&db, &migrations(&[draft]), true).await.unwrap();
        assert!(names(&db).await.is_empty(), "{engine:?}");
        db.rows("SELECT city FROM shops").await.unwrap();
    }
}

/// `shops` with an optional `kind` that only `allowed` may fill.
fn kinds(engine: Engine, allowed: &str) -> Snapshot {
    let mut snapshot = shops(engine, &[("name", false), ("kind", true)]);
    let kind = snapshot.tables[0]
        .columns
        .iter_mut()
        .find(|column| column.name == "kind")
        .unwrap();
    kind.check = Some(format!("kind IN ({allowed})"));
    snapshot
}

fn insert_kind(engine: Engine, name: &str, kind: &str) -> String {
    let id = match engine {
        Engine::Postgres => "gen_random_uuid()",
        Engine::Sqlite => "randomblob(16)",
    };
    format!("INSERT INTO shops (id, name, kind) VALUES ({id}, '{name}', '{kind}');")
}

/// A dev database made under the draft, which allowed `x`, and the migration frozen since,
/// which does not. Applied on `kind_of_rows`.
async fn drafted(test: &str, kind_of_rows: &str) -> Vec<(Connection, Migrations)> {
    let mut out = Vec::new();
    for db in databases(test).await {
        let engine = db.engine();
        let empty = Snapshot::empty(engine);
        let v1 = shops(engine, &[("name", false)]);
        let first = made("0001_create_shops", &empty, &v1, &[], &[]);
        let wide = kinds(engine, "'a', 'x'");
        let draft = made("draft", &v1, &wide, &[], &[]);
        migrate(&db, &migrations(&[first, draft]), true)
            .await
            .unwrap();
        db.batch(&insert_kind(engine, "Corner", kind_of_rows))
            .await
            .unwrap();
        let narrow = kinds(engine, "'a'");
        let second = made("0002_add_shops_kind", &v1, &narrow, &[], &[]);
        out.push((db, migrations(&[first, second])));
    }
    out
}

#[tokio::test]
async fn a_frozen_migration_that_refuses_draft_rows_rebuilds_the_dev_database() {
    let _postgres = POSTGRES.lock().await;
    for (db, project) in drafted("frozen_refuses", "x").await {
        let engine = db.engine();
        // Production never wipes: the rows stay, the history does not match.
        let error = migrate(&db, &project, false).await.unwrap_err();
        assert!(error.code.is_some(), "{engine:?}");
        assert_eq!(names(&db).await, ["Corner"], "{engine:?}");

        migrate(&db, &project, true).await.unwrap();
        assert!(names(&db).await.is_empty(), "{engine:?}");
        let applied = db
            .rows("SELECT name FROM balise_migrations ORDER BY name")
            .await
            .unwrap();
        assert_eq!(applied.len(), 2, "{engine:?}");
    }
}

#[tokio::test]
async fn a_frozen_migration_that_fails_for_another_reason_stops_the_dev_startup() {
    let _postgres = POSTGRES.lock().await;
    for (db, _) in drafted("frozen_breaks", "a").await {
        let engine = db.engine();
        let v1 = shops(engine, &[("name", false)]);
        let first = made("0001_create_shops", &Snapshot::empty(engine), &v1, &[], &[]);
        let mut target = kinds(engine, "'a'");
        target.tables[0].columns.push(column("city", "TEXT", false));
        if engine == Engine::Postgres {
            target.tables[0].columns.last_mut().unwrap().sql = "text".into();
        }
        let second = made(
            "0002_add_shops_kind",
            &v1,
            &target,
            &[],
            &[("shops.city", "UPDATE shops SET city = nowhere;")],
        );
        let error = migrate(&db, &migrations(&[first, second]), true)
            .await
            .unwrap_err();
        assert_eq!(error.code, Some(DB0014), "{engine:?}");
        assert_eq!(names(&db).await, ["Corner"], "{engine:?}");
    }
}

/// `shops` with a `name` and a `main` flag, and a unique key on the name for the main shops.
fn flagged(engine: Engine, keyed: bool) -> Snapshot {
    let (id, text, flag, when) = match engine {
        Engine::Postgres => ("uuid", "text", "boolean", "main = true"),
        Engine::Sqlite => ("BLOB", "TEXT", "INTEGER", "main = 1"),
    };
    let indexes = if keyed {
        vec![Index::keyed(
            "shops",
            vec!["name".into()],
            true,
            Some(when.into()),
        )]
    } else {
        Vec::new()
    };
    Snapshot {
        engine,
        tables: vec![SnapshotTable {
            name: "shops".into(),
            columns: vec![
                column("id", id, false),
                column("name", text, false),
                column("main", flag, false),
            ],
            indexes,
        }],
    }
}

fn insert_flagged(engine: Engine, name: &str, main: bool) -> String {
    let (id, flag) = match engine {
        Engine::Postgres => ("gen_random_uuid()", main.to_string()),
        Engine::Sqlite => ("randomblob(16)", i64::from(main).to_string()),
    };
    format!("INSERT INTO shops (id, name, main) VALUES ({id}, '{name}', {flag});")
}

#[tokio::test]
async fn a_partial_key_is_added_to_a_table_that_holds_rows_it_allows() {
    let _postgres = POSTGRES.lock().await;
    for db in databases("partial_added").await {
        let engine = db.engine();
        let v1 = flagged(engine, false);
        let v2 = flagged(engine, true);
        let first = made("0001_create_shops", &Snapshot::empty(engine), &v1, &[], &[]);
        migrate(&db, &migrations(&[first]), false).await.unwrap();
        // The same name twice, but only one of them is the main one: the key allows it.
        db.batch(&insert_flagged(engine, "Corner", true))
            .await
            .unwrap();
        db.batch(&insert_flagged(engine, "Corner", false))
            .await
            .unwrap();
        let second = made("0002_key_main_shops", &v1, &v2, &[], &[]);
        migrate(&db, &migrations(&[first, second]), false)
            .await
            .unwrap();
        // The key holds now, for the main ones only.
        db.batch(&insert_flagged(engine, "Corner", false))
            .await
            .unwrap();
        assert!(
            db.batch(&insert_flagged(engine, "Corner", true))
                .await
                .is_err(),
            "{engine:?}"
        );
    }
}

#[tokio::test]
async fn a_partial_key_is_refused_by_rows_that_break_it() {
    let _postgres = POSTGRES.lock().await;
    for db in databases("partial_refused").await {
        let engine = db.engine();
        let v1 = flagged(engine, false);
        let v2 = flagged(engine, true);
        let first = made("0001_create_shops", &Snapshot::empty(engine), &v1, &[], &[]);
        migrate(&db, &migrations(&[first]), false).await.unwrap();
        db.batch(&insert_flagged(engine, "Corner", true))
            .await
            .unwrap();
        db.batch(&insert_flagged(engine, "Corner", true))
            .await
            .unwrap();
        let second = made("0002_key_main_shops", &v1, &v2, &[], &[]);
        let error = migrate(&db, &migrations(&[first, second]), false)
            .await
            .unwrap_err();
        assert_eq!(error.code, Some(DB0014), "{engine:?}: {}", error.message);
    }
}

/// `properties` with an `id` and the `outline` as `sql` types it.
fn properties(outline: &str) -> Snapshot {
    Snapshot {
        engine: Engine::Postgres,
        tables: vec![SnapshotTable {
            name: "properties".into(),
            columns: vec![
                column("id", "uuid", false),
                column("outline", outline, true),
            ],
            indexes: Vec::new(),
        }],
    }
}

#[tokio::test]
async fn a_jsonb_column_becomes_geography_with_its_rows_and_back() {
    let _postgres = POSTGRES.lock().await;
    // PostgreSQL with PostGIS only, like `just test-postgres`.
    for db in databases("jsonb_geography").await {
        if db.engine() != Engine::Postgres {
            continue;
        }
        let polygon = r#"{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,0]]]}"#;
        let multi = r#"{"type":"MultiPolygon","coordinates":[[[[2,2],[3,2],[3,3],[2,2]]]]}"#;
        let json = properties("jsonb");
        let geo = properties("geography(MultiPolygon,4326)");
        let first = made(
            "0001_create",
            &Snapshot::empty(Engine::Postgres),
            &json,
            &[],
            &[],
        );
        migrate(&db, &migrations(&[first]), true).await.unwrap();
        db.batch(&format!(
            "INSERT INTO properties (id, outline) VALUES \
             (gen_random_uuid(), '{polygon}'), (gen_random_uuid(), '{multi}'), \
             (gen_random_uuid(), NULL), (gen_random_uuid(), 'null'::jsonb);"
        ))
        .await
        .unwrap();
        let second = made("0002_geography", &json, &geo, &[], &[]);
        assert!(
            second
                .sql
                .contains("-- jsonb to geography: the column is read as GeoJSON")
        );
        migrate(&db, &migrations(&[first, second]), true)
            .await
            .unwrap();
        let rows = db
            .rows(
                "SELECT ST_AsText(outline::geometry) FROM properties \
                 ORDER BY outline IS NULL, ST_AsText(outline::geometry)",
            )
            .await
            .unwrap();
        let text: Vec<Option<String>> = rows.into_iter().map(|r| r[0].clone()).collect();
        assert_eq!(
            text,
            [
                Some("MULTIPOLYGON(((0 0,1 0,1 1,0 0)))".to_string()),
                Some("MULTIPOLYGON(((2 2,3 2,3 3,2 2)))".to_string()),
                None,
                None
            ]
        );
        // The draft is the same when it is made again.
        assert_eq!(
            second.sql,
            made("0002_geography", &json, &geo, &[], &[]).sql
        );

        // And back to JSON: the rows keep their shape.
        let third = made("0003_json", &geo, &json, &[], &[]);
        migrate(&db, &migrations(&[first, second, third]), true)
            .await
            .unwrap();
        let rows = db
            .rows("SELECT outline->>'type' FROM properties WHERE outline IS NOT NULL ORDER BY 1")
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0].as_deref(), Some("MultiPolygon"));
        db.batch("DROP SCHEMA public CASCADE; CREATE SCHEMA public;")
            .await
            .unwrap();
    }
}
