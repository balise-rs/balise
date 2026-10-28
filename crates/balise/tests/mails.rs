//! Mails through the outbox: written in the transaction of the request that sends them,
//! sent by the worker once it commits, tried again when the mail server cannot take them
//! now, with the same `Message-ID`, given up when it refuses them, and claimed by one worker
//! only. On SQLite, and on PostgreSQL when `BALISE_TEST_POSTGRES` holds the URL of a
//! database the tests may empty; the mail server is a fake one, on this machine.

use std::sync::{Arc, Mutex};

use balise::__private::orm::{Engine, test_database};
use balise::__private::routes;
use balise::prelude::*;
use balise_core::config::{Config, Environment};
use balise_core::handler::Response;
use balise_core::router::Router;
use balise_engine::{Call, CallBody, Server};
use balise_mail::testing::{Captured, capturing, send_waiting};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

#[derive(AppError)]
enum WelcomeError {
    #[error(
        status = 409,
        code = "WLC0001",
        message = "Sent, then refused",
        fix = "Nothing: the test wants it."
    )]
    Refused,
}

fn welcome(to: &str) -> Mail {
    Mail {
        to: to.to_string(),
        subject: "Welcome".into(),
        text: format!("Hello {to}, see https://app.test/start"),
        html: None,
    }
}

#[post("/welcome/{to}")]
async fn send_welcome(to: Path<String>, mailer: Mailer) -> Result<NoContent> {
    mailer.send(welcome(&to)).await?;
    Ok(NoContent)
}

#[post("/welcome-failing/{to}")]
async fn send_failing(to: Path<String>, mailer: Mailer) -> Result<NoContent> {
    mailer.send(welcome(&to)).await?;
    Err(WelcomeError::Refused.into())
}

#[derive(Row)]
struct Waiting {
    message_id: String,
    attempts: i64,
    error: Option<String>,
    failed_at: Option<DateTime>,
    next_attempt_at: DateTime,
}

/// The databases to run on: a fresh SQLite file, and PostgreSQL when given.
fn databases(test: &str) -> Vec<(Engine, String)> {
    let path = std::env::temp_dir().join(format!("balise-mails-{test}.sqlite3"));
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

/// One test at a time: they share the database of `Db`, and the mail settings.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn server(config: Config) -> Arc<Server> {
    let router = Router::build(routes(), &config.api_base()).unwrap();
    Arc::new(Server::new(router, &config))
}

async fn post(server: &Arc<Server>, path: &str) -> Response {
    let call = Call {
        method: "POST".into(),
        path: format!("/api{path}"),
        query: String::new(),
        headers: Vec::new(),
        body: CallBody::Bytes(Vec::new()),
    };
    balise_engine::answer(server.clone(), call, false).await
}

async fn waiting(db: Db) -> Vec<Waiting> {
    db.sql(
        "SELECT message_id, attempts, error, failed_at, next_attempt_at FROM balise_outbox ORDER BY created_at",
        (),
    )
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mail_is_sent_once_its_request_commits() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("commit") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server(Config::defaults(Environment::Test));

        assert_eq!(post(&app, "/welcome/ann@example.com").await.status, 204);
        assert_eq!(
            post(&app, "/welcome-failing/bob@example.com").await.status,
            409
        );
        let refused = post(&app, "/welcome/bob").await;
        assert_eq!(refused.status, 500);
        assert!(
            String::from_utf8(refused.body)
                .unwrap()
                .contains("MAIL0001")
        );
        let rows = waiting(db).await;
        assert_eq!(
            rows.len(),
            1,
            "{engine:?}: the failed request wrote nothing"
        );
        assert!(rows[0].message_id.ends_with("@localhost>"));

        let captured = Captured::default();
        capturing(captured.clone(), send_waiting(db)).await;
        let mails = captured.lock().unwrap().clone();
        assert_eq!(mails.len(), 1);
        assert_eq!(mails[0].to, "ann@example.com");
        assert_eq!(mails[0].message_id, rows[0].message_id);
        assert!(waiting(db).await.is_empty(), "a mail sent goes");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mail_is_claimed_by_one_worker_only() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("claims") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server(Config::defaults(Environment::Test));
        for i in 0..45 {
            let to = format!("/welcome/user{i}@example.com");
            assert_eq!(post(&app, &to).await.status, 204);
        }
        let captured = Captured::default();
        let workers = (0..3).map(|_| tokio::spawn(capturing(captured.clone(), send_waiting(db))));
        for worker in workers.collect::<Vec<_>>() {
            worker.await.unwrap();
        }
        let mut ids: Vec<String> = captured
            .lock()
            .unwrap()
            .iter()
            .map(|mail| mail.message_id.clone())
            .collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 45, "{engine:?}");
        assert_eq!(captured.lock().unwrap().len(), 45, "{engine:?}: each once");
    }
}

/// A mail server on this machine: it answers `RCPT TO` with what `rcpt` holds, and keeps
/// the mails it takes.
async fn mail_server(rcpt: Arc<Mutex<&'static str>>, taken: Arc<Mutex<Vec<String>>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let (rcpt, taken) = (rcpt.clone(), taken.clone());
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut lines = BufReader::new(read).lines();
                let _ = write.write_all(b"220 test ESMTP\r\n").await;
                while let Ok(Some(line)) = lines.next_line().await {
                    let verb = line.to_ascii_uppercase();
                    let answer = if verb.starts_with("EHLO") {
                        "250-test\r\n250 OK".to_string()
                    } else if verb.starts_with("RCPT") {
                        rcpt.lock().unwrap().to_string()
                    } else if verb.starts_with("DATA") {
                        let _ = write.write_all(b"354 Go on\r\n").await;
                        let mut data = String::new();
                        while let Ok(Some(line)) = lines.next_line().await {
                            if line == "." {
                                break;
                            }
                            data.push_str(&line);
                            data.push('\n');
                        }
                        taken.lock().unwrap().push(data);
                        "250 Taken".to_string()
                    } else if verb.starts_with("QUIT") {
                        let _ = write.write_all(b"221 Bye\r\n").await;
                        return;
                    } else {
                        "250 OK".to_string()
                    };
                    let _ = write.write_all(format!("{answer}\r\n").as_bytes()).await;
                }
            });
        }
    });
    port
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mail_is_tried_again_with_its_message_id_then_given_up() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("smtp") {
        let db = test_database(engine, &url).await.unwrap();
        let rcpt = Arc::new(Mutex::new("451 Try again later"));
        let taken = Arc::new(Mutex::new(Vec::new()));
        let port = mail_server(rcpt.clone(), taken.clone()).await;
        let mut config = Config::defaults(Environment::Prod);
        config.set_module("mail.smtp_url", format!("smtp://127.0.0.1:{port}?tls=none"));
        config.set_module("mail.from", "Shop <no-reply@shop.test>".into());
        let app = server(config);

        assert_eq!(post(&app, "/welcome/ann@example.com").await.status, 204);
        send_waiting(db).await;
        let rows = waiting(db).await;
        assert_eq!(rows[0].attempts, 1, "{engine:?}");
        assert!(
            rows[0]
                .error
                .as_deref()
                .unwrap()
                .contains("Try again later")
        );
        assert!(
            rows[0].next_attempt_at > DateTime::now(),
            "tried again later"
        );
        assert!(rows[0].failed_at.is_none());
        let message_id = rows[0].message_id.clone();
        assert!(message_id.ends_with("@shop.test>"));

        // Due again: the server takes it now, with the same Message-ID.
        *rcpt.lock().unwrap() = "250 OK";
        db.execute(
            "UPDATE balise_outbox SET next_attempt_at = $1",
            (DateTime::now(),),
        )
        .await
        .unwrap();
        send_waiting(db).await;
        assert!(waiting(db).await.is_empty());
        let mail = taken.lock().unwrap().pop().unwrap();
        assert!(
            mail.contains(&format!("Message-ID: {message_id}")),
            "{mail}"
        );
        assert!(mail.contains("From: Shop <no-reply@shop.test>"), "{mail}");

        // Refused for good: given up at once, and kept.
        *rcpt.lock().unwrap() = "550 No such user";
        assert_eq!(post(&app, "/welcome/nobody@example.com").await.status, 204);
        send_waiting(db).await;
        let rows = waiting(db).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].attempts, 1);
        assert!(rows[0].failed_at.is_some());
        assert!(rows[0].error.as_deref().unwrap().contains("No such user"));
    }
}
