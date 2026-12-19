//! Places and areas: `Point` and `Polygon` fields on the database `BALISE_TEST_POSTGRES` names
//! (`just test-postgres`, whose image has PostGIS), skipped without it. SQLite refuses them when
//! the app starts. In a test binary of its own: the models of a binary are its tables.

use balise::__private::orm::{Engine, test_database};
use balise::prelude::*;

#[derive(Model, Debug)]
#[model(public)]
pub struct House {
    pub id: HouseId,
    pub location: Point,
    pub parcel: Option<Polygon>,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct Sale {
    pub id: SaleId,
    pub location: Point,
}

#[derive(Row, Debug, PartialEq)]
struct Known {
    n: i64,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct Parcel {
    pub id: ParcelId,
    pub name: String,
    pub outline: Polygon,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct Pin {
    pub id: PinId,
    pub name: String,
    pub spot: Option<Point>,
}

fn paris() -> Point {
    Point::lat_lon(48.8566, 2.3522).unwrap()
}

fn square(lat: f64, lon: f64, side: f64) -> Vec<Point> {
    let p = |a, b| Point::lat_lon(a, b).unwrap();
    vec![
        p(lat, lon),
        p(lat, lon + side),
        p(lat + side, lon + side),
        p(lat + side, lon),
        p(lat, lon),
    ]
}

/// The tests share one database: one at a time.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

macro_rules! postgres {
    ($db:ident) => {
        let _one = ONE.lock().await;
        let Ok(url) = std::env::var("BALISE_TEST_POSTGRES") else {
            eprintln!("PostgreSQL skipped: set BALISE_TEST_POSTGRES, or run `just test-postgres`");
            return;
        };
        let $db = test_database(Engine::Postgres, &url).await.unwrap();
    };
}

#[test]
fn places_and_areas_are_postgresql_types() {
    use balise_orm::tables;
    let postgres = tables(Engine::Postgres).unwrap();
    let houses = postgres.iter().find(|t| t.name == "houses").unwrap();
    let column = |name: &str| houses.columns.iter().find(|c| c.name == name).unwrap();
    assert_eq!(column("location").sql, "geography(Point,4326)");
    assert!(!column("location").nullable);
    assert_eq!(column("parcel").sql, "geography(MultiPolygon,4326)");
    assert!(column("parcel").nullable);
    let spatial: Vec<_> = houses.indexes.iter().filter(|i| i.gist).collect();
    assert_eq!(
        spatial.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(),
        ["houses_location_idx", "houses_parcel_idx"]
    );

    let refused = tables(Engine::Sqlite).unwrap_err();
    assert_eq!(refused.code.map(|c| c.code()), Some("RUN0010"));
    assert!(refused.message.contains("PostGIS"), "{}", refused.message);
}

#[tokio::test(flavor = "multi_thread")]
async fn places_and_areas_round_trip() {
    postgres!(db);
    let one = Polygon::new(vec![vec![
        square(48.0, 2.0, 0.1),
        square(48.02, 2.02, 0.01),
    ]])
    .unwrap();
    let two = Polygon::new(vec![
        vec![square(10.0, 10.0, 0.5)],
        vec![square(20.0, 20.0, 0.5)],
    ])
    .unwrap();
    let first = House::create(
        db,
        NewHouse {
            location: paris(),
            parcel: Some(one.clone()),
        },
    )
    .await
    .unwrap();
    let second = House::create(
        db,
        NewHouse {
            location: Point::lat_lon(-33.9, 151.2).unwrap(),
            parcel: Some(two.clone()),
        },
    )
    .await
    .unwrap();
    let third = House::create(
        db,
        NewHouse {
            location: Point::lat_lon(0.0, 179.9999).unwrap(),
            parcel: None,
        },
    )
    .await
    .unwrap();
    for (row, parcel) in [(&first, Some(&one)), (&second, Some(&two)), (&third, None)] {
        let read = House::get(db, row.id).await.unwrap();
        assert_eq!(read.location, row.location);
        assert_eq!(read.parcel.as_ref(), parcel);
    }
    assert_eq!(House::get(db, first.id).await.unwrap().location, paris());
}

#[tokio::test(flavor = "multi_thread")]
async fn tens_of_thousands_of_places_are_written_together() {
    postgres!(db);
    let rows: Vec<NewSale> = (0..50_000)
        .map(|i| NewSale {
            location: Point::lat_lon(
                43.0 + (i % 500) as f64 * 0.001,
                1.0 + (i / 500) as f64 * 0.001,
            )
            .unwrap(),
        })
        .collect();
    Sale::create_many(db, rows).await.unwrap();
    assert_eq!(Sale::query().count(db).await.unwrap(), 50_000);
}

#[tokio::test(flavor = "multi_thread")]
async fn factories_draw_places_around_a_reference_point() {
    postgres!(db);
    // Without a reference: within 10 km of Null Island.
    let first = Sale::fake().create(db).await.unwrap();
    assert!(
        Point::lat_lon(0.0, 0.0)
            .unwrap()
            .sphere_distance(&first.location)
            <= 10_000.0
    );
    // With one: within its radius, in a house's parcel as well.
    let houses = House::fake()
        .around(paris(), 300.0)
        .create_many(db, 40)
        .await
        .unwrap();
    for house in &houses {
        assert!(paris().sphere_distance(&house.location) <= 300.0);
        let parcel = house.parcel.as_ref().expect("an optional area is filled");
        for ring in parcel.parts().iter().flatten() {
            assert!(ring.iter().all(|p| paris().sphere_distance(p) <= 300.0));
        }
    }
    let refused = Sale::fake()
        .around(paris(), 0.0)
        .create(db)
        .await
        .unwrap_err();
    assert_eq!(refused.code(), "DB0053");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_empties_between_tests_without_touching_postgis() {
    postgres!(db);
    Sale::fake().create_many(db, 3).await.unwrap();
    let known: Vec<Known> = db
        .sql(
            "SELECT count(*)::bigint AS n FROM spatial_ref_sys WHERE srid = 4326",
            (),
        )
        .await
        .unwrap();
    assert_eq!(known, [Known { n: 1 }]);
}

fn page(query: &str) -> PageParams {
    PageParams::from_query(query).unwrap()
}

/// A sale `metres` north of Paris.
fn sale_at(metres: f64) -> NewSale {
    NewSale {
        location: paris().destination(0.0, metres),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sales_within_a_distance_come_nearest_first_with_their_distance() {
    postgres!(db);
    let offsets = [900.0, 200.0, 5_000.0, 600.0, 1_500.0];
    Sale::create_many(db, Vec::from(offsets.map(sale_at)))
        .await
        .unwrap();
    let near = || {
        Sale::query()
            .filter(|s| s.location.within(paris(), 1_000.0))
            .order_by(|s| s.location.distance_to(paris()).asc())
            .with_distance(|s| s.location, paris())
    };
    let first = near().page_numbered(db, page("per_page=2")).await.unwrap();
    assert_eq!(
        (first.total, first.total_pages, first.items.len()),
        (3, 2, 2)
    );
    let metres: Vec<f64> = first.items.iter().map(|m| m.value).collect();
    for (found, expected) in metres.iter().zip([200.0, 600.0]) {
        assert!(
            (found - expected).abs() < expected * 0.01,
            "{found} for {expected}"
        );
    }
    let second = near()
        .page_numbered(db, page("per_page=2&page=2"))
        .await
        .unwrap();
    assert_eq!(second.items.len(), 1);
    assert!((second.items[0].value - 900.0).abs() < 9.0);
    assert!(second.items[0].row.location.sphere_distance(&paris()) < 1_000.0);

    // Farthest first, every one of them, with a limit; and the nearest alone.
    let all = Sale::query()
        .order_by(|s| s.location.distance_to(paris()).desc())
        .with_distance(|s| s.location, paris())
        .limit(10)
        .all(db)
        .await
        .unwrap();
    let values: Vec<f64> = all.iter().map(|m| m.value).collect();
    assert_eq!(values.len(), 5);
    assert!(values.windows(2).all(|w| w[0] >= w[1]), "{values:?}");
    let nearest = Sale::query()
        .order_by(|s| s.location.distance_to(paris()).asc())
        .with_distance(|s| s.location, paris())
        .first(db)
        .await
        .unwrap()
        .unwrap();
    assert!((nearest.value - 200.0).abs() < 2.0);

    // Nothing is at a radius below zero, and a radius of zero is the place itself.
    let count = |metres| async move {
        Sale::query()
            .filter(|s| s.location.within(paris(), metres))
            .count(db)
            .await
            .unwrap()
    };
    assert_eq!(count(-1.0).await, 0);
    assert_eq!(count(f64::NAN).await, 0);
    assert_eq!(count(10_000.0).await, 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_distance_crosses_the_antimeridian_and_the_poles() {
    postgres!(db);
    let east = Point::lat_lon(0.0, 179.9995).unwrap();
    let west = Point::lat_lon(0.0, -179.9995).unwrap();
    let far = Point::lat_lon(0.0, 0.0).unwrap();
    Sale::create_many(
        db,
        Vec::from([east, west, far].map(|location| NewSale { location })),
    )
    .await
    .unwrap();
    let found = Sale::query()
        .filter(|s| s.location.within(east, 200.0))
        .order_by(|s| s.location.distance_to(east).asc())
        .with_distance(|s| s.location, east)
        .limit(10)
        .all(db)
        .await
        .unwrap();
    assert_eq!(found.len(), 2);
    assert!((found[1].value - 111.3).abs() < 1.0, "{}", found[1].value);

    // Two points at 89.9999 degrees, on each side of the pole, are 22 m apart.
    let one = Point::lat_lon(89.9999, 0.0).unwrap();
    let other = Point::lat_lon(89.9999, 180.0).unwrap();
    let near_pole = Sale::create(db, NewSale { location: other }).await.unwrap();
    let found = Sale::query()
        .filter(|s| s.location.within(one, 30.0))
        .one(db)
        .await
        .unwrap();
    assert_eq!(found.id, near_pole.id);
}

#[tokio::test(flavor = "multi_thread")]
async fn places_are_inside_areas_and_areas_meet() {
    postgres!(db);
    let zone = Polygon::new(vec![vec![square(0.0, 0.0, 0.01)]]).unwrap();
    let at = |lat, lon| Point::lat_lon(lat, lon).unwrap();
    let inside = Sale::create(
        db,
        NewSale {
            location: at(0.0047, 0.0053),
        },
    )
    .await
    .unwrap();
    let border = Sale::create(
        db,
        NewSale {
            location: at(0.0001, 0.005),
        },
    )
    .await
    .unwrap();
    Sale::create(
        db,
        NewSale {
            location: at(0.02, 0.02),
        },
    )
    .await
    .unwrap();
    let mut found: Vec<SaleId> = Sale::query()
        .filter(|s| s.location.inside(&zone))
        .limit(10)
        .all(db)
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect();
    found.sort_by_key(|id| id.to_string());
    let mut expected = vec![inside.id, border.id];
    expected.sort_by_key(|id| id.to_string());
    assert_eq!(found, expected);

    // A parcel of two parts is found by either, and by the point it holds.
    let parts = Polygon::new(vec![
        vec![square(0.0, 0.0, 0.01)],
        vec![square(1.0, 1.0, 0.01)],
    ])
    .unwrap();
    let alone = Polygon::new(vec![vec![square(5.0, 5.0, 0.01)]]).unwrap();
    for (name, outline) in [("parts", parts), ("alone", alone)] {
        Parcel::create(
            db,
            NewParcel {
                name: name.into(),
                outline,
            },
        )
        .await
        .unwrap();
    }
    let names = |parcels: Vec<Parcel>| parcels.into_iter().map(|p| p.name).collect::<Vec<_>>();
    let search = Polygon::circle(at(1.005, 1.005), 300.0).unwrap();
    let hit = Parcel::query()
        .filter(|p| p.outline.intersects(&search))
        .limit(10)
        .all(db)
        .await
        .unwrap();
    assert_eq!(names(hit), ["parts"]);
    let holding = Parcel::query()
        .filter(|p| p.outline.contains(at(5.0047, 5.0053)))
        .limit(10)
        .all(db)
        .await
        .unwrap();
    assert_eq!(names(holding), ["alone"]);
    let nobody = Parcel::query()
        .filter(|p| p.outline.contains(at(3.0, 3.0)))
        .count(db)
        .await
        .unwrap();
    assert_eq!(nobody, 0);

    // The surface of a parcel, in m²: 0.01 degree of the equator each way is 1,113 m.
    let surfaces = Parcel::query()
        .order_by(|p| p.name.asc())
        .with_area(|p| p.outline)
        .limit(10)
        .all(db)
        .await
        .unwrap();
    assert_eq!(surfaces.len(), 2);
    // A side of 0.01 degree is 1,113 m along the equator, less by the cosine of the latitude.
    let square_at = |degrees: f64| 1.2392e6 * degrees.to_radians().cos();
    let (alone, parts) = (surfaces[0].value, surfaces[1].value);
    assert!((alone - square_at(5.005)).abs() < alone * 0.015, "{alone}");
    let expected = square_at(0.005) + square_at(1.005);
    assert!((parts - expected).abs() < expected * 0.015, "{parts}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_row_without_a_place_has_no_distance() {
    postgres!(db);
    Pin::create(
        db,
        NewPin {
            name: "lost".into(),
            spot: None,
        },
    )
    .await
    .unwrap();
    Pin::create(
        db,
        NewPin {
            name: "kept".into(),
            spot: Some(paris()),
        },
    )
    .await
    .unwrap();
    let pins = Pin::query()
        .with_distance(|p| p.spot, paris())
        .limit(10)
        .all(db)
        .await
        .unwrap();
    assert_eq!(pins.len(), 1);
    assert_eq!(pins[0].row.name, "kept");
    assert!(pins[0].value < 0.001);
    let total = Pin::query()
        .with_distance(|p| p.spot, paris())
        .page_numbered(db, page("per_page=10"))
        .await
        .unwrap();
    assert_eq!(total.total, 1);
    // The place of a row, found or not.
    let at_paris = Pin::query()
        .filter(|p| p.spot.within(paris(), 10.0))
        .count(db)
        .await
        .unwrap();
    assert_eq!(at_paris, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cursor_cannot_follow_a_distance() {
    postgres!(db);
    Sale::create(db, sale_at(100.0)).await.unwrap();
    let error = Sale::query()
        .order_by(|s| s.location.distance_to(paris()).asc())
        .page(db, page("per_page=10"))
        .await
        .unwrap_err();
    assert_eq!(error.code(), "DB0052");
}

#[derive(Debug)]
struct Plan(String);

impl balise::query::Row for Plan {
    fn from_row(_: &[String], values: Vec<balise_core::shape::Stored>) -> Result<Plan, String> {
        match values.into_iter().next() {
            Some(balise_core::shape::Stored::Text(line)) => Ok(Plan(line)),
            other => Err(format!("{other:?}")),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn spatial_filters_use_the_index() {
    postgres!(db);
    let rows: Vec<NewSale> = (0..20_000)
        .map(|i| NewSale {
            location: Point::lat_lon(
                40.0 + (i % 200) as f64 * 0.05,
                -5.0 + (i / 200) as f64 * 0.05,
            )
            .unwrap(),
        })
        .collect();
    Sale::create_many(db, rows).await.unwrap();
    db.execute("ANALYZE sales", ()).await.unwrap();
    let plan = |sql: &'static str| async move {
        let lines: Vec<Plan> = db.sql(sql, ()).await.unwrap();
        lines
            .into_iter()
            .map(|l| l.0)
            .collect::<Vec<_>>()
            .join("\n")
    };
    let within = plan(
        "EXPLAIN SELECT id FROM sales WHERE ST_DWithin(location, ST_GeogFromText('SRID=4326;POINT(0 45)'), 1000)",
    )
    .await;
    assert!(within.contains("sales_location_idx"), "{within}");
    let inside = plan(
        "EXPLAIN SELECT id FROM sales WHERE ST_Covers(ST_GeogFromText('SRID=4326;POLYGON((0 45,0 45.1,0.1 45.1,0.1 45,0 45))'), location)",
    )
    .await;
    assert!(inside.contains("sales_location_idx"), "{inside}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_draft_is_rehearsed_on_tables_with_places_and_areas() {
    use balise_core::config::load::Files;
    use balise_core::config::{Config, Environment, Migration};
    use balise_orm::snapshot::{Snapshot, SnapshotColumn};
    use balise_orm::testing::rehearse;
    use balise_orm::{diff, migration, sql, tables};

    let _one = ONE.lock().await;
    let Ok(url) = std::env::var("BALISE_TEST_POSTGRES") else {
        eprintln!("PostgreSQL skipped: set BALISE_TEST_POSTGRES, or run `just test-postgres`");
        return;
    };

    let mut config = Config::defaults(Environment::Test);
    config.set_module(balise_orm::ENGINE, "postgres".to_string());
    config.set_module(balise_orm::URL, url);

    let all_tables = tables(Engine::Postgres).unwrap();
    let expected_rows = 2 * all_tables.len();
    let base = Snapshot::of(Engine::Postgres, &all_tables);
    let empty = Snapshot::empty(Engine::Postgres);
    let initial_changes = diff::diff(&empty, &base, &[]).unwrap().changes;
    let initial_steps = sql::steps(&initial_changes, &empty, &base);
    let initial_sql = migration::render(
        &["The models of the test."],
        &[],
        false,
        &initial_steps,
        &migration::Parsed::default(),
    );
    let frozen_sql: &'static str = Box::leak(initial_sql.into_boxed_str());
    let frozen_schema: &'static str = Box::leak(base.to_json().into_boxed_str());

    let draft_files = |table: &str, col_name: &str, nullable: bool, step: Option<&str>| -> Files {
        let mut after = base.clone();
        after
            .tables
            .iter_mut()
            .find(|t| t.name == table)
            .unwrap()
            .columns
            .push(SnapshotColumn {
                name: col_name.into(),
                sql: "text".into(),
                nullable,
                check: None,
                constraint: None,
                default: None,
                references: None,
                on_delete: None,
            });
        let changes = diff::diff(&base, &after, &[]).unwrap().changes;
        let steps = sql::steps(&changes, &base, &after);
        let parsed = migration::Parsed {
            data: step
                .map(|body| vec![(format!("{table}.{col_name}"), format!("{body}\n"))])
                .unwrap_or_default(),
            ..Default::default()
        };
        let text = migration::render(&["Draft."], &[], false, &steps, &parsed);
        let frozen = Migration {
            name: "0001_create",
            sql: frozen_sql,
            schema: frozen_schema,
        };
        let draft = Migration {
            name: "draft",
            sql: Box::leak(text.into_boxed_str()),
            schema: Box::leak(after.to_json().into_boxed_str()),
        };
        Files {
            config: "",
            budgets: "",
            crate_name: "geo",
            version: "0.1.0",
            commit: None,
            root: env!("CARGO_MANIFEST_DIR"),
            migrations: Box::leak(Box::new([frozen, draft])),
            assets: &[],
        }
    };

    // Adding an optional column to `pins`: every table holds 2 valid rows, no `fewer` warning.
    let rehearsal = rehearse(&config, &draft_files("pins", "label", true, None))
        .await
        .unwrap();
    assert!(rehearsal.ran);
    assert_eq!(rehearsal.rows, expected_rows, "{rehearsal:?}");
    assert!(rehearsal.fewer.is_empty(), "{rehearsal:?}");
    assert!(rehearsal.stopped.is_none(), "{rehearsal:?}");

    // Adding a required column to `houses` with a partial data step fails with DB0047,
    // confirming `houses` actually holds rows and is rehearsed.
    let error = rehearse(
        &config,
        &draft_files(
            "houses",
            "summary",
            false,
            Some("UPDATE houses SET summary = 'x' WHERE false;"),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code.map(|c| c.code()), Some("DB0047"), "{error:?}");

    // Complete data step using PostGIS succeeds with valid geometries in both `location` and `parcel`.
    let rehearsal = rehearse(
        &config,
        &draft_files(
            "houses",
            "summary",
            false,
            Some(
                "UPDATE houses SET summary = CASE WHEN ST_IsValid(location::geometry) AND (parcel IS NULL OR ST_IsValid(parcel::geometry)) THEN 'ok' END;",
            ),
        ),
    )
    .await
    .unwrap();
    assert!(rehearsal.ran);
    assert_eq!(rehearsal.rows, expected_rows, "{rehearsal:?}");
    assert!(rehearsal.fewer.is_empty(), "{rehearsal:?}");
    assert!(rehearsal.stopped.is_none(), "{rehearsal:?}");
}
