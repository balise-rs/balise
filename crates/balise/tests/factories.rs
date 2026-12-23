//! Factories on real databases: SQLite in a temporary file, and PostgreSQL when
//! `TEST_BALISE_POSTGRES` holds the URL of a database the tests may empty (`just
//! test-postgres`). In a test binary of its own: the models of a binary are its tables.

mod common;

use balise::__private::orm::{Engine, test_database};
use balise::__private::{Input, fake};
use balise::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
pub enum Plan {
    Free,
    Pro,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct User {
    pub id: UserId,
    #[field(email, unique)]
    pub email: String,
    pub name: String,
    pub plan: Plan,
}

#[derive(Model, Debug)]
#[model(public)]
#[unique(name)]
pub struct Shop {
    pub id: ShopId,
    #[field(length(max = 12))]
    pub name: String,
    pub city: Option<String>,
    pub opens: Time,
}

#[derive(Input, Output, Debug, Clone, PartialEq)]
pub struct Address {
    pub city: String,
    pub zip: String,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct Order {
    pub id: OrderId,
    pub shop: BelongsTo<Shop>,
    pub coupon: Option<BelongsTo<Shop>>,
    #[field(min = 1, max = 5)]
    pub quantity: u32,
    #[field(min = 1)]
    pub unit_price_cents: i64,
    #[field(default = false)]
    pub paid: bool,
    pub address: Json<Address>,
    pub created_at: DateTime,
}

/// A `check` that ties two fields: what the factory gives `discount_cents` meets it.
#[derive(Model, Debug)]
#[model(public)]
pub struct Voucher {
    pub id: VoucherId,
    #[field(min = 100)]
    pub price_cents: i64,
    #[field(check = "discount_cents <= price_cents", fake = 0)]
    pub discount_cents: i64,
}

#[derive(Model, Debug)]
#[model(owned_by = User)]
pub struct Note {
    pub id: NoteId,
    pub user: BelongsTo<User>,
    #[field(length(min = 3, max = 40))]
    pub title: String,
}

#[derive(Model, Debug)]
#[model(owned_through = note)]
pub struct Comment {
    pub id: CommentId,
    pub note: BelongsTo<Note>,
    pub body: String,
}

#[derive(Input, Debug)]
#[input(model = Order)]
pub struct CreateOrder {
    pub shop: ShopId,
    #[input(max = 3)]
    pub quantity: u32,
    #[input(one_of("express", "standard"))]
    pub delivery: String,
    pub contacts: Vec<Address>,
}

/// The databases to run on: a fresh SQLite file, and PostgreSQL when given. `Db` is the one
/// last opened, so each is opened when its turn comes.
fn databases(test: &str) -> Vec<(Engine, String)> {
    let path = common::temp_sqlite(&format!("factories-{test}"));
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

#[tokio::test(flavor = "current_thread")]
async fn a_factory_meets_a_check_over_several_fields_with_a_declared_fake() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("voucher") {
        let db = test_database(engine, &url).await.unwrap();
        let vouchers = Voucher::fake().create_many(db, 20).await.unwrap();
        assert!(vouchers.iter().all(|v| v.discount_cents == 0), "{engine:?}");
        let set = Voucher::fake()
            .set(|v| {
                v.price_cents = 500;
                v.discount_cents = 50;
            })
            .create(db)
            .await
            .unwrap();
        assert_eq!(set.discount_cents, 50);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_factory_writes_a_valid_row_and_its_parents() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("rows") {
        let db = test_database(engine, &url).await.unwrap();
        let order = Order::fake().create(db).await.unwrap();
        assert!((1..=5).contains(&order.quantity), "{engine:?}");
        assert!(order.unit_price_cents >= 100);
        assert!(!order.paid, "a default is kept");
        assert!(order.coupon.is_none(), "an optional parent is not created");
        assert!(!order.address.city.is_empty());
        let shop = Shop::get(db, order.shop.id()).await.unwrap();
        assert!(shop.name.chars().count() <= 12, "{}", shop.name);

        // A parent given is used; the closure runs for each row, unique values stay so.
        let orders = Order::fake()
            .set(|o| {
                o.shop = shop.id.into();
                o.quantity = 2;
            })
            .create_many(db, 30)
            .await
            .unwrap();
        assert!(
            orders
                .iter()
                .all(|o| o.shop.id() == shop.id && o.quantity == 2)
        );
        assert_eq!(Shop::query().count(db).await.unwrap(), 1, "{engine:?}");
        Shop::fake().create_many(db, 40).await.unwrap();
        User::fake().create_many(db, 40).await.unwrap();

        // An owner given, or created; through a parent, the parent is the owner's.
        let user = User::fake().create(db).await.unwrap();
        let note = Note::fake().owned_by(&user).create(db).await.unwrap();
        assert_eq!(note.user.id(), user.id);
        let owner = Owner::trusted(user.id, "the user of the test");
        let again = Note::fake().owned_by(owner).create(db).await.unwrap();
        assert_eq!(again.user.id(), user.id);
        let other = Note::fake().create(db).await.unwrap();
        assert_ne!(other.user.id(), user.id);
        let comment = Comment::fake().owned_by(&user).create(db).await.unwrap();
        let parent = Note::all_owners("a test")
            .get(db, comment.note.id())
            .await
            .unwrap();
        assert_eq!(parent.user.id(), user.id, "{engine:?}");
    }
}

#[test]
fn the_same_seed_gives_the_same_values() {
    let draw = || {
        fake::reseed(42);
        (0..3)
            .map(|_| {
                let input = CreateOrder::fake();
                (input.quantity, input.delivery, input.contacts)
            })
            .collect::<Vec<_>>()
    };
    let first = draw();
    assert_eq!(first, draw());
    for (quantity, delivery, contacts) in first {
        // The model's rules and the input's own.
        assert!((1..=3).contains(&quantity));
        assert!(["express", "standard"].contains(&delivery.as_str()));
        assert!(!contacts.is_empty() && contacts.len() <= 3);
    }
}

#[test]
fn a_fake_input_is_read_back_as_valid() {
    let input = CreateOrder::fake().set(|i| i.quantity = 2);
    assert_eq!(input.quantity, 2);
    let json = format!(
        r#"{{"shop": "{}", "quantity": {}, "delivery": "{}", "contacts": []}}"#,
        input.shop, input.quantity, input.delivery
    );
    let value = balise_core::json::parse(json.as_bytes()).unwrap();
    let read = CreateOrder::from_fields(balise::__private::Fields::from_json(value).unwrap());
    assert!(read.is_ok(), "{:?}", read.err());
}

#[derive(Output, Debug, PartialEq)]
pub struct OrderView {
    pub id: OrderId,
    pub quantity: u32,
    pub plan: Option<Plan>,
    pub address: Json<Address>,
    pub lines: Vec<Address>,
}

#[test]
fn what_the_app_writes_is_read_back() {
    use balise::__private::Output as _;
    use balise::__private::wire::{ReadJson, SendJson};
    let view = OrderView {
        id: Id::from_bits(7),
        quantity: 2,
        plan: Some(Plan::Pro),
        address: Json(Address {
            city: "Lyon".into(),
            zip: "69001".into(),
        }),
        lines: Vec::new(),
    };
    let mut json = String::new();
    view.write_json(&mut json);
    let value = balise_core::json::parse(json.as_bytes()).unwrap();
    assert_eq!(OrderView::read_json(value).unwrap(), view);

    // A type the body does not hold says where.
    let wrong = balise_core::json::parse(br#"{"id":"x","quantity":"2"}"#).unwrap();
    let error = OrderView::read_json(wrong).err().unwrap();
    assert!(error.starts_with("id: expected order id"), "{error}");

    // An input is written as a client sends it.
    let mut sent = String::new();
    CreateOrder::fake()
        .set(|i| i.contacts = Vec::new())
        .write_sent(&mut sent);
    assert!(sent.starts_with(r#"{"shop":"shop_"#), "{sent}");
    assert!(sent.ends_with(r#""contacts":[]}"#), "{sent}");
}

#[derive(Input, Debug)]
pub struct Contact {
    #[input(email)]
    pub email: String,
    #[input(url)]
    pub site: String,
}

#[test]
fn fake_emails_and_urls_use_the_reserved_domains_the_template_names() {
    // The template says which domains, on one line of its text: read it the same way.
    let template = include_str!("../../balise-cli/template/AGENTS.md.tpl");
    let template = template.split_whitespace().collect::<Vec<_>>().join(" ");
    const DOMAINS: [&str; 3] = ["example.com", "example.org", "example.net"];
    assert!(
        template.contains("reserved domains `example.com`, `example.org` or `example.net`"),
        "the template does not name the domains fake values use"
    );
    for _ in 0..200 {
        let contact = Contact::fake();
        let email_domain = contact.email.rsplit('@').next().unwrap();
        assert!(DOMAINS.contains(&email_domain), "{}", contact.email);
        let site_domain = contact
            .site
            .strip_prefix("https://")
            .and_then(|rest| rest.split('/').next())
            .unwrap();
        assert!(DOMAINS.contains(&site_domain), "{}", contact.site);
    }
}

/// A field that refuses texts with its own message, which the factory, the linked input and
/// the column all know.
#[derive(Model, Debug)]
#[model(public)]
pub struct Lead {
    pub id: LeadId,
    #[field(
        email,
        refuse(
            ends_with("@example.com", "@EXAMPLE.org"),
            message = "must be a work address"
        ),
        refuse(starts_with("spam"), message = "is not welcome")
    )]
    pub contact: String,
}

#[derive(Input, Debug)]
#[input(model = Lead)]
pub struct CreateLead {
    pub contact: String,
}

/// A `fake` that is not a text is checked when the factory makes a row.
#[derive(Model, Debug)]
#[model(public)]
pub struct Strict {
    pub id: StrictId,
    #[field(refuse(equals("root"), message = "is reserved"), fake = "ro".to_string() + "ot")]
    pub login: String,
}

#[tokio::test(flavor = "current_thread")]
async fn a_factory_never_breaks_a_refuse_rule_and_the_column_holds_it() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("lead") {
        let db = test_database(engine, &url).await.unwrap();
        // The reserved domains are three: two are refused, so every draw lands on the third.
        let leads = Lead::fake().create_many(db, 100).await.unwrap();
        assert!(
            leads.iter().all(|l| l.contact.ends_with("@example.net")),
            "{engine:?}"
        );
        // A value written by hand breaks the column's check, in any case.
        for contact in ["ana@Example.COM", "ana@example.org", "spamlord@acme.fr"] {
            let error = Lead::fake()
                .set(|l| l.contact = contact.to_string())
                .create(db)
                .await
                .unwrap_err();
            assert_eq!(error.code(), "DB0030", "{engine:?} {contact}");
        }
        let kept = Lead::fake()
            .set(|l| l.contact = "ana@acme.fr".to_string())
            .create(db)
            .await;
        assert!(kept.is_ok(), "{engine:?} {:?}", kept.err());
    }
}

#[tokio::test(flavor = "current_thread")]
#[should_panic(expected = "DB0050")]
async fn a_fake_that_its_own_refuse_rule_refuses_stops_the_factory() {
    let _one = ONE.lock().await;
    let (engine, url) = databases("strict").remove(0);
    let db = test_database(engine, &url).await.unwrap();
    let _ = Strict::fake().create(db).await;
}

#[test]
fn a_linked_input_refuses_a_text_with_the_message_of_the_rule() {
    let read = |contact: &str| {
        let json = format!(r#"{{"contact": "{contact}"}}"#);
        let value = balise_core::json::parse(json.as_bytes()).unwrap();
        CreateLead::from_fields(balise::__private::Fields::from_json(value).unwrap())
    };
    for (contact, message) in [
        ("ana@Example.com", "must be a work address"),
        ("SPAM@acme.fr", "is not welcome"),
    ] {
        let error = read(contact).expect_err(contact);
        let text = format!("{error:?}");
        assert!(
            text.contains("contact") && text.contains(message) && text.contains("VAL0006"),
            "{text}"
        );
    }
    assert!(read("ana@acme.fr").is_ok());
    // What the factory of the input makes is read back.
    for _ in 0..100 {
        let input = CreateLead::fake();
        assert!(input.contact.ends_with("@example.net"), "{}", input.contact);
    }
}

/// A listing whose `url` is unique, and whose `code` and `slot` are unique together.
#[derive(Model, Debug)]
#[model(public)]
#[unique(code, slot)]
pub struct Listing {
    pub id: ListingId,
    #[field(url, unique)]
    pub url: String,
    pub code: String,
    pub slot: u32,
    pub note: String,
}

#[derive(Input, Debug)]
#[input(model = Listing)]
pub struct CreateListing {
    pub url: String,
    pub code: String,
    pub slot: u32,
    pub note: String,
}

#[derive(Input, Debug)]
pub struct CreateProperty {
    pub title: String,
    pub listing: Option<CreateListing>,
}

/// The same fields on an input with no model: it cannot know which are unique.
#[derive(Input, Debug)]
pub struct Unlinked {
    pub url: String,
}

#[test]
fn the_fake_inputs_of_a_model_with_a_unique_key_never_collide() {
    // Whatever the seed, 1,500 fakes (twice the 675 URLs an unnumbered draw has) are distinct.
    for seed in [1, 2, 3, 42, 987_654_321] {
        fake::reseed(seed);
        let mut urls = std::collections::HashSet::new();
        let mut keys = std::collections::HashSet::new();
        for i in 0..1_500 {
            let property = CreateProperty::fake();
            let listing = property.listing.expect("an optional input is filled");
            assert!(
                urls.insert(listing.url.clone()),
                "seed {seed}: {}",
                listing.url
            );
            assert!(
                keys.insert((listing.code.clone(), listing.slot)),
                "seed {seed}"
            );
            // A row of the model draws from the same counter.
            if i % 100 == 0 {
                let row = fake::with(<Listing as balise::__private::orm::FakeModel>::fake_row);
                assert!(urls.insert(row.url.clone()), "seed {seed}: {}", row.url);
            }
        }
    }
}

#[test]
fn an_input_without_a_model_does_not_number_its_fakes() {
    fake::reseed(7);
    let urls: std::collections::HashSet<String> =
        (0..3_000).map(|_| Unlinked::fake().url).collect();
    assert!(
        urls.len() < 3_000,
        "an unnumbered URL has 675 values at most"
    );
}
