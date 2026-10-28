//! Tests of sign-up and sign-in, through the routes, as the front end calls them. Each
//! `#[balise::test]` has a database of its own, with the schema of the migrations and no
//! rows.

use balise::test::*;

use super::api::CurrentUserView;

#[balise::test]
async fn a_user_signs_up_then_signs_in_again(app: TestApp) {
    let body = json!({ "username": "Ann", "password": "correct horse" });
    let res = app.post("/auth/sign-up").body(body).send().await;
    res.assert_status(201);
    // Signed in: the next requests carry the session.
    let me: CurrentUserView = app.get("/auth/me").send().await.json();
    assert_eq!(me.username, "ann");
    app.post("/auth/sign-out").send().await.assert_status(204);
    app.get("/auth/me").send().await.assert_status(401);
    let body = json!({ "username": "ann", "password": "correct horse" });
    app.post("/auth/sign-in")
        .body(body)
        .send()
        .await
        .assert_status(200);
}

#[balise::test]
async fn a_username_taken_is_said(app: TestApp) {
    let body = json!({ "username": "ann", "password": "correct horse" });
    app.post("/auth/sign-up")
        .body(body)
        .send()
        .await
        .assert_status(201);
    let body = json!({ "username": "ANN", "password": "battery staple" });
    let res = app.post("/auth/sign-up").body(body).send().await;
    res.assert_status(409);
    assert_eq!(res.error().code(), "DB0027");
}
