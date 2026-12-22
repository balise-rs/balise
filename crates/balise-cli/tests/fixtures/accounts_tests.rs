use balise::prelude::*;
use balise::test::*;

use super::{Me, Visits};

#[balise::test]
async fn a_session_follows_the_requests_of_a_test(app: TestApp) -> Result<()> {
    let me: Me = app.get("/accounts/me").send().await.json();
    assert_eq!(me.user, None);
    app.post("/accounts/ann/sign-in").send().await.assert_status(204);
    let me: Me = app.get("/accounts/me").send().await.json();
    assert_eq!(me.user.as_deref(), Some("ann"));
    app.post("/accounts/sign-out").send().await.assert_status(204);
    let me: Me = app.get("/accounts/me").send().await.json();
    assert_eq!(me.user, None);
    Ok(())
}

#[balise::test]
async fn a_channel_reads_the_session_of_a_test(app: TestApp) -> Result<()> {
    app.subscribe("/accounts/ann/live").await.assert_status(403);
    app.post("/accounts/ann/sign-in").send().await.assert_status(204);
    app.subscribe("/accounts/ann/live").await.assert_status(200);
    app.subscribe("/accounts/bob/live").await.assert_status(403);
    Ok(())
}

#[balise::test]
async fn a_source_reads_and_writes_the_database_of_its_test(app: TestApp) -> Result<()> {
    let mut live = app.subscribe("/accounts/visits/hall").await;
    for _ in 0..3 {
        let visits: Visits = live.next().await.expect("the count").json();
        assert_eq!(visits.count, 1);
    }
    Ok(())
}

#[balise::test]
async fn another_test_has_its_own_source(app: TestApp) -> Result<()> {
    let mut live = app.subscribe("/accounts/visits/hall").await;
    for _ in 0..3 {
        let visits: Visits = live.next().await.expect("the count").json();
        assert_eq!(visits.count, 1);
    }
    Ok(())
}
