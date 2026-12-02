//! The `dev` dataset: what the dev database holds from the first run, so that each screen
//! shows credible data. The same rows each time it is loaded.

use balise::prelude::*;
{{#if example}}// balise:orders
use crate::orders::model::Order;
// /balise:orders
{{/if}}{{#if auth}}
use crate::users::model::{NewUser, User};
{{/if}}// balise:generate imports

#[balise::seed]
async fn dev(db: Db) -> Result<()> {
    // One line per model, between the marks of its resource, which `balise remove resource`
    // takes away with it. `balise generate resource` writes its lines above
    // `balise:generate rows`. A block that uses the rows of another comes after it: move the
    // block of a new parent above those of the rows that refer to it.
{{#if email}}    // Who to sign in as: ann@example.com, with the password `password`.
    let ann = User::create(
        db,
        NewUser {
            email: "ann@example.com".into(),
            password_hash: auth::hash_password("password").await?,
            confirmed_at: Some(DateTime::now()),
        },
    )
    .await?;
{{/if}}{{#if username}}    // Who to sign in as: ann, with the password `password`.
    let ann = User::create(
        db,
        NewUser {
            username: "ann".into(),
            password_hash: auth::hash_password("password").await?,
        },
    )
    .await?;
{{/if}}{{#if example}}    // balise:orders
{{/if}}{{#if owned_orders}}    Order::fake()
        .owned_by(Owner::trusted(ann.id, "the user of the dev dataset"))
        .create_many(db, 20)
        .await?;
{{/if}}{{#if public_orders}}    Order::fake().create_many(db, 20).await?;
{{/if}}{{#if example}}    // /balise:orders
{{/if}}{{#if auth}}    // The rows of the user, for a model owned by its users: `.owned_by(Owner::trusted(ann.id, …))`.
    let _ = ann;
{{/if}}    // balise:generate rows
    let _ = db;
    Ok(())
}
