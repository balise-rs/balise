//! Sign-in through the app's user model: by email, once it is confirmed, or by username; the
//! same answer whether the account exists or not; failures counted per identifier, a device
//! that signed in before keeping its own count; and the signed-in user of later requests. On
//! SQLite, and on PostgreSQL when `BALISE_TEST_POSTGRES` holds the URL of a database the
//! tests may empty.

use std::sync::Arc;

use balise::__private::orm::{Engine, test_database};
use balise::__private::routes;
use balise::prelude::*;
use balise_core::config::{Config, Environment};
use balise_core::handler::Response;
use balise_core::router::Router;
use balise_engine::{Call, CallBody, Server};

mod by_email {
    use balise::prelude::*;

    #[auth::user]
    #[derive(Model)]
    #[model(public)]
    pub struct User {
        pub id: UserId,
        #[field(unique, email, length(max = 254))]
        pub email: String,
        pub password_hash: String,
        pub confirmed_at: Option<DateTime>,
        pub created_at: DateTime,
        pub updated_at: DateTime,
    }
}

mod by_username {
    use balise::prelude::*;

    #[derive(Model)]
    #[model(public)]
    #[auth::user]
    pub struct Member {
        pub id: MemberId,
        #[field(unique, length(min = 3, max = 32))]
        pub username: String,
        pub password_hash: String,
        pub created_at: DateTime,
        pub updated_at: DateTime,
    }
}

use by_email::{NewUser, User, UserId};
use by_username::{Member, NewMember};

#[derive(Input)]
struct SignIn {
    identifier: String,
    password: String,
}

#[derive(Output)]
struct Me {
    id: String,
}

#[post("/users/sign-in")]
async fn sign_in(db: Db, sessions: Sessions, body: Body<SignIn>) -> Result<NoContent> {
    let user = User::authenticate(db, &body.identifier, &body.password).await?;
    sessions.sign_in(&user.id).await?;
    Ok(NoContent)
}

#[get("/users/me")]
async fn me(user: by_email::CurrentUser) -> Result<Me> {
    Ok(Me {
        id: user.id.to_string(),
    })
}

// The same answer whatever the place of `CurrentUser` in the signature.
#[get("/users/things/{id}")]
async fn thing_user_last(id: Path<u32>, user: by_email::CurrentUser) -> Result<Me> {
    Ok(Me {
        id: format!("{id} {}", user.id),
    })
}

#[get("/users/others/{id}")]
async fn thing_user_first(user: by_email::CurrentUser, id: Path<u32>) -> Result<Me> {
    Ok(Me {
        id: format!("{id} {}", user.id),
    })
}

#[get("/users/filtered")]
async fn filtered(filters: Query<SignIn>, user: by_email::CurrentUser) -> Result<Me> {
    Ok(Me {
        id: format!("{} {}", filters.identifier, user.id),
    })
}

#[post("/users/things/{id}")]
async fn thing_update(
    id: Path<u32>,
    input: Body<SignIn>,
    user: by_email::CurrentUser,
) -> Result<Me> {
    Ok(Me {
        id: format!("{id} {} {}", input.identifier, user.id),
    })
}

#[post("/members/sign-in")]
async fn member_sign_in(db: Db, sessions: Sessions, body: Body<SignIn>) -> Result<NoContent> {
    let member = Member::authenticate(db, &body.identifier, &body.password).await?;
    sessions.sign_in(&member.id).await?;
    Ok(NoContent)
}

#[get("/members/me")]
async fn member_me(member: by_username::CurrentUser) -> Result<Me> {
    Ok(Me {
        id: member.id.to_string(),
    })
}

/// The databases to run on: a fresh SQLite file, and PostgreSQL when given.
fn databases(test: &str) -> Vec<(Engine, String)> {
    let path = std::env::temp_dir().join(format!("balise-sign-in-{test}.sqlite3"));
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

fn server(config: Config) -> Arc<Server> {
    let router = Router::build(routes(), &config.api_base()).unwrap();
    Arc::new(Server::new(router, &config))
}

async fn call(
    server: &Arc<Server>,
    method: &str,
    path: &str,
    cookie: &str,
    body: &str,
) -> Response {
    let mut headers = vec![("content-type".to_string(), "application/json".to_string())];
    if !cookie.is_empty() {
        headers.push(("cookie".to_string(), cookie.to_string()));
    }
    let call = Call {
        method: method.to_string(),
        path: format!("/api{path}"),
        query: String::new(),
        headers,
        body: CallBody::Bytes(body.as_bytes().to_vec()),
    };
    balise_engine::answer(server.clone(), call, false).await
}

async fn sign_in_as(
    server: &Arc<Server>,
    path: &str,
    cookie: &str,
    identifier: &str,
    password: &str,
) -> Response {
    let body = format!(r#"{{"identifier":"{identifier}","password":"{password}"}}"#);
    call(server, "POST", path, cookie, &body).await
}

/// The `Cookie` header that sends back the cookies a response set, after `kept`.
fn cookies_of(response: &Response, kept: &str) -> String {
    let set = response
        .headers
        .iter()
        .filter(|(name, _)| *name == "set-cookie")
        .map(|(_, value)| value.split(';').next().unwrap().to_string());
    let mut cookies: Vec<String> = kept
        .split("; ")
        .filter(|c| !c.is_empty())
        .map(str::to_string)
        .collect();
    for cookie in set {
        let name = cookie.split('=').next().unwrap().to_string();
        cookies.retain(|c| !c.starts_with(&format!("{name}=")));
        cookies.push(cookie);
    }
    cookies.join("; ")
}

/// The error of a response, without its request id.
fn error_of(response: &Response) -> String {
    let body = String::from_utf8(response.body.clone()).unwrap();
    body.split(r#","request_id""#).next().unwrap().to_string()
}

async fn new_user(db: Db, email: &str, password: &str, confirmed: bool) -> User {
    User::create(
        db,
        NewUser {
            email: email.to_string(),
            password_hash: balise::auth::hash_password(password).await.unwrap(),
            confirmed_at: confirmed.then(DateTime::now),
        },
    )
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_user_signs_in_by_email_once_confirmed() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("email") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server(Config::defaults(Environment::Test));
        let ann = new_user(db, "ann@example.com", "correct horse", true).await;
        new_user(db, "bob@example.com", "battery staple", false).await;

        let wrong = sign_in_as(&app, "/users/sign-in", "", "ann@example.com", "wrong").await;
        assert_eq!(wrong.status, 401, "{engine:?}");
        let nobody = sign_in_as(&app, "/users/sign-in", "", "eve@example.com", "wrong").await;
        assert_eq!(nobody.status, 401);
        assert_eq!(
            error_of(&wrong),
            error_of(&nobody),
            "nothing tells them apart"
        );
        assert!(error_of(&wrong).contains("AUTH0001"));

        let unconfirmed = sign_in_as(
            &app,
            "/users/sign-in",
            "",
            "bob@example.com",
            "battery staple",
        )
        .await;
        assert_eq!(unconfirmed.status, 403);
        assert!(error_of(&unconfirmed).contains("AUTH0002"));

        let me = call(&app, "GET", "/users/me", "", "").await;
        assert_eq!(me.status, 401);
        assert!(error_of(&me).contains("AUTH0004"));

        // Compared as sign-up writes it.
        let signed_in = sign_in_as(
            &app,
            "/users/sign-in",
            "",
            " Ann@Example.com ",
            "correct horse",
        )
        .await;
        assert_eq!(signed_in.status, 204, "{}", error_of(&signed_in));
        let cookie = cookies_of(&signed_in, "");
        assert!(cookie.contains("balise_session="), "{cookie}");
        assert!(cookie.contains("balise_device="), "{cookie}");
        let me = call(&app, "GET", "/users/me", &cookie, "").await;
        assert_eq!(me.status, 200);
        let body = String::from_utf8(me.body).unwrap();
        assert!(body.contains(&ann.id.to_string()), "{body}");

        // A session of another model's users is none of this one's.
        assert_eq!(
            call(&app, "GET", "/members/me", &cookie, "").await.status,
            401
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_visitor_is_refused_before_the_path_the_query_or_the_body_is_read() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("order") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server(Config::defaults(Environment::Test));
        new_user(db, "ann@example.com", "correct horse", true).await;

        // No session: `401` whatever the id, the query or the body, and wherever the user is
        // in the signature.
        for path in [
            "/users/things/abc",
            "/users/things/7",
            "/users/others/abc",
            "/users/others/7",
            "/users/filtered",
        ] {
            let response = call(&app, "GET", path, "", "").await;
            assert_eq!(response.status, 401, "{engine:?} {path}");
            assert!(error_of(&response).contains("AUTH0004"), "{path}");
        }
        let response = call(&app, "POST", "/users/things/abc", "", "{not json").await;
        assert_eq!(response.status, 401, "{engine:?}");
        assert!(error_of(&response).contains("AUTH0004"));

        // A session: the path, the query and the body answer in their turn.
        let signed_in = sign_in_as(
            &app,
            "/users/sign-in",
            "",
            "ann@example.com",
            "correct horse",
        )
        .await;
        let cookie = cookies_of(&signed_in, "");
        for path in ["/users/things/abc", "/users/others/abc"] {
            let response = call(&app, "GET", path, &cookie, "").await;
            assert_eq!(response.status, 404, "{engine:?} {path}");
            assert!(error_of(&response).contains("HTTP0010"), "{path}");
        }
        let response = call(&app, "GET", "/users/things/7", &cookie, "").await;
        assert_eq!(response.status, 200, "{engine:?}");
        let response = call(&app, "GET", "/users/filtered", &cookie, "").await;
        assert_eq!(response.status, 422, "{engine:?}");
        let response = call(&app, "POST", "/users/things/7", &cookie, "{not json").await;
        assert_eq!(response.status, 400, "{engine:?}");
        assert!(error_of(&response).contains("VAL0002"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_signs_in_by_username() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("username") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server(Config::defaults(Environment::Test));
        let member = Member::create(
            db,
            NewMember {
                username: "ann".into(),
                password_hash: balise::auth::hash_password("correct horse").await.unwrap(),
            },
        )
        .await
        .unwrap();
        let wrong = sign_in_as(&app, "/members/sign-in", "", "ann", "wrong").await;
        assert_eq!(wrong.status, 401, "{engine:?}");
        assert!(error_of(&wrong).contains("Wrong username or password"));
        let signed_in = sign_in_as(&app, "/members/sign-in", "", "ANN", "correct horse").await;
        assert_eq!(signed_in.status, 204, "{}", error_of(&signed_in));
        let cookie = cookies_of(&signed_in, "");
        let me = call(&app, "GET", "/members/me", &cookie, "").await;
        let body = String::from_utf8(me.body).unwrap();
        assert!(body.contains(&member.id.to_string()), "{body}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn balise_page_signs_in_as_a_user_without_a_password() {
    let _one = ONE.lock().await;
    // Each user model registers its sign-in: an app has one.
    assert_eq!(balise_core::registry::DEV_SIGN_INS.len(), 2);
    for (engine, url) in databases("page") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server(Config::defaults(Environment::Test));
        let ann = new_user(db, "ann@example.com", "correct horse", true).await;

        let sign_in = balise::__private::auth::dev_sign_in::<User>;
        let opened = sign_in(Some(" Ann@Example.com ".into())).await.unwrap();
        assert!(opened.notes.is_empty(), "{:?}", opened.notes);
        let cookie = opened.cookie;
        assert!(
            cookie.starts_with("balise_session="),
            "{engine:?}: {cookie}"
        );
        let session = cookie.split(';').next().unwrap();
        let me = call(&app, "GET", "/users/me", session, "").await;
        let body = String::from_utf8(me.body).unwrap();
        assert!(body.contains(&ann.id.to_string()), "{body}");

        let nobody = sign_in(Some("eve@example.com".into())).await.unwrap_err();
        let event = nobody.event();
        assert_eq!(event.code.map(|code| code.code()), Some("DEV0025"));
        assert_eq!(
            event.message,
            "`--as eve@example.com`: no user has this email"
        );

        // An account that has not confirmed its email: the session opens, with a note, since a
        // real sign-in refuses it.
        new_user(db, "bob@example.com", "battery staple", false).await;
        let bob = sign_in(Some("bob@example.com".into())).await.unwrap();
        assert!(bob.cookie.starts_with("balise_session="), "{}", bob.cookie);
        assert_eq!(bob.notes.len(), 1);
        for part in ["AUTH0002", "skips sign-in", "balise mails"] {
            assert!(bob.notes[0].contains(part), "{}", bob.notes[0]);
        }

        // A visitor: the session the browser had ends.
        let visitor = sign_in(None).await.unwrap();
        assert!(visitor.notes.is_empty());
        let visitor = visitor.cookie;
        assert!(visitor.starts_with("balise_session=; "), "{visitor}");
        assert!(visitor.contains("Max-Age=0"), "{visitor}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn failures_lock_an_identifier_out_but_not_its_known_devices() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("lockout") {
        let db = test_database(engine, &url).await.unwrap();
        let mut config = Config::defaults(Environment::Test);
        config.set_module("auth.max_failures", "3".into());
        let app = server(config);
        new_user(db, "ann@example.com", "correct horse", true).await;
        let sign_in = |cookie: String, password: &'static str| {
            let app = app.clone();
            async move { sign_in_as(&app, "/users/sign-in", &cookie, "ann@example.com", password).await }
        };

        // Ann's own browser signs in: it is known from now on.
        let signed_in = sign_in(String::new(), "correct horse").await;
        assert_eq!(signed_in.status, 204, "{engine:?}");
        let known = cookies_of(&signed_in, "");

        // Someone else tries three passwords, then is refused, even with the right one.
        for _ in 0..3 {
            assert_eq!(sign_in(String::new(), "guess").await.status, 401);
        }
        let refused = sign_in(String::new(), "correct horse").await;
        assert_eq!(refused.status, 429, "{engine:?}");
        assert!(error_of(&refused).contains("AUTH0003"));
        assert!(
            error_of(&refused).contains("try again in 15 min"),
            "{}",
            error_of(&refused)
        );
        let retry = refused
            .headers
            .iter()
            .find(|(name, _)| *name == "retry-after");
        assert_eq!(retry.map(|(_, v)| v.as_str()), Some("900"));
        // So is an unknown address: the lock tells nothing about accounts.
        for _ in 0..3 {
            let other = sign_in_as(&app, "/users/sign-in", "", "eve@example.com", "x").await;
            assert_eq!(other.status, 401);
        }
        let other = sign_in_as(&app, "/users/sign-in", "", "eve@example.com", "x").await;
        assert_eq!(other.status, 429);

        // Ann's browser still signs in: it keeps its own count.
        let again = sign_in(known.clone(), "correct horse").await;
        assert_eq!(again.status, 204, "{}", error_of(&again));
        assert!(
            !again
                .headers
                .iter()
                .any(|(_, v)| v.starts_with("balise_device=")),
            "a known device keeps its cookie"
        );
        // And the others still wait: Ann's sign-in does not reset an attacker's count.
        let still = sign_in(String::new(), "correct horse").await;
        assert_eq!(still.status, 429, "{engine:?}");
    }
}

/// The user a link was sent to, as a request reads it: in a transaction, which `redeem`
/// locks the user in.
async fn redeem(db: Db, purpose: auth::Purpose, link: &str) -> Result<UserId> {
    let token = link.split_once("token=").unwrap().1.to_string();
    db.transaction(async move |db| Ok(User::redeem(db, purpose, &token).await?.id))
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_works_once_and_only_the_last_one() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("links") {
        let db = test_database(engine, &url).await.unwrap();
        let mut config = Config::defaults(Environment::Test);
        config.port = 4321;
        config.set_module("auth.confirm_ttl", "300ms".into());
        let _app = server(config);
        let ann = new_user(db, "ann@example.com", "correct horse", true).await;
        let refused = |result: Result<UserId>| result.err().map(|e| e.code());
        let (reset, confirm) = (auth::Purpose::ResetPassword, auth::Purpose::ConfirmEmail);

        let first = ann.link(db, reset).await.unwrap().unwrap();
        assert!(
            first.starts_with("http://localhost:4321/reset-password?token="),
            "{first}"
        );
        let last = ann.link(db, reset).await.unwrap().unwrap();
        // A newer link replaces it; a link is for its purpose only.
        let replaced = redeem(db, reset, &first).await;
        assert_eq!(refused(replaced), Some("AUTH0005"), "{engine:?}");
        assert_eq!(refused(redeem(db, confirm, &last).await), Some("AUTH0005"));
        assert_eq!(redeem(db, reset, &last).await.unwrap(), ann.id);
        // Once.
        assert_eq!(refused(redeem(db, reset, &last).await), Some("AUTH0005"));

        // Three links of a purpose in an hour, then none.
        for _ in 0..3 {
            assert!(ann.link(db, reset).await.unwrap().is_some());
        }
        assert_eq!(ann.link(db, reset).await.unwrap(), None);

        // Past `auth.confirm_ttl`, a link no longer works.
        let link = ann.link(db, confirm).await.unwrap().unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
        assert_eq!(refused(redeem(db, confirm, &link).await), Some("AUTH0005"));
    }
}
