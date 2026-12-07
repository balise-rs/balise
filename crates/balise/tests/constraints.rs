//! Constraints declared in models, on real databases: SQLite in a temporary file, and
//! PostgreSQL when `BALISE_TEST_POSTGRES` holds the URL of a database the tests may empty
//! (`just test-postgres`). In a test binary of its own: the models of a binary are its tables.

use balise::__private::{Fields, Input};
use balise::prelude::*;
use balise::{__private::orm::Engine, __private::orm::test_database};

#[derive(Model, Debug)]
#[model(public)]
pub struct User {
    pub id: UserId,
    #[field(unique, email, length(max = 254))]
    pub email: String,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct Shop {
    pub id: ShopId,
    #[field(length(min = 2, max = 40))]
    pub name: String,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct Coupon {
    pub id: CouponId,
    pub code: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
pub enum Status {
    Pending,
    Paid,
}

#[derive(Model, Debug)]
#[model(owned_by = User)]
#[unique(user, reference)]
#[index(shop, created_at)]
pub struct Order {
    pub id: OrderId,
    pub user: BelongsTo<User>,
    pub shop: BelongsTo<Shop>,
    #[field(on_delete = set_null)]
    pub coupon: Option<BelongsTo<Coupon>>,
    pub reference: String,
    #[field(min = 1, max = 100)]
    pub quantity: u32,
    #[field(default = Status::Pending)]
    pub status: Status,
    #[field(check = "length(note) > 0", constraint = "orders_note_not_empty")]
    pub note: Option<String>,
    pub created_at: DateTime,
    pub updated_at: DateTime,
}

#[derive(Model, Debug)]
#[model(owned_through = order)]
#[unique(order, sku)]
pub struct Line {
    pub id: LineId,
    #[field(on_delete = cascade)]
    pub order: BelongsTo<Order>,
    pub sku: String,
}

#[derive(Model, Debug)]
#[model(owned_by = User)]
#[unique(user)]
pub struct Profile {
    pub id: ProfileId,
    pub user: BelongsTo<User>,
    pub bio: String,
}

#[derive(Model, Debug)]
#[model(owned_by = User)]
#[unique(user, shop)]
pub struct Favorite {
    pub id: FavoriteId,
    pub user: BelongsTo<User>,
    pub shop: BelongsTo<Shop>,
}

#[derive(Model, Debug)]
#[model(public)]
#[unique(shop, label)]
pub struct Tag {
    pub id: TagId,
    pub shop: BelongsTo<Shop>,
    pub label: String,
}

#[derive(Input, Debug)]
#[input(model = Order)]
pub struct CreateOrder {
    pub reference: String,
    #[input(max = 10)]
    pub quantity: u32,
}

/// The databases to run on: a fresh SQLite file, and PostgreSQL when given. `Db` is the one
/// last opened, so each is opened when its turn comes.
fn databases(test: &str) -> Vec<(Engine, String)> {
    let path = std::env::temp_dir().join(format!("balise-constraints-{test}.sqlite3"));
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
    shop: ShopId,
}

async fn fill(db: Db) -> Data {
    let users = User::create_many(
        db,
        ["alice@example.com", "bob@example.com"].map(|email| NewUser {
            email: email.to_string(),
        }),
    )
    .await
    .unwrap();
    let shop = Shop::create(
        db,
        NewShop {
            name: "Corner".into(),
        },
    )
    .await
    .unwrap();
    Data {
        alice: users[0].id,
        bob: users[1].id,
        shop: shop.id,
    }
}

fn order(user: UserId, shop: ShopId, reference: &str, quantity: u32) -> NewOrder {
    NewOrder {
        user: Owner::trusted(user, "the user of the test"),
        shop: shop.into(),
        coupon: None,
        reference: reference.to_string(),
        quantity,
        note: None,
    }
}

/// The fields a response names, sorted: the keys of `"fields":{…}`, read without a parser.
fn field_names(error: Error) -> Vec<String> {
    let body = String::from_utf8(error.into_response("r", true).body).unwrap();
    let Some((_, rest)) = body.split_once(r#""fields":{"#) else {
        return Vec::new();
    };
    let (mut depth, mut key, mut names) = (1, String::new(), Vec::new());
    let mut in_string = false;
    for c in rest.chars() {
        match c {
            '"' if in_string => {
                in_string = false;
                let text = std::mem::take(&mut key);
                if depth == 1 {
                    names.push(text);
                }
            }
            '"' => in_string = true,
            _ if in_string => key.push(c),
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
    }
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread")]
async fn violations_name_the_field() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("violations") {
        let db = test_database(engine, &url).await.unwrap();
        let data = fill(db).await;

        let error = User::create(
            db,
            NewUser {
                email: "alice@example.com".into(),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(
            (error.status(), error.code()),
            (409, "DB0027"),
            "{engine:?}"
        );
        assert_eq!(error.message(), "A `User` with this `email` already exists");
        // The cause names the key, never the value of the row: it is logged, and shown in dev.
        let cause = error.event().cause.unwrap();
        assert!(cause.contains("email"), "{engine:?}: {cause}");
        assert!(!cause.contains("alice@example.com"), "{engine:?}: {cause}");
        // The field, as a form shows it next to its input.
        let body = String::from_utf8(error.into_response("r", true).body).unwrap();
        assert!(!body.contains("alice@example.com"), "{engine:?}: {body}");
        assert!(
            body.contains(r#""fields":{"email":{"code":"DB0027""#),
            "{body}"
        );

        Order::create(db, order(data.alice, data.shop, "A-1", 2))
            .await
            .unwrap();
        let error = Order::create(db, order(data.alice, data.shop, "A-1", 3))
            .await
            .unwrap_err();
        assert_eq!(
            error.message(),
            "A `Order` with this `reference` already exists"
        );
        // The owner is set by the application, no form has it: only `reference` is named.
        assert_eq!(field_names(error), ["reference"], "{engine:?}");
        // Another owner's key is another key.
        Order::create(db, order(data.bob, data.shop, "A-1", 3))
            .await
            .unwrap();

        let error = Order::create(db, order(data.alice, data.shop, "A-2", 0))
            .await
            .unwrap_err();
        assert_eq!((error.status(), error.code()), (422, "DB0030"));
        assert!(
            error
                .message()
                .starts_with("`quantity` of `Order` breaks its rule: `"),
            "{}",
            error.message()
        );
        let error = Order::create(
            db,
            NewOrder {
                note: Some(String::new()),
                ..order(data.alice, data.shop, "A-3", 1)
            },
        )
        .await
        .unwrap_err();
        assert_eq!(
            error.message(),
            "`note` of `Order` breaks its rule: `(length(note) > 0)`"
        );
        let error = Shop::create(db, NewShop { name: "X".into() })
            .await
            .unwrap_err();
        assert_eq!(error.code(), "DB0030");

        let nowhere: ShopId = Id::new();
        let error = Order::create(db, order(data.alice, nowhere, "A-4", 1))
            .await
            .unwrap_err();
        assert_eq!(
            (error.status(), error.code()),
            (422, "DB0028"),
            "{engine:?}"
        );
        assert_eq!(
            error.message(),
            "`shop` of `Order` refers to a `Shop` that does not exist"
        );

        // Deleting a shop with orders is refused: a foreign key restricts by default.
        let shop = data.shop;
        let error = db
            .transaction(async move |db| Shop::get(db, shop).for_update().await?.delete(db).await)
            .await
            .unwrap_err();
        assert_eq!(
            (error.status(), error.code()),
            (409, "DB0029"),
            "{engine:?}"
        );
        assert_eq!(
            error.message(),
            "The `Shop` is still referenced by rows of `orders`, through `Order.shop`"
        );
        let error = Shop::query()
            .unbounded("a test deletes every shop")
            .delete(db)
            .await
            .unwrap_err();
        assert_eq!(error.code(), "DB0029");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn deletes_follow_the_declared_rule() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("deletes") {
        let db = test_database(engine, &url).await.unwrap();
        let data = fill(db).await;
        let coupon = Coupon::create(db, NewCoupon { code: "TEN".into() })
            .await
            .unwrap();
        let order = Order::create(
            db,
            NewOrder {
                coupon: Some(coupon.id.into()),
                ..order(data.alice, data.shop, "A-1", 1)
            },
        )
        .await
        .unwrap();
        Line::create(
            db,
            NewLine {
                order: order.id.into(),
                sku: "tea".into(),
            },
        )
        .await
        .unwrap();

        let id = coupon.id;
        db.transaction(async move |db| Coupon::get(db, id).for_update().await?.delete(db).await)
            .await
            .unwrap();
        let alice = Owner::trusted(data.alice, "the user of the test");
        let read = Order::owned_by(alice).get(db, order.id).await.unwrap();
        assert!(read.coupon.is_none(), "{engine:?}: set_null");

        let id = order.id;
        db.transaction(async move |db| {
            Order::owned_by(alice)
                .get(db, id)
                .for_update()
                .await?
                .delete(db)
                .await
        })
        .await
        .unwrap();
        let lines = Line::all_owners("a test counts every line")
            .query()
            .count(db)
            .await
            .unwrap();
        assert_eq!(lines, 0, "{engine:?}: cascade");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn defaults_and_upserts() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("upserts") {
        let db = test_database(engine, &url).await.unwrap();
        let data = fill(db).await;

        let pending = Order::create(db, order(data.alice, data.shop, "A-1", 1))
            .await
            .unwrap();
        assert_eq!(pending.status, Status::Pending);
        let paid = Order::create(
            db,
            order(data.alice, data.shop, "A-2", 1).with_status(Status::Paid),
        )
        .await
        .unwrap();
        assert_eq!(paid.status, Status::Paid);

        // The same reference for the same owner: the row is updated, its id kept.
        let again = Order::upsert(
            db,
            order(data.alice, data.shop, "A-1", 5).with_status(Status::Paid),
            |o| o.reference,
        )
        .await
        .unwrap();
        assert_eq!(
            (again.id, again.quantity, again.status),
            (pending.id, 5, Status::Paid),
            "{engine:?}"
        );
        assert_eq!(again.created_at, pending.created_at);
        // Another owner's: a new row.
        let bobs = Order::upsert(db, order(data.bob, data.shop, "A-1", 7), |o| o.reference)
            .await
            .unwrap();
        assert_ne!(bobs.id, pending.id);

        let error = Order::upsert(db, order(data.alice, data.shop, "A-9", 1), |o| o.quantity)
            .await
            .unwrap_err();
        assert_eq!(error.code(), "DB0031");
        assert_eq!(
            error.message(),
            "`Order::upsert` is on `user` and `quantity`, which no unique key of `Order` has"
        );
    }
}

#[test]
fn an_input_inherits_its_models_rules() {
    let read = |json: &str| {
        let value = balise_core::json::parse(json.as_bytes()).unwrap();
        CreateOrder::from_fields(Fields::from_json(value).unwrap())
    };
    assert!(read(r#"{"reference": "A-1", "quantity": 3}"#).is_ok());
    // The model's `min = 1`, then the input's `max = 10`.
    let errors = read(r#"{"reference": "A-1", "quantity": 0}"#).unwrap_err();
    assert_eq!(errors[0].field, "quantity");
    assert_eq!(errors[0].message, "must be at least 1");
    let errors = read(r#"{"reference": "A-1", "quantity": 20}"#).unwrap_err();
    assert_eq!(errors[0].message, "must be at most 10");
}

#[test]
fn the_schema_has_the_keys_and_the_types_of_the_rules() {
    use balise_orm::tables;
    let postgres = tables(Engine::Postgres).unwrap();
    let orders = postgres.iter().find(|t| t.name == "orders").unwrap();
    let names: Vec<&str> = orders.indexes.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "orders_user_id_reference_key",
            "orders_shop_id_created_at_idx",
            "orders_coupon_id_idx"
        ]
    );
    let users = postgres.iter().find(|t| t.name == "users").unwrap();
    assert_eq!(users.columns[1].sql, "varchar(254)");
    assert_eq!(users.indexes[0].name, "users_email_key");
    let status = orders.columns.iter().find(|c| c.name == "status").unwrap();
    assert_eq!(status.default.as_deref(), Some("'pending'"));
}

/// A data exception quotes the value in its message (`invalid input syntax for type integer:
/// "abc"`): the cause says it was refused, not which value.
#[tokio::test(flavor = "multi_thread")]
async fn a_cause_does_not_quote_the_value_of_a_data_exception() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("data-exception") {
        if engine != Engine::Postgres {
            continue;
        }
        let db = test_database(engine, &url).await.unwrap();
        let error = db
            .execute("SELECT CAST('secret-value' AS integer)", ())
            .await
            .unwrap_err();
        assert_eq!(error.code(), "DB0018");
        let cause = error.event().cause.unwrap();
        assert!(cause.contains("(22P02)"), "{cause}");
        assert!(cause.contains(r#""***""#), "{cause}");
        assert!(!cause.contains("secret-value"), "{cause}");
        assert!(
            !error.message().contains("secret-value"),
            "{}",
            error.message()
        );
    }
}

/// The owner is set by the application and no form carries it: a key taken names the fields
/// the client sends, the owner only when the key is nothing else.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_taken_does_not_name_the_owner() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("owner_not_named") {
        let db = test_database(engine, &url).await.unwrap();
        let data = fill(db).await;
        let alice = Owner::trusted(data.alice, "the user of the test");

        // The owner alone: nothing else to name.
        Profile::create(
            db,
            NewProfile {
                user: alice,
                bio: "a".into(),
            },
        )
        .await
        .unwrap();
        let error = Profile::create(
            db,
            NewProfile {
                user: alice,
                bio: "b".into(),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(error.code(), "DB0027", "{engine:?}");
        assert_eq!(
            error.message(),
            "A `Profile` with this `user` already exists"
        );
        assert_eq!(field_names(error), ["user"], "{engine:?}");

        // The owner and a relation: the relation is named, the owner is not, whoever the
        // owner is (an admin writes for another user with `Owner::trusted`).
        for user in [data.alice, data.bob] {
            let owner = Owner::trusted(user, "the user of the test");
            let new = || NewFavorite {
                user: owner,
                shop: data.shop.into(),
            };
            Favorite::create(db, new()).await.unwrap();
            let error = Favorite::create(db, new()).await.unwrap_err();
            assert_eq!(
                error.message(),
                "A `Favorite` with this `shop` already exists"
            );
            assert_eq!(field_names(error), ["shop"], "{engine:?}");
        }

        // A model without owner names every field of its key.
        let new = || NewTag {
            shop: data.shop.into(),
            label: "tea".into(),
        };
        Tag::create(db, new()).await.unwrap();
        let error = Tag::create(db, new()).await.unwrap_err();
        assert_eq!(
            error.message(),
            "A `Tag` with this `shop` and `label` already exists"
        );
        assert_eq!(field_names(error), ["label", "shop"], "{engine:?}");

        // Owned through a parent: the parent is a field the client sends.
        let order = Order::create(db, order(data.alice, data.shop, "A-1", 1))
            .await
            .unwrap();
        let new = || NewLine {
            order: order.id.into(),
            sku: "tea".into(),
        };
        Line::create(db, new()).await.unwrap();
        let error = Line::create(db, new()).await.unwrap_err();
        assert_eq!(
            error.message(),
            "A `Line` with this `order` and `sku` already exists"
        );
        assert_eq!(field_names(error), ["order", "sku"], "{engine:?}");
    }
}
