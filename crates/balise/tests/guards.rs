//! The signed-in user end to end: rows owned by users, created with `user.owner()` and read
//! with `owned_by(&user)`, another user's row a `404` whose log says why; a channel for
//! signed-in users; and guards, run before every route of their module and of the modules
//! under it, in the description of each. On SQLite, and on PostgreSQL when
//! `BALISE_TEST_POSTGRES` holds the URL of a database the tests may empty.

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
use balise_realtime::Frame;

mod users {
    use balise::prelude::*;

    #[auth::user]
    #[derive(Model)]
    #[model(public)]
    pub struct User {
        pub id: UserId,
        #[field(unique, length(min = 3, max = 32))]
        pub username: String,
        pub password_hash: String,
        pub admin: bool,
        pub created_at: DateTime,
        pub updated_at: DateTime,
    }
}

mod orders {
    use balise::prelude::*;

    use crate::users::{CurrentUser, User};

    #[derive(Model)]
    #[model(owned_by = User)]
    pub struct Order {
        pub id: OrderId,
        pub user: BelongsTo<User>,
        pub quantity: u32,
        pub created_at: DateTime,
        pub updated_at: DateTime,
    }

    #[derive(Output)]
    #[output(from = Order)]
    pub struct OrderView {
        pub id: OrderId,
        pub quantity: u32,
    }

    #[post("/orders")]
    async fn create(user: CurrentUser, db: Db) -> Result<Created<OrderView>> {
        let order = Order::create(
            db,
            NewOrder {
                user: user.owner(),
                quantity: 2,
            },
        )
        .await?;
        Ok(Created(order.into()))
    }

    #[get("/orders/{id}")]
    async fn get(id: Path<OrderId>, user: CurrentUser, db: Db) -> Result<OrderView> {
        Ok(Order::owned_by(&user).get(db, id).await?.into())
    }

    #[channel("/orders/live")]
    async fn live(user: CurrentUser) -> Result<Channel<OrderView>> {
        let _ = user;
        Ok(Channel::open())
    }
}

mod admin {
    use balise::prelude::*;

    use crate::users::{CurrentUser, User};

    #[derive(AppError)]
    pub enum AdminError {
        #[error(
            status = 403,
            code = "ADM0001",
            message = "For administrators only",
            fix = "Sign in as an administrator."
        )]
        NotAdmin,
    }

    #[balise::guard]
    async fn admins_only(user: CurrentUser, db: Db) -> Result<()> {
        match User::get(db, user.id).await?.admin {
            true => Ok(()),
            false => Err(AdminError::NotAdmin.into()),
        }
    }

    #[get("/admin/stats")]
    async fn stats() -> Result<NoContent> {
        Ok(NoContent)
    }

    pub mod reports {
        use balise::prelude::*;

        #[get("/admin/reports")]
        async fn reports() -> Result<NoContent> {
            Ok(NoContent)
        }
    }
}

use orders::OrderView;
use users::{NewUser, User};

fn databases(test: &str) -> Vec<(Engine, String)> {
    let path = std::env::temp_dir().join(format!("balise-guards-{test}.sqlite3"));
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

/// One test at a time: they share the database of `Db`, and the settings.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn server() -> Arc<Server> {
    let config = Config::defaults(Environment::Test);
    let router = Router::build(routes(), &config.api_base()).unwrap();
    Arc::new(Server::new(router, &config))
}

async fn call(server: &Arc<Server>, method: &str, path: &str, cookie: &str) -> Response {
    let mut headers = vec![("content-type".to_string(), "application/json".to_string())];
    if !cookie.is_empty() {
        headers.push(("cookie".to_string(), cookie.to_string()));
    }
    let call = Call {
        method: method.to_string(),
        path: format!("/api{path}"),
        query: String::new(),
        headers,
        body: CallBody::Bytes(b"{}".to_vec()),
    };
    balise_engine::answer(server.clone(), call, false).await
}

/// The code of an error response, from its body.
fn code(response: &Response) -> String {
    let body = String::from_utf8_lossy(&response.body);
    body.split(r#""code":""#)
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_default()
        .to_string()
}

/// What the app logs, kept in memory.
fn logs() -> Arc<Mutex<Vec<String>>> {
    let lines = Arc::new(Mutex::new(Vec::new()));
    log::install(Logger {
        format: Format::Text,
        min_level: Level::Info,
        color: false,
        sink: Sink::Memory(lines.clone()),
    });
    lines
}

/// A user, and the cookie of a session of theirs.
async fn signed_in(db: Db, username: &str, admin: bool) -> (User, String) {
    let user = User::create(
        db,
        NewUser {
            username: username.into(),
            password_hash: String::new(),
            admin,
        },
    )
    .await
    .unwrap();
    let (name, token) = balise_auth::test_session(db, &user.id).await.unwrap();
    (user, format!("{name}={token}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_user_reads_their_rows_only() {
    let _one = ONE.lock().await;
    let lines = logs();
    for (engine, url) in databases("owned") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server();
        let (ann, ann_cookie) = signed_in(db, "ann", false).await;
        let (_, bob_cookie) = signed_in(db, "bob", false).await;

        let created = call(&app, "POST", "/orders", &ann_cookie).await;
        assert_eq!(created.status, 201, "{engine:?}");
        let order: OrderView = balise_core::wire::ReadJson::read_json(
            balise_core::json::parse(&created.body).unwrap(),
        )
        .unwrap();
        let path = format!("/orders/{}", order.id);
        assert_eq!(call(&app, "GET", &path, &ann_cookie).await.status, 200);

        // Bob's request finds nothing, as if it did not exist; the log says why.
        let theirs = call(&app, "GET", &path, &bob_cookie).await;
        assert_eq!((theirs.status, code(&theirs).as_str()), (404, "DB0042"));
        assert!(!String::from_utf8_lossy(&theirs.body).contains("another user"));
        let missing = format!("/orders/{}", balise::Id::<orders::Order>::new());
        let none = call(&app, "GET", &missing, &ann_cookie).await;
        assert_eq!(none.status, 404);
        let logged = lines.lock().unwrap().join("\n");
        let theirs = format!("No Order with id {} for ", order.id);
        assert!(
            logged.contains(&theirs) && logged.contains(": it belongs to another user"),
            "{logged}"
        );
        assert!(
            logged.contains(&format!("for {}: there is none", ann.id)),
            "{logged}"
        );

        // Signed out, nothing is read: before the handler runs.
        let anonymous = call(&app, "GET", &path, "").await;
        assert_eq!(
            (anonymous.status, code(&anonymous).as_str()),
            (401, "AUTH0004")
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_channel_is_for_signed_in_users() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("channel") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server();
        let (_, cookie) = signed_in(db, "ann", false).await;
        let subscribe = |cookie: String| {
            let app = app.clone();
            async move {
                let headers = vec![("cookie".to_string(), cookie)];
                let (session, mut frames) =
                    balise_engine::subscribe_test(app, "/orders/live", &headers).await;
                let first = frames.recv().await;
                (session, first)
            }
        };
        let (_session, first) = subscribe(cookie).await;
        assert!(
            matches!(first, Some(Frame::Subscribed { .. })),
            "{engine:?}: {first:?}"
        );
        let (_session, first) = subscribe(String::new()).await;
        assert!(
            matches!(&first, Some(Frame::Refused { status: 401, error, .. }) if error.contains("AUTH0004")),
            "{first:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guard_runs_before_every_route_of_its_module() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("guard") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server();
        let (_, admin) = signed_in(db, "ann", true).await;
        let (_, user) = signed_in(db, "bob", false).await;
        for path in ["/admin/stats", "/admin/reports"] {
            assert_eq!(
                call(&app, "GET", path, &admin).await.status,
                204,
                "{engine:?}"
            );
            let refused = call(&app, "GET", path, &user).await;
            assert_eq!(
                (refused.status, code(&refused).as_str()),
                (403, "ADM0001"),
                "{path}"
            );
            let anonymous = call(&app, "GET", path, "").await;
            assert_eq!(
                (anonymous.status, code(&anonymous).as_str()),
                (401, "AUTH0004")
            );
        }
        // Routes of other modules do not have it.
        let (_, cookie) = signed_in(db, "cid", false).await;
        assert_eq!(call(&app, "POST", "/orders", &cookie).await.status, 201);
    }
}

#[test]
fn a_route_is_described_with_its_guards() {
    let route = routes()
        .iter()
        .find(|route| route.function == "reports")
        .unwrap();
    let mut types = balise_core::describe::Types::default();
    let described = balise_core::describe::route(route, &mut types).unwrap();
    assert_eq!(described.guards, ["admin::admins_only"]);
    let params: Vec<&str> = described.params.iter().map(|p| p.name.as_str()).collect();
    assert!(params.contains(&"CurrentUser"), "{params:?}");
    let codes: Vec<&str> = described.errors.iter().map(|e| e.code.code()).collect();
    for code in ["AUTH0004", "ADM0001"] {
        assert!(codes.contains(&code), "{codes:?}");
    }
    let orders = routes().iter().find(|r| r.function == "create").unwrap();
    let described = balise_core::describe::route(orders, &mut types).unwrap();
    assert!(described.guards.is_empty());
}
