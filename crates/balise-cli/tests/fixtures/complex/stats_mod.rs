//! Numbers of no model of their own: what the orders add up to.

use balise::prelude::*;

use crate::orders::model::{Order, OrderStatus};

#[derive(Output)]
pub struct Stats {
    pub orders: u64,
    pub pending: u64,
}

#[get("/stats")]
async fn summary(db: Db) -> Result<Stats> {
    let orders = Order::query().count(db).await?;
    let pending = Order::query()
        .filter(|o| o.status.eq(OrderStatus::Pending))
        .count(db)
        .await?;
    Ok(Stats { orders, pending })
}
