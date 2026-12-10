use balise::prelude::*;
use balise::test::*;

#[balise::test]
async fn the_guard_refuses_a_request_without_the_token(app: TestApp) -> Result<()> {
    app.setting("cron.token", "s3cret");
    app.post("/cron/run").send().await.assert_status(401);
    let res = app.post("/cron/run").bearer("wrong").send().await;
    res.assert_status(401);
    assert_eq!(res.error().code(), "CRN0001");
    app.post("/cron/run")
        .header("authorization", "Basic s3cret")
        .send()
        .await
        .assert_status(401);
    Ok(())
}

#[balise::test]
async fn the_token_lets_the_request_through(app: TestApp) -> Result<()> {
    app.setting("cron.token", "s3cret");
    let res = app
        .post("/cron/run")
        .bearer("s3cret")
        .header("X-Job", "weekly")
        .send()
        .await;
    res.assert_status(200);
    res.assert_json_includes(json!({ "job": "weekly" }));
    Ok(())
}

#[balise::test]
async fn each_test_has_its_own_token(app: TestApp) -> Result<()> {
    app.setting("cron.token", "other");
    app.post("/cron/run").bearer("s3cret").send().await.assert_status(401);
    app.post("/cron/run").bearer("other").send().await.assert_status(200);
    Ok(())
}

#[balise::test]
async fn without_a_token_set_the_route_answers_a_coded_error(app: TestApp) -> Result<()> {
    let res = app.post("/cron/run").bearer("s3cret").send().await;
    res.assert_status(500);
    assert_eq!(res.error().code(), "CFG0016");
    Ok(())
}
