//! Tests of the orders. Each `#[balise::test]` with `db: Db` has a database of its own, with
//! the schema of the migrations and no rows; the factories fill it.

use balise::prelude::*;

use super::model::{Order, OrderStatus};

#[balise::test]
async fn a_new_order_is_pending(db: Db) -> Result<()> {
    let order = Order::fake().set(|o| o.quantity = 3).create(db).await?;
    assert_eq!(order.status, OrderStatus::Pending);
    assert_eq!(Order::get(db, order.id).await?.quantity, 3);
    Ok(())
}
