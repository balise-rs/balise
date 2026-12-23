//! Writes and transactions on real databases: SQLite in a temporary file, and PostgreSQL when
//! `TEST_BALISE_POSTGRES` holds the URL of a database the tests may empty (`just
//! test-postgres`). In a test binary of its own: the models of a binary are its tables.

mod common;

use std::sync::Arc;
use std::time::Duration;

use balise::__private::routes;
use balise::prelude::*;
use balise::{__private::orm::Engine, __private::orm::test_database};
use balise_core::config::Config;
use balise_core::router::Router;
use balise_engine::Server;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

#[derive(Model, Debug)]
#[model(public)]
pub struct User {
    pub id: UserId,
    pub name: String,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct Product {
    pub id: ProductId,
    /// What the shop calls it.
    pub name: String,
    pub stock: i64,
    pub note: Option<String>,
    pub archived_at: Option<DateTime>,
    pub created_at: DateTime,
    pub updated_at: DateTime,
}

#[derive(Model, Debug)]
#[model(owned_by = User)]
pub struct Order {
    pub id: OrderId,
    pub user: BelongsTo<User>,
    pub product: BelongsTo<Product>,
    pub quantity: u32,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct Attempt {
    pub id: AttemptId,
    pub email: String,
}

#[derive(Input)]
#[input(model = Product)]
pub struct UpdateProduct {
    pub name: Patch<String>,
    pub note: Patch<Option<String>>,
}

#[derive(Output)]
#[output(from = Product)]
pub struct ProductView {
    pub id: ProductId,
    pub name: String,
    pub stock: i64,
}

#[derive(AppError)]
pub enum ProductError {
    #[error(
        status = 409,
        code = "PRD0001",
        message = "The product is out of stock",
        fix = "Order another product."
    )]
    OutOfStock,
}

#[post("/products")]
async fn create(db: Db) -> Result<Created<ProductView>> {
    let product = Product::create(db, new_product("Tea", 2)).await?;
    Ok(Created(product.into()))
}

/// Writes, then fails: nothing it wrote is kept, but its independent insert is.
#[post("/products/failing")]
async fn failing(db: Db) -> Result<ProductView> {
    Product::create(db, new_product("Lost", 1)).await?;
    db.independent()
        .create(NewAttempt {
            email: "kept@example.com".to_string(),
        })
        .await?;
    db.after_commit(async { panic!("a failed request commits nothing") });
    Err(ProductError::OutOfStock.into())
}

/// What the task of `/products/spawned` read: `0` not yet, `1` the row, `2` nothing.
static SPAWNED_READ: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Creates a row, spawns a task that looks for it once, and keeps its transaction open a while
/// before answering: the task must wait for the commit to see the row.
#[post("/products/spawned")]
async fn spawned(db: Db) -> Result<NoContent> {
    Product::create(db, new_product("Spawned", 1)).await?;
    balise::spawn(async move |db: Db| {
        let found = Product::query()
            .filter(|p| p.name.eq("Spawned"))
            .exists(db)
            .await?;
        SPAWNED_READ.store(
            if found { 1 } else { 2 },
            std::sync::atomic::Ordering::SeqCst,
        );
        Ok(())
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    Ok(NoContent)
}

/// A request cannot commit in the middle (`DB0055`).
#[post("/products/commit")]
async fn commits_in_a_request(db: Db) -> Result<NoContent> {
    Product::create(db, new_product("Half", 1)).await?;
    db.commit().await?;
    Ok(NoContent)
}

#[post("/products/{id}/sell")]
async fn sell(id: Path<ProductId>, db: Db) -> Result<ProductView> {
    let product = Product::get(db, id).for_update().await?;
    if product.stock == 0 {
        return Err(ProductError::OutOfStock.into());
    }
    let product = product.update(db, |p| p.stock -= 1).await?;
    Ok(product.into())
}

fn new_product(name: &str, stock: i64) -> NewProduct {
    NewProduct {
        name: name.to_string(),
        stock,
        note: None,
        archived_at: None,
    }
}

/// The databases to run on: a fresh SQLite file, and PostgreSQL when given. `Db` is the one
/// last opened, so each is opened when its turn comes.
fn databases(test: &str) -> Vec<(Engine, String)> {
    let path = common::temp_sqlite(&format!("writes-{test}"));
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

fn owner(id: UserId) -> Owner<User> {
    Owner::trusted(id, "the user of the test")
}

/// An owner fills a reference to a user that is not the row's owner, as its id does.
#[test]
fn an_owner_is_a_reference_to_its_user() {
    let id = UserId::new();
    let reference: BelongsTo<User> = owner(id).into();
    assert_eq!(reference.id(), id);
}

/// A helper shared by routes and datasets: the owner is `Copy`, so it serves every row.
async fn add_orders(db: Db, owner: Owner<User>, product: ProductId) -> Result<()> {
    for quantity in [1, 2] {
        let order = NewOrder {
            user: owner,
            product: product.into(),
            quantity,
        };
        Order::create(db, order).await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_owner_is_reused_for_several_rows() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("owner-reused") {
        let db = test_database(engine, &url).await.unwrap();
        let user = User::create(db, NewUser { name: "Ann".into() })
            .await
            .unwrap();
        let tea = Product::create(db, new_product("Tea", 3)).await.unwrap();

        let ann = owner(user.id);
        add_orders(db, ann, tea.id).await.unwrap();

        let hers = Order::owned_by(ann).query().count(db).await.unwrap();
        assert_eq!(hers, 2, "{engine:?}");
        let other = owner(UserId::new());
        let none = Order::owned_by(other).query().count(db).await.unwrap();
        assert_eq!(none, 0, "{engine:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rows_are_created_updated_and_deleted() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("rows") {
        let db = test_database(engine, &url).await.unwrap();

        let tea = Product::create(db, new_product("Tea", 3)).await.unwrap();
        assert_eq!((tea.name.as_str(), tea.stock), ("Tea", 3));
        assert_eq!(tea.created_at, tea.updated_at);
        assert_eq!(Product::get(db, tea.id).await.unwrap().stock, 3);

        let many = Product::create_many(db, (0..3).map(|i| new_product(&format!("P{i}"), i)))
            .await
            .unwrap();
        let names: Vec<&str> = many.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["P0", "P1", "P2"]);
        let none: [NewProduct; 0] = [];
        assert!(Product::create_many(db, none).await.unwrap().is_empty());

        // A lock needs a transaction: handlers and tasks have one, a test opens it.
        let error = Product::get(db, tea.id).for_update().await.unwrap_err();
        assert_eq!(error.code(), "DB0023");

        let id = tea.id;
        let updated = db
            .transaction(async move |db| {
                let tea = Product::get(db, id).for_update().await?;
                assert_eq!(tea.stock, 3);
                let input = UpdateProduct {
                    name: Patch::Set("Green tea".to_string()),
                    note: Patch::Unchanged,
                };
                tea.update(db, |p| {
                    input.apply_to(p);
                    p.stock += 1;
                })
                .await
            })
            .await
            .unwrap();
        assert_eq!((updated.name.as_str(), updated.stock), ("Green tea", 4));
        assert!(updated.updated_at > tea.updated_at);
        assert_eq!(updated.created_at, tea.created_at);
        assert_eq!(Product::get(db, id).await.unwrap().name, "Green tea");

        // Nothing changed, nothing written.
        let same = db
            .transaction(async move |db| {
                let tea = Product::get(db, id).for_update().await?;
                tea.update(db, |p| p.stock = 4).await
            })
            .await
            .unwrap();
        assert_eq!(same.updated_at, updated.updated_at);

        db.transaction(async move |db| {
            let tea = Product::query()
                .filter(|p| p.name.eq("Green tea"))
                .one(db)
                .for_update()
                .await?;
            tea.delete(db).await
        })
        .await
        .unwrap();
        assert!(Product::get(db, id).await.is_err());
        let none = db
            .transaction(async move |db| {
                Product::query()
                    .filter(|p| p.name.eq("Green tea"))
                    .first(db)
                    .for_update()
                    .await
            })
            .await
            .unwrap();
        assert!(none.is_none());
    }
}

/// A row that may be gone, read by id: `None` when it is, and any other failure an error,
/// which `let Ok(..) else` on `get` would drop.
#[tokio::test(flavor = "multi_thread")]
async fn a_row_that_may_be_gone_is_told_from_an_error() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("maybe-gone") {
        let db = test_database(engine, &url).await.unwrap();
        let user = User::create(db, NewUser { name: "Ann".into() })
            .await
            .unwrap();
        let tea = Product::create(db, new_product("Tea", 3)).await.unwrap();
        let ann = owner(user.id);
        let order = NewOrder {
            user: ann,
            product: tea.id.into(),
            quantity: 1,
        };
        let order = Order::create(db, order).await.unwrap().id;
        let (tea, gone) = (tea.id, ProductId::new());

        let read = db
            .transaction(async move |db| {
                let kept = Product::query()
                    .filter(|p| p.id.eq(tea))
                    .first(db)
                    .for_update()
                    .await?;
                let missing = Product::query()
                    .filter(|p| p.id.eq(gone))
                    .first(db)
                    .for_update()
                    .await?;
                let hers = Order::owned_by(ann)
                    .query()
                    .filter(|o| o.id.eq(order))
                    .first(db)
                    .for_update()
                    .await?;
                let theirs = Order::owned_by(owner(UserId::new()))
                    .query()
                    .filter(|o| o.id.eq(order))
                    .first(db)
                    .for_update()
                    .await?;
                Ok([
                    kept.is_some(),
                    missing.is_some(),
                    hers.is_some(),
                    theirs.is_some(),
                ])
            })
            .await
            .unwrap();
        assert_eq!(read, [true, false, true, false], "{engine:?}");

        // Without a transaction, as in a test that forgot it: an error, not a missing row.
        let error = Product::query()
            .filter(|p| p.id.eq(tea))
            .first(db)
            .for_update()
            .await
            .unwrap_err();
        assert_eq!(error.code(), "DB0023", "{engine:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_row_saved_from_an_older_copy_is_refused() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("unchanged") {
        let db = test_database(engine, &url).await.unwrap();
        let tea = Product::create(db, new_product("Tea", 3)).await.unwrap();
        let (id, read) = (tea.id, tea.updated_at);

        // The first save is from the row as it is: it passes, and moves `updated_at`.
        let saved = db
            .transaction(async move |db| {
                let tea = Product::get(db, id).for_update().await?;
                tea.unchanged_since(read)?;
                tea.update(db, |p| p.note = Some("first".to_string())).await
            })
            .await
            .unwrap();
        assert!(saved.updated_at > read);

        // The second is from the same older copy: refused, nothing written.
        let error = db
            .transaction(async move |db| {
                let tea = Product::get(db, id).for_update().await?;
                tea.unchanged_since(read)?;
                tea.update(db, |p| p.note = Some("second".to_string()))
                    .await
            })
            .await
            .unwrap_err();
        assert_eq!((error.code(), error.status()), ("DB0049", 409));
        assert!(
            error
                .to_string()
                .contains("product changed since it was read")
        );
        assert_eq!(
            Product::get(db, id).await.unwrap().note.as_deref(),
            Some("first")
        );

        // A bulk update moves it too.
        Product::query()
            .filter(|p| p.id.eq(id))
            .update(db, |p| p.stock.increment(1))
            .await
            .unwrap();
        let read = saved.updated_at;
        let error = db
            .transaction(async move |db| {
                let tea = Product::get(db, id).for_update().await?;
                tea.unchanged_since(read)
            })
            .await
            .unwrap_err();
        assert_eq!(error.code(), "DB0049");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transaction_keeps_all_or_nothing() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("transactions") {
        let db = test_database(engine, &url).await.unwrap();

        let error = db
            .transaction(async move |db| {
                Product::create(db, new_product("Lost", 1)).await?;
                Err::<(), Error>(ProductError::OutOfStock.into())
            })
            .await
            .unwrap_err();
        assert_eq!(error.code(), "PRD0001");
        assert_eq!(Product::query().count(db).await.unwrap(), 0);

        // Inside a transaction, another one is a savepoint: its error rolls back its writes
        // only.
        db.transaction(async move |db| {
            Product::create(db, new_product("Kept", 1)).await?;
            let inner = db
                .transaction(async move |db| {
                    Product::create(db, new_product("Lost", 1)).await?;
                    Err::<(), Error>(ProductError::OutOfStock.into())
                })
                .await;
            assert!(inner.is_err());
            // A transaction reads its own writes.
            assert_eq!(Product::query().count(db).await?, 1);
            Ok(())
        })
        .await
        .unwrap();
        let names: Vec<String> = Product::query()
            .limit(10)
            .all(db)
            .await
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["Kept"]);

        // A `db` kept after its transaction is closed.
        let (sender, receiver) = tokio::sync::oneshot::channel();
        db.transaction(async move |db| {
            let _ = sender.send(db);
            Ok(())
        })
        .await
        .unwrap();
        let ended = receiver.await.unwrap();
        let error = Product::query().count(ended).await.unwrap_err();
        assert_eq!(error.code(), "DB0022");

        // After the commit only.
        let (sender, receiver) = tokio::sync::oneshot::channel();
        db.transaction(async move |db| {
            db.after_commit(async move {
                let _ = sender.send(());
                Ok(())
            });
            Product::create(db, new_product("Seen", 1)).await?;
            Ok(())
        })
        .await
        .unwrap();
        assert!(receiver.await.is_ok());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn bulk_writes_compute_in_sql() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("bulk") {
        let db = test_database(engine, &url).await.unwrap();
        let products = Product::create_many(db, [new_product("Tea", 5), new_product("Rice", 1)])
            .await
            .unwrap();
        let tea = products[0].id;

        let changed = Product::query()
            .filter(|p| p.id.eq(tea))
            .update(db, |p| (p.stock.decrement(2), p.note.set("on sale")))
            .await
            .unwrap();
        assert_eq!(changed, 1);
        let read = Product::get(db, tea).await.unwrap();
        assert_eq!((read.stock, read.note.as_deref()), (3, Some("on sale")));
        assert!(read.updated_at > products[0].updated_at);

        // `clear()` empties optional columns of every matching row, in one statement.
        let mut stale = new_product("Old", 1);
        stale.note = Some("old".to_string());
        stale.archived_at = Some(DateTime::now());
        let stale = Product::create(db, stale).await.unwrap();
        let cleared = Product::query()
            .filter(|p| p.archived_at.is_not_null())
            .update(db, |p| (p.note.clear(), p.archived_at.clear()))
            .await
            .unwrap();
        assert_eq!(cleared, 1);
        let read = Product::get(db, stale.id).await.unwrap();
        assert_eq!((read.note, read.archived_at), (None, None));
        assert!(read.updated_at > stale.updated_at);
        assert_eq!(
            Product::get(db, tea).await.unwrap().note.as_deref(),
            Some("on sale")
        );

        // A field that is not an `Option` cannot be cleared: refused before any write.
        let error = Product::query()
            .filter(|p| p.id.eq(tea))
            .update(db, |p| p.name.clear())
            .await
            .unwrap_err();
        assert_eq!(error.code(), "DB0054");
        assert_eq!(Product::get(db, tea).await.unwrap().name, "Tea");

        let error = Product::query()
            .update(db, |p| p.stock.increment(1))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "DB0026");
        assert_eq!(
            error.message(),
            "`.update(db)` writes every row of `Product`: the query has no filter, and does not say why all"
        );
        let all = Product::query()
            .unbounded("a test restocks every product")
            .update(db, |p| p.stock.increment(10))
            .await
            .unwrap();
        assert_eq!(all, 3);

        // Owned rows: the scope applies to bulk writes too.
        let users = User::create_many(
            db,
            ["Alice", "Bob"].map(|name| NewUser {
                name: name.to_string(),
            }),
        )
        .await
        .unwrap();
        let (alice, bob) = (users[0].id, users[1].id);
        let orders = [alice, alice, bob].map(|user| NewOrder {
            user: owner(user),
            product: tea.into(),
            quantity: 1,
        });
        Order::create_many(db, orders).await.unwrap();
        let deleted = Order::owned_by(owner(alice))
            .query()
            .unbounded("a test empties Alice's orders")
            .delete(db)
            .await
            .unwrap();
        assert_eq!(deleted, 2);
        let left = Order::all_owners("a test").query().count(db).await.unwrap();
        assert_eq!(left, 1);
        let error = Order::owned_by(owner(bob))
            .query()
            .delete(db)
            .await
            .unwrap_err();
        assert_eq!(error.code(), "DB0026");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_locked_row_waits_for_the_other_writer() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("locks") {
        let db = test_database(engine, &url).await.unwrap();
        let id = Product::create(db, new_product("Tea", 10))
            .await
            .unwrap()
            .id;
        let sell = move || {
            tokio::spawn(async move {
                db.transaction(async move |db| {
                    let product = Product::get(db, id).for_update().await?;
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    product.update(db, |p| p.stock -= 1).await?;
                    Ok(())
                })
                .await
            })
        };
        let (first, second) = (sell(), sell());
        first.await.unwrap().unwrap();
        second.await.unwrap().unwrap();
        // Without the lock, both would have read 10 and written 9.
        assert_eq!(Product::get(db, id).await.unwrap().stock, 8);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deadlock_names_the_other_lock() {
    let _one = ONE.lock().await;
    let Ok(url) = std::env::var("TEST_BALISE_POSTGRES") else {
        eprintln!("PostgreSQL skipped: set TEST_BALISE_POSTGRES, or run `just test-postgres`");
        return;
    };
    let db = test_database(Engine::Postgres, &url).await.unwrap();
    let products = Product::create_many(db, [new_product("A", 1), new_product("B", 1)])
        .await
        .unwrap();
    let (a, b) = (products[0].id, products[1].id);
    let both = Arc::new(tokio::sync::Barrier::new(2));
    let lock = move |first: ProductId, then: ProductId| {
        let both = both.clone();
        tokio::spawn(async move {
            db.transaction(async move |db| {
                Product::get(db, first).for_update().await?;
                both.wait().await;
                Product::get(db, then).for_update().await?;
                Ok(())
            })
            .await
        })
    };
    let (one, other) = (lock(a, b), lock(b, a));
    let results = [one.await.unwrap(), other.await.unwrap()];
    let errors: Vec<&Error> = results.iter().filter_map(|r| r.as_ref().err()).collect();
    assert_eq!(errors.len(), 1, "{results:?}");
    assert_eq!(errors[0].code(), "DB0025");
    assert!(
        errors[0]
            .message()
            .contains("locked by `.for_update()` at crates/balise/tests/writes.rs:"),
        "{}",
        errors[0].message()
    );
}

async fn start() -> std::net::SocketAddr {
    start_with(Config::default()).await
}

async fn start_with(config: Config) -> std::net::SocketAddr {
    let server = Server::new(
        Router::build(routes(), &config.api_base()).unwrap(),
        &config,
    );
    let listener = balise_engine::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(balise_engine::serve(
        listener,
        Arc::new(server),
        std::future::pending(),
    ));
    address
}

async fn request(address: std::net::SocketAddr, method: &str, path: &str) -> String {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let raw = format!(
        "{method} /api{path} HTTP/1.1\r\nHost: test\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
    );
    stream.write_all(raw.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    response
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_commits_when_its_handler_succeeds() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("requests") {
        let db = test_database(engine, &url).await.unwrap();
        let address = start().await;

        let response = request(address, "POST", "/products").await;
        assert!(response.starts_with("HTTP/1.1 201"), "{response}");
        let tea = Product::query().one(db).await.unwrap();
        assert_eq!(tea.stock, 2);

        let response = request(address, "POST", "/products/failing").await;
        assert!(response.starts_with("HTTP/1.1 409"), "{response}");
        assert_eq!(Product::query().count(db).await.unwrap(), 1);
        // The independent insert is kept; on SQLite, it ran once the request ended.
        assert_eq!(Attempt::query().count(db).await.unwrap(), 1);

        let path = format!("/products/{}/sell", tea.id);
        let sales: Vec<_> = (0..3)
            .map(|_| {
                let path = path.clone();
                tokio::spawn(async move { request(address, "POST", &path).await })
            })
            .collect();
        let mut statuses = Vec::new();
        for sale in sales {
            statuses.push(sale.await.unwrap()[9..12].to_string());
        }
        statuses.sort();
        assert_eq!(statuses, ["200", "200", "409"]);
        assert_eq!(Product::get(db, tea.id).await.unwrap().stock, 0);

        // A task has its own transaction, committed when it returns `Ok`.
        let (sender, receiver) = tokio::sync::oneshot::channel();
        balise::spawn(async move |db: Db| {
            Product::create(db, new_product("From a task", 1)).await?;
            let _ = sender.send(());
            Ok(())
        });
        receiver.await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let made = Product::query()
            .filter(|p| p.name.eq("From a task"))
            .exists(db)
            .await
            .unwrap();
        assert!(made);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_spawned_by_a_request_reads_what_the_request_wrote() {
    use std::sync::atomic::Ordering;
    let _one = ONE.lock().await;
    for (engine, url) in databases("spawned") {
        test_database(engine, &url).await.unwrap();
        let address = start().await;
        SPAWNED_READ.store(0, Ordering::SeqCst);

        let response = request(address, "POST", "/products/spawned").await;
        assert!(response.starts_with("HTTP/1.1 204"), "{response}");
        for _ in 0..200 {
            if SPAWNED_READ.load(Ordering::SeqCst) != 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(
            SPAWNED_READ.load(Ordering::SeqCst),
            1,
            "{engine:?}: the task read before the commit (0: it never ran)"
        );
    }
}

/// A large batch is inserted a few hundred rows per statement, in the order given, and the
/// future gives the thread back between statements: no step of it grows with the batch. The
/// steps are counted, not timed, so that a loaded machine cannot make it fail.
#[tokio::test(flavor = "multi_thread")]
async fn a_large_create_many_keeps_its_order_and_yields_between_statements() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("large-batch") {
        let db = test_database(engine, &url).await.unwrap();
        let rows = 4500;
        let batch = (0..rows).map(|i| new_product(&format!("P{i}"), i as i64));
        let mut future = Box::pin(Product::create_many(db, batch));
        let mut polls = 0usize;
        let created = std::future::poll_fn(|cx| {
            polls += 1;
            future.as_mut().poll(cx)
        })
        .await
        .unwrap();

        assert_eq!(created.len(), rows, "{engine:?}");
        for (i, product) in created.iter().enumerate() {
            assert_eq!(product.stock, i as i64, "{engine:?}: row {i} out of order");
        }
        assert_eq!(Product::query().count(db).await.unwrap(), rows as u64);
        // 9 statements of at most 500 rows, each followed by a yield.
        assert!(polls >= 9, "{engine:?}: {polls} polls");

        // Inside the caller's transaction, nothing stays when it fails.
        let failed: Result<(), balise::Error> = db
            .transaction(async move |db| {
                Product::create_many(db, (0..600).map(|i| new_product("T", i))).await?;
                Product::get(db, ProductId::new()).await?;
                Ok(())
            })
            .await;
        assert!(failed.is_err());
        assert_eq!(Product::query().count(db).await.unwrap(), rows as u64);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_commits_its_progress_and_keeps_it_when_it_fails_later() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static HOOK: AtomicBool = AtomicBool::new(false);
    static LATE_HOOK: AtomicBool = AtomicBool::new(false);
    let _one = ONE.lock().await;
    for (engine, url) in databases("commit") {
        let db = test_database(engine, &url).await.unwrap();
        HOOK.store(false, Ordering::SeqCst);
        LATE_HOOK.store(false, Ordering::SeqCst);
        let (committed, seen) = tokio::sync::oneshot::channel();
        let (go, wait) = tokio::sync::oneshot::channel::<()>();
        let (ended, over) = tokio::sync::oneshot::channel();
        balise::spawn(async move |db: Db| {
            Product::create(db, new_product("Batch 1", 1)).await?;
            // Queued on SQLite until the transaction ends: it runs at the checkpoint.
            db.independent()
                .create(NewAttempt {
                    email: "checkpoint@example.com".to_string(),
                })
                .await?;
            db.after_commit(async {
                HOOK.store(true, Ordering::SeqCst);
                Ok(())
            });
            db.commit().await?;
            let _ = committed.send(());
            let _ = wait.await;
            Product::create(db, new_product("Batch 2", 1)).await?;
            db.after_commit(async {
                LATE_HOOK.store(true, Ordering::SeqCst);
                Ok(())
            });
            let _ = ended.send(());
            Err(balise::Error::from(std::io::Error::other("stops")))
        });
        seen.await.unwrap();
        // The first batch is visible while the task still runs, and its hook has run.
        let exists = |name: &'static str| async move {
            Product::query()
                .filter(move |p| p.name.eq(name))
                .exists(db)
                .await
                .unwrap()
        };
        assert!(exists("Batch 1").await, "{engine:?}");
        assert!(
            HOOK.load(Ordering::SeqCst),
            "{engine:?}: hook at the checkpoint"
        );
        // A request writes between two batches.
        Product::create(db, new_product("Between", 1))
            .await
            .unwrap();
        let _ = go.send(());
        over.await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(exists("Batch 1").await, "{engine:?}");
        assert!(exists("Between").await, "{engine:?}");
        assert!(
            !exists("Batch 2").await,
            "{engine:?}: the last batch rolls back"
        );
        assert!(!LATE_HOOK.load(Ordering::SeqCst), "{engine:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn commit_is_refused_in_a_request_and_in_a_transaction_and_free_outside() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("commit-refused") {
        test_database(engine, &url).await.unwrap();
        // A test configuration shows the code of an error in the response.
        let address = start_with(Config::defaults(balise_core::config::Environment::Test)).await;
        let response = request(address, "POST", "/products/commit").await;
        assert!(response.starts_with("HTTP/1.1 500"), "{response}");
        assert!(response.contains("DB0055"), "{response}");
        let db = test_database(engine, &url).await.unwrap();
        assert!(
            !Product::query()
                .filter(|p| p.name.eq("Half"))
                .exists(db)
                .await
                .unwrap()
        );

        db.commit().await.unwrap();
        let inside = db
            .transaction(async move |db| {
                Product::create(db, new_product("In", 1)).await?;
                db.commit().await
            })
            .await
            .unwrap_err();
        assert_eq!(inside.code(), "DB0056", "{engine:?}");
        assert!(
            !Product::query()
                .filter(|p| p.name.eq("In"))
                .exists(db)
                .await
                .unwrap()
        );
    }
}
