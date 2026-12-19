//! Sessions through the app: started in a cookie sent once the request succeeds, rotated
//! at each sign-in, ended by sign-out, revocation, or time, with the subscriptions of their
//! connections; and requests of other sites refused. On SQLite, and on PostgreSQL when
//! `BALISE_TEST_POSTGRES` holds the URL of a database the tests may empty.

mod common;

use std::sync::Arc;
use std::time::Duration;

use balise::__private::SessionUser;
use balise::__private::orm::{Engine, test_database};
use balise::__private::routes;
use balise::prelude::*;
use balise_core::config::{Config, Environment};
use balise_core::handler::Response;
use balise_core::router::Router;
use balise_engine::{Call, CallBody, Server};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

#[derive(Output)]
struct Me {
    user: Option<String>,
}

#[derive(AppError)]
enum SignInError {
    #[error(
        status = 409,
        code = "SGN0001",
        message = "Signed in, then refused",
        fix = "Nothing: the test wants it."
    )]
    Refused,
}

#[post("/sign-in/{user}")]
async fn sign_in(user: Path<String>, sessions: Sessions) -> Result<NoContent> {
    sessions.sign_in(&user.to_string()).await?;
    Ok(NoContent)
}

/// Starts a session, then fails: the session is rolled back, and its cookie never sent.
#[post("/sign-in-failing/{user}")]
async fn sign_in_failing(user: Path<String>, sessions: Sessions) -> Result<NoContent> {
    sessions.sign_in(&user.to_string()).await?;
    Err(SignInError::Refused.into())
}

#[post("/sign-out")]
async fn sign_out(sessions: Sessions) -> Result<NoContent> {
    sessions.sign_out().await?;
    Ok(NoContent)
}

#[post("/revoke/{user}")]
async fn revoke(user: Path<String>, sessions: Sessions) -> Result<NoContent> {
    sessions.revoke_all(&user.to_string()).await?;
    Ok(NoContent)
}

#[get("/me")]
async fn me(user: SessionUser) -> Result<Me> {
    Ok(Me { user: user.0 })
}

#[post("/orders")]
async fn order() -> Result<NoContent> {
    Ok(NoContent)
}

#[channel("/live")]
async fn live() -> Result<Channel<Me>> {
    Ok(Channel::open())
}

/// The databases to run on: a fresh SQLite file, and PostgreSQL when given.
fn databases(test: &str) -> Vec<(Engine, String)> {
    let path = common::temp_sqlite(&format!("sessions-{test}"));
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

fn server(config: Config) -> Arc<Server> {
    let router = Router::build(routes(), &config.api_base()).unwrap();
    Arc::new(Server::new(router, &config))
}

/// An app whose `session.cache` and other settings of the module are `settings`.
fn server_with(settings: &[(&'static str, &str)]) -> Arc<Server> {
    let mut config = Config::defaults(Environment::Test);
    for (key, value) in settings {
        config.set_module(key, value.to_string());
    }
    server(config)
}

async fn call(
    server: &Arc<Server>,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> Response {
    let call = Call {
        method: method.to_string(),
        path: format!("/api{path}"),
        query: String::new(),
        headers: headers
            .iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect(),
        body: CallBody::Bytes(Vec::new()),
    };
    balise_engine::answer(server.clone(), call, false).await
}

/// The cookie a response sets, as `Set-Cookie` writes it.
fn set_cookie(response: &Response) -> Option<&str> {
    response
        .headers
        .iter()
        .find(|(name, _)| *name == "set-cookie")
        .map(|(_, value)| value.as_str())
}

/// The `Cookie` header that sends back what a response set.
fn cookie_of(response: &Response) -> String {
    let set = set_cookie(response).expect("a cookie");
    set.split(';').next().unwrap().to_string()
}

async fn user_of(server: &Arc<Server>, cookie: &str) -> Option<String> {
    let response = call(server, "GET", "/me", &[("cookie", cookie)]).await;
    assert_eq!(response.status, 200);
    let body = String::from_utf8(response.body).unwrap();
    body.split("\"user\":\"")
        .nth(1)
        .map(|rest| rest.split('"').next().unwrap().to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_is_started_rotated_and_ended() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("lifecycle") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server(Config::defaults(Environment::Test));

        let first = call(&app, "POST", "/sign-in/user_1", &[]).await;
        assert_eq!(first.status, 204, "{engine:?}");
        let set = set_cookie(&first).unwrap();
        let token = set.strip_prefix("balise_session=").unwrap();
        assert_eq!(token.find(';'), Some(64), "{set}");
        assert!(
            set.ends_with("; Path=/; Max-Age=2592000; HttpOnly; SameSite=Lax"),
            "{set}"
        );
        let a = cookie_of(&first);
        assert_eq!(user_of(&app, &a).await.as_deref(), Some("user_1"));
        assert_eq!(user_of(&app, "balise_session=nothing").await, None);

        // A sign-in ends the session the request came with.
        let second = call(&app, "POST", "/sign-in/user_2", &[("cookie", &a)]).await;
        let b = cookie_of(&second);
        assert_ne!(a, b);
        assert_eq!(user_of(&app, &a).await, None);
        assert_eq!(user_of(&app, &b).await.as_deref(), Some("user_2"));

        // A request that fails starts nothing.
        let failed = call(&app, "POST", "/sign-in-failing/user_3", &[]).await;
        assert_eq!(failed.status, 409);
        assert_eq!(set_cookie(&failed), None);
        let count = |user: &'static str| async move {
            db.sql::<Count>(
                "SELECT COUNT(*) AS n FROM balise_sessions WHERE user_id = $1",
                (user.to_string(),),
            )
            .await
            .unwrap()[0]
                .n
        };
        assert_eq!(count("user_3").await, 0);

        let out = call(&app, "POST", "/sign-out", &[("cookie", &b)]).await;
        assert_eq!(out.status, 204);
        assert!(
            set_cookie(&out)
                .unwrap()
                .starts_with("balise_session=; Path=/; Max-Age=0")
        );
        assert_eq!(user_of(&app, &b).await, None);

        // Revoked: every session of the user, on every device.
        let c = cookie_of(&call(&app, "POST", "/sign-in/user_1", &[]).await);
        let d = cookie_of(&call(&app, "POST", "/sign-in/user_1", &[]).await);
        let other = cookie_of(&call(&app, "POST", "/sign-in/user_4", &[]).await);
        assert_eq!(call(&app, "POST", "/revoke/user_1", &[]).await.status, 204);
        assert_eq!(user_of(&app, &c).await, None);
        assert_eq!(user_of(&app, &d).await, None);
        assert_eq!(user_of(&app, &other).await.as_deref(), Some("user_4"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_ends_after_its_idle_time_and_its_lifetime() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("time") {
        let db = test_database(engine, &url).await.unwrap();
        // Times are rewritten in the database: nothing may be kept in memory.
        let app = server_with(&[("session.cache", "0")]);
        let set_back = |column: &'static str, by: Duration| async move {
            let sql = match column {
                "last_seen_at" => "UPDATE balise_sessions SET last_seen_at = $1",
                _ => "UPDATE balise_sessions SET created_at = $1",
            };
            db.execute(sql, (DateTime::now() - by,)).await.unwrap();
        };

        // Used now and then, its last request is written once an hour.
        let a = cookie_of(&call(&app, "POST", "/sign-in/user_1", &[]).await);
        set_back("last_seen_at", Duration::from_secs(2 * 3600)).await;
        assert_eq!(user_of(&app, &a).await.as_deref(), Some("user_1"));
        let seen: Vec<Seen> = db
            .sql("SELECT last_seen_at FROM balise_sessions", ())
            .await
            .unwrap();
        assert!(
            seen[0].last_seen_at > DateTime::now() - Duration::from_secs(60),
            "{engine:?}"
        );

        set_back("last_seen_at", Duration::from_secs(8 * 24 * 3600)).await;
        assert_eq!(user_of(&app, &a).await, None, "7 days without a request");
        let left: Vec<Seen> = db
            .sql("SELECT last_seen_at FROM balise_sessions", ())
            .await
            .unwrap();
        assert!(left.is_empty(), "an ended session goes");

        let b = cookie_of(&call(&app, "POST", "/sign-in/user_1", &[]).await);
        set_back("created_at", Duration::from_secs(31 * 24 * 3600)).await;
        assert_eq!(user_of(&app, &b).await, None, "30 days after it started");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn production_cookies_are_secure_and_kept_to_their_host() {
    let _one = ONE.lock().await;
    let (engine, url) = databases("production").remove(0);
    test_database(engine, &url).await.unwrap();
    let app = server(Config::defaults(Environment::Prod));
    let response = call(&app, "POST", "/sign-in/user_1", &[]).await;
    let set = set_cookie(&response).unwrap();
    assert!(set.starts_with("__Host-balise_session="), "{set}");
    assert!(set.ends_with("; HttpOnly; SameSite=Lax; Secure"), "{set}");
    let cookie = cookie_of(&response);
    assert_eq!(user_of(&app, &cookie).await.as_deref(), Some("user_1"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_of_another_site_cannot_change_data() {
    let mut config = Config::defaults(Environment::Test);
    config.security.trusted_origins = vec!["https://admin.example.com".into()];
    let app = server(config);
    let cross = [
        ("sec-fetch-site", "cross-site"),
        ("origin", "https://evil.test"),
    ];
    let refused = call(&app, "POST", "/orders", &cross).await;
    assert_eq!(refused.status, 403);
    let body = String::from_utf8(refused.body).unwrap();
    assert!(
        body.contains(r#""code":"SEC0001","message":"`POST /api/orders` was sent by a page of another site, `https://evil.test`: refused""#),
        "{body}"
    );
    // Reading is not changing.
    assert_eq!(call(&app, "GET", "/me", &cross).await.status, 200);
    for allowed in [
        vec![("sec-fetch-site", "same-origin")],
        vec![
            ("sec-fetch-site", "same-site"),
            ("origin", "https://admin.example.com"),
        ],
        vec![("origin", "http://app.test"), ("host", "app.test")],
        // curl, another server.
        vec![],
    ] {
        assert_eq!(
            call(&app, "POST", "/orders", &allowed).await.status,
            204,
            "{allowed:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_subscriptions_of_a_session_close_when_it_ends() {
    let _one = ONE.lock().await;
    let (engine, url) = databases("subscriptions").remove(0);
    test_database(engine, &url).await.unwrap();
    let app = server(Config::defaults(Environment::Test));
    let cookie = cookie_of(&call(&app, "POST", "/sign-in/user_1", &[]).await);

    let listener = balise_engine::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(balise_engine::serve(
        listener,
        app.clone(),
        std::future::pending(),
    ));
    let mut stream = TcpStream::connect(address).await.unwrap();
    let raw =
        format!("GET /api/_channels?c=/live HTTP/1.1\r\nHost: test\r\nCookie: {cookie}\r\n\r\n");
    stream.write_all(raw.as_bytes()).await.unwrap();
    let mut live = BufReader::new(stream);
    let mut next = async || loop {
        let mut line = String::new();
        let read = tokio::time::timeout(Duration::from_secs(2), live.read_line(&mut line));
        read.await.expect("a frame").unwrap();
        if let Some(data) = line.trim_end().strip_prefix("data: ") {
            return data.to_string();
        }
    };
    assert_eq!(next().await, r#"{"channel":"/live","subscribed":true}"#);
    assert_eq!(call(&app, "POST", "/revoke/user_1", &[]).await.status, 204);
    assert!(
        next().await.starts_with(r#"{"closed":{"code":"RT0006""#),
        "the connection of the session revoked"
    );
}

#[derive(Row)]
struct Count {
    n: i64,
}

#[derive(Row)]
struct Seen {
    last_seen_at: DateTime,
}

/// The row of every session, removed behind the app's back: what a request that still sees
/// its user was answered from memory.
async fn delete_rows(db: Db) {
    db.execute("DELETE FROM balise_sessions", ()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_read_lately_is_answered_without_a_query() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("cached") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server_with(&[("session.cache", "1h")]);
        let a = cookie_of(&call(&app, "POST", "/sign-in/user_1", &[]).await);
        assert_eq!(user_of(&app, &a).await.as_deref(), Some("user_1"));
        delete_rows(db).await;
        assert_eq!(
            user_of(&app, &a).await.as_deref(),
            Some("user_1"),
            "{engine:?}"
        );

        // Off, every request reads the database.
        let app = server_with(&[("session.cache", "0")]);
        let b = cookie_of(&call(&app, "POST", "/sign-in/user_2", &[]).await);
        assert_eq!(user_of(&app, &b).await.as_deref(), Some("user_2"));
        delete_rows(db).await;
        assert_eq!(user_of(&app, &b).await, None, "{engine:?}");
        // A session unknown to the database is not kept either.
        assert_eq!(user_of(&app, &a).await, None, "{engine:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_or_revocation_counts_at_once_with_the_cache_on() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("cached-revoked") {
        test_database(engine, &url).await.unwrap();
        let app = server_with(&[("session.cache", "1h")]);
        let a = cookie_of(&call(&app, "POST", "/sign-in/user_1", &[]).await);
        let b = cookie_of(&call(&app, "POST", "/sign-in/user_1", &[]).await);
        let other = cookie_of(&call(&app, "POST", "/sign-in/user_2", &[]).await);
        for cookie in [&a, &b, &other] {
            assert!(user_of(&app, cookie).await.is_some());
        }
        call(&app, "POST", "/sign-out", &[("cookie", &a)]).await;
        assert_eq!(user_of(&app, &a).await, None, "{engine:?}");
        assert!(user_of(&app, &b).await.is_some());
        call(&app, "POST", "/revoke/user_1", &[]).await;
        assert_eq!(user_of(&app, &b).await, None, "{engine:?}");
        assert_eq!(user_of(&app, &other).await.as_deref(), Some("user_2"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_or_idle_session_is_refused_from_the_cache() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("cached-expired") {
        let db = test_database(engine, &url).await.unwrap();
        for setting in ["session.idle", "session.lifetime"] {
            let app = server_with(&[("session.cache", "1h"), (setting, "300ms")]);
            let a = cookie_of(&call(&app, "POST", "/sign-in/user_1", &[]).await);
            assert_eq!(user_of(&app, &a).await.as_deref(), Some("user_1"));
            tokio::time::sleep(Duration::from_millis(1000)).await;
            assert_eq!(user_of(&app, &a).await, None, "{engine:?} {setting}");
            let left: Vec<Seen> = db
                .sql("SELECT last_seen_at FROM balise_sessions", ())
                .await
                .unwrap();
            assert!(left.is_empty(), "an ended session goes");
        }
    }
}

#[test]
fn production_config_checks_refuse_http_app_url_outside_localhost() {
    let check_codes = |environment: Environment, url: Option<&str>| -> Vec<&'static str> {
        let mut config = Config::defaults(environment);
        if let Some(url) = url {
            config.set_module("app.url", url.into());
        }
        balise_core::registry::config_checks()
            .iter()
            .flat_map(|check| check(&config))
            .filter_map(|need| need.event.code.map(|code| code.code()))
            .collect()
    };

    assert!(
        check_codes(Environment::Prod, Some("http://cada.test.localhost:18080"))
            .contains(&"AUTH0007")
    );
    assert!(
        !check_codes(Environment::Prod, Some("https://cada.test.localhost:18443"))
            .contains(&"AUTH0007")
    );
    assert!(!check_codes(Environment::Prod, Some("http://localhost:8080")).contains(&"AUTH0007"));
    assert!(!check_codes(Environment::Prod, None).contains(&"AUTH0007"));
    assert!(
        !check_codes(Environment::Dev, Some("http://cada.test.localhost:18080"))
            .contains(&"AUTH0007")
    );
    assert!(
        !check_codes(Environment::Test, Some("http://cada.test.localhost:18080"))
            .contains(&"AUTH0007")
    );
}
