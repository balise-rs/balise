//! Relations loaded with `.with()`, on real databases: SQLite in a temporary file, and
//! PostgreSQL when `BALISE_TEST_POSTGRES` holds the URL of a database the tests may empty
//! (`just test-postgres`). In a test binary of its own: the models of a binary are its tables.

use balise::__private::orm::{Engine, test_database};
use balise::prelude::*;

#[derive(Model, Debug)]
#[model(public)]
pub struct User {
    pub id: UserId,
    pub name: String,
    #[relation(by = author)]
    pub posts: HasMany<Post>,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct Shop {
    pub id: ShopId,
    pub name: String,
    pub orders: HasMany<Order>,
}

#[derive(Model, Debug)]
#[model(owned_by = User)]
pub struct Order {
    pub id: OrderId,
    pub user: BelongsTo<User>,
    pub shop: BelongsTo<Shop>,
    pub coupon: Option<BelongsTo<Coupon>>,
    pub reference: String,
    pub lines: HasMany<Line>,
    pub created_at: DateTime,
}

#[derive(Model, Debug)]
#[model(owned_through = order)]
pub struct Line {
    pub id: LineId,
    pub order: BelongsTo<Order>,
    pub sku: String,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct Coupon {
    pub id: CouponId,
    pub code: String,
}

/// Two fields to `User`: the `HasMany` on `User` says which.
#[derive(Model, Debug)]
#[model(public)]
pub struct Post {
    pub id: PostId,
    pub author: BelongsTo<User>,
    pub reviewer: Option<BelongsTo<User>>,
    pub title: String,
}

/// A tree: a category and its children.
#[derive(Model, Debug)]
#[model(public)]
pub struct Category {
    pub id: CategoryId,
    pub parent: Option<BelongsTo<Category>>,
    pub name: String,
    pub children: HasMany<Category>,
}

#[derive(Output, Debug)]
#[output(from = Shop)]
pub struct ShopView {
    pub name: String,
}

#[derive(Output, Debug)]
#[output(from = Line)]
pub struct LineView {
    pub sku: String,
}

#[derive(Output, Debug)]
#[output(from = Order)]
pub struct OrderView {
    pub reference: String,
    pub shop: ShopView,
    pub lines: Vec<LineView>,
}

/// A relation as its id, loaded or not; the row's own id as it is.
#[derive(Output, Debug)]
#[output(from = Order)]
pub struct OrderIds {
    pub id: OrderId,
    pub shop: ShopId,
    pub coupon: Option<CouponId>,
    pub user: Id<User>,
}

/// The databases to run on: a fresh SQLite file, and PostgreSQL when given. `Db` is the one
/// last opened, so each is opened when its turn comes.
fn databases(test: &str) -> Vec<(Engine, String)> {
    let path = std::env::temp_dir().join(format!("balise-relations-{test}.sqlite3"));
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

struct Data {
    alice: UserId,
    bob: UserId,
    corner: ShopId,
    market: ShopId,
}

/// Two users, two shops; alice has three orders at the corner, bob one at the market, and
/// the first order has two lines.
async fn fill(db: Db) -> Data {
    let users = User::create_many(
        db,
        ["alice", "bob"].map(|name| NewUser { name: name.into() }),
    )
    .await
    .unwrap();
    let shops = Shop::create_many(
        db,
        ["Corner", "Market"].map(|name| NewShop { name: name.into() }),
    )
    .await
    .unwrap();
    let (alice, bob) = (users[0].id, users[1].id);
    let (corner, market) = (shops[0].id, shops[1].id);
    let order = |user: UserId, shop: ShopId, reference: &str| NewOrder {
        user: Owner::trusted(user, "the user of the test"),
        shop: shop.into(),
        coupon: None,
        reference: reference.into(),
    };
    let mut first = None;
    for reference in ["A-1", "A-2", "A-3"] {
        let created = Order::create(db, order(alice, corner, reference))
            .await
            .unwrap();
        first.get_or_insert(created.id);
    }
    Order::create(db, order(bob, market, "B-1")).await.unwrap();
    Line::create_many(
        db,
        ["tea", "cake"].map(|sku| NewLine {
            order: first.unwrap().into(),
            sku: sku.into(),
        }),
    )
    .await
    .unwrap();
    Data {
        alice,
        bob,
        corner,
        market,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn relations_load_with_their_rows() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("load") {
        let db = test_database(engine, &url).await.unwrap();
        let data = fill(db).await;
        let alice = Owner::trusted(data.alice, "the user of the test");

        // To one row, on a query: one more query for every shop.
        let orders = Order::owned_by(alice)
            .query()
            .with(|o| o.shop)
            .with(|o| o.coupon)
            .order_by(|o| o.reference.asc())
            .limit(10)
            .all(db)
            .await
            .unwrap();
        assert_eq!(orders.len(), 3, "{engine:?}");
        for order in &orders {
            assert_eq!(order.shop.loaded().name, "Corner");
            assert_eq!(order.shop.id(), data.corner);
            assert!(order.coupon.is_none());
        }

        // To many rows, the lines of an order: they follow its owner, no scope to choose.
        let first = Order::owned_by(alice)
            .query()
            .with(|o| o.lines.order_by(|l| l.sku.asc()).unbounded("every line"))
            .with(|o| o.shop)
            .order_by(|o| o.reference.asc())
            .first(db)
            .await
            .unwrap()
            .unwrap();
        let skus: Vec<&str> = first
            .lines
            .loaded()
            .iter()
            .map(|l| l.sku.as_str())
            .collect();
        assert_eq!(skus, ["cake", "tea"], "{engine:?}");
        // Not loaded, a relation still gives its id.
        let (id, shop, user) = (first.id, first.shop.id(), first.user.id());
        let ids: OrderIds = Order::owned_by(alice).get(db, id).await.unwrap().into();
        assert_eq!(
            (ids.id, ids.shop, ids.coupon, ids.user),
            (id, shop, None, user)
        );
        let view: OrderView = first.into();
        assert_eq!(view.shop.name, "Corner");
        assert_eq!(view.lines.len(), 2);

        // And back, with nesting: the order of a line, and that order's shop.
        let line = Line::owned_by(alice)
            .query()
            .with(|l| l.order.with(|o| o.shop))
            .first(db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(line.order.loaded().shop.loaded().name, "Corner");

        // A limit applies to each row: the two latest orders of each shop.
        let shops = Shop::get_many(db, [data.corner, data.market])
            .with(|s| {
                s.orders
                    .all_owners("a test reads every order")
                    .order_by(|o| o.reference.desc())
                    .limit(2)
            })
            .await
            .unwrap();
        let references = |shop: &Shop| -> Vec<String> {
            shop.orders
                .loaded()
                .iter()
                .map(|o| o.reference.clone())
                .collect()
        };
        assert_eq!(references(&shops[0]), ["A-3", "A-2"], "{engine:?}");
        assert_eq!(references(&shops[1]), ["B-1"]);

        // One owner's rows: bob has none at the corner.
        let bob = Owner::trusted(data.bob, "the other user of the test");
        let corner = Shop::get(db, data.corner)
            .with(|s| s.orders.owned_by(bob).limit(10))
            .await
            .unwrap();
        assert!(corner.orders.loaded().is_empty());

        // Two keys to `User`: `posts` goes through `author`.
        Post::create(
            db,
            NewPost {
                author: data.bob.into(),
                reviewer: Some(data.alice.into()),
                title: "Hello".into(),
            },
        )
        .await
        .unwrap();
        let users = User::query()
            .with(|u| u.posts.limit(5))
            .order_by(|u| u.name.asc())
            .limit(2)
            .all(db)
            .await
            .unwrap();
        assert!(users[0].posts.loaded().is_empty());
        assert_eq!(users[1].posts.loaded()[0].title, "Hello");
        let post = Post::query()
            .with(|p| p.reviewer)
            .with(|p| p.author)
            .first(db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(post.reviewer.as_ref().unwrap().loaded().name, "alice");
        assert_eq!(post.author.loaded().name, "bob");

        // A tree: a model's relation to itself.
        let root = Category::create(
            db,
            NewCategory {
                parent: None,
                name: "Drinks".into(),
            },
        )
        .await
        .unwrap();
        Category::create(
            db,
            NewCategory {
                parent: Some(root.id.into()),
                name: "Tea".into(),
            },
        )
        .await
        .unwrap();
        let root = Category::get(db, root.id)
            .with(|c| c.children.limit(10).with(|c| c.parent))
            .await
            .unwrap();
        let child = &root.children.loaded()[0];
        assert_eq!(child.name, "Tea");
        assert_eq!(child.parent.as_ref().unwrap().loaded().name, "Drinks");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_row_of_another_owner_is_not_found() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("owner") {
        let db = test_database(engine, &url).await.unwrap();
        let data = fill(db).await;
        let bob = Owner::trusted(data.bob, "the other user of the test");
        let alice = Owner::trusted(data.alice, "the user of the test");
        let line = Line::owned_by(alice)
            .query()
            .first(db)
            .await
            .unwrap()
            .unwrap();
        // The line's order, read through bob's rows: as `Order::owned_by(bob).get(…)`.
        let error = Line::owned_by(alice)
            .get(db, line.id)
            .with(|l| l.order.owned_by(bob))
            .await
            .unwrap_err();
        assert_eq!(
            (error.status(), error.code()),
            (404, "DB0042"),
            "{engine:?}"
        );
        let _ = data.market;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_update_keeps_what_was_loaded() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("update") {
        let db = test_database(engine, &url).await.unwrap();
        let data = fill(db).await;
        let alice = Owner::trusted(data.alice, "the user of the test");
        let id = Order::owned_by(alice)
            .query()
            .first(db)
            .await
            .unwrap()
            .unwrap()
            .id;
        let market = data.market;
        let (renamed, moved) = db
            .transaction(async move |db| {
                let order = Order::owned_by(alice)
                    .get(db, id)
                    .with(|o| o.shop)
                    .for_update()
                    .await?;
                let renamed = order.update(db, |o| o.reference = "A-9".into()).await?;
                assert_eq!(renamed.shop.loaded().name, "Corner");
                let order = Order::owned_by(alice).get(db, id).for_update().await?;
                let moved = order.update(db, |o| o.shop = market.into()).await?;
                Ok((renamed, moved))
            })
            .await
            .unwrap();
        assert_eq!(renamed.reference, "A-9", "{engine:?}");
        assert_eq!(moved.shop.id(), market);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relation_not_loaded_panics_with_its_code() {
    let _one = ONE.lock().await;
    let (engine, url) = databases("panic").remove(0);
    let db = test_database(engine, &url).await.unwrap();
    let data = fill(db).await;
    let shop = Shop::get(db, data.corner).await.unwrap();
    let panic = std::panic::catch_unwind(|| shop.orders.loaded().len()).unwrap_err();
    let message = panic.downcast_ref::<String>().unwrap();
    assert_eq!(
        message,
        "DB0032: A relation was read without being loaded: the `Order` rows of a `HasMany`"
    );
}
