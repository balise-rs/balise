//! Tests of the users. Each `#[balise::test]` has a database of its own, with the schema of
//! the migrations and no rows.

use balise::prelude::*;

use super::model::{NewUser, User};

#[balise::test]
async fn a_user_signs_in_once_their_email_is_confirmed(db: Db) -> Result<()> {
    let user = User::create(
        db,
        NewUser {
            email: "ann@example.com".into(),
            password_hash: balise::auth::hash_password("correct horse").await?,
            confirmed_at: Some(DateTime::now()),
        },
    )
    .await?;
    // Compared in lowercase, without the spaces around it.
    let signed_in = User::authenticate(db, " Ann@example.com", "correct horse").await?;
    assert_eq!(signed_in.id, user.id);
    let wrong = User::authenticate(db, "ann@example.com", "wrong").await;
    assert_eq!(wrong.err().map(|e| e.code()), Some("AUTH0001"));
    Ok(())
}
