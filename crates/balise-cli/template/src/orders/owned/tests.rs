//! Tests of the orders. Each `#[balise::test]` has a database of its own, with the schema of
//! the migrations and no rows: `db: Db` reads and writes it, `app: TestApp` calls the routes
//! on it, signed in with `app.sign_in_as(&user)`. The factories fill it.

use balise::prelude::*;
use balise::test::*;

use super::api::{CreateOrder, OrderView};
use super::model::{Order, OrderStatus};
use crate::users::model::User;

#[balise::test]
async fn a_new_order_is_pending(db: Db) -> Result<()> {
    // Its owner, a user, is created with it.
    let order = Order::fake().set(|o| o.quantity = 3).create(db).await?;
    assert_eq!(order.status, OrderStatus::Pending);
    assert_eq!(order.quantity, 3);
    Ok(())
}

#[balise::test]
async fn an_order_is_created_through_the_api(app: TestApp, db: Db) -> Result<()> {
    let ann = User::fake().create(db).await?;
    app.sign_in_as(&ann).await;
    let input = CreateOrder::fake().set(|i| i.quantity = 2);
    let res = app.post("/orders").body(input).send().await;
    res.assert_status(201);
    let order: OrderView = res.json();
    assert_eq!(order.quantity, 2);
    let res = app.get(&format!("/orders/{}", order.id)).send().await;
    res.assert_status(200);
    Ok(())
}

#[balise::test]
async fn another_users_order_is_not_found(app: TestApp, db: Db) -> Result<()> {
    let theirs = Order::fake().create(db).await?;
    let ann = User::fake().create(db).await?;
    app.sign_in_as(&ann).await;
    let res = app.get(&format!("/orders/{}", theirs.id)).send().await;
    res.assert_status(404);
    assert_eq!(res.error().code(), "DB0042");
    Ok(())
}

#[balise::test]
async fn orders_are_for_signed_in_users(app: TestApp) {
    let res = app.get("/orders").send().await;
    res.assert_status(401);
    assert_eq!(res.error().code(), "AUTH0004");
}

#[balise::test]
async fn a_quantity_out_of_its_rules_is_refused(app: TestApp, db: Db) -> Result<()> {
    let ann = User::fake().create(db).await?;
    app.sign_in_as(&ann).await;
    let body = json!({ "quantity": 0, "unit_price_cents": 100, "contact": "ann@example.com" });
    let res = app.post("/orders").body(body).send().await;
    res.assert_status(422);
    assert_eq!(res.error().fields(), [("quantity", "VAL0006")]);
    Ok(())
}
