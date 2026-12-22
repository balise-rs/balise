//! The lines `balise dev` says about jobs: each step, once, in order, with the job's name and
//! id. In a test binary of its own, with one test: the logger and the worker are the
//! process's. On SQLite, and on PostgreSQL when `TEST_BALISE_POSTGRES` holds the URL of a
//! database the tests may empty (`just test-postgres`).

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use balise::__private::orm::{Engine, test_database};
use balise::__private::routes;
use balise::prelude::*;
use balise_core::config::{Config, Environment};
use balise_core::event::Level;
use balise_core::log::{Format, Logger, Sink};
use balise_core::router::Router;
use balise_core::time::DateTime;
use balise_engine::{Call, CallBody, Server};
use balise_jobs::testing::{run_all, run_due, set_next_run, start_worker};

#[derive(Model, Debug)]
#[model(public)]
pub struct Note {
    pub id: NoteId,
    pub text: String,
}

#[derive(JobArgs)]
struct Parent;

#[derive(JobArgs)]
struct Child;

#[derive(JobArgs)]
struct CommitThenFail;

#[derive(JobArgs)]
struct Flaky;

#[derive(JobArgs)]
struct Once;

#[derive(JobArgs)]
struct Gated {
    n: u32,
}

#[derive(JobArgs)]
struct Paced {
    n: u32,
}

#[balise::job]
async fn parent(_: Parent, jobs: Jobs) -> Result<()> {
    jobs.enqueue(Child).await?;
    Ok(())
}

#[balise::job]
async fn child(_: Child) -> Result<()> {
    Ok(())
}

#[balise::job(attempts = 1)]
async fn commit_then_fail(_: CommitThenFail, db: Db, jobs: Jobs) -> Result<()> {
    jobs.enqueue(Child).await?;
    db.commit().await?;
    Err(std::io::Error::other("after the commit").into())
}

#[balise::job(attempts = 2, backoff = "1s")]
async fn flaky(_: Flaky) -> Result<()> {
    Err(std::io::Error::other("down").into())
}

#[balise::job(unique)]
async fn once(_: Once) -> Result<()> {
    Ok(())
}

static OPEN: AtomicBool = AtomicBool::new(false);

#[balise::job(concurrency = 1)]
async fn gated(_: Gated) -> Result<()> {
    while !OPEN.load(Ordering::SeqCst) {
        balise::sleep(Duration::from_millis(10)).await;
    }
    Ok(())
}

#[balise::job(rate = "1/2s")]
async fn paced(_: Paced) -> Result<()> {
    Ok(())
}

#[balise::job(schedule = "0 3 * * *")]
async fn nightly() -> Result<()> {
    Ok(())
}

#[derive(Debug, AppError)]
pub enum RouteError {
    #[error(status = 409, code = "LIN0001", message = "refused", fix = "nothing")]
    Refused,
}

#[post("/chain")]
async fn chain(jobs: Jobs) -> Result<NoContent> {
    jobs.enqueue(Parent).await?;
    Ok(NoContent)
}

#[post("/refused")]
async fn refused(jobs: Jobs) -> Result<NoContent> {
    jobs.enqueue(Child).await?;
    Err(RouteError::Refused.into())
}

#[post("/savepoint")]
async fn savepoint(db: Db, jobs: Jobs) -> Result<NoContent> {
    let undone: Result<()> = db
        .transaction(async move |_| {
            jobs.enqueue(Child).await?;
            Err(RouteError::Refused.into())
        })
        .await;
    assert!(undone.is_err());
    Ok(NoContent)
}

#[post("/commit-then-fail")]
async fn queue_commit_then_fail(jobs: Jobs) -> Result<NoContent> {
    jobs.enqueue(CommitThenFail).await?;
    Ok(NoContent)
}

#[post("/flaky")]
async fn queue_flaky(jobs: Jobs) -> Result<NoContent> {
    jobs.enqueue(Flaky).await?;
    Ok(NoContent)
}

#[post("/retry/{id}")]
async fn retry(id: Path<String>, jobs: Jobs) -> Result<NoContent> {
    jobs.retry(&id).await?;
    Ok(NoContent)
}

#[post("/later-then-cancel")]
async fn later_then_cancel(jobs: Jobs) -> Result<NoContent> {
    let id = jobs.enqueue_in(Child, Duration::from_secs(3600)).await?;
    jobs.cancel(&id).await?;
    Ok(NoContent)
}

#[post("/once-twice")]
async fn once_twice(jobs: Jobs) -> Result<NoContent> {
    jobs.enqueue_in(Once, Duration::from_secs(3600)).await?;
    jobs.enqueue(Once).await?;
    Ok(NoContent)
}

#[post("/gated")]
async fn queue_gated(jobs: Jobs) -> Result<NoContent> {
    for n in 0..3 {
        jobs.enqueue(Gated { n }).await?;
    }
    Ok(NoContent)
}

#[post("/paced")]
async fn queue_paced(jobs: Jobs) -> Result<NoContent> {
    for n in 0..3 {
        jobs.enqueue(Paced { n }).await?;
    }
    Ok(NoContent)
}

fn databases() -> Vec<(Engine, String)> {
    let path = common::temp_sqlite("job-lines");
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

async fn call(server: &Arc<Server>, path: &str) -> u16 {
    let call = Call {
        method: "POST".into(),
        path: format!("/api{path}"),
        query: String::new(),
        headers: Vec::new(),
        body: CallBody::Bytes(Vec::new()),
    };
    balise_engine::answer(server.clone(), call, false)
        .await
        .status
}

/// The lines logged so far.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    fn clear(&self) {
        self.0.lock().unwrap().clear();
    }

    /// The lines about jobs and schedules that hold `text`.
    fn with(&self, text: &str) -> Vec<String> {
        let lines = self.0.lock().unwrap();
        lines.iter().filter(|l| l.contains(text)).cloned().collect()
    }

    async fn wait(&self, text: &str, count: usize) {
        for _ in 0..600 {
            if self.with(text).len() >= count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!(
            "no {count} lines with `{text}`:\n{}",
            self.0.lock().unwrap().join("\n")
        );
    }

    /// Where the first line with `text` is.
    fn at(&self, text: &str) -> usize {
        let lines = self.0.lock().unwrap();
        lines
            .iter()
            .position(|l| l.contains(text))
            .unwrap_or_else(|| panic!("no line with `{text}`:\n{}", lines.join("\n")))
    }
}

/// The id a job's line names.
fn id_of(line: &str) -> String {
    let at = line.find("(`job_").expect("an id") + 2;
    line[at..].split('`').next().unwrap().to_string()
}

fn name(job: &str) -> String {
    format!("`job_lines::{job}`")
}

#[tokio::test(flavor = "multi_thread")]
async fn each_step_of_a_job_is_said_once_in_order() {
    let log = Log::default();
    assert!(balise_core::log::install(Logger {
        format: Format::Text,
        min_level: Level::Info,
        color: false,
        sink: Sink::Memory(log.0.clone()),
    }));
    let config = Config::defaults(Environment::Test);
    let router = Router::build(routes(), &config.api_base()).unwrap();
    let app = Arc::new(Server::new(router, &config));
    let targets = databases();

    // With no worker started, as in a `TestApp`, nothing is said about jobs.
    let db = test_database(targets[0].0, &targets[0].1).await.unwrap();
    assert_eq!(call(&app, "/chain").await, 204);
    run_due(db).await.unwrap();
    run_all(db).await.unwrap();
    assert!(log.with("Job `").is_empty(), "{:?}", log.with("Job `"));
    assert!(log.with("Schedule `").is_empty());

    balise_engine::run_all_startups().await.unwrap();
    for (i, (engine, url)) in targets.iter().enumerate() {
        let db = if i == 0 {
            db
        } else {
            test_database(*engine, url).await.unwrap()
        };
        log.clear();
        OPEN.store(false, Ordering::SeqCst);
        if i == 0 {
            start_worker();
            // The next run of a schedule, when the worker starts.
            log.wait("Schedule `job_lines::nightly` (0 3 * * * UTC): next run", 1)
                .await;
        }
        steps(&app, db, &log).await;
    }
}

async fn steps(app: &Arc<Server>, db: Db, log: &Log) {
    // A chain: each step, in order, the child queued before its parent is done.
    log.clear();
    assert_eq!(call(app, "/chain").await, 204);
    log.wait(&format!("{} (", name("child")), 3).await;
    let parent = name("parent");
    let child = name("child");
    let order: Vec<usize> = [
        (&parent, ") queued"),
        (&parent, ") started, attempt 1 of 5"),
        (&child, ") queued"),
        (&parent, ") done in "),
        (&child, ") started, attempt 1 of 5"),
        (&child, ") done in "),
    ]
    .iter()
    .map(|(job, step)| {
        let lines = log.with(job);
        let line = lines.iter().find(|l| l.contains(step));
        log.at(line.unwrap_or_else(|| panic!("no `{step}` in {lines:?}")))
    })
    .collect();
    assert!(order.is_sorted(), "{order:?}");
    for job in [&parent, &child] {
        let lines = log.with(job);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines.iter().all(|l| id_of(l) == id_of(&lines[0])));
    }

    // What is rolled back was never queued.
    log.clear();
    assert_eq!(call(app, "/refused").await, 409);
    assert_eq!(call(app, "/savepoint").await, 204);
    assert!(log.with("Job `").is_empty(), "{:?}", log.with("Job `"));

    // What `db.commit()` committed is, even when the job then fails, with one line for it.
    log.clear();
    assert_eq!(call(app, "/commit-then-fail").await, 204);
    log.wait(&format!("{child} ("), 3).await;
    log.wait("JOB0003", 1).await;
    let failures = log.with("was given up");
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0].contains(&id_of(&log.with(&name("commit_then_fail"))[0])),
        "{failures:?}"
    );
    assert!(log.with(") done in ").len() == 1, "the child only");

    // A failure is one line each, `JOB0001` then `JOB0003`; a retry queues the job again.
    log.clear();
    assert_eq!(call(app, "/flaky").await, 204);
    log.wait("was given up", 1).await;
    let flaky = name("flaky");
    let lines = log.with(&flaky);
    let id = id_of(&lines[0]);
    assert_eq!(lines.len(), 5, "{lines:?}");
    for (line, step) in lines.iter().zip([
        "queued",
        "started, attempt 1 of 2",
        "failed (attempt 1 of 2)",
        "started, attempt 2 of 2",
        "was given up",
    ]) {
        assert!(line.contains(step) && line.contains(&id), "{lines:?}");
    }
    log.clear();
    // The line comes just before the row says the job is given up.
    let mut status = 404;
    while status == 404 {
        tokio::time::sleep(Duration::from_millis(25)).await;
        status = call(app, &format!("/retry/{id}")).await;
    }
    assert_eq!(status, 204);
    log.wait("was given up", 1).await;
    assert!(log.with(&flaky)[0].contains("queued"), "{lines:?}");

    // Delayed and cancelled; a unique job skipped is no step.
    log.clear();
    assert_eq!(call(app, "/later-then-cancel").await, 204);
    let lines = log.with(&child);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].contains("queued, to run at "), "{lines:?}");
    assert!(lines[1].contains("cancelled"), "{lines:?}");
    log.clear();
    assert_eq!(call(app, "/once-twice").await, 204);
    assert_eq!(log.with(&name("once")).len(), 1);

    // Held by its concurrency: said once, however many claim passes follow.
    log.clear();
    assert_eq!(call(app, "/gated").await, 204);
    log.wait("held by `concurrency = 1`", 2).await;
    for _ in 0..3 {
        assert_eq!(call(app, "/chain").await, 204);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(log.with("held by").len(), 2, "{:?}", log.with("held by"));
    OPEN.store(true, Ordering::SeqCst);
    let gated = name("gated");
    log.wait(&format!("{gated} ("), 3 * 3 + 2).await;
    assert_eq!(log.with("held by").len(), 2, "{:?}", log.with("held by"));

    // Held by its rate, with when it runs.
    log.clear();
    assert_eq!(call(app, "/paced").await, 204);
    let paced = name("paced");
    log.wait(&format!("{paced} ("), 3 * 3 + 2).await;
    let held = log.with("held by `rate = \"1/2s\"`, next run at ");
    assert_eq!(held.len(), 2, "{held:?}");
    assert_ne!(id_of(&held[0]), id_of(&held[1]));

    // A run queued by the schedule, and the next one.
    log.clear();
    set_next_run(
        db,
        "job_lines::nightly",
        DateTime::now() - Duration::from_secs(60),
    )
    .await
    .unwrap();
    assert_eq!(call(app, "/chain").await, 204);
    log.wait("Schedule `job_lines::nightly`", 1).await;
    log.wait(&format!("{} (", name("nightly")), 3).await;
    assert!(log.at(&format!("{} (", name("nightly"))) < log.at("Schedule `"));
}
