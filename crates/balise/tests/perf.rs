//! Dev instrumentation end to end: the N+1 of
//! `crates/balise-core/tests/outputs/3-n-plus-one/`, logged as the reference file shows it,
//! then each finding and what is not one: duplicates, writes in a loop, full scans in the
//! plans of new queries, ranked by the size their table declares, a transaction held open
//! without a query; and a task that captured the request's `db`. On SQLite, and on PostgreSQL
//! when `TEST_BALISE_POSTGRES` holds the URL of a database the tests may empty.

mod common;

use std::sync::{Arc, Mutex};

use balise::__private::orm::{Engine, test_database};
use balise::__private::routes;
use balise::prelude::*;
use balise_core::config::{Config, Environment};
use balise_core::event::Level;
use balise_core::handler::Response;
use balise_core::log::{self, Format, Logger, Sink};
use balise_core::router::Router;
use balise_engine::{Call, CallBody, Server};

#[derive(Model)]
#[model(public)]
pub struct User {
    pub id: UserId,
    pub email: String,
}

/// The reference case's model is owned by its user, and its index starts with it: here, an index
/// that serves the dashboard's sort, which is not what the case is about. Rows with the same
/// time are sorted by id: the index ends with it.
#[derive(Model)]
#[model(public)]
#[index(created_at, id)]
pub struct Order {
    pub id: OrderId,
    pub user: BelongsTo<User>,
    pub quantity: u32,
    pub status: String,
    pub created_at: DateTime,
    pub updated_at: DateTime,
}

/// Declared small: a full scan is not reported.
#[derive(Model)]
#[model(public, expected_rows = "300")]
pub struct Country {
    pub id: CountryId,
    pub name: String,
}

/// Declared large: a full scan is a warning.
#[derive(Model)]
#[model(public, expected_rows = "1M")]
pub struct Visit {
    pub id: VisitId,
    pub path: String,
}

mod orders {
    use balise::prelude::*;

    use balise::__private::orm::NewRow;

    use crate::{NewOrder, Order, OrderId, User};

    #[derive(Output)]
    pub struct AdminOrderView {
        pub id: OrderId,
        pub email: String,
    }

    /// The line of the query the fix names, and of the read in the loop.
    pub const QUERY_LINE: u32 = line!() + 8;
    pub const LOOP_LINE: u32 = line!() + 11;

    #[get("/admin/orders/latest")]
    async fn latest(db: Db) -> Result<Vec<AdminOrderView>> {
        let orders = Order::query()
            .order_by(|o| o.created_at.desc())
            .limit(20)
            .all(db)
            .await?;
        let mut views = Vec::new();
        for order in orders {
            let customer = User::get(db, order.user.id()).await?;
            views.push(AdminOrderView {
                id: order.id,
                email: customer.email,
            });
        }
        Ok(views)
    }

    /// Two users read once each: not a loop.
    #[get("/pair")]
    async fn pair(db: Db) -> Result<NoContent> {
        let users = User::query().limit(2).all(db).await?;
        for user in &users {
            User::get(db, user.id).await?;
        }
        Ok(NoContent)
    }

    pub const AGAIN_LINE: u32 = line!() + 6;

    /// The same user read twice, then once more after a write to the table.
    #[get("/again")]
    async fn again(db: Db) -> Result<NoContent> {
        let id = User::query().limit(1).all(db).await?.remove(0).id;
        User::get(db, id).await?;
        User::get(db, id).await?;
        User::query()
            .filter(|u| u.id.eq(id))
            .update(db, |u| u.email.set("x@example.com".to_string()))
            .await?;
        User::get(db, id).await?;
        Ok(NoContent)
    }

    pub const LOCKED_LINE: u32 = line!() + 8;

    /// The user read, an order locked, the user read twice: the read after the lock is not a
    /// duplicate of the first, the two after it are.
    #[get("/locked_again")]
    async fn locked_again(db: Db) -> Result<NoContent> {
        let id = User::query().limit(1).all(db).await?.remove(0).id;
        let order = Order::query().limit(1).all(db).await?.remove(0).id;
        User::get(db, id).await?;
        Order::get(db, order).for_update().await?;
        User::get(db, id).await?;
        User::get(db, id).await?;
        Ok(NoContent)
    }

    pub static COMMITTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// A task that reads, commits, and reads the same row again.
    #[post("/committed")]
    async fn committed(_db: Db) -> Result<NoContent> {
        balise::spawn(async move |db: Db| {
            let id = User::query().limit(1).all(db).await?.remove(0).id;
            User::get(db, id).await?;
            db.commit().await?;
            User::get(db, id).await?;
            COMMITTED.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        });
        Ok(NoContent)
    }

    pub static SHARED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    /// A route that reads a user, and the task it starts reads the same user: two transactions,
    /// no duplicate.
    #[post("/shared")]
    async fn shared(db: Db) -> Result<NoContent> {
        let id = User::query().limit(1).all(db).await?.remove(0).id;
        User::get(db, id).await?;
        balise::spawn(async move |db: Db| {
            User::get(db, id).await?;
            SHARED.store(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        });
        Ok(NoContent)
    }

    /// A task that reads the same user twice: its own duplicate.
    #[post("/task_twice")]
    async fn task_twice(_db: Db) -> Result<NoContent> {
        balise::spawn(async move |db: Db| {
            let id = User::query().limit(1).all(db).await?.remove(0).id;
            User::get(db, id).await?;
            User::get(db, id).await?;
            SHARED.store(2, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        });
        Ok(NoContent)
    }

    pub const INSERT_LINE: u32 = line!() + 7;

    /// One insert per row, then the same rows in one.
    #[post("/bulk")]
    async fn bulk(db: Db) -> Result<NoContent> {
        let user = User::query().limit(1).all(db).await?.remove(0);
        for _ in 0..3 {
            Order::create(db, new_order(&user)).await?;
        }
        let rows: Vec<NewOrder> = (0..3).map(|_| new_order(&user)).collect();
        Order::create_many(db, rows).await?;
        Ok(NoContent)
    }

    /// An import of 4500 rows, in batches of every size: one insert each, not a loop.
    #[post("/batches")]
    async fn batches(db: Db) -> Result<NoContent> {
        let user = User::query().limit(1).all(db).await?.remove(0);
        for size in [2000, 2000, 500] {
            let rows: Vec<NewOrder> = (0..size).map(|_| new_order(&user)).collect();
            Order::create_many(db, rows).await?;
        }
        for _ in 0..9 {
            let rows: Vec<NewOrder> = (0..500).map(|_| new_order(&user)).collect();
            Order::create_many(db, rows).await?;
        }
        Ok(NoContent)
    }

    pub static IMPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// An import in a task: batches of 20 rows, a commit after each.
    #[post("/import")]
    async fn import(_db: Db) -> Result<NoContent> {
        balise::spawn(async move |db: Db| {
            let user = User::query().limit(1).all(db).await?.remove(0);
            for _ in 0..6 {
                let rows: Vec<NewOrder> = (0..20).map(|_| new_order(&user)).collect();
                Order::create_many(db, rows).await?;
                db.commit().await?;
            }
            IMPORTED.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        });
        Ok(NoContent)
    }

    pub const SMALL_LINE: u32 = line!() + 8;

    /// Three rows per iteration: too few to be a batch.
    #[post("/small")]
    async fn small(db: Db) -> Result<NoContent> {
        let user = User::query().limit(1).all(db).await?.remove(0);
        for _ in 0..3 {
            let rows: Vec<NewOrder> = (0..3).map(|_| new_order(&user)).collect();
            Order::create_many(db, rows).await?;
        }
        Ok(NoContent)
    }

    fn new_order(user: &User) -> NewOrder {
        NewOrder {
            user: user.id.into(),
            quantity: 1,
            status: "paid".into(),
        }
    }

    /// A filter on a column no index serves, then on one an index serves.
    #[get("/paid")]
    async fn paid(db: Db) -> Result<NoContent> {
        Order::query()
            .filter(|o| o.status.eq("paid".to_string()))
            .limit(5)
            .all(db)
            .await?;
        Order::query()
            .order_by(|o| o.created_at.desc())
            .limit(5)
            .all(db)
            .await?;
        Ok(NoContent)
    }

    #[derive(Input)]
    pub struct Photo {
        #[input(max_size = "5MB", types("image/png"))]
        pub photo: File,
    }

    /// A file larger than its field allows: refused while it is read.
    #[post("/photos")]
    async fn photo(input: Body<Photo>) -> Result<NoContent> {
        let _ = input.photo.size();
        Ok(NoContent)
    }

    /// The first page of a sort an index serves, then the page after its cursor.
    #[get("/pages")]
    async fn pages(db: Db) -> Result<NoContent> {
        let newest = || Order::query().order_by(|o| o.created_at.desc());
        let first = newest()
            .page(db, PageParams::from_query("per_page=5").unwrap())
            .await?;
        let next = first.next_cursor.expect("a page after the first");
        let query = format!("per_page=5&cursor={next}");
        newest()
            .page(db, PageParams::from_query(&query).unwrap())
            .await?;
        Ok(NoContent)
    }

    /// The loop of `latest` and a full scan, each accepted with its reason.
    #[get("/accepted")]
    async fn accepted(db: Db) -> Result<NoContent> {
        let orders = Order::query()
            .order_by(|o| o.created_at.desc())
            .limit(20)
            .all(db)
            .await?;
        for order in &orders {
            User::query()
                .filter(|u| u.id.eq(order.user.id()))
                .accept(PERF0001, "the users of a page of an admin screen")
                .one(db)
                .await?;
        }
        Order::query()
            .filter(|o| o.quantity.eq(3))
            .accept(PERF0005, "a few orders of three")
            .limit(5)
            .all(db)
            .await?;
        Ok(NoContent)
    }

    pub const WAIT_LINE: u32 = line!() + 6;

    /// A write, a wait of another kind, then a write: the transaction waits in between.
    #[post("/slow")]
    async fn slow(db: Db) -> Result<NoContent> {
        let user = User::query().limit(1).all(db).await?.remove(0);
        Order::create(db, new_order(&user)).await?;
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        Order::create(db, new_order(&user)).await?;
        Ok(NoContent)
    }

    /// A filter without an index on a small table, then on a large one.
    #[get("/sized")]
    async fn sized(db: Db) -> Result<NoContent> {
        crate::Country::query()
            .filter(|c| c.name.eq("France".to_string()))
            .limit(5)
            .all(db)
            .await?;
        crate::Visit::query()
            .filter(|v| v.path.eq("/".to_string()))
            .limit(5)
            .all(db)
            .await?;
        Ok(NoContent)
    }

    /// What the task that used the request's `db` was refused with.
    pub static REFUSED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

    /// A task that uses the request's `db`, which it starts once the request has answered:
    /// refused at once.
    #[post("/captured")]
    async fn captured(db: Db) -> Result<NoContent> {
        balise::spawn(async move || {
            let refused = User::query().count(db).await.err();
            *REFUSED.lock().unwrap() = refused.map(|error| error.code().to_string());
            Ok(())
        });
        Ok(NoContent)
    }

    /// The same wait before the first write: no transaction is open yet.
    #[post("/slow-first")]
    async fn slow_first(db: Db) -> Result<NoContent> {
        let user = User::query().limit(1).all(db).await?.remove(0);
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        Order::create(db, new_order(&user)).await?;
        Ok(NoContent)
    }

    /// Computes for 25 ms of the thread's own time: a gap, the system running something
    /// else, is not counted, so that a loaded machine does not make the step shorter.
    pub fn compute() {
        let (mut ran, mut last) = (std::time::Duration::ZERO, std::time::Instant::now());
        while ran < std::time::Duration::from_millis(25) {
            let now = std::time::Instant::now();
            let delta = now - last;
            if delta < std::time::Duration::from_millis(1) {
                ran += delta;
            }
            last = now;
        }
    }

    /// An order whose row Balise is slow to build.
    struct SlowNewOrder(NewOrder);

    impl NewRow for SlowNewOrder {
        type Model = Order;
        fn into_model(self) -> Order {
            compute();
            self.0.into_model()
        }
    }

    pub const HELD_LINE: u32 = line!() + 5;

    #[post("/held-by-balise")]
    async fn held_by_balise(db: Db) -> Result<NoContent> {
        let user = User::query().limit(1).all(db).await?.remove(0);
        Order::create_many(db, [SlowNewOrder(new_order(&user))]).await?;
        Ok(NoContent)
    }

    /// An answer Balise is slow to write.
    struct SlowOutput;

    impl balise::__private::Output for SlowOutput {
        fn write_json(&self, out: &mut String) {
            compute();
            out.push_str("{}");
        }
    }

    pub const ANSWERED_LINE: u32 = line!() + 2;

    #[get("/held-answering")]
    async fn held_answering() -> Result<SlowOutput> {
        Ok(SlowOutput)
    }

    /// A short call of Balise, then the app's own work.
    #[post("/held-by-app")]
    async fn held_by_app(db: Db) -> Result<NoContent> {
        Order::query().limit(1).all(db).await?;
        compute();
        Ok(NoContent)
    }

    /// The app's work in what it gives Balise: a lazy iterator, then the closure of an update.
    #[post("/held-in-arguments")]
    async fn held_in_arguments(db: Db) -> Result<NoContent> {
        let user = User::query().limit(1).all(db).await?.remove(0);
        let orders = std::iter::once_with(|| {
            compute();
            new_order(&user)
        });
        let order = Order::create_many(db, orders).await?.remove(0);
        let locked = Order::get(db, order.id).for_update().await?;
        locked.update(db, |_| compute()).await?;
        Ok(NoContent)
    }
}

fn databases(test: &str) -> Vec<(Engine, String)> {
    let path = common::temp_sqlite(&format!("perf-{test}"));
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

/// One test at a time: they share the database of `Db`, and the logs.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What the app logs, kept in memory, emptied for each test.
fn logs() -> Arc<Mutex<Vec<String>>> {
    static LINES: Mutex<Option<Arc<Mutex<Vec<String>>>>> = Mutex::new(None);
    let mut lines = LINES.lock().unwrap();
    let lines = lines.get_or_insert_with(|| {
        let lines = Arc::new(Mutex::new(Vec::new()));
        log::install(Logger {
            format: Format::Text,
            min_level: Level::Info,
            color: false,
            sink: Sink::Memory(lines.clone()),
        });
        lines
    });
    lines.lock().unwrap().clear();
    lines.clone()
}

fn server() -> Arc<Server> {
    common::use_temp_storage("perf-tests");
    let config = Config::defaults(Environment::Test);
    let router = Router::build(routes(), &config.api_base()).unwrap();
    Arc::new(Server::new(router, &config))
}

async fn call(server: &Arc<Server>, method: &str, path: &str) -> Response {
    let call = Call {
        method: method.to_string(),
        path: format!("/api{path}"),
        query: String::new(),
        headers: vec![("content-type".to_string(), "application/json".to_string())],
        body: CallBody::Bytes(b"{}".to_vec()),
    };
    let response = balise_engine::answer(server.clone(), call, false).await;
    assert!(
        response.status < 400,
        "{method} {path}: {}",
        response.status
    );
    response
}

/// Twenty orders, each of its own user.
async fn twenty_orders(db: Db) {
    Order::fake().create_many(db, 20).await.unwrap();
}

/// The reference file, with what changes from a run to the next replaced, and the logs the
/// same way: this file's name and lines, and SQLite's parameters, written `?1`.
fn normalize(text: &str) -> String {
    let here = "crates/balise/tests/perf.rs";
    let text = text
        .replace(
            &format!("{here}:{}", orders::LOOP_LINE),
            "src/orders/mod.rs:72",
        )
        .replace(&format!("on line {}", orders::QUERY_LINE), "on line 64")
        .replace("?1", "$1");
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(start) = rest.find("req_") {
        out.push_str(&rest[..start]);
        out.push_str("<req>");
        rest = rest[start + 4..].trim_start_matches(|c: char| c.is_ascii_alphanumeric());
    }
    out.push_str(rest);
    let durations = durations(&out);
    durations
        .lines()
        .map(|line| match line.get(..8) {
            Some(time)
                if time.as_bytes().get(2) == Some(&b':')
                    && time.as_bytes().get(5) == Some(&b':') =>
            {
                format!("<time>{}", &line[8..])
            }
            _ => line.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `52 ms`, `4.6 ms`, `312 µs`: `<ms>`.
fn durations(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    loop {
        let next = [" ms", " µs"]
            .iter()
            .filter_map(|unit| rest.find(unit).map(|at| (at, unit.len())))
            .min();
        let Some((at, unit)) = next else {
            out.push_str(rest);
            return out;
        };
        let number = rest[..at]
            .rfind(|c: char| !(c.is_ascii_digit() || c == '.'))
            .map_or(0, |i| i + 1);
        if number == at {
            out.push_str(&rest[..at + unit]);
        } else {
            out.push_str(&rest[..number]);
            out.push_str("<ms>");
        }
        rest = &rest[at + unit..];
    }
}

fn expected(file: &str) -> String {
    let path = format!(
        "{}/../balise-core/tests/outputs/3-n-plus-one/{file}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(path).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_n_plus_one_of_the_reference_output() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("n_plus_one") {
        let lines = logs();
        let db = test_database(engine, &url).await.unwrap();
        twenty_orders(db).await;
        let app = server();
        call(&app, "GET", "/admin/orders/latest").await;
        call(&app, "GET", "/admin/orders/latest").await;

        // Reported once, with the line of the loop and the fix; each request names it.
        let logged = normalize(&lines.lock().unwrap().join("\n"));
        let file = normalize(&expected("dev.txt"));
        assert_eq!(logged, file, "{engine:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_are_a_loop_from_three_and_a_duplicate_until_a_write() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("reads") {
        let lines = logs();
        let db = test_database(engine, &url).await.unwrap();
        twenty_orders(db).await;
        let app = server();
        call(&app, "GET", "/pair").await;
        call(&app, "GET", "/again").await;

        let logged = lines.lock().unwrap().join("\n");
        assert!(!logged.contains("PERF0001"), "{engine:?}\n{logged}");
        // Under its budget, a request says how many queries it ran, and no more.
        assert!(
            logged.contains("(orders::pair returned 204 in ")
                && logged.contains(" with 3 queries)"),
            "{engine:?}\n{logged}"
        );
        let at = format!("at crates/balise/tests/perf.rs:{}", orders::AGAIN_LINE + 1);
        assert!(
            logged.contains("PERF0003  Duplicate query: the same query with the same values ran 2 times in one request")
                && logged.contains(&at),
            "{engine:?}\n{logged}"
        );
        assert!(
            logged.contains(&format!(
                "fix: Keep the value read on line {} and pass it to the code on line {}, instead of reading it again.",
                orders::AGAIN_LINE,
                orders::AGAIN_LINE + 1,
            )),
            "{engine:?}\n{logged}"
        );
        assert!(
            logged.contains("(orders::again returned 204 in ")
                && logged.contains("; warning PERF0003)"),
            "{engine:?}\n{logged}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_after_a_lock_is_not_a_duplicate_of_one_before() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("locked") {
        let lines = logs();
        let db = test_database(engine, &url).await.unwrap();
        twenty_orders(db).await;
        call(&server(), "GET", "/locked_again").await;

        let logged = lines.lock().unwrap().join("\n");
        // Only the two reads after the lock are the same rows twice.
        let after = format!("at crates/balise/tests/perf.rs:{}", orders::LOCKED_LINE + 3);
        let before = format!("at crates/balise/tests/perf.rs:{}", orders::LOCKED_LINE + 2);
        assert!(
            logged.contains("PERF0003  Duplicate query: the same query with the same values ran 2 times in one request")
                && logged.contains(&after)
                && !logged.contains(&before),
            "{engine:?}\n{logged}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_shared_by_a_route_and_its_task_is_not_a_duplicate() {
    use std::sync::atomic::Ordering;
    let _one = ONE.lock().await;
    for (engine, url) in databases("shared") {
        let lines = logs();
        let db = test_database(engine, &url).await.unwrap();
        twenty_orders(db).await;
        orders::SHARED.store(0, Ordering::SeqCst);
        call(&server(), "POST", "/shared").await;
        for _ in 0..200 {
            if orders::SHARED.load(Ordering::SeqCst) == 1 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert_eq!(orders::SHARED.load(Ordering::SeqCst), 1, "{engine:?}");
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let logged = lines.lock().unwrap().join("\n");
        assert!(!logged.contains("PERF0003"), "{engine:?}\n{logged}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finding_of_a_task_names_a_task_and_the_route_that_started_it() {
    use std::sync::atomic::Ordering;
    let _one = ONE.lock().await;
    for (engine, url) in databases("task_twice") {
        let lines = logs();
        let db = test_database(engine, &url).await.unwrap();
        twenty_orders(db).await;
        orders::SHARED.store(0, Ordering::SeqCst);
        call(&server(), "POST", "/task_twice").await;
        for _ in 0..200 {
            if orders::SHARED.load(Ordering::SeqCst) == 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert_eq!(orders::SHARED.load(Ordering::SeqCst), 2, "{engine:?}");
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let logged = lines.lock().unwrap().join("\n");
        assert!(logged.contains("PERF0003"), "{engine:?}\n{logged}");
        assert!(
            logged.contains("in a task, request")
                && logged.contains("started_by: POST /task_twice"),
            "{engine:?}\n{logged}"
        );
        assert!(
            !logged.contains("in orders::task_twice"),
            "{engine:?}\n{logged}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_after_a_commit_is_not_a_duplicate_of_one_before() {
    use std::sync::atomic::Ordering;
    let _one = ONE.lock().await;
    for (engine, url) in databases("committed") {
        let lines = logs();
        let db = test_database(engine, &url).await.unwrap();
        twenty_orders(db).await;
        orders::COMMITTED.store(false, Ordering::SeqCst);
        call(&server(), "POST", "/committed").await;
        for _ in 0..200 {
            if orders::COMMITTED.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(
            orders::COMMITTED.load(Ordering::SeqCst),
            "{engine:?}: the task did not end"
        );
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let logged = lines.lock().unwrap().join("\n");
        assert!(!logged.contains("PERF0003"), "{engine:?}\n{logged}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn inserts_in_a_loop_are_one_insert_of_many() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("writes") {
        let lines = logs();
        let db = test_database(engine, &url).await.unwrap();
        twenty_orders(db).await;
        let app = server();
        call(&app, "POST", "/bulk").await;

        let logged = lines.lock().unwrap().join("\n");
        let at = format!("at crates/balise/tests/perf.rs:{}", orders::INSERT_LINE);
        assert!(
            logged
                .contains("PERF0004  Writes in a loop: the same insert ran 3 times in one request")
                && logged.contains(&at)
                && logged.contains("`Order::create_many(db, rows)`"),
            "{engine:?}\n{logged}"
        );
        // Once: `create_many` is one insert.
        assert_eq!(logged.matches("PERF0004  ").count(), 1, "{logged}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn batches_of_any_size_are_not_a_loop() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("batches") {
        let lines = logs();
        let db = test_database(engine, &url).await.unwrap();
        twenty_orders(db).await;
        let app = server();
        call(&app, "POST", "/batches").await;

        let logged = lines.lock().unwrap().join("\n");
        assert!(!logged.contains("PERF0004"), "{engine:?}\n{logged}");
        let rows = Order::query().count(db).await.unwrap();
        assert_eq!(rows, 20 + 4500 + 4500, "{engine:?}");

        // A few rows per iteration is still a loop of inserts.
        call(&app, "POST", "/small").await;
        let logged = lines.lock().unwrap().join("\n");
        assert!(
            logged
                .contains("PERF0004  Writes in a loop: the same insert ran 3 times in one request")
                && logged.contains(&format!(
                    "at crates/balise/tests/perf.rs:{}",
                    orders::SMALL_LINE
                )),
            "{engine:?}\n{logged}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_filter_no_index_serves_is_a_full_scan() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("plans") {
        let lines = logs();
        let db = test_database(engine, &url).await.unwrap();
        twenty_orders(db).await;
        let app = server();
        call(&app, "GET", "/paid").await;

        let logged = lines.lock().unwrap().join("\n");
        assert!(
            logged.contains(
                "PERF0005  Full scan of `orders` for a filter on `status`: no index serves it"
            ),
            "{engine:?}\n{logged}"
        );
        assert!(
            logged.contains("fix: Add `#[index(status)]` to `Order` (crates/balise/tests/perf.rs:"),
            "{engine:?}\n{logged}"
        );
        // Information, not a warning: the request does not name it; the sort has its index.
        assert_eq!(
            logged.matches("PERF0005  ").count(),
            1,
            "{engine:?}\n{logged}"
        );
        assert!(!logged.contains("warning"), "{engine:?}\n{logged}");
    }
}

/// A task that commits after each batch of an import is not a write in a loop, and holds the
/// event loop no longer than a batch.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_importing_in_batches_with_commits_raises_no_finding() {
    use std::sync::atomic::Ordering;
    let _one = ONE.lock().await;
    for (engine, url) in databases("import") {
        let lines = logs();
        let db = test_database(engine, &url).await.unwrap();
        twenty_orders(db).await;
        orders::IMPORTED.store(false, Ordering::SeqCst);
        call(&server(), "POST", "/import").await;
        for _ in 0..200 {
            if orders::IMPORTED.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(
            orders::IMPORTED.load(Ordering::SeqCst),
            "{engine:?}: the task did not end"
        );
        assert_eq!(
            Order::query().count(db).await.unwrap(),
            20 + 120,
            "{engine:?}"
        );
        let logged = lines.lock().unwrap().join("\n");
        assert!(!logged.contains("PERF0004"), "{engine:?}\n{logged}");
        assert!(!logged.contains("PERF0002"), "{engine:?}\n{logged}");
    }
}

/// A large body already there, as in a test, is parsed a chunk at a time: the time is never
/// one step of the handler that holds the event loop.
#[tokio::test(flavor = "multi_thread")]
async fn a_large_upload_does_not_hold_the_event_loop() {
    let _one = ONE.lock().await;
    let lines = logs();
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.resize(6 * 1024 * 1024, 7);
    let mut body =
        b"--XyZ\r\nContent-Disposition: form-data; name=\"photo\"; filename=\"a.png\"\r\n\r\n"
            .to_vec();
    body.extend_from_slice(&png);
    body.extend_from_slice(b"\r\n--XyZ--\r\n");
    let call = Call {
        method: "POST".to_string(),
        path: "/api/photos".to_string(),
        query: String::new(),
        headers: vec![(
            "content-type".to_string(),
            "multipart/form-data; boundary=XyZ".to_string(),
        )],
        body: CallBody::Bytes(body),
    };
    let response = balise_engine::answer(server(), call, false).await;
    assert_eq!(response.status, 413);
    let logged = lines.lock().unwrap().join("\n");
    assert!(!logged.contains("PERF0002"), "{logged}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_after_its_cursor_reads_the_index_from_there() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("cursor") {
        let lines = logs();
        let db = test_database(engine, &url).await.unwrap();
        twenty_orders(db).await;
        call(&server(), "GET", "/pages").await;

        // The cursor's condition starts the read of `(created_at, id)`: not a full scan.
        let logged = lines.lock().unwrap().join("\n");
        assert!(!logged.contains("PERF0005"), "{engine:?}\n{logged}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transaction_that_waits_without_a_query_is_reported() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("quiet") {
        let lines = logs();
        let db = test_database(engine, &url).await.unwrap();
        twenty_orders(db).await;
        let app = server();
        call(&app, "POST", "/slow-first").await;
        call(&app, "POST", "/slow").await;

        let logged = lines.lock().unwrap().join("\n");
        assert!(
            logged.contains("(orders::slow_first returned 204 in ")
                && !logged.contains("slow_first, request"),
            "{engine:?}\n{logged}"
        );
        assert!(
            logged.contains("; warning PERF0006)"),
            "{engine:?}\n{logged}"
        );
        if engine == Engine::Sqlite {
            assert!(
                logged.contains("PERF0006  The transaction of this request stayed open ")
                    && logged.contains(&format!(
                        " without a query, between lines {} and {} of crates/balise/tests/perf.rs",
                        orders::WAIT_LINE,
                        orders::WAIT_LINE + 2
                    )),
                "{logged}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_scan_is_ranked_by_the_size_its_table_declares() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("sized") {
        let lines = logs();
        test_database(engine, &url).await.unwrap();
        let app = server();
        call(&app, "GET", "/sized").await;

        let logged = lines.lock().unwrap().join("\n");
        assert!(!logged.contains("of `countries`"), "{engine:?}\n{logged}");
        assert!(
            logged.contains("WARN  PERF0005  Full scan of `visits` for a filter on `path`")
                && logged.contains("; warning PERF0005)"),
            "{engine:?}\n{logged}"
        );
        assert!(!logged.contains("declare its size instead"), "{logged}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_cannot_use_the_requests_db() {
    let _one = ONE.lock().await;
    let (engine, url) = databases("captured").remove(0);
    let _lines = logs();
    test_database(engine, &url).await.unwrap();
    call(&server(), "POST", "/captured").await;
    for _ in 0..200 {
        if let Some(refused) = orders::REFUSED.lock().unwrap().take() {
            assert_eq!(refused, "DB0022");
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("the task did not answer");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_accepted_finding_is_not_reported() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("accepted") {
        let lines = logs();
        let db = test_database(engine, &url).await.unwrap();
        twenty_orders(db).await;
        let app = server();
        call(&app, "GET", "/accepted").await;

        let logged = lines.lock().unwrap().join("\n");
        assert!(
            logged.contains("(orders::accepted returned 204 in "),
            "{engine:?}\n{logged}"
        );
        assert!(!logged.contains("PERF0001"), "{engine:?}\n{logged}");
        assert!(!logged.contains("PERF0005"), "{engine:?}\n{logged}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_step_held_inside_balise_names_the_call_and_its_line() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("held-by-balise") {
        let lines = logs();
        let db = test_database(engine, &url).await.unwrap();
        twenty_orders(db).await;
        call(&server(), "POST", "/held-by-balise").await;

        let logged = lines.lock().unwrap().join("\n");
        assert!(
            logged.contains("inside Balise (`Order::create_many`)"),
            "{engine:?}\n{logged}"
        );
        let at = format!("crates/balise/tests/perf.rs:{}", orders::HELD_LINE);
        assert!(logged.contains(&at), "{engine:?} {at}\n{logged}");
        assert!(logged.contains("warning PERF0012"), "{engine:?}\n{logged}");
        assert!(!logged.contains("PERF0002"), "{engine:?}\n{logged}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_step_held_by_the_app_is_not_blamed_on_balise() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("held-by-app") {
        let lines = logs();
        let db = test_database(engine, &url).await.unwrap();
        twenty_orders(db).await;
        let app = server();
        for path in ["/held-by-app", "/held-in-arguments"] {
            lines.lock().unwrap().clear();
            call(&app, "POST", path).await;

            let logged = lines.lock().unwrap().join("\n");
            assert!(logged.contains("PERF0002"), "{engine:?} {path}\n{logged}");
            assert!(!logged.contains("PERF0012"), "{engine:?} {path}\n{logged}");
        }
    }
}

/// Writing the answer has no line of its own: the handler's is given.
#[tokio::test(flavor = "multi_thread")]
async fn a_step_held_writing_the_answer_names_the_handler() {
    let _one = ONE.lock().await;
    let lines = logs();
    call(&server(), "GET", "/held-answering").await;

    let logged = lines.lock().unwrap().join("\n");
    assert!(
        logged.contains("inside Balise (serializing the response)"),
        "{logged}"
    );
    let at = format!("crates/balise/tests/perf.rs:{}", orders::ANSWERED_LINE);
    assert!(logged.contains(&at), "{at}\n{logged}");
}
