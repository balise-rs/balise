//! A list sorted, and paged with a cursor, on a value of another table: SQLite in a temporary
//! file, and PostgreSQL when `BALISE_TEST_POSTGRES` holds the URL of a database the tests may
//! empty (`just test-postgres`). In a test binary of its own: the models of a binary are its
//! tables.

use std::time::Duration;

use balise::__private::orm::{Engine, Unbounded, test_database};
use balise::prelude::*;
use balise::query::Query as OrmQuery;

#[derive(Model, Debug)]
#[model(public)]
pub struct Property {
    pub id: PropertyId,
    pub name: String,
    pub visits: HasMany<Visit>,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct Visit {
    pub id: VisitId,
    pub property: BelongsTo<Property>,
    pub starts_at: DateTime,
    pub note: Option<String>,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct User {
    pub id: UserId,
    pub name: String,
}

/// A flat belongs to its landlord, and a viewing to the user who comes to see it.
#[derive(Model, Debug)]
#[model(owned_by = User)]
pub struct Flat {
    pub id: FlatId,
    pub landlord: BelongsTo<User>,
    pub name: String,
    pub viewings: HasMany<Viewing>,
}

#[derive(Model, Debug)]
#[model(owned_by = User)]
pub struct Viewing {
    pub id: ViewingId,
    pub viewer: BelongsTo<User>,
    pub flat: BelongsTo<Flat>,
    pub starts_at: DateTime,
}

/// A model related to itself.
#[derive(Model, Debug)]
#[model(public)]
pub struct Category {
    pub id: CategoryId,
    pub name: String,
    pub parent: Option<BelongsTo<Category>>,
    pub children: HasMany<Category>,
}

fn databases(test: &str) -> Vec<(Engine, String)> {
    let path = std::env::temp_dir().join(format!("balise-related-sort-{test}.sqlite3"));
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

/// One test at a time: they share the database of `Db`.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn base() -> DateTime {
    "2026-10-19T08:00:00Z".parse().unwrap()
}

fn days(n: u64) -> Duration {
    Duration::from_secs(n * 86_400)
}

/// The moment the lists are read at: the visits of each property are around it.
fn now() -> DateTime {
    base() + days(10)
}

/// Six properties, created in this order, and the days of their visits from `now()`:
/// Alpha -3, +4, +9; Beta +2, +2; Gamma -5; Delta +4; Epsilon none; Zeta +1, -1.
async fn fill(db: Db) {
    let visits: [(&str, &[i64]); 6] = [
        ("Alpha", &[-3, 4, 9]),
        ("Beta", &[2, 2]),
        ("Gamma", &[-5]),
        ("Delta", &[4]),
        ("Epsilon", &[]),
        ("Zeta", &[1, -1]),
    ];
    for (name, days_from_now) in visits {
        let id: PropertyId = Id::new();
        db.execute(
            "INSERT INTO properties (id, name) VALUES ($1, $2)",
            (id, name.to_string()),
        )
        .await
        .unwrap();
        for day in days_from_now {
            let at = match *day >= 0 {
                true => now() + days(*day as u64),
                false => now() - days(day.unsigned_abs()),
            };
            db.execute(
                "INSERT INTO visits (id, property_id, starts_at) VALUES ($1, $2, $3)",
                (VisitId::new(), id, at),
            )
            .await
            .unwrap();
        }
    }
}

fn params(query: &str) -> PageParams {
    PageParams::from_query(query).unwrap()
}

fn names(items: &[Property]) -> Vec<&str> {
    items.iter().map(|p| p.name.as_str()).collect()
}

/// The properties by their next visit from `at`, the nearest first.
fn by_next_visit(at: DateTime) -> OrmQuery<Property, Unbounded> {
    Property::query().order_by(move |p| {
        p.visits
            .filter(|v| v.starts_at.gte(at))
            .min(|v| v.starts_at)
            .asc()
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_is_sorted_by_a_min_or_a_max_of_related_rows() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("sorted") {
        let db = test_database(engine, &url).await.unwrap();
        fill(db).await;

        // The next visit: a tie goes by the id, and no future visit comes last.
        let rows = by_next_visit(now()).limit(10).all(db).await.unwrap();
        assert_eq!(
            names(&rows),
            ["Zeta", "Beta", "Alpha", "Delta", "Gamma", "Epsilon"],
            "{engine:?}"
        );

        // The other way: the empty ones are still last, the id follows the key.
        let rows = Property::query()
            .order_by(|p| {
                p.visits
                    .filter(|v| v.starts_at.gte(now()))
                    .min(|v| v.starts_at)
                    .desc()
            })
            .limit(10)
            .all(db)
            .await
            .unwrap();
        assert_eq!(
            names(&rows),
            ["Delta", "Alpha", "Beta", "Zeta", "Epsilon", "Gamma"],
            "{engine:?}"
        );

        // The last visit, whenever it is, the latest first.
        let rows = Property::query()
            .order_by(|p| p.visits.max(|v| v.starts_at).desc())
            .limit(10)
            .all(db)
            .await
            .unwrap();
        assert_eq!(
            names(&rows),
            ["Alpha", "Delta", "Beta", "Zeta", "Gamma", "Epsilon"],
            "{engine:?}"
        );

        // A filter of the query too, and the first row.
        let first = by_next_visit(now())
            .filter(|p| p.name.ne("Zeta"))
            .first(db)
            .await
            .unwrap();
        assert_eq!(first.map(|p| p.name), Some("Beta".to_string()));

        // Then by a column of the row: the ties of the key go by it.
        let rows = Property::query()
            .order_by(|p| {
                p.visits
                    .filter(|v| v.starts_at.gte(now()))
                    .min(|v| v.starts_at)
                    .asc()
            })
            .order_by(|p| p.name.desc())
            .limit(10)
            .all(db)
            .await
            .unwrap();
        assert_eq!(
            names(&rows),
            ["Zeta", "Beta", "Delta", "Alpha", "Gamma", "Epsilon"],
            "{engine:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn cursors_go_through_a_list_sorted_on_related_rows() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("cursors") {
        let db = test_database(engine, &url).await.unwrap();
        fill(db).await;

        for per_page in [1, 2, 4] {
            // Forwards to the end.
            let mut pages = Vec::new();
            let mut cursor: Option<String> = None;
            loop {
                let asked = match &cursor {
                    Some(cursor) => format!("per_page={per_page}&cursor={cursor}"),
                    None => format!("per_page={per_page}"),
                };
                let page = by_next_visit(now()).page(db, params(&asked)).await.unwrap();
                assert_eq!(page.prev_cursor.is_some(), cursor.is_some(), "{engine:?}");
                cursor = page.next_cursor.clone();
                pages.push(page);
                if cursor.is_none() {
                    break;
                }
            }
            let seen: Vec<&str> = pages.iter().flat_map(|p| names(&p.items)).collect();
            assert_eq!(
                seen,
                ["Zeta", "Beta", "Alpha", "Delta", "Gamma", "Epsilon"],
                "{engine:?} per page {per_page}"
            );

            // Backwards from the last page: the same pages, in reverse.
            let last = pages.len() - 1;
            let mut cursor = pages[last].prev_cursor.clone();
            for expected in pages[..last].iter().rev() {
                let asked = format!("per_page={per_page}&cursor={}", cursor.unwrap());
                let page = by_next_visit(now()).page(db, params(&asked)).await.unwrap();
                assert_eq!(names(&page.items), names(&expected.items), "{engine:?}");
                cursor = page.prev_cursor;
            }
            assert!(cursor.is_none(), "the first page has none before it");
        }

        // The other way, with the empty ones last.
        let by_last_visit = || Property::query().order_by(|p| p.visits.max(|v| v.starts_at).desc());
        let first = by_last_visit()
            .page(db, params("per_page=4"))
            .await
            .unwrap();
        assert_eq!(names(&first.items), ["Alpha", "Delta", "Beta", "Zeta"]);
        let asked = format!("per_page=4&cursor={}", first.next_cursor.unwrap());
        let second = by_last_visit().page(db, params(&asked)).await.unwrap();
        assert_eq!(names(&second.items), ["Gamma", "Epsilon"], "{engine:?}");
        assert!(!second.has_more);

        // A numbered page, in the same order.
        let page = by_next_visit(now())
            .page_numbered(db, params("page=2&per_page=4"))
            .await
            .unwrap();
        assert_eq!(names(&page.items), ["Gamma", "Epsilon"], "{engine:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cursor_is_read_again_with_the_values_of_the_next_request() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("later") {
        let db = test_database(engine, &url).await.unwrap();
        fill(db).await;

        // The first page at `now()`, the second an hour later: the filter has other values,
        // the key is the same, and the cursor is accepted.
        let first = by_next_visit(now())
            .page(db, params("per_page=2"))
            .await
            .unwrap();
        assert_eq!(names(&first.items), ["Zeta", "Beta"]);
        let asked = format!("per_page=2&cursor={}", first.next_cursor.unwrap());
        let later = now() + Duration::from_secs(3_600);
        let second = by_next_visit(later).page(db, params(&asked)).await.unwrap();
        assert_eq!(names(&second.items), ["Alpha", "Delta"], "{engine:?}");

        // Another key is another list: another comparison, or another aggregate.
        let asked = format!("per_page=2&cursor={}", second.next_cursor.unwrap());
        let others = [
            Property::query().order_by(|p| {
                p.visits
                    .filter(|v| v.starts_at.gt(now()))
                    .min(|v| v.starts_at)
                    .asc()
            }),
            Property::query().order_by(|p| p.visits.min(|v| v.starts_at).asc()),
            Property::query().order_by(|p| {
                p.visits
                    .filter(|v| v.starts_at.gte(now()))
                    .max(|v| v.starts_at)
                    .asc()
            }),
            Property::query().order_by(|p| p.name.asc()),
        ];
        for other in others {
            let error = other.page(db, params(&asked)).await.unwrap_err();
            assert_eq!(error.status(), 422, "{engine:?}");
        }
        let accepted = by_next_visit(later).page(db, params(&asked)).await.unwrap();
        assert_eq!(names(&accepted.items), ["Gamma", "Epsilon"], "{engine:?}");
    }
}

fn owner(id: UserId) -> Owner<User> {
    Owner::trusted(id, "the user of the test")
}

#[tokio::test(flavor = "multi_thread")]
async fn the_related_rows_of_another_owner_do_not_decide_the_order() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("owners") {
        let db = test_database(engine, &url).await.unwrap();
        let (ann, bob): (UserId, UserId) = (Id::new(), Id::new());
        for (id, name) in [(ann, "Ann"), (bob, "Bob")] {
            db.execute(
                "INSERT INTO users (id, name) VALUES ($1, $2)",
                (id, name.to_string()),
            )
            .await
            .unwrap();
        }
        // Ann's two flats; Bob views the second one earlier than Ann views either.
        let flats: Vec<FlatId> = (0..2).map(|_| Id::new()).collect();
        for (flat, name) in flats.iter().zip(["Loft", "Studio"]) {
            db.execute(
                "INSERT INTO flats (id, landlord_id, name) VALUES ($1, $2, $3)",
                (*flat, ann, name.to_string()),
            )
            .await
            .unwrap();
        }
        let viewings = [
            (ann, flats[0], 5),
            (ann, flats[1], 7),
            (bob, flats[1], 2),
            (bob, flats[1], 1),
        ];
        for (viewer, flat, day) in viewings {
            db.execute(
                "INSERT INTO viewings (id, viewer_id, flat_id, starts_at) VALUES ($1, $2, $3, $4)",
                (ViewingId::new(), viewer, flat, base() + days(day)),
            )
            .await
            .unwrap();
        }
        let flats_of = |viewer: UserId| {
            Flat::owned_by(owner(ann)).query().order_by(move |f| {
                f.viewings
                    .owned_by(owner(viewer))
                    .min(|v| v.starts_at)
                    .asc()
            })
        };
        // By Ann's viewings, the loft comes first; by Bob's, which only the studio has,
        // the studio.
        let rows = flats_of(ann).limit(10).all(db).await.unwrap();
        assert_eq!(names_of(&rows), ["Loft", "Studio"], "{engine:?}");
        let rows = flats_of(bob).limit(10).all(db).await.unwrap();
        assert_eq!(names_of(&rows), ["Studio", "Loft"], "{engine:?}");
        // Whoever's, deliberately.
        let rows = Flat::owned_by(owner(ann))
            .query()
            .order_by(|f| {
                f.viewings
                    .all_owners("the first viewing, whoever comes")
                    .min(|v| v.starts_at)
                    .asc()
            })
            .limit(10)
            .all(db)
            .await
            .unwrap();
        assert_eq!(names_of(&rows), ["Studio", "Loft"], "{engine:?}");
    }
}

fn names_of(items: &[Flat]) -> Vec<&str> {
    items.iter().map(|f| f.name.as_str()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_related_to_itself_is_sorted_on_its_own_rows() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("self") {
        let db = test_database(engine, &url).await.unwrap();
        let ids: Vec<CategoryId> = (0..4).map(|_| Id::new()).collect();
        // "Books" has the children "Fiction" and "Atlas"; "Music" has "Jazz"; the others none.
        let rows = [
            (ids[0], "Books", None),
            (ids[1], "Music", None),
            (ids[2], "Fiction", Some(ids[0])),
            (ids[3], "Jazz", Some(ids[1])),
        ];
        let atlas: CategoryId = Id::new();
        let all = rows
            .into_iter()
            .chain([(atlas, "Atlas", Some(ids[0]))])
            .collect::<Vec<_>>();
        for (id, name, parent) in all {
            db.execute(
                "INSERT INTO categories (id, name, parent_id) VALUES ($1, $2, $3)",
                (id, name.to_string(), parent),
            )
            .await
            .unwrap();
        }
        let rows = Category::query()
            .order_by(|c| c.children.min(|child| child.name).asc())
            .limit(10)
            .all(db)
            .await
            .unwrap();
        let seen: Vec<&str> = rows.iter().map(|c| c.name.as_str()).collect();
        // Books (Atlas), Music (Jazz), then those without children, by id.
        assert_eq!(
            seen,
            ["Books", "Music", "Fiction", "Jazz", "Atlas"],
            "{engine:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_goes_with_a_bounded_list_is_read_by_its_ids() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("ids") {
        let db = test_database(engine, &url).await.unwrap();
        fill(db).await;
        let properties = by_next_visit(now()).limit(4).all(db).await.unwrap();
        assert_eq!(properties.ids().len(), 4);
        assert_eq!(properties.ids()[0], properties[0].id);
        let mut visits = Visit::query()
            .filter(|v| v.property.is_in(properties.ids()))
            .unbounded("the visits of at most 4 properties")
            .all(db)
            .await
            .unwrap()
            .group_by(|v| v.property.id());
        let counts: Vec<usize> = properties.iter().map(|p| visits.take(p.id).len()).collect();
        assert_eq!(counts, [2, 2, 3, 1], "{engine:?}");

        // A page of them, sorted the same way, is read by its ids too.
        let page = by_next_visit(now())
            .page(db, params("per_page=3"))
            .await
            .unwrap();
        assert_eq!(page.ids().len(), 3);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relation_is_loaded_in_the_order_of_a_related_value() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("loaded") {
        let db = test_database(engine, &url).await.unwrap();
        // Two categories with children, each child with children of its own: the children
        // of a category are read by their own smallest child.
        let (books, music): (CategoryId, CategoryId) = (Id::new(), Id::new());
        let kids = [
            // (id, name, parent, a grandchild's name)
            (Id::new(), "Fiction", books, Some("Zine")),
            (Id::new(), "Atlas", books, Some("Map")),
            (Id::new(), "Plain", books, None),
            (Id::new(), "Jazz", music, Some("Bebop")),
        ];
        for (id, name) in [(books, "Books"), (music, "Music")] {
            db.execute(
                "INSERT INTO categories (id, name) VALUES ($1, $2)",
                (id, name.to_string()),
            )
            .await
            .unwrap();
        }
        for (id, name, parent, grandchild) in kids {
            let id: CategoryId = id;
            db.execute(
                "INSERT INTO categories (id, name, parent_id) VALUES ($1, $2, $3)",
                (id, name.to_string(), Some(parent)),
            )
            .await
            .unwrap();
            if let Some(grandchild) = grandchild {
                db.execute(
                    "INSERT INTO categories (id, name, parent_id) VALUES ($1, $2, $3)",
                    (CategoryId::new(), grandchild.to_string(), Some(id)),
                )
                .await
                .unwrap();
            }
        }
        let names_of = |category: &Category| -> Vec<String> {
            category
                .children
                .loaded()
                .iter()
                .map(|c| c.name.clone())
                .collect()
        };
        fn by_first_child(c: &CategoryColumns) -> balise::query::Sort {
            c.children.min(|child| child.name).asc()
        }
        for limit in [None, Some(2), Some(5)] {
            let read = |id: CategoryId| async move {
                let get = Category::get(db, id);
                match limit {
                    None => {
                        get.with(|c| {
                            c.children
                                .order_by(by_first_child)
                                .unbounded("the children of one category")
                        })
                        .await
                    }
                    Some(n) => {
                        get.with(|c| c.children.order_by(by_first_child).limit(n))
                            .await
                    }
                }
                .unwrap()
            };
            let all = ["Atlas", "Fiction", "Plain"].map(String::from).to_vec();
            let expected = match limit {
                Some(2) => all[..2].to_vec(),
                _ => all,
            };
            // Atlas (Map) comes before Fiction (Zine); Plain has none, so last.
            assert_eq!(
                names_of(&read(books).await),
                expected,
                "{engine:?} {limit:?}"
            );
            assert_eq!(
                names_of(&read(music).await),
                ["Jazz"],
                "{engine:?} {limit:?}"
            );
        }
    }
}
