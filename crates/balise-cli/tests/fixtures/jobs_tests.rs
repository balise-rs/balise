use balise::prelude::*;
use balise::test::*;

use crate::orders::model::Order;

async fn seen(db: Db) -> Result<u64> {
    Ok(Order::query().filter(|o| o.note.eq("seen")).count(db).await?)
}

#[balise::test]
async fn a_task_sees_the_row_its_request_created(app: TestApp, db: Db) -> Result<()> {
    app.post("/jobs/spawn").send().await.assert_status(204);
    assert_eq!(seen(db).await?, 1);
    Ok(())
}

#[balise::test]
async fn a_failed_request_starts_no_task(app: TestApp, db: Db) -> Result<()> {
    app.post("/jobs/refused").send().await.assert_status(409);
    assert_eq!(Order::query().count(db).await?, 0);
    assert_eq!(seen(db).await?, 0);
    Ok(())
}

#[balise::test]
async fn a_task_spawned_after_the_commit_sees_the_row(app: TestApp, db: Db) -> Result<()> {
    app.post("/jobs/after-commit").send().await.assert_status(204);
    assert_eq!(seen(db).await?, 1);
    Ok(())
}

#[balise::test]
async fn a_task_of_a_task_starts_once_its_parent_has_committed(
    app: TestApp,
    db: Db,
) -> Result<()> {
    app.post("/jobs/nested").send().await.assert_status(204);
    assert_eq!(seen(db).await?, 1);
    Ok(())
}

/// A `db` used outside a request, as a test does, gives the tasks it starts the test's database.
#[balise::test]
async fn a_task_started_after_a_commit_of_the_test_has_its_database(db: Db) -> Result<()> {
    db.after_commit(async move {
        balise::spawn(async move |db: Db| {
            Order::create(db, super::new_order()).await?;
            Ok(())
        });
        Ok(())
    });
    for _ in 0..100 {
        if Order::query().count(db).await? == 1 {
            return Ok(());
        }
        balise::blocking(|| std::thread::sleep(std::time::Duration::from_millis(20))).await;
    }
    panic!("the task did not write in the test's database");
}
