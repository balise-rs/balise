//! Tests of sign-up, sign-in and password reset, through the routes, as the front end calls
//! them: a test follows the link of a mail as the user would, from `app.mails()`. Each
//! `#[balise::test]` has a database of its own, with the schema of the migrations and no
//! rows.

use balise::prelude::*;
use balise::test::*;

use super::api::CurrentUserView;
use crate::users::model::{NewUser, User};

/// The token of the link of the last mail sent to `to`.
async fn token_mailed_to(app: &TestApp, to: &str) -> String {
    let mails = app.mails().await;
    let mail = mails.iter().rev().find(|m| m.to == to).expect("a mail");
    let link = mail.links().into_iter().next().expect("a link");
    link.split_once("token=").expect("a token").1.to_string()
}

async fn confirmed_user(db: Db, email: &str, password: &str) -> Result<User> {
    User::create(
        db,
        NewUser {
            email: email.into(),
            password_hash: auth::hash_password(password).await?,
            confirmed_at: Some(DateTime::now()),
        },
    )
    .await
}

#[balise::test]
async fn a_user_signs_up_and_chooses_their_password_from_the_link(app: TestApp) {
    let res = app
        .post("/auth/sign-up")
        .body(json!({ "email": "Ann@example.com" }))
        .send()
        .await;
    res.assert_status(204);
    let token = token_mailed_to(&app, "ann@example.com").await;
    let body = json!({ "token": token, "password": "correct horse" });
    let res = app.post("/auth/confirm").body(body).send().await;
    res.assert_status(200);
    // Signed in: the next requests carry the session.
    let me: CurrentUserView = app.get("/auth/me").send().await.json();
    assert_eq!(me.email, "ann@example.com");
    app.post("/auth/sign-out").send().await.assert_status(204);
    app.get("/auth/me").send().await.assert_status(401);
    let body = json!({ "email": "ann@example.com", "password": "correct horse" });
    app.post("/auth/sign-in")
        .body(body)
        .send()
        .await
        .assert_status(200);
}

#[balise::test]
async fn signing_up_with_an_email_taken_answers_the_same(app: TestApp, db: Db) -> Result<()> {
    confirmed_user(db, "ann@example.com", "correct horse").await?;
    let res = app
        .post("/auth/sign-up")
        .body(json!({ "email": "ann@example.com" }))
        .send()
        .await;
    res.assert_status(204);
    // The owner is told, by mail only.
    let mails = app.mails().await;
    assert_eq!(mails.last().unwrap().subject, "You already have an account");
    Ok(())
}

#[balise::test]
async fn a_forgotten_password_is_reset_from_the_mail(app: TestApp, db: Db) -> Result<()> {
    confirmed_user(db, "ann@example.com", "correct horse").await?;
    let body = json!({ "email": "ann@example.com" });
    let res = app.post("/auth/password-reset").body(body).send().await;
    res.assert_status(204);
    let token = token_mailed_to(&app, "ann@example.com").await;
    let body = json!({ "token": token, "password": "battery staple" });
    let res = app
        .post("/auth/password-reset/confirm")
        .body(body.clone())
        .send()
        .await;
    res.assert_status(200);
    // The link works once.
    let res = app
        .post("/auth/password-reset/confirm")
        .body(body)
        .send()
        .await;
    assert_eq!(res.error().code(), "AUTH0005");
    let old = json!({ "email": "ann@example.com", "password": "correct horse" });
    let res = app.post("/auth/sign-in").body(old).send().await;
    assert_eq!(res.error().code(), "AUTH0001");
    Ok(())
}
