//! Queries on real databases: SQLite in a temporary file, and PostgreSQL when
//! `BALISE_TEST_POSTGRES` holds the URL of a database the tests may empty (`just
//! test-postgres`). In a test binary of its own: the models of a binary are its tables.

use balise::prelude::*;
use balise::{__private::orm::Engine, __private::orm::test_database};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
pub enum Status {
    Pending,
    Paid,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct User {
    pub id: UserId,
    pub name: String,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct Shop {
    pub id: ShopId,
    pub name: String,
    pub opened_on: Option<Date>,
}

#[derive(Model, Debug)]
#[model(owned_by = User)]
pub struct Order {
    pub id: OrderId,
    pub user: BelongsTo<User>,
    pub shop: BelongsTo<Shop>,
    pub quantity: u32,
    pub status: Status,
    pub note: Option<String>,
    pub paid: bool,
    pub created_at: DateTime,
}

#[derive(Model, Debug)]
#[model(owned_through = order)]
pub struct OrderLine {
    pub id: OrderLineId,
    pub order: BelongsTo<Order>,
    pub sku: String,
}

/// A column of `f64`, for the aggregates.
#[derive(Model, Debug)]
#[model(public)]
pub struct Reading {
    pub id: ReadingId,
    pub value: Option<f64>,
}

/// A stall belongs to its keeper; a booking is its customer's, and in a stall.
#[derive(Model, Debug)]
#[model(owned_by = User)]
pub struct Stall {
    pub id: StallId,
    pub keeper: BelongsTo<User>,
    pub name: String,
}

#[derive(Model, Debug)]
#[model(owned_by = User)]
pub struct Booking {
    pub id: BookingId,
    pub customer: BelongsTo<User>,
    pub stall: BelongsTo<Stall>,
    pub seats: u32,
}

/// Everyone reads a notice; only the user who wrote it changes it.
#[derive(Model, Debug)]
#[model(public, owned_by = User)]
pub struct Notice {
    pub id: NoticeId,
    pub author: BelongsTo<User>,
    pub text: String,
}

/// Integers of two sizes and an empty one, for the calculations of the aggregates.
#[derive(Model, Debug)]
#[model(public)]
pub struct Line {
    pub id: LineId,
    pub quantity: i32,
    pub unit_price_cents: i64,
    pub discount_cents: Option<i64>,
    pub weight: f64,
}

#[derive(Row, Debug, PartialEq)]
struct ShopTotal {
    shop: ShopId,
    total: i64,
}

#[derive(Row, Debug)]
#[allow(dead_code)]
struct Wrong {
    missing: i64,
}

/// The databases to run on: a fresh SQLite file, and PostgreSQL when given. `Db` is the one
/// last opened, so each is opened when its turn comes.
fn databases(test: &str) -> Vec<(Engine, String)> {
    let path = std::env::temp_dir().join(format!("balise-queries-{test}.sqlite3"));
    let _ = std::fs::remove_file(&path);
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

struct Data {
    alice: UserId,
    bob: UserId,
    corner: ShopId,
    market: ShopId,
    orders: Vec<OrderId>,
}

async fn fill(db: Db) -> Data {
    let (alice, bob): (UserId, UserId) = (Id::new(), Id::new());
    for (id, name) in [(alice, "Alice"), (bob, "Bob")] {
        db.execute(
            "INSERT INTO users (id, name) VALUES ($1, $2)",
            (id, name.to_string()),
        )
        .await
        .unwrap();
    }
    let (corner, market): (ShopId, ShopId) = (Id::new(), Id::new());
    let opened: Date = "2026-01-15".parse().unwrap();
    db.execute(
        "INSERT INTO shops (id, name, opened_on) VALUES ($1, $2, $3)",
        (corner, "Corner".to_string(), Some(opened)),
    )
    .await
    .unwrap();
    db.execute(
        "INSERT INTO shops (id, name, opened_on) VALUES ($1, $2, $3)",
        (market, "Market".to_string(), None::<Date>),
    )
    .await
    .unwrap();
    let start: DateTime = "2026-10-19T08:00:00Z".parse().unwrap();
    let mut orders = Vec::new();
    for i in 0..7u32 {
        let id: OrderId = Id::new();
        let (user, shop) = if i < 5 {
            (alice, corner)
        } else {
            (bob, market)
        };
        let status = if i % 2 == 0 {
            Status::Pending
        } else {
            Status::Paid
        };
        let note = (i == 3).then(|| "gift for Ann".to_string());
        let at = start + std::time::Duration::from_secs(60 * u64::from(i));
        db.execute(
            "INSERT INTO orders (id, user_id, shop_id, quantity, status, note, paid, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            (id, user, shop, i % 3 + 1, status, note, status == Status::Paid, at),
        )
        .await
        .unwrap();
        orders.push(id);
    }
    let line: OrderLineId = Id::new();
    db.execute(
        "INSERT INTO order_lines (id, order_id, sku) VALUES ($1, $2, $3)",
        (line, orders[5], "tea".to_string()),
    )
    .await
    .unwrap();
    Data {
        alice,
        bob,
        corner,
        market,
        orders,
    }
}

fn owner(id: UserId) -> Owner<User> {
    Owner::trusted(id, "the user of the test")
}

#[tokio::test]
async fn aggregates_read_the_rows_of_the_query_and_of_its_owner() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("aggregates") {
        let db = test_database(engine, &url).await.unwrap();
        let data = fill(db).await;
        let alices = || Order::owned_by(owner(data.alice)).query();

        // Alice's quantities are 1, 2, 3, 1, 2; Bob's 3 and 1 are not hers.
        assert_eq!(alices().sum(db, |o| o.quantity).await.unwrap(), 9);
        let paid = alices().filter(|o| o.paid.eq(true));
        assert_eq!(paid.sum(db, |o| o.quantity).await.unwrap(), 3);
        assert_eq!(alices().avg(db, |o| o.quantity).await.unwrap(), Some(1.8));
        assert_eq!(alices().min(db, |o| o.quantity).await.unwrap(), Some(1));
        let latest = alices().max(db, |o| o.created_at).await.unwrap();
        assert_eq!(latest.unwrap().to_string(), "2026-10-19T08:04:00Z");
        let earliest = alices().min(db, |o| o.created_at).await.unwrap();
        assert_eq!(earliest.unwrap().to_string(), "2026-10-19T08:00:00Z");
        // An `Option` column: its empty values are left out.
        let note = alices().max(db, |o| o.note).await.unwrap();
        assert_eq!(note.as_deref(), Some("gift for Ann"));
        let opened = Shop::query().max(db, |s| s.opened_on).await.unwrap();
        assert_eq!(opened.unwrap().to_string(), "2026-01-15");

        // No row: a sum of zero, no average and no largest value.
        let none = || alices().filter(|o| o.quantity.gt(10));
        assert_eq!(none().sum(db, |o| o.quantity).await.unwrap(), 0);
        assert_eq!(none().avg(db, |o| o.quantity).await.unwrap(), None);
        assert_eq!(none().max(db, |o| o.created_at).await.unwrap(), None);

        // `f64` adds up as `f64`, an empty one as `0.0`.
        assert_eq!(Reading::query().sum(db, |r| r.value).await.unwrap(), 0.0);
        for value in [Some(1.5), None, Some(2.0)] {
            let id: ReadingId = Id::new();
            db.execute(
                "INSERT INTO readings (id, value) VALUES ($1, $2)",
                (id, value),
            )
            .await
            .unwrap();
        }
        assert_eq!(Reading::query().sum(db, |r| r.value).await.unwrap(), 3.5);
        assert_eq!(
            Reading::query().avg(db, |r| r.value).await.unwrap(),
            Some(1.75)
        );
        assert_eq!(
            Reading::query().min(db, |r| r.value).await.unwrap(),
            Some(1.5)
        );
    }
}

#[tokio::test]
async fn rows_are_read_by_id_and_by_query() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("read") {
        let db = test_database(engine, &url).await.unwrap();
        let data = fill(db).await;

        let shop = Shop::get(db, data.corner).await.unwrap();
        assert_eq!(shop.name, "Corner");
        assert_eq!(shop.opened_on.unwrap().to_string(), "2026-01-15");
        let missing: ShopId = Id::new();
        let error = Shop::get(db, missing).await.unwrap_err();
        assert_eq!((error.status(), error.code()), (404, "DB0042"));
        assert_eq!(error.message(), format!("No Shop with id {missing}"));

        let shops = Shop::get_many(db, [data.market, missing, data.corner])
            .await
            .unwrap();
        assert_eq!(shops.len(), 2);

        let order = Order::owned_by(owner(data.alice))
            .get(db, data.orders[3])
            .await
            .unwrap();
        assert_eq!(order.note.as_deref(), Some("gift for Ann"));
        assert_eq!(
            (order.status, order.paid, order.quantity),
            (Status::Paid, true, 1)
        );
        assert_eq!(order.created_at.to_string(), "2026-10-19T08:03:00Z");
        // Another owner's row is missing, not forbidden.
        let error = Order::owned_by(owner(data.bob))
            .get(db, data.orders[3])
            .await
            .unwrap_err();
        assert_eq!(error.status(), 404);

        let alices = Order::owned_by(owner(data.alice))
            .query()
            .filter(|o| o.status.eq(Status::Pending))
            .order_by(|o| o.created_at.desc())
            .limit(10)
            .all(db)
            .await
            .unwrap();
        let ids: Vec<OrderId> = alices.iter().map(|o| o.id).collect();
        assert_eq!(ids, [data.orders[4], data.orders[2], data.orders[0]]);

        let every = Order::all_owners("a test reads every order").query();
        assert_eq!(every.count(db).await.unwrap(), 7);
        let count = |q: balise::query::Query<Order, balise::query::Unbounded>| async move {
            q.count(db).await.unwrap()
        };
        assert_eq!(
            count(
                Order::all_owners("a test")
                    .query()
                    .filter(|o| o.note.is_null())
            )
            .await,
            6
        );
        assert_eq!(
            count(
                Order::all_owners("a test")
                    .query()
                    .filter(|o| o.note.contains("Ann"))
            )
            .await,
            1
        );
        assert_eq!(
            count(
                Order::all_owners("a test")
                    .query()
                    .filter(|o| o.note.contains("ann"))
            )
            .await,
            0
        );
        assert_eq!(
            count(
                Order::all_owners("a test")
                    .query()
                    .filter(|o| o.note.starts_with("gift"))
            )
            .await,
            1
        );
        assert_eq!(
            count(
                Order::all_owners("a test")
                    .query()
                    .filter(|o| o.shop.eq(data.market))
            )
            .await,
            2
        );
        assert_eq!(
            count(
                Order::all_owners("a test")
                    .query()
                    .filter(|o| o.quantity.gte(2).and(o.paid.eq(false)))
            )
            .await,
            2
        );
        assert_eq!(
            count(
                Order::all_owners("a test")
                    .query()
                    .filter(|o| o.quantity.eq(1).or(o.quantity.eq(3)))
            )
            .await,
            5
        );
        assert_eq!(
            count(
                Order::all_owners("a test")
                    .query()
                    .filter(|o| o.id.is_in([]))
            )
            .await,
            0
        );
        assert_eq!(
            count(
                Order::all_owners("a test")
                    .query()
                    .filter(|o| o.id.is_in([data.orders[0], data.orders[6]]))
            )
            .await,
            2
        );
        let since: DateTime = "2026-10-19T08:04:00Z".parse().unwrap();
        assert_eq!(
            count(
                Order::all_owners("a test")
                    .query()
                    .filter(|o| o.created_at.gte(since))
            )
            .await,
            3
        );

        let first = Order::owned_by(owner(data.bob))
            .query()
            .order_by(|o| o.created_at.asc())
            .first(db)
            .await
            .unwrap();
        assert_eq!(first.map(|o| o.id), Some(data.orders[5]));
        let none = Shop::query()
            .filter(|s| s.name.eq("Nowhere"))
            .first(db)
            .await
            .unwrap();
        assert!(none.is_none());
        let error = Shop::query()
            .filter(|s| s.name.eq("Nowhere"))
            .one(db)
            .await
            .unwrap_err();
        assert_eq!(error.message(), "No Shop matches the query");
        assert!(
            Shop::query()
                .filter(|s| s.name.eq("Market"))
                .exists(db)
                .await
                .unwrap()
        );

        // Owned through its order: Bob's line, not Alice's.
        let lines = |user| async move {
            OrderLine::owned_by(owner(user))
                .query()
                .limit(10)
                .all(db)
                .await
                .unwrap()
                .len()
        };
        assert_eq!((lines(data.bob).await, lines(data.alice).await), (1, 0));
    }
}

#[tokio::test]
async fn pages_follow_their_cursor_to_the_end() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("pages") {
        let db = test_database(engine, &url).await.unwrap();
        let data = fill(db).await;
        let params = |cursor: Option<&str>| {
            let mut query = "per_page=3".to_string();
            if let Some(cursor) = cursor {
                query.push_str(&format!("&cursor={cursor}"));
            }
            PageParams::from_query(&query).unwrap()
        };
        let mut seen = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let page = Order::all_owners("a test pages every order")
                .query()
                .order_by(|o| o.quantity.desc())
                .page(db, params(cursor.as_deref()))
                .await
                .unwrap();
            seen.extend(page.items.iter().map(|o| (o.quantity, o.id)));
            assert_eq!(page.has_more, page.next_cursor.is_some());
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        assert_eq!(seen.len(), data.orders.len());
        // The id goes in the direction of the sort before it.
        let mut sorted = seen.clone();
        sorted.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.to_string().cmp(&a.1.to_string())));
        assert_eq!(seen, sorted);

        // A page converts with `.map`, and an empty value sorts last.
        let page = Shop::query()
            .order_by(|s| s.opened_on.desc())
            .page(db, params(None))
            .await
            .unwrap()
            .map(|shop| shop.name);
        assert_eq!(page.items, ["Corner", "Market"]);

        let error = Shop::query()
            .page(db, params(Some("bm90LWEtY3Vyc29y")))
            .await
            .unwrap_err();
        assert_eq!(error.status(), 422);
    }
}

#[tokio::test]
async fn raw_sql_reads_rows_by_column_name() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("raw") {
        let db = test_database(engine, &url).await.unwrap();
        let data = fill(db).await;
        // Every user's orders: `orders` is owned, so its raw SQL says why it has no scope.
        let mut totals: Vec<ShopTotal> = db
            .raw_unscoped("totals of every user's orders, per shop")
            .sql(
                "SELECT shop_id AS shop, CAST(SUM(quantity) AS bigint) AS total FROM orders GROUP BY shop_id",
                (),
            )
            .await
            .unwrap();
        totals.sort_by_key(|t| t.total);
        assert_eq!(
            totals,
            [
                ShopTotal {
                    shop: data.market,
                    total: 4
                },
                ShopTotal {
                    shop: data.corner,
                    total: 9
                }
            ]
        );
        let changed = db
            .raw_unscoped("a shop's orders, whoever placed them")
            .execute(
                "UPDATE orders SET paid = $1 WHERE shop_id = $2",
                (true, data.market),
            )
            .await
            .unwrap();
        assert_eq!(changed, 2);

        let error = db.sql::<Wrong>("SELECT 1 AS other", ()).await.unwrap_err();
        assert_eq!((error.status(), error.code()), (500, "DB0020"));
        assert!(
            error.message().contains("no column `missing`"),
            "{}",
            error.message()
        );
        let error = db
            .execute("UPDATE nowhere SET a = 1", ())
            .await
            .unwrap_err();
        assert_eq!(error.code(), "DB0018");
    }
}

#[derive(Row)]
struct Named {
    name: String,
}

#[tokio::test]
async fn a_statement_prepared_before_a_migration_still_runs() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("prepared") {
        let db = test_database(engine, &url).await.unwrap();
        fill(db).await;
        // Its rows change shape: a statement prepared before is prepared again.
        let names = async || {
            let mut names: Vec<String> = db
                .sql::<Named>("SELECT * FROM shops", ())
                .await
                .unwrap()
                .into_iter()
                .map(|shop| shop.name)
                .collect();
            names.sort();
            names
        };
        assert_eq!(names().await, ["Corner", "Market"], "{engine:?}");
        db.execute("ALTER TABLE shops ADD COLUMN city text", ())
            .await
            .unwrap();
        for _ in 0..3 {
            assert_eq!(names().await, ["Corner", "Market"], "{engine:?}");
        }
    }
}

#[tokio::test]
async fn aggregates_calculate_over_columns() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("calculations") {
        let db = test_database(engine, &url).await.unwrap();
        let lines = || Line::query();
        assert_eq!(
            lines()
                .sum(db, |l| l.quantity.times(l.unit_price_cents))
                .await
                .unwrap(),
            0
        );
        // 100_000 * 100_000 would overflow an `i32`; a missing discount counts for nothing.
        for (quantity, price, discount, weight) in [
            (100_000, 100_000, None, 1.5),
            (2, 250, Some(100), 2.0),
            (3, 10, Some(5), 0.5),
        ] {
            let id: LineId = Id::new();
            db.execute(
                "INSERT INTO lines (id, quantity, unit_price_cents, discount_cents, weight) VALUES ($1, $2, $3, $4, $5)",
                (id, quantity, price, discount, weight),
            )
            .await
            .unwrap();
        }
        let total = lines()
            .sum(db, |l| l.quantity.times(l.unit_price_cents))
            .await
            .unwrap();
        assert_eq!(total, 10_000_000_000 + 500 + 30);
        let net = lines()
            .sum(db, |l| l.unit_price_cents.minus(l.discount_cents))
            .await
            .unwrap();
        assert_eq!(net, 150 + 5);
        let shipped = lines()
            .filter(|l| l.quantity.lt(10))
            .sum(db, |l| l.quantity.times(l.unit_price_cents).plus(7))
            .await
            .unwrap();
        assert_eq!(shipped, 500 + 30 + 14);
        let doubled = lines()
            .sum(db, |l| l.unit_price_cents.times(2).minus(l.quantity))
            .await
            .unwrap();
        assert_eq!(doubled, 200_000 + 500 + 20 - 100_005);
        let grams = lines().sum(db, |l| l.weight.times(1000.0)).await.unwrap();
        assert_eq!(grams, 4000.0);
        let biggest = lines()
            .max(db, |l| l.quantity.times(l.unit_price_cents))
            .await
            .unwrap();
        assert_eq!(biggest, Some(10_000_000_000));
        let average = lines()
            .avg(db, |l| l.quantity.times(l.unit_price_cents))
            .await
            .unwrap();
        assert_eq!(average, Some(10_000_000_530.0 / 3.0));
    }
}

#[tokio::test]
async fn the_owner_of_a_parent_reads_its_children() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("through") {
        let db = test_database(engine, &url).await.unwrap();
        let (ann, bob, cleo): (UserId, UserId, UserId) = (Id::new(), Id::new(), Id::new());
        for (id, name) in [(ann, "Ann"), (bob, "Bob"), (cleo, "Cleo")] {
            db.execute(
                "INSERT INTO users (id, name) VALUES ($1, $2)",
                (id, name.to_string()),
            )
            .await
            .unwrap();
        }
        let owner = |id| Owner::trusted(id, "the user of the test");
        // Ann keeps two stalls and Bob one; Cleo books in each of them.
        let mut stalls = Vec::new();
        for (keeper, name) in [(ann, "tea"), (ann, "salt"), (bob, "figs")] {
            let id: StallId = Id::new();
            db.execute(
                "INSERT INTO stalls (id, keeper_id, name) VALUES ($1, $2, $3)",
                (id, keeper, name.to_string()),
            )
            .await
            .unwrap();
            stalls.push(id);
        }
        let mut bookings = Vec::new();
        for (i, stall) in stalls.iter().enumerate() {
            let id: BookingId = Id::new();
            db.execute(
                "INSERT INTO bookings (id, customer_id, stall_id, seats) VALUES ($1, $2, $3, $4)",
                (id, cleo, *stall, i as i32 + 1),
            )
            .await
            .unwrap();
            bookings.push(id);
        }

        let of = |keeper| Booking::through(|b| b.stall).owned_by(owner(keeper));
        // Ann reads the bookings of her two stalls, Bob that of his, a stranger none.
        assert_eq!(of(ann).query().count(db).await.unwrap(), 2, "{engine:?}");
        assert_eq!(of(bob).query().sum(db, |b| b.seats).await.unwrap(), 3);
        assert_eq!(of(cleo).query().count(db).await.unwrap(), 0);
        // By id: hers is there, Bob's is a 404 that reveals nothing.
        assert!(of(ann).get(db, bookings[0]).await.is_ok());
        let missing = of(ann).get(db, bookings[2]).await.unwrap_err();
        assert_eq!(missing.status(), 404);
        // It narrows like any scope, and the customer still reads their own.
        let seats = of(ann).query().filter(|b| b.seats.gt(1)).count(db).await;
        assert_eq!(seats.unwrap(), 1);
        let own = Booking::owned_by(owner(cleo)).query().count(db).await;
        assert_eq!(own.unwrap(), 3);
        assert_eq!(
            Booking::owned_by(owner(ann))
                .query()
                .count(db)
                .await
                .unwrap(),
            0
        );
    }
}

#[tokio::test]
async fn everyone_reads_the_rows_their_owner_writes() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("notices") {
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
        let owner = |id| Owner::trusted(id, "the user of the test");
        let notice = Notice::create(
            db,
            NewNotice {
                author: owner(ann),
                text: "tea".into(),
            },
        )
        .await
        .unwrap();
        // Everyone reads it, with no owner to say.
        assert_eq!(Notice::get(db, notice.id).await.unwrap().text, "tea");
        assert_eq!(Notice::query().count(db).await.unwrap(), 1, "{engine:?}");
        // Its owner changes it; another user finds nothing to change.
        let id = notice.id;
        db.transaction(async move |db| {
            let row = Notice::owned_by(owner(ann))
                .get(db, id)
                .for_update()
                .await?;
            row.update(db, |n| n.text = "salt".into()).await
        })
        .await
        .unwrap();
        let other = db
            .transaction(async move |db| {
                Notice::owned_by(owner(bob))
                    .get(db, id)
                    .for_update()
                    .await
                    .map(|_| ())
            })
            .await;
        assert_eq!(other.unwrap_err().status(), 404);
        assert_eq!(Notice::get(db, notice.id).await.unwrap().text, "salt");
    }
}
