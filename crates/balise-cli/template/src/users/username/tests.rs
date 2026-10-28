//! Tests of the users. Each `#[balise::test]` has a database of its own, with the schema of
//! the migrations and no rows.

use balise::prelude::*;

use super::model::{NewUser, User};

#[balise::test]
async fn a_user_signs_in_with_their_username(db: Db) -> Result<()> {
    let user = User::create(
        db,
        NewUser {
            username: "ann".into(),
            password_hash: balise::auth::hash_password("correct horse").await?,
        },
    )
    .await?;
    // Compared in lowercase, without the spaces around it.
    let signed_in = User::authenticate(db, " Ann", "correct horse").await?;
    assert_eq!(signed_in.id, user.id);
    let wrong = User::authenticate(db, "ann", "wrong").await;
    assert_eq!(wrong.err().map(|e| e.code()), Some("AUTH0001"));
    Ok(())
}
