//! The functions of `#[balise::startup]`: run in order before the first request, each as a
//! task does, on SQLite and, with `BALISE_TEST_POSTGRES`, on PostgreSQL (`just
//! test-postgres`). In a test binary of its own: the models of a binary are its tables.

use std::sync::Mutex;
use std::time::Duration;

use balise::__private::Startup;
use balise::__private::orm::{Engine, test_database};
use balise::prelude::*;
use balise_core::registry;
use balise_core::task::task_future;

#[derive(Model, Debug)]
#[model(public)]
pub struct Job {
    pub id: JobId,
    pub name: String,
}

/// The order the registered functions ran in.
static RAN: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// Where one function reads what the one before wrote, and spawns a task that reads what it
/// wrote itself: the task starts once the function has committed.
#[balise::startup]
async fn first(db: Db) -> Result<()> {
    RAN.lock().unwrap().push("first");
    Job::create(
        db,
        NewJob {
            name: "first".into(),
        },
    )
    .await?;
    balise::spawn(async move |db: Db| {
        let sees_first = Job::query()
            .filter(|j| j.name.eq("first"))
            .exists(db)
            .await?;
        let name = if sees_first {
            "task saw first"
        } else {
            "task saw nothing"
        };
        Job::create(db, NewJob { name: name.into() }).await?;
        Ok(())
    });
    Ok(())
}

#[balise::startup]
async fn second(db: Db) -> Result<()> {
    RAN.lock().unwrap().push("second");
    let sees_first = Job::query()
        .filter(|j| j.name.eq("first"))
        .exists(db)
        .await?;
    let name = if sees_first {
        "second saw first"
    } else {
        "second saw nothing"
    };
    Job::create(db, NewJob { name: name.into() }).await?;
    Ok(())
}

/// A startup function that writes, spawns a task, then fails.
fn failing() -> Startup {
    async fn doomed(db: Db) -> Result<()> {
        Job::create(
            db,
            NewJob {
                name: "doomed".into(),
            },
        )
        .await?;
        balise::spawn(async move |db: Db| {
            Job::create(
                db,
                NewJob {
                    name: "doomed task".into(),
                },
            )
            .await?;
            Ok(())
        });
        Err(std::io::Error::other("the queue is gone").into())
    }
    Startup {
        name: "startup::doomed",
        run: || task_future(doomed),
        file: "src/doomed.rs",
        line: 7,
    }
}

fn panicking() -> Startup {
    async fn crashes(_db: Db) -> Result<()> {
        panic!("the table is not there");
    }
    Startup {
        name: "startup::crashes",
        run: || task_future(crashes),
        file: "src/crashes.rs",
        line: 3,
    }
}

fn databases() -> Vec<(Engine, String)> {
    let path = std::env::temp_dir().join("balise-startup.sqlite3");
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

async fn exists(db: Db, name: &'static str) -> bool {
    Job::query()
        .filter(|j| j.name.eq(name))
        .exists(db)
        .await
        .unwrap()
}

/// Waits for what a task writes, which starts after the function that spawned it returns.
async fn wait_for(db: Db, name: &'static str) -> bool {
    for _ in 0..200 {
        if exists(db, name).await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    false
}

#[test]
fn the_functions_are_in_the_order_of_their_lines() {
    let names: Vec<&str> = registry::startups().iter().map(|s| s.name).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(
        names[0].ends_with("::first") && names[1].ends_with("::second"),
        "{names:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_functions_run_in_order_and_their_tasks_start_once_they_have_committed() {
    let _one = ONE.lock().await;
    for (engine, url) in databases() {
        RAN.lock().unwrap().clear();
        let db = test_database(engine, &url).await.unwrap();

        balise_engine::run_all_startups().await.unwrap();

        assert_eq!(*RAN.lock().unwrap(), ["first", "second"], "{engine:?}");
        assert!(
            exists(db, "second saw first").await,
            "{engine:?}: the order"
        );
        assert!(
            wait_for(db, "task saw first").await,
            "{engine:?}: the task read before the commit"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_function_that_fails_stops_the_startup_and_keeps_nothing() {
    let _one = ONE.lock().await;
    for (engine, url) in databases() {
        let db = test_database(engine, &url).await.unwrap();
        let (doomed, never) = (
            failing(),
            Startup {
                name: "startup::never",
                ..failing()
            },
        );

        let event = balise_engine::run_startups(&[&doomed, &never])
            .await
            .unwrap_err();

        let text = event.render_text(false);
        assert!(text.contains("RUN0013"), "{engine:?}: {text}");
        assert!(text.contains("startup::doomed"), "{engine:?}: {text}");
        assert!(text.contains("the queue is gone"), "{engine:?}: {text}");
        assert!(text.contains("src/doomed.rs:7"), "{engine:?}: {text}");
        assert!(
            !exists(db, "doomed").await,
            "{engine:?}: its write was kept"
        );
        // A task it spawned never starts.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            !exists(db, "doomed task").await,
            "{engine:?}: its task started"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_function_that_panics_stops_the_startup() {
    let _one = ONE.lock().await;
    for (engine, url) in databases() {
        test_database(engine, &url).await.unwrap();
        let crashes = panicking();

        let event = balise_engine::run_startups(&[&crashes]).await.unwrap_err();

        let text = event.render_text(false);
        assert!(text.contains("RUN0013"), "{engine:?}: {text}");
        assert!(text.contains("startup::crashes"), "{engine:?}: {text}");
        assert!(
            text.contains("the table is not there"),
            "{engine:?}: {text}"
        );
    }
}
