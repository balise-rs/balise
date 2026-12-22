//! Durable jobs: queued in the transaction of the request, run by the worker, tried again
//! when they fail, given up after their last attempt, claimed by one worker only. On SQLite,
//! and on PostgreSQL when `BALISE_TEST_POSTGRES` holds the URL of a database the tests may
//! empty (`just test-postgres`). In a test binary of its own: the models of a binary are its
//! tables.

mod common;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use balise::__private::orm::{Engine, test_database};
use balise::__private::{JobArgs as _, routes};
use balise::prelude::*;
use balise_core::config::{Config, Environment};
use balise_core::handler::Response;
use balise_core::router::Router;
use balise_core::time::DateTime;
use balise_engine::{Call, CallBody, Server};
use balise_jobs::testing::{
    expire_leases, failed, pending, retry_all, run_all, run_due, schedules, set_next_run,
    set_schedule, take_without_running, tick,
};

#[derive(Model, Debug)]
#[model(public)]
pub struct Note {
    pub id: NoteId,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
pub enum Kind {
    Plain,
    Chained,
}

#[derive(JobArgs)]
struct Write {
    text: String,
    kind: Kind,
    note: Option<String>,
    tags: Vec<String>,
    count: u32,
}

#[derive(JobArgs)]
struct Next {
    text: String,
}

#[derive(JobArgs)]
struct Flaky {
    fail_times: u32,
}

#[derive(JobArgs)]
struct Doomed;

#[derive(JobArgs)]
struct Explodes;

#[derive(JobArgs)]
struct Slow;

#[derive(JobArgs)]
struct Racy;

#[derive(JobArgs)]
struct ChainThenFail;

async fn note(db: Db, text: &str) -> Result<()> {
    Note::create(db, NewNote { text: text.into() }).await?;
    Ok(())
}

#[balise::job]
async fn write_note(args: Write, db: Db, jobs: Jobs) -> Result<()> {
    note(db, &args.text).await?;
    if args.kind == Kind::Chained {
        jobs.enqueue(Next {
            text: format!("{} next", args.text),
        })
        .await?;
    }
    Ok(())
}

#[balise::job]
async fn write_next(args: Next, db: Db) -> Result<()> {
    note(db, &args.text).await
}

/// Attempts made by `flaky`, over every database of a test.
static FLAKY: AtomicU32 = AtomicU32::new(0);

#[balise::job(attempts = 5, backoff = "10s")]
async fn flaky(args: Flaky, db: Db) -> Result<()> {
    note(db, "partial").await?;
    if FLAKY.fetch_add(1, Ordering::SeqCst) < args.fail_times {
        return Err(std::io::Error::other("the service is down").into());
    }
    note(db, "flaky done").await
}

#[balise::job(attempts = 2)]
async fn doomed(_: Doomed, db: Db) -> Result<()> {
    note(db, "doomed partial").await?;
    Err(std::io::Error::other("always down").into())
}

#[balise::job(attempts = 1)]
async fn explodes(_: Explodes) -> Result<()> {
    panic!("boom")
}

#[balise::job(attempts = 1, timeout = "200ms")]
async fn slow(_: Slow, db: Db) -> Result<()> {
    note(db, "slow partial").await?;
    balise::sleep(Duration::from_secs(30)).await;
    Ok(())
}

static ONCE: Mutex<bool> = Mutex::new(false);

/// Loses its lease: another worker takes the job while it runs, as after a long freeze.
#[balise::job]
async fn racy(_: Racy, db: Db) -> Result<()> {
    note(db, "racy partial").await?;
    let first = !std::mem::replace(&mut *ONCE.lock().unwrap(), true);
    if first {
        expire_leases(db).await?;
        take_without_running(db).await?;
    }
    Ok(())
}

#[balise::job(attempts = 1)]
async fn chain_then_fail(_: ChainThenFail, db: Db, jobs: Jobs) -> Result<()> {
    note(db, "chain partial").await?;
    jobs.enqueue(Next {
        text: "never queued".into(),
    })
    .await?;
    Err(std::io::Error::other("failed after chaining").into())
}

/// Every night at three, in the zone of the app, `UTC` here. It takes no payload: a test
/// calls the function.
#[balise::job(schedule = "0 3 * * *")]
async fn nightly(db: Db, jobs: Jobs) -> Result<()> {
    note(db, "nightly").await?;
    jobs.enqueue(Next {
        text: "after nightly".into(),
    })
    .await?;
    Ok(())
}

#[balise::job(schedule = "30 8 * * mon-fri", attempts = 2)]
async fn weekdays(db: Db) -> Result<()> {
    note(db, "weekdays").await
}

#[balise::job(schedule = "0 0 1 1 *", unique)]
async fn yearly_unique(db: Db) -> Result<()> {
    note(db, "yearly_unique").await
}

#[derive(JobArgs)]
struct UniqueNote {
    text: String,
}

#[derive(JobArgs)]
struct UniqueOther {
    text: String,
}

#[derive(JobArgs)]
struct UniqueDoomed {
    text: String,
}

#[derive(JobArgs)]
struct UniqueFlaky {
    text: String,
}

#[balise::job(unique)]
async fn unique_note(args: UniqueNote, db: Db) -> Result<()> {
    note(db, &format!("unique:{}", args.text)).await
}

#[balise::job(unique)]
async fn unique_other(args: UniqueOther, db: Db) -> Result<()> {
    note(db, &format!("other:{}", args.text)).await
}

#[balise::job(unique, attempts = 1)]
async fn unique_doomed(args: UniqueDoomed, db: Db) -> Result<()> {
    note(db, &format!("doomed:{}", args.text)).await?;
    Err(std::io::Error::other("always down").into())
}

#[balise::job(unique, attempts = 3, backoff = "1h")]
async fn unique_flaky(args: UniqueFlaky, db: Db) -> Result<()> {
    note(db, &format!("flaky:{}", args.text)).await?;
    Err(std::io::Error::other("retry later").into())
}

const NIGHTLY: &str = "jobs::nightly";
const YEARLY_UNIQUE: &str = "jobs::yearly_unique";

fn at(text: &str) -> DateTime {
    text.parse().unwrap()
}

#[derive(AppError)]
enum RouteError {
    #[error(
        status = 409,
        code = "JBT0001",
        message = "Queued, then refused",
        fix = "Nothing: the test wants it."
    )]
    Refused,
}

#[post("/write/{text}")]
async fn write_route(text: Path<String>, jobs: Jobs) -> Result<NoContent> {
    jobs.enqueue(write(&text, Kind::Plain)).await?;
    Ok(NoContent)
}

#[post("/write-failing/{text}")]
async fn write_failing(text: Path<String>, jobs: Jobs) -> Result<NoContent> {
    jobs.enqueue(write(&text, Kind::Plain)).await?;
    Err(RouteError::Refused.into())
}

#[post("/write-later/{text}")]
async fn write_later(text: Path<String>, jobs: Jobs) -> Result<NoContent> {
    jobs.enqueue_in(write(&text, Kind::Plain), Duration::from_secs(3600))
        .await?;
    Ok(NoContent)
}

#[post("/queue-later/{text}")]
async fn queue_later(text: Path<String>, jobs: Jobs) -> Result<Queued> {
    let id = jobs
        .enqueue_in(write(&text, Kind::Plain), Duration::from_secs(3600))
        .await?;
    Ok(Queued { id })
}

#[derive(Output)]
struct Queued {
    id: String,
}

#[post("/cancel-then-fail/{id}")]
async fn cancel_then_fail(id: Path<String>, jobs: Jobs) -> Result<NoContent> {
    jobs.cancel(&id).await?;
    Err(RouteError::Refused.into())
}

#[post("/cancel/{id}")]
async fn cancel_route(id: Path<String>, jobs: Jobs) -> Result<NoContent> {
    jobs.cancel(&id).await?;
    Ok(NoContent)
}

#[get("/failed")]
async fn failed_route(jobs: Jobs) -> Result<Vec<FailedJob>> {
    jobs.failed().await
}

#[post("/retry/{id}")]
async fn retry_route(id: Path<String>, jobs: Jobs) -> Result<NoContent> {
    jobs.retry(&id).await?;
    Ok(NoContent)
}

#[derive(Output)]
struct QueuedPair {
    first: String,
    second: String,
}

#[post("/unique/{text}")]
async fn queue_unique(text: Path<String>, jobs: Jobs) -> Result<Queued> {
    let id = jobs
        .enqueue(UniqueNote {
            text: text.to_string(),
        })
        .await?;
    Ok(Queued { id })
}

#[post("/unique-twice/{text}")]
async fn queue_unique_twice(text: Path<String>, jobs: Jobs) -> Result<QueuedPair> {
    let first = jobs
        .enqueue(UniqueNote {
            text: text.to_string(),
        })
        .await?;
    let second = jobs
        .enqueue(UniqueNote {
            text: text.to_string(),
        })
        .await?;
    Ok(QueuedPair { first, second })
}

#[post("/unique-other/{text}")]
async fn queue_unique_other(text: Path<String>, jobs: Jobs) -> Result<Queued> {
    let id = jobs
        .enqueue(UniqueOther {
            text: text.to_string(),
        })
        .await?;
    Ok(Queued { id })
}

#[post("/unique-doomed/{text}")]
async fn queue_unique_doomed(text: Path<String>, jobs: Jobs) -> Result<Queued> {
    let id = jobs
        .enqueue(UniqueDoomed {
            text: text.to_string(),
        })
        .await?;
    Ok(Queued { id })
}

#[post("/unique-flaky/{text}")]
async fn queue_unique_flaky(text: Path<String>, jobs: Jobs) -> Result<Queued> {
    let id = jobs
        .enqueue(UniqueFlaky {
            text: text.to_string(),
        })
        .await?;
    Ok(Queued { id })
}

#[post("/doomed")]
async fn queue_doomed(jobs: Jobs) -> Result<Queued> {
    let id = jobs.enqueue(Doomed).await?;
    Ok(Queued { id })
}

fn write(text: &str, kind: Kind) -> Write {
    Write {
        text: text.to_string(),
        kind,
        note: None,
        tags: vec!["a".into(), "b".into()],
        count: 3,
    }
}

/// The databases to run on: a fresh SQLite file, and PostgreSQL when given.
fn databases(test: &str) -> Vec<(Engine, String)> {
    let path = common::temp_sqlite(&format!("jobs-{test}"));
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

/// One test at a time: they share the database of `Db`, and the counters.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn server() -> Arc<Server> {
    let config = Config::defaults(Environment::Test);
    let router = Router::build(routes(), &config.api_base()).unwrap();
    Arc::new(Server::new(router, &config))
}

async fn call(server: &Arc<Server>, method: &str, path: &str) -> Response {
    let call = Call {
        method: method.into(),
        path: format!("/api{path}"),
        query: String::new(),
        headers: Vec::new(),
        body: CallBody::Bytes(Vec::new()),
    };
    balise_engine::answer(server.clone(), call, false).await
}

async fn notes(db: Db) -> Vec<String> {
    let mut notes: Vec<String> = Note::query()
        .unbounded("a test reads them all")
        .all(db)
        .await
        .unwrap()
        .into_iter()
        .map(|n| n.text)
        .collect();
    notes.sort();
    notes
}

/// A job row written as a deploy that renamed a function, or changed a payload, leaves it.
async fn insert_raw(db: Db, job: &str, payload: &str) {
    balise_jobs::testing::insert_raw(db, job, payload)
        .await
        .unwrap();
}

const WRITE: &str = "jobs::write_note";

#[test]
fn a_payload_is_written_and_read_back() {
    let payload = Write {
        text: "a \"quoted\" text".into(),
        kind: Kind::Chained,
        note: Some("n".into()),
        tags: vec!["x".into()],
        count: 7,
    };
    let json = payload.to_json();
    assert_eq!(
        json,
        r#"{"text":"a \"quoted\" text","kind":"chained","note":"n","tags":["x"],"count":7}"#
    );
    let read = Write::from_json(&json).unwrap();
    assert_eq!(read.text, payload.text);
    assert_eq!(read.kind, Kind::Chained);
    assert_eq!(read.note.as_deref(), Some("n"));
    assert_eq!((read.tags, read.count), (vec!["x".to_string()], 7));
    // A field added as an `Option` leaves old payloads readable; a required one does not.
    let old = Write::from_json(r#"{"text":"t","kind":"plain","tags":[],"count":1}"#).unwrap();
    assert_eq!(old.note, None);
    let error = Write::from_json(r#"{"text":"t","kind":"plain","tags":[]}"#)
        .err()
        .unwrap();
    assert_eq!(error, "`count` is missing");
    assert!(Doomed::from_json("{}").is_ok());
    assert_eq!(Doomed.to_json(), "{}");
}

#[test]
fn each_job_is_registered_under_its_module_path() {
    let names: Vec<&str> = balise_core::registry::jobs()
        .iter()
        .map(|j| j.name)
        .collect();
    for name in ["write_note", "flaky", "doomed", "slow"] {
        assert!(
            names.iter().any(|n| n.ends_with(&format!("::{name}"))),
            "{names:?}"
        );
    }
    let flaky = balise_core::registry::jobs()
        .iter()
        .find(|j| j.name.ends_with("::flaky"))
        .unwrap();
    assert_eq!(flaky.attempts, Some(5));
    assert_eq!(flaky.backoff, Some(Duration::from_secs(10)));
    assert_eq!(flaky.timeout, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_is_queued_with_its_request_and_run_once_it_commits() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("commit") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server();

        assert_eq!(call(&app, "POST", "/write/first").await.status, 204);
        assert_eq!(call(&app, "POST", "/write-failing/never").await.status, 409);
        assert_eq!(call(&app, "POST", "/write-later/later").await.status, 204);

        let queued = pending(db).await.unwrap();
        assert_eq!(
            queued.len(),
            2,
            "{engine:?}: the failed request queued nothing"
        );
        assert!(queued.iter().all(|job| job.job.ends_with("::write_note")));
        assert!(notes(db).await.is_empty(), "{engine:?}: nothing ran yet");

        assert_eq!(
            run_due(db).await.unwrap(),
            1,
            "{engine:?}: the delayed job waits"
        );
        assert_eq!(notes(db).await, ["first"]);
        assert_eq!(pending(db).await.unwrap().len(), 1);

        run_all(db).await.unwrap();
        assert_eq!(notes(db).await, ["first", "later"]);
        assert!(
            pending(db).await.unwrap().is_empty(),
            "{engine:?}: a job done goes"
        );
        assert!(failed(db).await.unwrap().is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_chains_the_next_one_in_its_own_transaction() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("chain") {
        let db = test_database(engine, &url).await.unwrap();

        // Queued by hand, as a handler would.
        let app = server();
        assert_eq!(call(&app, "POST", "/write/one").await.status, 204);
        // `write_note` of a `Chained` payload queues `Next`: run it from a payload row.
        insert_raw(
            db,
            "jobs::write_note",
            r#"{"text":"two","kind":"chained","tags":[],"count":1}"#,
        )
        .await;
        run_due(db).await.unwrap();
        assert_eq!(notes(db).await, ["one", "two", "two next"], "{engine:?}");
        assert!(pending(db).await.unwrap().is_empty());

        // A job that queues the next one, then fails: neither its writes nor the next job
        // are kept.
        insert_raw(db, "jobs::chain_then_fail", "{}").await;
        run_due(db).await.unwrap();
        assert_eq!(notes(db).await, ["one", "two", "two next"], "{engine:?}");
        let given_up = failed(db).await.unwrap();
        assert_eq!(given_up.len(), 1);
        assert!(pending(db).await.unwrap().is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_that_fails_is_tried_again_with_its_writes_rolled_back() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("retry") {
        let db = test_database(engine, &url).await.unwrap();
        FLAKY.store(0, Ordering::SeqCst);
        insert_raw(db, "jobs::flaky", r#"{"fail_times":2}"#).await;

        assert_eq!(run_due(db).await.unwrap(), 1);
        let waiting = pending(db).await.unwrap();
        assert_eq!(waiting.len(), 1, "{engine:?}");
        assert_eq!(waiting[0].attempts, 1);
        assert!(
            waiting[0]
                .error
                .as_deref()
                .unwrap()
                .contains("the service is down"),
            "{:?}",
            waiting[0].error
        );
        assert!(
            notes(db).await.is_empty(),
            "{engine:?}: the attempt is rolled back"
        );
        // It waits: a worker looking now finds nothing.
        assert_eq!(run_due(db).await.unwrap(), 0);

        // Without waiting, a test runs the retries.
        run_all(db).await.unwrap();
        assert_eq!(FLAKY.load(Ordering::SeqCst), 3);
        // Only the attempt that succeeded wrote: the failed ones were rolled back.
        assert_eq!(notes(db).await, ["flaky done", "partial"]);
        assert!(pending(db).await.unwrap().is_empty());
        assert!(failed(db).await.unwrap().is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_is_given_up_after_its_last_attempt_and_can_be_retried() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("given-up") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server();
        insert_raw(db, "jobs::doomed", "{}").await;

        run_all(db).await.unwrap();

        assert!(pending(db).await.unwrap().is_empty());
        let dead = failed(db).await.unwrap();
        assert_eq!(dead.len(), 1, "{engine:?}");
        assert_eq!(dead[0].attempts, 2);
        let error = dead[0].error.as_deref().unwrap();
        assert!(
            error.contains("JOB0003") || error.contains("given up"),
            "{error}"
        );
        assert!(error.contains("always down"), "{error}");
        assert!(notes(db).await.is_empty());

        // The route of the app lists it, and its "Retry" button puts it back.
        let listed = call(&app, "GET", "/failed").await;
        assert_eq!(listed.status, 200);
        let body = String::from_utf8(listed.body).unwrap();
        assert!(body.contains("jobs::doomed"), "{body}");
        let id = body
            .split("\"id\":\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        assert!(id.starts_with("job_"), "{id}");
        assert_eq!(
            call(&app, "POST", &format!("/retry/{id}")).await.status,
            204
        );
        assert_eq!(pending(db).await.unwrap().len(), 1);
        assert!(failed(db).await.unwrap().is_empty());

        // A job not given up, or not a job: JOB0007.
        let again = call(&app, "POST", &format!("/retry/{id}")).await;
        assert_eq!(again.status, 404);
        assert!(String::from_utf8(again.body).unwrap().contains("JOB0007"));
        assert_eq!(call(&app, "POST", "/retry/nonsense").await.status, 404);

        run_all(db).await.unwrap();
        assert_eq!(
            failed(db).await.unwrap().len(),
            1,
            "{engine:?}: given up again"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_that_waits_or_was_given_up_can_be_cancelled_but_not_one_that_runs() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("cancel") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server();

        // The id that enqueue returns cancels the job.
        let queued = call(&app, "POST", "/queue-later/one").await;
        assert_eq!(queued.status, 200, "{engine:?}");
        let body = String::from_utf8(queued.body).unwrap();
        let id = body
            .split("\"id\":\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .to_string();
        assert!(id.starts_with("job_"), "{id}");
        assert_eq!(pending(db).await.unwrap().len(), 1);

        // A request that fails cancels nothing.
        let refused = call(&app, "POST", &format!("/cancel-then-fail/{id}")).await;
        assert_eq!(
            refused.status,
            409,
            "{}",
            String::from_utf8_lossy(&refused.body)
        );
        assert_eq!(pending(db).await.unwrap().len(), 1, "{engine:?}");

        assert_eq!(
            call(&app, "POST", &format!("/cancel/{id}")).await.status,
            204
        );
        assert!(pending(db).await.unwrap().is_empty());
        assert_eq!(run_all(db).await.unwrap(), 0);
        assert!(notes(db).await.is_empty());

        // Twice, unknown and malformed: JOB0010.
        for path in [
            format!("/cancel/{id}"),
            "/cancel/job_nonsense".into(),
            "/cancel/nonsense".into(),
        ] {
            let gone = call(&app, "POST", &path).await;
            assert_eq!(gone.status, 404, "{path}");
            assert!(String::from_utf8(gone.body).unwrap().contains("JOB0010"));
        }

        // A job that ran is gone from the table.
        insert_raw(
            db,
            "jobs::write_note",
            r#"{"text":"ran","kind":"plain","tags":[],"count":1}"#,
        )
        .await;
        let queued_id = {
            let held = take_without_running(db).await.unwrap();
            assert_eq!(held.len(), 1);
            held[0].clone()
        };
        // Held by a worker: JOB0011 (409), the job is kept.
        let held = call(&app, "POST", &format!("/cancel/{queued_id}")).await;
        assert_eq!(held.status, 409, "{engine:?}");
        assert!(String::from_utf8(held.body).unwrap().contains("JOB0011"));
        assert_eq!(pending(db).await.unwrap().len(), 1);
        // The worker died: the lease ends and the job can go.
        expire_leases(db).await.unwrap();
        assert_eq!(
            call(&app, "POST", &format!("/cancel/{queued_id}"))
                .await
                .status,
            204
        );
        assert!(pending(db).await.unwrap().is_empty());

        insert_raw(
            db,
            "jobs::write_note",
            r#"{"text":"ran","kind":"plain","tags":[],"count":1}"#,
        )
        .await;
        let ran = take_without_running(db).await.unwrap()[0].clone();
        expire_leases(db).await.unwrap();
        run_all(db).await.unwrap();
        assert_eq!(notes(db).await, ["ran"]);
        let done = call(&app, "POST", &format!("/cancel/{ran}")).await;
        assert_eq!(done.status, 404);
        assert!(String::from_utf8(done.body).unwrap().contains("JOB0010"));

        // A job given up leaves `failed()` when cancelled.
        insert_raw(db, "jobs::doomed", "{}").await;
        run_all(db).await.unwrap();
        assert_eq!(failed(db).await.unwrap().len(), 1);
        let listed = String::from_utf8(call(&app, "GET", "/failed").await.body).unwrap();
        let dead = listed
            .split("\"id\":\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        assert_eq!(
            call(&app, "POST", &format!("/cancel/{dead}")).await.status,
            204
        );
        assert!(failed(db).await.unwrap().is_empty(), "{engine:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_panic_and_a_timeout_each_count_as_a_failed_attempt() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("panic-timeout") {
        let db = test_database(engine, &url).await.unwrap();
        insert_raw(db, "jobs::explodes", "{}").await;
        insert_raw(db, "jobs::slow", "{}").await;

        run_all(db).await.unwrap();

        let dead = failed(db).await.unwrap();
        assert_eq!(dead.len(), 2, "{engine:?}: {dead:?}");
        let explodes = dead.iter().find(|j| j.job.ends_with("::explodes")).unwrap();
        assert!(
            explodes.error.as_deref().unwrap().contains("boom"),
            "{explodes:?}"
        );
        let slow = dead.iter().find(|j| j.job.ends_with("::slow")).unwrap();
        assert!(
            slow.error.as_deref().unwrap().contains("time limit"),
            "{slow:?}"
        );
        assert!(
            notes(db).await.is_empty(),
            "{engine:?}: the timed out attempt is rolled back"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_nobody_declares_or_a_payload_it_cannot_read_is_given_up_at_once() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("unreadable") {
        let db = test_database(engine, &url).await.unwrap();
        insert_raw(db, "jobs::renamed_since", "{}").await;
        insert_raw(db, WRITE, r#"{"text":"t","kind":"plain","tags":[]}"#).await;

        run_due(db).await.unwrap();

        let dead = failed(db).await.unwrap();
        assert_eq!(dead.len(), 2, "{engine:?}");
        let unknown = dead
            .iter()
            .find(|j| j.job == "jobs::renamed_since")
            .unwrap();
        assert!(
            unknown
                .error
                .as_deref()
                .unwrap()
                .contains("no function declares")
        );
        assert_eq!(unknown.attempts, 1);
        let unreadable = dead.iter().find(|j| j.job == WRITE).unwrap();
        assert!(
            unreadable
                .error
                .as_deref()
                .unwrap()
                .contains("`count` is missing")
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_held_by_a_worker_that_died_runs_again_after_its_lease() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("lease") {
        let db = test_database(engine, &url).await.unwrap();
        insert_raw(
            db,
            WRITE,
            r#"{"text":"held","kind":"plain","tags":[],"count":1}"#,
        )
        .await;

        // A worker takes it, and dies.
        assert_eq!(take_without_running(db).await.unwrap().len(), 1);
        assert_eq!(run_due(db).await.unwrap(), 0, "{engine:?}: held");

        expire_leases(db).await.unwrap();
        assert_eq!(run_due(db).await.unwrap(), 1, "{engine:?}: taken again");
        assert_eq!(notes(db).await, ["held"]);
        assert!(pending(db).await.unwrap().is_empty());

        // Dying during the last attempt does not loop forever: attempts count at the claim.
        insert_raw(db, "jobs::explodes", "{}").await;
        take_without_running(db).await.unwrap();
        expire_leases(db).await.unwrap();
        run_due(db).await.unwrap();
        let dead = failed(db).await.unwrap();
        assert_eq!(dead.len(), 1, "{engine:?}");
        assert!(dead[0].error.as_deref().unwrap().contains("worker stopped"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_that_lost_its_lease_rolls_back_and_runs_again() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("lost") {
        let db = test_database(engine, &url).await.unwrap();
        *ONCE.lock().unwrap() = false;
        insert_raw(db, "jobs::racy", "{}").await;

        // The first attempt finds its job taken by another worker: nothing of it is kept.
        run_due(db).await.unwrap();
        assert!(
            notes(db).await.is_empty(),
            "{engine:?}: {:?}",
            notes(db).await
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_workers_never_take_the_same_job() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("claim") {
        let db = test_database(engine, &url).await.unwrap();
        for i in 0..24 {
            let text = format!("job {i}");
            let payload = format!(r#"{{"text":"{text}","kind":"plain","tags":[],"count":1}}"#);
            insert_raw(db, WRITE, &payload).await;
        }
        let workers: Vec<_> = (0..4)
            .map(|_| tokio::spawn(async move { take_without_running(db).await.unwrap() }))
            .collect();
        let mut taken = Vec::new();
        for worker in workers {
            taken.extend(worker.await.unwrap());
        }
        let total = taken.len();
        taken.sort();
        taken.dedup();
        assert_eq!(taken.len(), total, "{engine:?}: a job was taken twice");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_worker_runs_what_a_request_queued_without_a_test_calling_it() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("worker") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server();
        // The worker waits for the app to have started.
        balise_engine::run_all_startups().await.unwrap();
        balise_jobs::testing::start_worker();

        assert_eq!(call(&app, "POST", "/write/by-worker").await.status, 204);

        let mut written = false;
        for _ in 0..200 {
            if notes(db).await == ["by-worker"] {
                written = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(written, "{engine:?}: the worker never ran the job");
        assert!(pending(db).await.unwrap().is_empty());
    }
}

#[test]
fn a_scheduled_job_is_registered_with_its_schedule_and_no_payload() {
    let jobs = balise_core::registry::jobs();
    let nightly = jobs.iter().find(|j| j.name == NIGHTLY).unwrap();
    assert_eq!(nightly.schedule, Some("0 3 * * *"));
    let weekdays = jobs
        .iter()
        .find(|j| j.name.ends_with("::weekdays"))
        .unwrap();
    assert_eq!(weekdays.schedule, Some("30 8 * * mon-fri"));
    assert_eq!(weekdays.attempts, Some(2));
    // A job queued with a payload has none.
    let write = jobs.iter().find(|j| j.name == WRITE).unwrap();
    assert_eq!(write.schedule, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_schedule_is_made_once_then_queues_its_run_when_its_time_comes() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("schedule") {
        let db = test_database(engine, &url).await.unwrap();

        // The first tick makes the rows and runs nothing: no run is made up for the past.
        assert_eq!(tick(db, at("2026-06-01T10:00:00Z")).await.unwrap(), 0);
        let rows = schedules(db).await.unwrap();
        assert_eq!(rows.len(), 3, "{engine:?}");
        let nightly = rows.iter().find(|r| r.job == NIGHTLY).unwrap();
        assert_eq!(nightly.schedule, "0 3 * * * UTC");
        assert_eq!(nightly.next_run_at, at("2026-06-02T03:00:00Z"));
        assert_eq!(nightly.last_run_at, None);
        let weekdays = rows.iter().find(|r| r.job.ends_with("::weekdays")).unwrap();
        // 2026-06-01 is a Monday.
        assert_eq!(weekdays.next_run_at, at("2026-06-02T08:30:00Z"));

        // Before its time: nothing, and the same row.
        assert_eq!(tick(db, at("2026-06-02T02:59:59Z")).await.unwrap(), 0);
        assert!(pending(db).await.unwrap().is_empty());
        assert_eq!(schedules(db).await.unwrap(), rows);

        // At its time: one run, and the row moves to the next day.
        assert_eq!(tick(db, at("2026-06-02T03:00:30Z")).await.unwrap(), 1);
        let queued = pending(db).await.unwrap();
        assert_eq!(queued.len(), 1, "{engine:?}");
        assert_eq!(queued[0].job, NIGHTLY);
        let rows = schedules(db).await.unwrap();
        let nightly = rows.iter().find(|r| r.job == NIGHTLY).unwrap();
        assert_eq!(nightly.next_run_at, at("2026-06-03T03:00:00Z"));
        assert_eq!(nightly.last_run_at, Some(at("2026-06-02T03:00:30Z")));

        // The same period is not run twice.
        assert_eq!(tick(db, at("2026-06-02T03:00:31Z")).await.unwrap(), 0);
        assert_eq!(pending(db).await.unwrap().len(), 1);

        // The worker runs the job like any other, with its transaction: what it writes and
        // the job it queues commit together.
        run_due(db).await.unwrap();
        let mut written = notes(db).await;
        written.sort();
        assert_eq!(written, ["after nightly", "nightly"], "{engine:?}");
        assert!(pending(db).await.unwrap().is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_ticking_together_queue_one_run() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("schedule-race") {
        let db = test_database(engine, &url).await.unwrap();
        tick(db, at("2026-06-01T10:00:00Z")).await.unwrap();

        for round in 0..3 {
            let now = at(&format!("2026-06-0{}T03:00:10Z", 2 + round));
            let tickers: Vec<_> = (0..4)
                .map(|_| tokio::spawn(async move { tick(db, now).await.unwrap() }))
                .collect();
            for ticker in tickers {
                ticker.await.unwrap();
            }
            // One run of `nightly` a round, whatever the number of tickers: the swap of the
            // row is won once.
            let nightly = pending(db).await.unwrap();
            let nightly = nightly.iter().filter(|j| j.job == NIGHTLY).count();
            assert_eq!(nightly, round + 1, "{engine:?}: round {round}");
        }
        // `weekdays` is due from the second round: once each, in the same way.
        let all = pending(db).await.unwrap();
        assert_eq!(all.len(), 3 + 2, "{engine:?}: {all:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn runs_missed_while_no_instance_was_up_are_queued_once() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("schedule-missed") {
        let db = test_database(engine, &url).await.unwrap();
        tick(db, at("2026-06-01T10:00:00Z")).await.unwrap();

        // Down for five nights: it was due on the 2nd.
        let now = at("2026-06-07T09:00:00Z");
        assert_eq!(
            tick(db, now).await.unwrap(),
            2,
            "nightly and weekdays: one each"
        );
        assert_eq!(pending(db).await.unwrap().len(), 2, "{engine:?}");
        let rows = schedules(db).await.unwrap();
        let nightly = rows.iter().find(|r| r.job == NIGHTLY).unwrap();
        assert_eq!(nightly.next_run_at, at("2026-06-08T03:00:00Z"));
        // 2026-06-07 is a Sunday: weekdays waits for Monday.
        let weekdays = rows.iter().find(|r| r.job.ends_with("::weekdays")).unwrap();
        assert_eq!(weekdays.next_run_at, at("2026-06-08T08:30:00Z"));
        assert_eq!(tick(db, now).await.unwrap(), 0, "{engine:?}: nothing more");

        // A time set by hand in the past works the same.
        set_next_run(db, NIGHTLY, at("2026-01-01T03:00:00Z"))
            .await
            .unwrap();
        assert_eq!(tick(db, now).await.unwrap(), 1);
        assert_eq!(pending(db).await.unwrap().len(), 3);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_schedule_changed_in_the_code_is_worked_out_again_without_a_run() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("schedule-changed") {
        let db = test_database(engine, &url).await.unwrap();
        tick(db, at("2026-06-01T10:00:00Z")).await.unwrap();

        // The row says it was worked out for another schedule.
        set_schedule(db, NIGHTLY, "0 5 * * * UTC").await.unwrap();
        set_next_run(db, NIGHTLY, at("2026-01-01T00:00:00Z"))
            .await
            .unwrap();
        assert_eq!(tick(db, at("2026-06-02T02:00:00Z")).await.unwrap(), 0);
        let rows = schedules(db).await.unwrap();
        let nightly = rows.iter().find(|r| r.job == NIGHTLY).unwrap();
        assert_eq!(nightly.schedule, "0 3 * * * UTC");
        assert_eq!(nightly.next_run_at, at("2026-06-02T03:00:00Z"));
        assert!(pending(db).await.unwrap().is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scheduled_job_is_tested_by_calling_its_function() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("schedule-function") {
        let db = test_database(engine, &url).await.unwrap();
        // No ticking in tests: the function is the job.
        weekdays(db).await.unwrap();
        assert_eq!(notes(db).await, ["weekdays"], "{engine:?}");
        assert!(pending(db).await.unwrap().is_empty());
    }
}

fn json_field(body: &[u8], key: &str) -> String {
    let text = String::from_utf8(body.to_vec()).unwrap();
    let needle = format!("\"{key}\":\"");
    text.split(&needle)
        .nth(1)
        .unwrap_or_else(|| panic!("missing `{key}` in {text}"))
        .split('"')
        .next()
        .unwrap()
        .to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn unique_job_skips_equal_payload_and_returns_pending_id() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("unique-dedup") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server();

        // Twice in the same request transaction: one row, same id.
        let pair = call(&app, "POST", "/unique-twice/alpha").await;
        assert_eq!(pair.status, 200, "{engine:?}");
        let first = json_field(&pair.body, "first");
        let second = json_field(&pair.body, "second");
        assert_eq!(first, second, "{engine:?}");
        assert_eq!(pending(db).await.unwrap().len(), 1, "{engine:?}");

        // Again in a separate request while still pending: skipped, returns same id.
        let again = call(&app, "POST", "/unique/alpha").await;
        assert_eq!(again.status, 200, "{engine:?}");
        let again_id = json_field(&again.body, "id");
        assert_eq!(again_id, first, "{engine:?}");
        assert_eq!(pending(db).await.unwrap().len(), 1, "{engine:?}");

        // Different payload for the same unique job: queued separately.
        let beta = call(&app, "POST", "/unique/beta").await;
        assert_eq!(beta.status, 200, "{engine:?}");
        let beta_id = json_field(&beta.body, "id");
        assert_ne!(beta_id, first, "{engine:?}");

        // Different unique job with identical JSON payload: does not collide.
        let other = call(&app, "POST", "/unique-other/alpha").await;
        assert_eq!(other.status, 200, "{engine:?}");
        assert_eq!(pending(db).await.unwrap().len(), 3, "{engine:?}");

        // Non-unique job still queues duplicates for equal payloads.
        assert_eq!(call(&app, "POST", "/write/dup").await.status, 204);
        assert_eq!(call(&app, "POST", "/write/dup").await.status, 204);
        assert_eq!(pending(db).await.unwrap().len(), 5, "{engine:?}");

        // Run all due: each unique job ran once, non-unique ran twice.
        run_due(db).await.unwrap();
        let mut written = notes(db).await;
        written.sort();
        assert_eq!(
            written,
            ["dup", "dup", "other:alpha", "unique:alpha", "unique:beta",],
            "{engine:?}"
        );
        assert!(pending(db).await.unwrap().is_empty());

        // After completion, the same payload can be queued again with a new id.
        let after = call(&app, "POST", "/unique/alpha").await;
        assert_eq!(after.status, 200, "{engine:?}");
        let after_id = json_field(&after.body, "id");
        assert_ne!(after_id, first, "{engine:?}");

        // After cancel, the same payload can be queued again with a new id.
        let cancelled = call(&app, "POST", &format!("/cancel/{after_id}")).await;
        assert_eq!(cancelled.status, 204, "{engine:?}");
        let after_cancel = call(&app, "POST", "/unique/alpha").await;
        assert_eq!(after_cancel.status, 200, "{engine:?}");
        let after_cancel_id = json_field(&after_cancel.body, "id");
        assert_ne!(after_cancel_id, after_id, "{engine:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn unique_job_skips_while_running_and_while_waiting_for_retry() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("unique-running-retry") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server();

        // While running (claimed by a worker): duplicate enqueue is skipped and returns held id.
        let first = call(&app, "POST", "/unique/inflight").await;
        let first_id = json_field(&first.body, "id");
        let taken = take_without_running(db).await.unwrap();
        assert_eq!(taken, [first_id.as_str()], "{engine:?}");

        let during = call(&app, "POST", "/unique/inflight").await;
        assert_eq!(during.status, 200, "{engine:?}");
        let during_id = json_field(&during.body, "id");
        assert_eq!(during_id, first_id, "{engine:?}");
        assert_eq!(pending(db).await.unwrap().len(), 1, "{engine:?}");

        expire_leases(db).await.unwrap();
        run_due(db).await.unwrap();

        // While waiting for retry (attempts > 0, failed_at IS NULL): duplicate enqueue is
        // skipped and does not reset run_at / backoff.
        let flaky = call(&app, "POST", "/unique-flaky/backoff").await;
        let flaky_id = json_field(&flaky.body, "id");
        run_due(db).await.unwrap();
        let waiting = pending(db).await.unwrap();
        assert_eq!(waiting.len(), 1, "{engine:?}");
        assert_eq!(waiting[0].attempts, 1, "{engine:?}");
        let backoff_run_at = waiting[0].run_at;

        let dup = call(&app, "POST", "/unique-flaky/backoff").await;
        assert_eq!(dup.status, 200, "{engine:?}");
        let dup_id = json_field(&dup.body, "id");
        assert_eq!(dup_id, flaky_id, "{engine:?}");
        let still_waiting = pending(db).await.unwrap();
        assert_eq!(still_waiting.len(), 1, "{engine:?}");
        assert_eq!(still_waiting[0].run_at, backoff_run_at, "{engine:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn unique_job_retry_conflict_and_retry_all() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("unique-retry") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server();

        // Fail a unique job once: it is given up and stays in failed().
        let first = call(&app, "POST", "/unique-doomed/conflict").await;
        let first_id = json_field(&first.body, "id");
        run_due(db).await.unwrap();
        assert_eq!(failed(db).await.unwrap().len(), 1, "{engine:?}");
        assert!(pending(db).await.unwrap().is_empty(), "{engine:?}");

        // After being given up, a fresh run with the same payload can be queued.
        let fresh = call(&app, "POST", "/unique-doomed/conflict").await;
        let fresh_id = json_field(&fresh.body, "id");
        assert_ne!(fresh_id, first_id, "{engine:?}");
        assert_eq!(pending(db).await.unwrap().len(), 1, "{engine:?}");
        assert_eq!(failed(db).await.unwrap().len(), 1, "{engine:?}");

        // Retrying the failed row while the fresh run is pending fails with 409 / JOB0012.
        let retry = call(&app, "POST", &format!("/retry/{first_id}")).await;
        assert_eq!(retry.status, 409, "{engine:?}");
        let body = String::from_utf8(retry.body).unwrap();
        assert!(body.contains("JOB0012"), "{engine:?}: {body}");

        // Also create two failed rows for another unique payload ("twice") and two failed
        // non-unique Doomed rows.
        call(&app, "POST", "/unique-doomed/twice").await;
        call(&app, "POST", "/doomed").await;
        call(&app, "POST", "/doomed").await;
        run_all(db).await.unwrap();
        // Now failed: 2 x "conflict", 1 x "twice", 2 x non-unique Doomed.
        // Fail "twice" one more time so it has 2 failed rows, and queue a pending "conflict".
        call(&app, "POST", "/unique-doomed/twice").await;
        run_all(db).await.unwrap();
        call(&app, "POST", "/unique-doomed/conflict").await;

        // State before retry_all:
        // - pending: 1 ("conflict")
        // - failed: 2 x "conflict" (skipped: already pending),
        //           2 x "twice" (only 1 retried, 1 stays failed),
        //           2 x non-unique Doomed (both retried).
        assert_eq!(pending(db).await.unwrap().len(), 1, "{engine:?}");
        assert_eq!(failed(db).await.unwrap().len(), 6, "{engine:?}");

        let retried = retry_all(db).await.unwrap();
        assert_eq!(retried, 3, "{engine:?}: 2 non-unique + 1 unique 'twice'");
        assert_eq!(pending(db).await.unwrap().len(), 4, "{engine:?}");
        assert_eq!(failed(db).await.unwrap().len(), 3, "{engine:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn scheduled_unique_job_skips_tick_while_pending_or_running() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("schedule-unique") {
        let db = test_database(engine, &url).await.unwrap();

        let job = balise_core::registry::jobs()
            .iter()
            .find(|j| j.name == YEARLY_UNIQUE)
            .unwrap();
        assert_eq!(job.schedule, Some("0 0 1 1 *"));
        assert!(job.unique);

        // Initialize schedules.
        assert_eq!(tick(db, at("2026-06-01T10:00:00Z")).await.unwrap(), 0);

        // First due tick queues 1 run.
        set_next_run(db, YEARLY_UNIQUE, at("2026-06-01T11:00:00Z"))
            .await
            .unwrap();
        assert_eq!(tick(db, at("2026-06-01T11:00:10Z")).await.unwrap(), 1);
        assert_eq!(pending(db).await.unwrap().len(), 1, "{engine:?}");

        // Next tick while previous run is still pending: skipped (0 queued, still 1 pending).
        set_next_run(db, YEARLY_UNIQUE, at("2026-06-01T12:00:00Z"))
            .await
            .unwrap();
        assert_eq!(tick(db, at("2026-06-01T12:00:10Z")).await.unwrap(), 0);
        assert_eq!(pending(db).await.unwrap().len(), 1, "{engine:?}");

        // Next tick while previous run is claimed/running: still skipped.
        let taken = take_without_running(db).await.unwrap();
        assert_eq!(taken.len(), 1, "{engine:?}");
        set_next_run(db, YEARLY_UNIQUE, at("2026-06-01T13:00:00Z"))
            .await
            .unwrap();
        assert_eq!(tick(db, at("2026-06-01T13:00:10Z")).await.unwrap(), 0);
        assert_eq!(pending(db).await.unwrap().len(), 1, "{engine:?}");

        // Once the run finishes, the next tick queues a new run.
        expire_leases(db).await.unwrap();
        run_due(db).await.unwrap();
        assert_eq!(notes(db).await, ["yearly_unique"], "{engine:?}");
        assert!(pending(db).await.unwrap().is_empty(), "{engine:?}");

        set_next_run(db, YEARLY_UNIQUE, at("2026-06-01T14:00:00Z"))
            .await
            .unwrap();
        assert_eq!(tick(db, at("2026-06-01T14:00:10Z")).await.unwrap(), 1);
        assert_eq!(pending(db).await.unwrap().len(), 1, "{engine:?}");
    }
}

#[derive(Output)]
struct Fed {
    done: bool,
}

/// A source has no transaction: what it writes, queues and sends is committed on its own,
/// while it runs.
#[channel("/jobs-feed")]
async fn jobs_feed() -> Result<Channel<Fed>> {
    Ok(Channel::fed_by(
        async move |channels: Channels, db: Db, jobs: Jobs, mailer: Mailer| {
            note(db, "from the source").await?;
            let next = |text: &str| Next { text: text.into() };
            let later = jobs
                .enqueue_in(next("never"), Duration::from_secs(3600))
                .await?;
            jobs.cancel(&later).await?;
            jobs.enqueue(next("queued by the source")).await?;
            assert!(jobs.failed().await?.is_empty());
            mailer
                .send(Mail {
                    to: "someone@example.com".into(),
                    subject: "From a source".into(),
                    text: "Hello".into(),
                    html: None,
                })
                .await?;
            channels.publish(jobs_feed(), Fed { done: true });
            std::future::pending::<()>().await;
            Ok(())
        },
    ))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_writes_queues_and_sends_without_a_transaction() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("source") {
        let db = test_database(engine, &url).await.unwrap();
        let (session, mut frames) =
            balise_engine::subscribe_test(server(), "/jobs-feed", &[]).await;
        let wait = Duration::from_secs(5);
        frames.within(wait).await.expect("subscribed");
        let event = frames.within(wait).await.expect("what the source did");
        assert!(event.to_json().contains(r#""done":true"#), "{event:?}");
        assert_eq!(notes(db).await, ["from the source"], "{engine:?}");
        assert_eq!(pending(db).await.unwrap().len(), 1, "{engine:?}");
        run_due(db).await.unwrap();
        assert_eq!(
            notes(db).await,
            ["from the source", "queued by the source"],
            "{engine:?}"
        );
        let mails = balise_mail::testing::Captured::default();
        balise_mail::testing::capturing(mails.clone(), balise_mail::testing::send_waiting(db))
            .await;
        assert_eq!(mails.lock().unwrap().len(), 1, "{engine:?}");
        session.leave().await;
    }
}
