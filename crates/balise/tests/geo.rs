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
