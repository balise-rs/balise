//! Constraints declared in models, on real databases: SQLite in a temporary file, and
//! PostgreSQL when `TEST_BALISE_POSTGRES` holds the URL of a database the tests may empty
//! (`just test-postgres`). In a test binary of its own: the models of a binary are its tables.

mod common;

use balise::__private::{Fields, FromRequest, Input, Request, RequestBody};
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
pub struct Preference {
    pub id: PreferenceId,
    #[field(unique)]
    pub user: BelongsTo<User>,
    pub theme: String,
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
    let path = common::temp_sqlite(&format!("constraints-{test}"));
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    let mut targets = vec![(Engine::Sqlite, format!("sqlite://{}", path.display()))];
    match std::env::var("TEST_BALISE_POSTGRES") {
        Ok(url) => targets.push((Engine::Postgres, url)),
        Err(_) => {
            eprintln!("PostgreSQL skipped: set TEST_BALISE_POSTGRES, or run `just test-postgres`")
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
            body.contains(r#""fields":{"email":{"code":"DB0027","rule":"unique","params":{"model":"User","fields":["email"]},"message":"#),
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
        let body = String::from_utf8(error.into_response("r", true).body).unwrap();
        assert!(
            body.contains(r#""note":{"code":"VAL0006","rule":"check","params":{"check":"#),
            "{engine:?}: {body}"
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
        let body = String::from_utf8(error.into_response("r", true).body).unwrap();
        assert!(
            body.contains(r#""shop":{"code":"VAL0006","rule":"references","params":{"parent":"Shop"},"message":"must be the id of an existing `Shop`""#),
            "{engine:?}: {body}"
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

        // Explicit owner in either order updates the same row.
        let both = Order::upsert(db, order(data.alice, data.shop, "A-1", 8), |o| {
            (o.user, o.reference)
        })
        .await
        .unwrap();
        assert_eq!((both.id, both.quantity), (pending.id, 8), "{engine:?}");
        let swapped = Order::upsert(db, order(data.alice, data.shop, "A-1", 9), |o| {
            (o.reference, o.user)
        })
        .await
        .unwrap();
        assert_eq!(
            (swapped.id, swapped.quantity),
            (pending.id, 9),
            "{engine:?}"
        );

        // `owned_through` with `#[unique(order, sku)]`: with and without the parent field.
        let line = Line::upsert(
            db,
            NewLine {
                order: pending.id.into(),
                sku: "SKU-1".into(),
            },
            |l| l.sku,
        )
        .await
        .unwrap();
        let same_line = Line::upsert(
            db,
            NewLine {
                order: pending.id.into(),
                sku: "SKU-1".into(),
            },
            |l| (l.order, l.sku),
        )
        .await
        .unwrap();
        assert_eq!(same_line.id, line.id, "{engine:?}");
        let swapped_line = Line::upsert(
            db,
            NewLine {
                order: pending.id.into(),
                sku: "SKU-1".into(),
            },
            |l| (l.sku, l.order),
        )
        .await
        .unwrap();
        assert_eq!(swapped_line.id, line.id, "{engine:?}");

        // `#[field(unique)]` on the owner field itself.
        let pref = Preference::upsert(
            db,
            NewPreference {
                user: Owner::trusted(data.alice, "a test upserts"),
                theme: "light".into(),
            },
            |p| p.user,
        )
        .await
        .unwrap();
        let updated_pref = Preference::upsert(
            db,
            NewPreference {
                user: Owner::trusted(data.alice, "a test upserts"),
                theme: "dark".into(),
            },
            |p| p.user,
        )
        .await
        .unwrap();
        assert_eq!(
            (updated_pref.id, updated_pref.theme.as_str()),
            (pref.id, "dark"),
            "{engine:?}"
        );

        // `#[field(unique)]` on a public model.
        let alice = User::upsert(
            db,
            NewUser {
                email: "alice@example.com".into(),
            },
            |u| u.email,
        )
        .await
        .unwrap();
        assert_eq!(alice.id, data.alice, "{engine:?}");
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

#[derive(Model, Debug)]
#[model(public)]
pub struct Listing {
    pub id: ListingId,
    #[field(unique)]
    pub url: String,
    #[field(check = "length(title) > 0", constraint = "listings_title_not_empty")]
    pub title: String,
    pub shop: BelongsTo<Shop>,
}

#[derive(Input, Debug)]
#[input(model = Listing)]
pub struct CreateListing {
    pub url: String,
    pub title: String,
    pub shop: ShopId,
}

/// Linked to a model, as the inputs of a nested field are.
#[derive(Input, Debug)]
#[input(model = Shop)]
pub struct CreateProperty {
    pub name: String,
    pub listing: Option<CreateListing>,
    pub listings: Vec<CreateListing>,
}

/// Not linked: nothing says which model its fields are written to.
#[derive(Input, Debug)]
pub struct LooseListing {
    pub url: String,
    pub title: String,
    pub shop: ShopId,
}

#[derive(Input, Debug)]
pub struct CreateLoose {
    pub name: String,
    pub listing: LooseListing,
}

/// Two levels down: `property.listing.url`.
#[derive(Input, Debug)]
pub struct CreateDeep {
    pub property: CreateProperty,
}

/// A list: the index of the row is not known.
#[derive(Input, Debug)]
pub struct CreateBatch {
    pub listings: Vec<CreateListing>,
}

/// Two inputs of the same model at the same depth: which one is not known.
#[derive(Input, Debug)]
pub struct CreateTwo {
    pub first: CreateListing,
    pub second: Option<CreateListing>,
}

/// The request a client sends: the input is read, so that the response knows its shape.
async fn read<T: Input + Send>(json: &str) -> Request {
    let mut request = Request {
        request_id: "r".into(),
        body: RequestBody::from_bytes(json.as_bytes().to_vec(), 1 << 20),
        ..Request::default()
    };
    request
        .headers
        .push(("content-type".into(), "application/json".into()));
    Body::<T>::from_request(&mut request).await.ok().unwrap();
    request
}

fn answered(error: Error, request: &Request) -> Vec<String> {
    let body = String::from_utf8(error.respond(request).body).unwrap();
    field_names_of(&body)
}

fn field_names_of(body: &str) -> Vec<String> {
    let Some((_, rest)) = body.split_once(r#""fields":{"#) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    let (mut depth, mut key, mut in_string) = (1, String::new(), false);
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

/// A database error on the row of a nested input is named from the field that holds it, as
/// a validation error is: `listing.url`.
#[tokio::test(flavor = "multi_thread")]
async fn a_violation_on_a_nested_input_is_named_from_its_field() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("nested_paths") {
        let db = test_database(engine, &url).await.unwrap();
        let data = fill(db).await;
        let shop = data.shop;
        let new = |url: &str, title: &str, shop: ShopId| NewListing {
            url: url.into(),
            title: title.into(),
            shop: shop.into(),
        };
        Listing::create(db, new("https://a.example.com", "A", shop))
            .await
            .unwrap();
        let property =
            |input: &str| format!(r#"{{"name":"Corner","listing":{input},"listings":[{input}]}}"#);
        let body = property(&format!(
            r#"{{"url":"https://a.example.com","title":"A","shop":"{shop}"}}"#
        ));
        let request = read::<CreateProperty>(&body).await;

        // A unique key, a check and a foreign key, each by the row of the nested input.
        let error = Listing::create(db, new("https://a.example.com", "B", shop))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "DB0027", "{engine:?}");
        assert_eq!(answered(error, &request), ["listing.url"], "{engine:?}");
        let error = Listing::create(db, new("https://b.example.com", "", shop))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "DB0030", "{engine:?}");
        assert_eq!(answered(error, &request), ["listing.title"], "{engine:?}");
        let missing: ShopId = Id::new();
        let error = Listing::create(db, new("https://c.example.com", "C", missing))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "DB0028", "{engine:?}");
        assert_eq!(answered(error, &request), ["listing.shop"], "{engine:?}");

        // The model of the request's own input is the top level: no prefix.
        let error = Shop::create(db, NewShop { name: "X".into() })
            .await
            .unwrap_err();
        assert_eq!(error.code(), "DB0030", "{engine:?}");
        assert_eq!(answered(error, &request), ["name"], "{engine:?}");

        let deep = format!(r#"{{"property":{body}}}"#);
        let deep = read::<CreateDeep>(&deep).await;
        let error = Listing::create(db, new("https://a.example.com", "B", shop))
            .await
            .unwrap_err();
        assert_eq!(
            answered(error, &deep),
            ["property.listing.url"],
            "{engine:?}"
        );
        let error = Shop::create(db, NewShop { name: "X".into() })
            .await
            .unwrap_err();
        assert_eq!(answered(error, &deep), ["property.name"], "{engine:?}");

        // An input not linked to a model, and a row that is not in the request's input.
        let loose = read::<CreateLoose>(&format!(
            r#"{{"name":"x","listing":{{"url":"u","title":"t","shop":"{shop}"}}}}"#
        ))
        .await;
        let error = Listing::create(db, new("https://a.example.com", "B", shop))
            .await
            .unwrap_err();
        assert_eq!(answered(error, &loose), ["url"], "{engine:?}");
        let one = r#"{"url":"u","title":"t","shop":""#.to_string() + &shop.to_string() + r#""}"#;
        for body in [
            format!(r#"{{"listings":[{one}]}}"#),
            format!(r#"{{"first":{one},"second":{one}}}"#),
        ] {
            let request = match body.starts_with(r#"{"l"#) {
                true => read::<CreateBatch>(&body).await,
                false => read::<CreateTwo>(&body).await,
            };
            let error = Listing::create(db, new("https://a.example.com", "B", shop))
                .await
                .unwrap_err();
            assert_eq!(answered(error, &request), ["url"], "{engine:?}");
        }
        let error = Order::create(db, order(data.alice, shop, "A-1", 1))
            .await
            .and(Order::create(db, order(data.alice, shop, "A-1", 1)).await)
            .unwrap_err();
        assert_eq!(answered(error, &request), ["reference"], "{engine:?}");
    }
}

/// A field with two `refuse` rules: a direct write that breaks one is answered with its
/// declared message, as an input linked to the model answers it.
#[derive(Model, Debug)]
#[model(public)]
pub struct Contact {
    pub id: ContactId,
    #[field(
        refuse(ends_with("@gmail.com"), message = "must be a work address"),
        refuse(starts_with("spam"), message = "is not welcome")
    )]
    pub address: String,
}

#[derive(Input, Debug)]
#[input(model = Contact)]
pub struct CreateContact {
    pub address: String,
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_refuse_answers_with_its_declared_message() {
    let _one = ONE.lock().await;
    let work = r#""address":{"code":"VAL0006","rule":"refuse","params":{"by":"ends_with","values":["@gmail.com"]},"message":"must be a work address"}"#;
    let welcome = r#""address":{"code":"VAL0006","rule":"refuse","params":{"by":"starts_with","values":["spam"]},"message":"is not welcome"}"#;
    for (engine, url) in databases("refuse") {
        let db = test_database(engine, &url).await.unwrap();

        // The input path and the column give one answer.
        let input = read::<CreateContact>(r#"{"address":"bob@work.com"}"#).await;
        let direct = Contact::create(
            db,
            NewContact {
                address: "bob@GMAIL.com".into(),
            },
        )
        .await
        .unwrap_err();
        assert_eq!((direct.status(), direct.code()), (422, "DB0030"));
        assert_eq!(
            direct.message(),
            r#"`address` of `Contact` breaks its rule: `refuse(ends_with("@gmail.com"), message = "must be a work address")`"#,
            "{engine:?}"
        );
        assert_eq!(answered(direct, &input), ["address"], "{engine:?}");

        let body = |error: Error| String::from_utf8(error.into_response("r", true).body).unwrap();
        let error = Contact::create(
            db,
            NewContact {
                address: "bob@gmail.com".into(),
            },
        )
        .await
        .unwrap_err();
        let text = body(error);
        assert!(text.contains(work), "{engine:?}: {text}");
        assert!(!text.contains("LIKE"), "{engine:?}: {text}");

        // Each rule has its own message.
        let error = Contact::create(
            db,
            NewContact {
                address: "spam@work.com".into(),
            },
        )
        .await
        .unwrap_err();
        let text = body(error);
        assert!(text.contains(welcome), "{engine:?}: {text}");

        // The first rule in declaration order, when two match.
        let error = Contact::create(
            db,
            NewContact {
                address: "spam@gmail.com".into(),
            },
        )
        .await
        .unwrap_err();
        assert!(body(error).contains(work), "{engine:?}");

        // An update says the same, and several rows are searched.
        let ok = Contact::create(
            db,
            NewContact {
                address: "ann@work.com".into(),
            },
        )
        .await
        .unwrap();
        let id = ok.id;
        let error = db
            .transaction(async move |db| {
                let row = Contact::get(db, id).for_update().await?;
                row.update(db, |c| c.address = "ann@gmail.com".into())
                    .await?;
                Ok(())
            })
            .await
            .unwrap_err();
        assert!(body(error).contains(work), "{engine:?}");
        let error = Contact::create_many(
            db,
            vec![
                NewContact {
                    address: "a@work.com".into(),
                },
                NewContact {
                    address: "spam2@work.com".into(),
                },
            ],
        )
        .await
        .unwrap_err();
        assert!(body(error).contains(welcome), "{engine:?}");
    }
}
