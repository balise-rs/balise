//! The commands of accounts, `./app user …`, against a script in place of the terminal: what
//! they ask, what they refuse, and what they change in the database. On SQLite, and on
//! PostgreSQL when `TEST_BALISE_POSTGRES` holds the URL of a database the tests may empty.

mod common;

use std::collections::VecDeque;
use std::sync::Arc;

use balise::__private::auth::{Answer, Delays, Terminal, USER_MODELS, UserModel};
use balise::__private::orm::{Engine, test_database};
use balise::__private::routes;
use balise::auth::Purpose;
use balise::prelude::*;
use balise_core::command::{self, Arg, Args, Parsed};
use balise_core::config::{Config, Environment};
use balise_core::event::Event;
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
        #[field(password_length(min = 8, max = 128))]
        pub password_hash: String,
        pub confirmed_at: Option<DateTime>,
        pub created_at: DateTime,
        pub updated_at: DateTime,
    }
}

/// Signs in by username, with a required field of each type that can be typed, and fields
/// that are not asked.
mod typed {
    use balise::prelude::*;

    #[derive(Enum, Debug, PartialEq)]
    pub enum Role {
        Admin,
        Member,
    }

    #[auth::user]
    #[derive(Model)]
    #[model(public)]
    pub struct Member {
        pub id: MemberId,
        #[field(unique, length(min = 3, max = 32))]
        pub username: String,
        #[field(password_length(min = 8))]
        pub password_hash: String,
        #[field(unique, length(min = 2))]
        pub display_name: String,
        pub role: Role,
        pub newsletter: bool,
        #[field(min = 18)]
        pub age: u8,
        pub score: f64,
        pub born: Date,
        pub wakes: Time,
        pub joined: DateTime,
        pub nickname: Option<String>,
        #[field(default = 3)]
        pub credits: i64,
        pub created_at: DateTime,
    }
}

mod untypable {
    use balise::prelude::*;

    #[auth::user]
    #[derive(Model)]
    #[model(public)]
    pub struct Portrait {
        pub id: PortraitId,
        #[field(unique)]
        pub username: String,
        #[field(password_length(min = 8))]
        pub password_hash: String,
        pub motto: String,
        pub avatar: StoredFile,
    }
}

mod without_rule {
    use balise::prelude::*;

    #[auth::user]
    #[derive(Model)]
    #[model(public)]
    pub struct Bare {
        pub id: BareId,
        #[field(unique)]
        pub username: String,
        pub password_hash: String,
    }
}

use by_email::{NewUser, User};

#[derive(Input)]
struct SignIn {
    email: String,
    password: String,
}

#[derive(Input)]
#[input(model = User)]
#[allow(dead_code)]
struct SignUp {
    #[input(secret)]
    password: String,
}

#[derive(Output)]
struct Me {
    email: String,
}

#[post("/accounts/sign-in")]
async fn sign_in(db: Db, sessions: Sessions, body: Body<SignIn>) -> Result<NoContent> {
    let user = User::authenticate(db, &body.email, &body.password).await?;
    sessions.sign_in(&user.id).await?;
    Ok(NoContent)
}

#[get("/accounts/me")]
async fn me(db: Db, user: by_email::CurrentUser) -> Result<Me> {
    let user = User::get(db, user.id).await?;
    Ok(Me { email: user.email })
}

/// A terminal, or a script's pipe, whose answers are written in advance.
#[derive(Default)]
struct Script {
    interactive: bool,
    answers: VecDeque<String>,
    piped: Option<String>,
    /// The questions, the remarks and the result, in order.
    said: Vec<String>,
}

impl Script {
    fn typing(answers: &[&str]) -> Script {
        Script {
            interactive: true,
            answers: answers.iter().map(|a| a.to_string()).collect(),
            ..Script::default()
        }
    }

    fn piping(password: &str) -> Script {
        Script {
            piped: Some(password.to_string()),
            ..Script::default()
        }
    }

    fn transcript(&self) -> String {
        self.said.join("\n")
    }

    fn answer(&mut self, prompt: String) -> Answer<'_> {
        self.said.push(prompt);
        let answer = self.answers.pop_front();
        Box::pin(async move { Ok(answer) })
    }
}

impl Terminal for Script {
    fn interactive(&self) -> bool {
        self.interactive
    }
    fn stdin_is_terminal(&self) -> bool {
        self.interactive
    }
    fn ask(&mut self, prompt: String) -> Answer<'_> {
        self.answer(prompt)
    }
    fn ask_hidden(&mut self, prompt: String) -> Answer<'_> {
        self.answer(prompt)
    }
    fn stdin_line(&mut self) -> Answer<'_> {
        let line = self.piped.take();
        Box::pin(async move { Ok(line) })
    }
    fn say(&mut self, line: &str) {
        self.said.push(line.to_string());
    }
    fn done(&mut self, line: &str) {
        self.said.push(line.to_string());
    }
}

fn model(table: &str) -> &'static UserModel {
    USER_MODELS.iter().find(|m| m.table == table).unwrap()
}

/// The arguments of `./app user password …`.
fn arguments(identifier: &str, given: &[&str]) -> Args {
    let declared = [
        Arg::positional(identifier, ""),
        Arg::flag("password-stdin", ""),
    ];
    let given: Vec<String> = given.iter().map(|a| a.to_string()).collect();
    match command::parse("user password", &declared, &given) {
        Ok(Parsed::Run(args)) => args,
        _ => panic!("{given:?}"),
    }
}

async fn password(table: &str, given: &[&str], script: &mut Script) -> Result<(), Event> {
    let model = model(table);
    let args = arguments(model.identifier, given);
    (model.password)(args, Delays::default(), script).await
}

/// `./app user create …`, with the options its model declares.
async fn create(table: &str, given: &[&str], script: &mut Script) -> Result<(), Event> {
    let model = model(table);
    let mut declared = vec![
        Arg::positional(model.identifier, ""),
        Arg::flag("password-stdin", ""),
    ];
    for option in [
        "display-name",
        "role",
        "newsletter",
        "age",
        "score",
        "born",
        "wakes",
        "joined",
    ] {
        declared.push(Arg::option(option, "value", ""));
    }
    let given: Vec<String> = given.iter().map(|a| a.to_string()).collect();
    let Ok(Parsed::Run(args)) = command::parse("user create", &declared, &given) else {
        panic!("{given:?}");
    };
    (model.create)(args, Delays::default(), script).await
}

fn code(result: Result<(), Event>) -> &'static str {
    result.unwrap_err().code.unwrap().code()
}

/// The databases to run on: a fresh SQLite file, and PostgreSQL when given.
fn databases(test: &str) -> Vec<(Engine, String)> {
    let path = common::temp_sqlite(&format!("accounts-{test}"));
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

/// One test at a time: they share the database of `Db`, and the settings.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn server() -> Arc<Server> {
    let config = Config::defaults(Environment::Test);
    balise_core::registry::configure(&config);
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

async fn sign_in_as(server: &Arc<Server>, email: &str, password: &str) -> Response {
    let body = format!(r#"{{"email":"{email}","password":"{password}"}}"#);
    call(server, "POST", "/accounts/sign-in", "", &body).await
}

fn session_of(response: &Response) -> String {
    response
        .headers
        .iter()
        .filter(|(name, _)| *name == "set-cookie")
        .map(|(_, value)| value.split(';').next().unwrap())
        .find(|cookie| cookie.starts_with("balise_session="))
        .unwrap()
        .to_string()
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
async fn a_changed_password_ends_the_sessions_and_the_wait() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("password") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server();
        let ann = new_user(db, "ann@example.com", "correct horse", true).await;
        let signed_in = sign_in_as(&app, "ann@example.com", "correct horse").await;
        assert_eq!(signed_in.status, 204, "{engine:?}");
        let session = session_of(&signed_in);
        assert_eq!(
            call(&app, "GET", "/accounts/me", &session, "").await.status,
            200
        );
        let link = ann.link(db, Purpose::ResetPassword).await.unwrap().unwrap();
        for _ in 0..10 {
            sign_in_as(&app, "ann@example.com", "a guess").await;
        }
        let locked = sign_in_as(&app, "ann@example.com", "correct horse").await;
        assert_eq!(locked.status, 429, "{engine:?}");

        // A refused answer is asked again.
        let mut script = Script::typing(&[
            " Ann@Example.com ",
            "short",
            "a new password",
            "another one",
            "a new password",
            "a new password",
        ]);
        password("users", &[], &mut script).await.unwrap();
        let prompt = "New password (8 to 128 characters): ";
        assert_eq!(
            script.said,
            [
                "Email: ",
                prompt,
                "✗ password must have from 8 to 128 characters",
                prompt,
                "Password again: ",
                "✗ The two passwords differ",
                prompt,
                "Password again: ",
                "✓ Password changed for ann@example.com. Its sessions end within 10s (`session.cache`). The wait after failed sign-ins is lifted.",
            ]
        );

        assert_eq!(
            call(&app, "GET", "/accounts/me", &session, "").await.status,
            401,
            "{engine:?}"
        );
        let new = sign_in_as(&app, "ann@example.com", "a new password").await;
        assert_eq!(new.status, 204, "{engine:?}");
        let token = link.split("token=").nth(1).unwrap().to_string();
        assert!(
            User::redeem(db, Purpose::ResetPassword, &token)
                .await
                .is_err(),
            "the link sent before no longer works"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_password_of_an_unconfirmed_account_is_piped_and_its_email_confirmed() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("piped") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server();
        new_user(db, "bob@example.com", "correct horse", false).await;

        let mut script = Script::piping("battery staple");
        let given = ["bob@example.com", "--password-stdin"];
        password("users", &given, &mut script).await.unwrap();
        let said = script.transcript();
        assert!(said.contains("Its email is now confirmed."), "{said}");
        assert!(!said.contains("battery"), "{said}");
        let signed_in = sign_in_as(&app, "bob@example.com", "battery staple").await;
        assert_eq!(signed_in.status, 204, "{engine:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_password_command_refuses() {
    let _one = ONE.lock().await;
    let (engine, url) = databases("refused").remove(0);
    let db = test_database(engine, &url).await.unwrap();
    server();
    new_user(db, "ann@example.com", "correct horse", true).await;

    let mut script = Script::default();
    let missing = password("users", &[], &mut script).await.unwrap_err();
    assert_eq!(
        missing.message,
        "Missing the email and the password (`--password-stdin`): there is no terminal to ask for them"
    );
    assert_eq!(
        code(password("users", &["ann@example.com"], &mut script).await),
        "AUTH0009"
    );
    assert!(script.said.is_empty(), "nothing asked: {:?}", script.said);

    let given = ["eve@example.com", "--password-stdin"];
    let mut script = Script::piping("battery staple");
    assert_eq!(
        code(password("users", &given, &mut script).await),
        "AUTH0010"
    );

    let given = ["ann@example.com", "--password-stdin"];
    let refused = password("users", &given, &mut Script::piping("s3cret"))
        .await
        .unwrap_err();
    assert_eq!(
        refused.message,
        "`password` must have from 8 to 128 characters"
    );
    assert_eq!(
        code(password("users", &given, &mut Script::piping("")).await),
        "AUTH0011"
    );
    assert_eq!(
        code(password("users", &given, &mut Script::default()).await),
        "AUTH0009"
    );
    // Typed at a terminal, what `--password-stdin` reads would be shown.
    assert_eq!(
        code(password("users", &given, &mut Script::typing(&[])).await),
        "CFG0019"
    );
    // The input ended at a question.
    assert_eq!(
        code(password("users", &["ann@example.com"], &mut Script::typing(&[])).await),
        "AUTH0009"
    );

    // Without the rule of the password, nothing is asked.
    let mut script = Script::typing(&["ann", "battery staple"]);
    let refused = password("bares", &[], &mut script).await.unwrap_err();
    assert_eq!(refused.code.unwrap().code(), "AUTH0013");
    let fix = refused.fix.unwrap();
    assert!(
        fix.contains("#[field(password_length(min = 8, max = 128))] pub password_hash: String,"),
        "{fix}"
    );
    assert!(script.said.is_empty(), "{:?}", script.said);
}

#[test]
fn an_input_linked_to_the_user_model_inherits_the_rule_of_the_password() {
    assert!(SignUp::from_json_text(r#"{"password":"correct horse"}"#).is_ok());
    let error = SignUp::from_json_text(r#"{"password":"s3cret"}"#)
        .map(|_| ())
        .unwrap_err();
    assert_eq!(error.code(), "VAL0001");
    let body = format!("{:?}", error.event());
    assert!(body.contains("password"), "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_is_created_and_signs_in_by_email() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("create") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server();
        new_user(db, "bob@example.com", "correct horse", true).await;

        let mut script = Script::typing(&[
            "not an address",
            "Bob@example.com",
            " Ann@Example.com",
            "correct horse",
            "correct horse",
        ]);
        create("users", &[], &mut script).await.unwrap();
        let prompt = "Password (8 to 128 characters): ";
        assert_eq!(
            script.said,
            [
                "Email: ",
                "✗ email must be an email address",
                "Email: ",
                "✗ bob@example.com already has an account",
                "Email: ",
                prompt,
                "Password again: ",
                "✓ Account created for ann@example.com. Its email is confirmed: it can sign in now.",
            ],
            "{engine:?}"
        );
        let signed_in = sign_in_as(&app, "ann@example.com", "correct horse").await;
        assert_eq!(signed_in.status, 204, "{engine:?}");

        let given = ["ann@example.com", "--password-stdin"];
        let taken = create("users", &given, &mut Script::piping("battery staple"))
            .await
            .unwrap_err();
        assert_eq!(
            taken.message,
            "`email` `ann@example.com` already has an account"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn each_required_field_is_asked_and_checked() {
    use typed::{Member, Role};
    let _one = ONE.lock().await;
    for (engine, url) in databases("fields") {
        let db = test_database(engine, &url).await.unwrap();
        server();
        let mut script = Script::typing(&[
            "an",
            "ann",
            "correct horse",
            "correct horse",
            "A",
            "Ann B",
            "owner",
            "admin",
            "yes",
            "true",
            "17",
            "300",
            "42",
            "1.5",
            "1990-02-30",
            "1990-02-03",
            "07:30:00",
            "2026-01-02T03:04:05Z",
        ]);
        create("members", &[], &mut script).await.unwrap();
        let said = script.transcript();
        for expected in [
            "✗ username must have from 3 to 32 characters",
            "✗ display_name must have at least 2 characters",
            "role (admin, member): ",
            "✗ role must be one of admin, member",
            "✗ newsletter must be ",
            "✗ age must be at least 18",
            "✗ age must be ",
            "✗ born must be ",
            "✓ Account created for ann.",
        ] {
            assert!(said.contains(expected), "{engine:?} {expected}: {said}");
        }
        // What has a default, or may be empty, is not asked.
        assert!(
            !said.contains("nickname") && !said.contains("credits"),
            "{said}"
        );
        assert!(!said.contains("correct horse"), "{said}");
        let all = Member::query().limit(5).all(db).await.unwrap();
        let ann = &all[0];
        assert_eq!((ann.display_name.as_str(), ann.age), ("Ann B", 42));
        assert!(ann.role == Role::Admin && ann.newsletter && ann.score == 1.5);
        assert_eq!((ann.credits, ann.nickname.clone()), (3, None));
        assert_eq!(ann.born.to_string(), "1990-02-03");

        // Without a terminal, each as an option, and all that is missing said at once.
        let missing = create("members", &["ben"], &mut Script::default())
            .await
            .unwrap_err();
        assert!(
            missing
                .message
                .starts_with("Missing `--display-name`, `--role`"),
            "{}",
            missing.message
        );
        let options = |name: &'static str, age: &'static str| {
            [
                "ben",
                "--display-name",
                name,
                "--role=member",
                "--newsletter=false",
                age,
                "--score=2",
                "--born=2000-01-01",
                "--wakes=06:00:00",
                "--joined=2026-01-02T03:04:05Z",
                "--password-stdin",
            ]
        };
        let refused = create(
            "members",
            &options("Ben", "--age=12"),
            &mut Script::piping("battery staple"),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.message, "`age` must be at least 18");
        // Another unique key already taken is the database's error.
        let given = options("Ann B", "--age=20");
        let taken = create("members", &given, &mut Script::piping("battery staple")).await;
        assert_eq!(code(taken), "DB0027", "{engine:?}");
        let given = options("Ben", "--age=20");
        create("members", &given, &mut Script::piping("battery staple"))
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_field_that_cannot_be_typed_is_refused() {
    let _one = ONE.lock().await;
    let (engine, url) = databases("untypable").remove(0);
    test_database(engine, &url).await.unwrap();
    server();
    let mut script = Script::typing(&["ann"]);
    let refused = create("portraits", &[], &mut script).await.unwrap_err();
    assert_eq!(
        refused.message,
        "`user create` cannot ask for `Portrait.avatar`: a `StoredFile` cannot be typed in a terminal"
    );
    assert!(script.said.is_empty(), "nothing asked: {:?}", script.said);

    let mut script = Script::typing(&["ann"]);
    assert_eq!(code(create("bares", &[], &mut script).await), "AUTH0013");
    assert!(script.said.is_empty(), "{:?}", script.said);
}
