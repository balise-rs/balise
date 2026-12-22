//! Durable jobs: queued in the transaction of the request, run by the worker, tried again
//! when they fail, given up after their last attempt, claimed by one worker only. On SQLite,
//! and on PostgreSQL when `TEST_BALISE_POSTGRES` holds the URL of a database the tests may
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
    claim_at, claim_at_queuing, expire_leases, failed, insert_rate, pending, prune_stale_rates,
    rate_count, retry_all, run_all, run_due, schedules, set_next_run, set_schedule,
    take_without_running, tick,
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

#[balise::job(schedule = "0 0 2 1 *", concurrency = 1, rate = "1/h")]
async fn yearly_limited(db: Db) -> Result<()> {
    note(db, "yearly_limited").await
}

#[derive(JobArgs)]
struct SingleSlot {
    text: String,
}

#[derive(JobArgs)]
struct DoubleSlot {
    text: String,
}

#[derive(JobArgs)]
struct TwoPerMinute {
    text: String,
}

#[derive(JobArgs)]
struct OnePerMinute {
    text: String,
}

#[derive(JobArgs)]
struct PacedFast {
    text: String,
}

#[derive(JobArgs)]
struct LimitedUnique {
    text: String,
}

#[balise::job(concurrency = 1)]
async fn single_slot(args: SingleSlot, db: Db) -> Result<()> {
    note(db, &format!("single:{}", args.text)).await
}

#[balise::job(concurrency = 2)]
async fn double_slot(args: DoubleSlot, db: Db) -> Result<()> {
    note(db, &format!("double:{}", args.text)).await
}

#[balise::job(rate = "2/m")]
async fn two_per_minute(args: TwoPerMinute, db: Db) -> Result<()> {
    note(db, &format!("rate2:{}", args.text)).await
}

#[balise::job(rate = "1/m")]
async fn one_per_minute(args: OnePerMinute, db: Db) -> Result<()> {
    note(db, &format!("rate1:{}", args.text)).await
}

#[balise::job(rate = "1/300ms")]
async fn paced_fast(args: PacedFast, db: Db) -> Result<()> {
    note(db, &format!("paced:{}", args.text)).await
}

#[balise::job(concurrency = 1, rate = "2/m", unique)]
async fn limited_unique(args: LimitedUnique, db: Db) -> Result<()> {
    note(db, &format!("limuniq:{}", args.text)).await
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
const YEARLY_LIMITED: &str = "jobs::yearly_limited";
const SINGLE_SLOT: &str = "jobs::single_slot";
const DOUBLE_SLOT: &str = "jobs::double_slot";
const TWO_PER_MINUTE: &str = "jobs::two_per_minute";
const ONE_PER_MINUTE: &str = "jobs::one_per_minute";
const PACED_FAST: &str = "jobs::paced_fast";
const LIMITED_UNIQUE: &str = "jobs::limited_unique";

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

#[post("/queue-rate-burst")]
async fn queue_rate_burst(jobs: Jobs) -> Result<NoContent> {
    for i in 0..4 {
        jobs.enqueue(TwoPerMinute {
            text: format!("b{i}"),
        })
        .await?;
    }
    Ok(NoContent)
}

#[post("/queue-single-burst")]
async fn queue_single_burst(jobs: Jobs) -> Result<NoContent> {
    for i in 0..3 {
        jobs.enqueue(SingleSlot {
            text: format!("s{i}"),
        })
        .await?;
    }
    Ok(NoContent)
}

#[post("/limited-unique/{text}")]
async fn queue_limited_unique(text: Path<String>, jobs: Jobs) -> Result<Queued> {
    let id = jobs
        .enqueue(LimitedUnique {
            text: text.to_string(),
        })
        .await?;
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
    match std::env::var("TEST_BALISE_POSTGRES") {
        Ok(url) => targets.push((Engine::Postgres, url)),
        Err(_) => {
            eprintln!("PostgreSQL skipped: set TEST_BALISE_POSTGRES, or run `just test-postgres`")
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
        assert_eq!(rows.len(), 4, "{engine:?}");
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

#[test]
fn limited_jobs_are_registered_with_their_concurrency_and_rate() {
    use balise_core::registry::JobRate;
    let find = |name: &str| {
        balise_core::registry::jobs()
            .iter()
            .find(|j| j.name == name)
            .unwrap_or_else(|| panic!("missing job {name}"))
    };
    let unlimited = find(WRITE);
    assert_eq!(unlimited.concurrency, None);
    assert_eq!(unlimited.rate, None);

    let single = find(SINGLE_SLOT);
    assert_eq!(single.concurrency, Some(1));
    assert_eq!(single.rate, None);

    let rated = find(TWO_PER_MINUTE);
    assert_eq!(rated.concurrency, None);
    assert_eq!(
        rated.rate,
        Some(JobRate {
            count: 2,
            period: Duration::from_secs(60),
        })
    );

    let combined = find(LIMITED_UNIQUE);
    assert_eq!(combined.concurrency, Some(1));
    assert_eq!(
        combined.rate,
        Some(JobRate {
            count: 2,
            period: Duration::from_secs(60),
        })
    );
    assert!(combined.unique);

    let scheduled = find(YEARLY_LIMITED);
    assert_eq!(scheduled.schedule, Some("0 0 2 1 *"));
    assert_eq!(scheduled.concurrency, Some(1));
    assert_eq!(
        scheduled.rate,
        Some(JobRate {
            count: 1,
            period: Duration::from_secs(3600),
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrency_limit_holds_across_concurrent_workers() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("concurrency") {
        let db = test_database(engine, &url).await.unwrap();
        for i in 0..10 {
            insert_raw(db, SINGLE_SLOT, &format!(r#"{{"text":"one-{i}"}}"#)).await;
        }
        let workers: Vec<_> = (0..4)
            .map(|_| tokio::spawn(async move { take_without_running(db).await.unwrap() }))
            .collect();
        let mut taken = Vec::new();
        for worker in workers {
            taken.extend(worker.await.unwrap());
        }
        assert_eq!(taken.len(), 1, "{engine:?}: concurrency = 1");
        let queued = pending(db).await.unwrap();
        assert_eq!(queued.len(), 10, "{engine:?}");
        assert_eq!(
            queued.iter().filter(|j| j.attempts == 0).count(),
            9,
            "{engine:?}: blocked runs burn no attempts"
        );

        // Now add 10 runs of a `concurrency = 2` job alongside the saturated `single_slot`.
        for i in 0..10 {
            insert_raw(db, DOUBLE_SLOT, &format!(r#"{{"text":"two-{i}"}}"#)).await;
        }
        let workers: Vec<_> = (0..4)
            .map(|_| tokio::spawn(async move { take_without_running(db).await.unwrap() }))
            .collect();
        let mut taken2 = Vec::new();
        for worker in workers {
            taken2.extend(worker.await.unwrap());
        }
        assert_eq!(taken2.len(), 2, "{engine:?}: concurrency = 2");
        let double_pending: Vec<_> = pending(db)
            .await
            .unwrap()
            .into_iter()
            .filter(|j| j.job == DOUBLE_SLOT)
            .collect();
        assert_eq!(
            double_pending.iter().filter(|j| j.attempts == 0).count(),
            8,
            "{engine:?}: blocked runs of concurrency = 2 burn no attempts"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn dead_worker_lease_expiry_frees_concurrency_slot() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("concurrency-lease") {
        let db = test_database(engine, &url).await.unwrap();
        for i in 0..3 {
            insert_raw(db, SINGLE_SLOT, &format!(r#"{{"text":"d{i}"}}"#)).await;
        }
        // One worker claims a run and dies without finishing it.
        assert_eq!(
            take_without_running(db).await.unwrap().len(),
            1,
            "{engine:?}"
        );
        // Another claim takes 0 and leaves the 2 queued rows untouched (attempts == 0).
        assert!(
            take_without_running(db).await.unwrap().is_empty(),
            "{engine:?}"
        );
        let waiting = pending(db).await.unwrap();
        assert_eq!(waiting.len(), 3, "{engine:?}");
        assert_eq!(waiting.iter().filter(|j| j.attempts == 0).count(), 2);

        // Once the lease expires, `run_due` reclaims the expired job and drains the rest.
        expire_leases(db).await.unwrap();
        assert_eq!(run_due(db).await.unwrap(), 3, "{engine:?}");
        assert_eq!(
            notes(db).await,
            ["single:d0", "single:d1", "single:d2"],
            "{engine:?}"
        );
        assert!(pending(db).await.unwrap().is_empty(), "{engine:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rate_limit_enforces_rolling_window_across_concurrent_workers() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("rate-window") {
        let db = test_database(engine, &url).await.unwrap();
        for i in 0..5 {
            insert_raw(db, TWO_PER_MINUTE, &format!(r#"{{"text":"r{i}"}}"#)).await;
        }
        let t0 = DateTime::now() + Duration::from_secs(1);

        // Four concurrent workers at t0 claim exactly 2 total.
        let workers: Vec<_> = (0..4)
            .map(|_| tokio::spawn(async move { claim_at(db, 10, t0).await.unwrap() }))
            .collect();
        let mut taken = Vec::new();
        for worker in workers {
            taken.extend(worker.await.unwrap().0);
        }
        assert_eq!(taken.len(), 2, "{engine:?}: rate = 2/m");

        // At t0 + 30s, the window is still full: 0 claimed, next_at == t0 + 60s, 3 untouched.
        let (mid, next_at) = claim_at(db, 10, t0 + Duration::from_secs(30))
            .await
            .unwrap();
        assert!(mid.is_empty(), "{engine:?}");
        assert_eq!(
            next_at,
            Some(t0 + Duration::from_secs(60)),
            "{engine:?}: next_at points to window opening"
        );
        let waiting = pending(db).await.unwrap();
        assert_eq!(waiting.iter().filter(|j| j.attempts == 0).count(), 3);

        // At t0 + 60s, the window opens, expired entries are pruned, and 2 more are claimed.
        let (later, _) = claim_at(db, 10, t0 + Duration::from_secs(60))
            .await
            .unwrap();
        assert_eq!(later.len(), 2, "{engine:?}");
        assert_eq!(
            rate_count(db, Some(TWO_PER_MINUTE)).await.unwrap(),
            2,
            "{engine:?}: expired rows pruned"
        );
        let waiting = pending(db).await.unwrap();
        assert_eq!(waiting.iter().filter(|j| j.attempts == 0).count(), 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrency_rate_and_unique_hold_together() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("combined-limits") {
        let db = test_database(engine, &url).await.unwrap();
        let app = server();

        // Unique deduplicates equal payloads while distinct payloads queue separately.
        let a1 = json_field(&call(&app, "POST", "/limited-unique/a").await.body, "id");
        let a2 = json_field(&call(&app, "POST", "/limited-unique/a").await.body, "id");
        assert_eq!(a1, a2, "{engine:?}: unique dedup");
        let _b = json_field(&call(&app, "POST", "/limited-unique/b").await.body, "id");
        let _c = json_field(&call(&app, "POST", "/limited-unique/c").await.body, "id");
        assert_eq!(pending(db).await.unwrap().len(), 3, "{engine:?}");

        let t0 = DateTime::now() + Duration::from_secs(1);
        // Concurrency = 1 caps simultaneous claims to 1 even though rate allows 2/m.
        let (first, _) = claim_at(db, 10, t0).await.unwrap();
        assert_eq!(first.len(), 1, "{engine:?}: concurrency = 1");
        let (blocked_by_conc, _) = claim_at(db, 10, t0).await.unwrap();
        assert!(blocked_by_conc.is_empty(), "{engine:?}: still active");

        // Finish all due via `run_due` after expiring the held lease? No, test fresh DB flow:
        // Expire lease to let `run_due` run: `t0` already recorded 1 rate start, so `run_due`
        // (at `now <= t0`, within the 60s window) runs 1 more (reaching 2/m) and leaves 2 pending!
        expire_leases(db).await.unwrap();
        assert_eq!(run_due(db).await.unwrap(), 1, "{engine:?}: rate 2/m cap");
        assert_eq!(pending(db).await.unwrap().len(), 2, "{engine:?}");

        // `run_all` bypasses rate while still respecting concurrency = 1, draining the rest.
        assert_eq!(run_all(db).await.unwrap(), 2, "{engine:?}");
        assert!(pending(db).await.unwrap().is_empty(), "{engine:?}");
        assert_eq!(
            notes(db).await,
            ["limuniq:a", "limuniq:b", "limuniq:c"],
            "{engine:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_limited_job_queued_during_a_claim_is_not_taken_past_its_limit() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("limit-race") {
        let db = test_database(engine, &url).await.unwrap();
        // The one run `concurrency = 1` allows is held, and the rate of 1/m is used up.
        insert_raw(db, SINGLE_SLOT, r#"{"text":"held"}"#).await;
        insert_raw(db, ONE_PER_MINUTE, r#"{"text":"first"}"#).await;
        let t0 = DateTime::now() + Duration::from_secs(60);
        assert_eq!(claim_at(db, 10, t0).await.unwrap().0.len(), 2);

        for (job, text) in [(SINGLE_SLOT, "single"), (ONE_PER_MINUTE, "rate")] {
            // Only an unlimited job is due when the claim lists them.
            insert_raw(
                db,
                WRITE,
                &format!(r#"{{"text":"{text}","kind":"plain","tags":[],"count":1}}"#),
            )
            .await;
            let taken = claim_at_queuing(db, 10, t0, job, &format!(r#"{{"text":"{text}"}}"#))
                .await
                .unwrap();
            assert_eq!(taken.len(), 1, "{engine:?}: {job} taken past its limit");
            let waiting = pending(db).await.unwrap();
            assert!(
                waiting.iter().any(|j| j.job == job && j.attempts == 0),
                "{engine:?}: {job} still queued"
            );
        }
        assert_eq!(rate_count(db, Some(ONE_PER_MINUTE)).await.unwrap(), 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn blocked_limited_jobs_do_not_head_of_line_block_other_jobs() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("no-hol-blocking") {
        let db = test_database(engine, &url).await.unwrap();
        // Enqueue 10 runs of a concurrency = 1 job and 10 runs of a rate = 1/m job first.
        for i in 0..10 {
            insert_raw(db, SINGLE_SLOT, &format!(r#"{{"text":"s{i}"}}"#)).await;
            insert_raw(db, ONE_PER_MINUTE, &format!(r#"{{"text":"r{i}"}}"#)).await;
        }
        let t0 = DateTime::now() + Duration::from_secs(1);
        // Saturate both limited jobs at t0 (1 each).
        let (saturated, _) = claim_at(db, 20, t0).await.unwrap();
        assert_eq!(saturated.len(), 2, "{engine:?}");

        // Now enqueue 3 unlimited jobs and 2 runs of a `concurrency = 2` job (later run_at).
        for i in 0..3 {
            insert_raw(
                db,
                WRITE,
                &format!(r#"{{"text":"u{i}","kind":"plain","tags":[],"count":1}}"#),
            )
            .await;
        }
        for i in 0..2 {
            insert_raw(db, DOUBLE_SLOT, &format!(r#"{{"text":"d{i}"}}"#)).await;
        }

        let t1 = DateTime::now() + Duration::from_secs(2);
        let (taken, next_at) = claim_at(db, 20, t1).await.unwrap();
        assert_eq!(
            taken.len(),
            5,
            "{engine:?}: 3 unlimited + 2 double_slot claimed despite 18 blocked rows ahead"
        );
        assert_eq!(
            next_at,
            Some(t0 + Duration::from_secs(60)),
            "{engine:?}: reports rate window opening of blocked job"
        );

        let all_pending = pending(db).await.unwrap();
        let untouched_single = all_pending
            .iter()
            .filter(|j| j.job == SINGLE_SLOT && j.attempts == 0)
            .count();
        let untouched_rate = all_pending
            .iter()
            .filter(|j| j.job == ONE_PER_MINUTE && j.attempts == 0)
            .count();
        assert_eq!(untouched_single, 9, "{engine:?}");
        assert_eq!(untouched_rate, 9, "{engine:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn worker_wakes_for_short_rate_window_faster_than_poll() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("worker-rate-wakeup") {
        let db = test_database(engine, &url).await.unwrap();
        balise_engine::run_all_startups().await.unwrap();
        balise_jobs::testing::start_worker();

        let started = std::time::Instant::now();
        for i in 0..3 {
            insert_raw(db, PACED_FAST, &format!(r#"{{"text":"p{i}"}}"#)).await;
        }
        // Wake the worker as a commit would, then wait for all 3 runs of `1/300ms`.
        let mut done = false;
        for _ in 0..100 {
            if notes(db).await.len() == 3 {
                done = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let elapsed = started.elapsed();
        assert!(done, "{engine:?}: worker did not finish all 3 runs");
        assert!(
            elapsed >= Duration::from_millis(550),
            "{engine:?}: ran too fast ({elapsed:?}), did not respect 1/300ms"
        );
        assert!(
            elapsed < Duration::from_secs(3),
            "{engine:?}: took too long ({elapsed:?}), waited for 5s jobs.poll"
        );
        assert_eq!(
            notes(db).await,
            ["paced:p0", "paced:p1", "paced:p2"],
            "{engine:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_rate_rows_are_pruned_globally_by_age() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("rate-prune") {
        let db = test_database(engine, &url).await.unwrap();
        let now = DateTime::now();
        let old = now - Duration::from_secs(25 * 3600);
        let recent = now - Duration::from_secs(3600);

        // Rows from a renamed/removed job and a job whose rate limit was removed, plus a recent row.
        insert_rate(db, "removed::old_job", old).await.unwrap();
        insert_rate(db, WRITE, old).await.unwrap();
        insert_rate(db, TWO_PER_MINUTE, recent).await.unwrap();
        assert_eq!(rate_count(db, None).await.unwrap(), 3, "{engine:?}");

        let pruned = prune_stale_rates(db, now).await.unwrap();
        assert_eq!(
            pruned, 2,
            "{engine:?}: removed both stale rows across all jobs"
        );
        assert_eq!(
            rate_count(db, Some("removed::old_job")).await.unwrap(),
            0,
            "{engine:?}"
        );
        assert_eq!(rate_count(db, Some(WRITE)).await.unwrap(), 0, "{engine:?}");
        assert_eq!(
            rate_count(db, Some(TWO_PER_MINUTE)).await.unwrap(),
            1,
            "{engine:?}: recent row kept"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn run_due_keeps_to_the_rate_and_run_all_does_not_wait_for_it() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("run-rate") {
        let db = test_database(engine, &url).await.unwrap();
        for i in 0..4 {
            insert_raw(db, TWO_PER_MINUTE, &format!(r#"{{"text":"r{i}"}}"#)).await;
        }
        // What `send()` calls runs what the rate allows.
        assert_eq!(run_due(db).await.unwrap(), 2, "{engine:?}");
        assert_eq!(notes(db).await.len(), 2, "{engine:?}");
        let left = pending(db).await.unwrap();
        assert_eq!(left.len(), 2, "{engine:?}");
        assert!(left.iter().all(|j| j.attempts == 0), "{engine:?}");

        // What `app.jobs().run()` calls runs the rest without waiting for the window.
        assert_eq!(run_all(db).await.unwrap(), 2, "{engine:?}");
        assert!(pending(db).await.unwrap().is_empty(), "{engine:?}");
        assert_eq!(notes(db).await.len(), 4, "{engine:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn run_due_and_run_all_stop_at_a_held_concurrency_place() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("run-held") {
        let db = test_database(engine, &url).await.unwrap();
        for i in 0..3 {
            insert_raw(db, SINGLE_SLOT, &format!(r#"{{"text":"held{i}"}}"#)).await;
        }
        assert_eq!(take_without_running(db).await.unwrap().len(), 1);

        // The one place is taken: both return without running or looping.
        assert_eq!(run_due(db).await.unwrap(), 0, "{engine:?}");
        assert_eq!(run_all(db).await.unwrap(), 0, "{engine:?}");
        let left = pending(db).await.unwrap();
        assert_eq!(left.len(), 3, "{engine:?}");
        assert_eq!(left.iter().filter(|j| j.attempts == 0).count(), 2);

        // Once it is free, `run_all` runs all 3, one at a time.
        expire_leases(db).await.unwrap();
        assert_eq!(run_all(db).await.unwrap(), 3, "{engine:?}");
        assert!(pending(db).await.unwrap().is_empty(), "{engine:?}");
        assert_eq!(notes(db).await.len(), 3, "{engine:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn run_due_runs_a_concurrency_limited_burst_one_after_the_other() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("run-burst") {
        let db = test_database(engine, &url).await.unwrap();
        for i in 0..3 {
            insert_raw(db, SINGLE_SLOT, &format!(r#"{{"text":"b{i}"}}"#)).await;
        }
        assert_eq!(run_due(db).await.unwrap(), 3, "{engine:?}");
        assert!(pending(db).await.unwrap().is_empty(), "{engine:?}");
        assert_eq!(notes(db).await.len(), 3, "{engine:?}");
    }
}

fn test_app_files() -> balise_core::config::load::Files {
    use balise_core::config::Migration;
    use balise_core::config::load::Files;
    use balise_orm::{diff, migration, snapshot::Snapshot, sql, tables};

    let engine = Engine::Sqlite;
    let empty = Snapshot::empty(engine);
    let models = Snapshot::of(engine, &tables(engine).unwrap());
    let changes = diff::diff(&empty, &models, &[]).unwrap().changes;
    let steps = sql::steps(&changes, &empty, &models);
    let sql = migration::render(
        &["The models of the jobs TestApp test."],
        &[],
        false,
        &steps,
        &migration::Parsed::default(),
    );
    let migration = Migration {
        name: "0001_create",
        sql: Box::leak(sql.into_boxed_str()),
        schema: Box::leak(models.to_json().into_boxed_str()),
    };
    Files {
        config: "[database]\nengine = \"sqlite\"\n",
        budgets: "",
        crate_name: "jobs_test_app",
        version: "0.1.0",
        commit: None,
        root: env!("CARGO_MANIFEST_DIR"),
        migrations: Box::leak(Box::new([migration])),
        assets: &[],
    }
}

#[test]
fn test_app_send_enforces_rate_and_jobs_run_drains() {
    let _one = ONE.blocking_lock();
    balise::__private::test::run_with(
        test_app_files(),
        "test_app_jobs_rate",
        true,
        |mut ctx| async move {
            let app = ctx.app();
            let db = ctx.db();

            // Route queues 4 runs of `two_per_minute` (`rate = "2/m"`): `send()` runs 2
            // and leaves 2 pending with attempts == 0.
            app.post("/queue-rate-burst")
                .send()
                .await
                .assert_status(204);
            assert_eq!(notes(db).await.len(), 2);
            let left = app.jobs().pending().await;
            assert_eq!(left.len(), 2);
            assert!(left.iter().all(|j| j.attempts == 0));

            // `app.jobs().run()` drains the remaining 2 without waiting for the rate window.
            app.jobs().run().await;
            assert!(app.jobs().pending().await.is_empty());
            assert_eq!(notes(db).await.len(), 4);
        },
    );
}

#[test]
fn test_app_jobs_run_respects_concurrency_without_looping() {
    let _one = ONE.blocking_lock();
    balise::__private::test::run_with(
        test_app_files(),
        "test_app_jobs_concurrency",
        true,
        |mut ctx| async move {
            let app = ctx.app();
            let db = ctx.db();

            // Hold 1 run of `single_slot` (`concurrency = 1`) with 2 more queued:
            // `app.jobs().run()` respects `concurrency = 1` and returns cleanly without
            // looping forever, leaving the 2 queued rows untouched (attempts == 0).
            for i in 0..3 {
                insert_raw(db, SINGLE_SLOT, &format!(r#"{{"text":"held{i}"}}"#)).await;
            }
            assert_eq!(take_without_running(db).await.unwrap().len(), 1);
            app.jobs().run().await;
            let left = app.jobs().pending().await;
            assert_eq!(left.len(), 3);
            assert_eq!(left.iter().filter(|j| j.attempts == 0).count(), 2);

            // Expiring the lease lets `app.jobs().run()` drain all 3 sequentially.
            app.jobs().expire_leases().await;
            app.jobs().run().await;
            assert!(app.jobs().pending().await.is_empty());
            assert_eq!(notes(db).await.len(), 3);
        },
    );
}

#[test]
fn test_app_send_runs_concurrency_limited_burst_sequentially() {
    let _one = ONE.blocking_lock();
    balise::__private::test::run_with(
        test_app_files(),
        "test_app_jobs_single_burst",
        true,
        |mut ctx| async move {
            let app = ctx.app();
            let db = ctx.db();

            // `concurrency = 1`: `send()` runs all 3 sequentially.
            app.post("/queue-single-burst")
                .send()
                .await
                .assert_status(204);
            assert_eq!(notes(db).await.len(), 3);
            assert!(app.jobs().pending().await.is_empty());
        },
    );
}
