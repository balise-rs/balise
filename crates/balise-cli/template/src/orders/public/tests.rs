//! Tests of the orders. Each `#[balise::test]` has a database of its own, with the schema of
//! the migrations and no rows: `db: Db` reads and writes it, `app: TestApp` calls the routes
//! on it. The factories fill it.

use balise::prelude::*;
use balise::test::*;

use super::api::{CreateOrder, OrderView};
use super::model::{Order, OrderStatus};

#[balise::test]
async fn a_new_order_is_pending(db: Db) -> Result<()> {
    let order = Order::fake().set(|o| o.quantity = 3).create(db).await?;
    assert_eq!(order.status, OrderStatus::Pending);
    assert_eq!(Order::get(db, order.id).await?.quantity, 3);
    Ok(())
}

#[balise::test]
async fn an_order_is_created_through_the_api(app: TestApp, db: Db) -> Result<()> {
    let input = CreateOrder::fake().set(|i| i.quantity = 2);
    let res = app.post("/orders").body(input).send().await;
    res.assert_status(201);
    let order: OrderView = res.json();
    assert_eq!(order.quantity, 2);
    assert_eq!(Order::get(db, order.id).await?.status, OrderStatus::Pending);
    Ok(())
}

#[balise::test]
async fn a_quantity_out_of_its_rules_is_refused(app: TestApp) {
    let body = json!({ "quantity": 0, "unit_price_cents": 100, "contact": "ann@example.com" });
    let res = app.post("/orders").body(body).send().await;
    res.assert_status(422);
    assert_eq!(res.error().fields(), [("quantity", "VAL0006")]);
}
