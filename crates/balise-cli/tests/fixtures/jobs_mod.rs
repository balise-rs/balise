//! Tasks spawned by requests that write: they start once the request has committed.

#[cfg(test)]
mod tests;

use balise::prelude::*;

use crate::orders::model::{NewOrder, Order, OrderId};

pub(super) fn new_order() -> NewOrder {
    NewOrder {
        quantity: 1,
        unit_price_cents: 100,
        note: None,
        contact: "ann@example.com".to_string(),
    }
}

/// Reads the order its request created, which only a committed order allows, and marks it.
async fn mark(db: Db, id: OrderId) -> Result<()> {
    let order = Order::get(db, id).for_update().await?;
    order.update(db, |o| o.note = Some("seen".to_string())).await?;
    Ok(())
}

#[derive(AppError)]
pub enum JobError {
    #[error(
        status = 409,
        code = "TSK0001",
        message = "This job is refused",
        fix = "Try again."
    )]
    Refused,
}

#[post("/jobs/spawn")]
async fn start(db: Db) -> Result<NoContent> {
    let order = Order::create(db, new_order()).await?;
    let id = order.id;
    balise::spawn(async move |db: Db| mark(db, id).await);
    Ok(NoContent)
}

#[post("/jobs/refused")]
async fn refused(db: Db) -> Result<NoContent> {
    let order = Order::create(db, new_order()).await?;
    let id = order.id;
    balise::spawn(async move |db: Db| mark(db, id).await);
    Err(JobError::Refused.into())
}

#[post("/jobs/after-commit")]
async fn after_commit(db: Db) -> Result<NoContent> {
    let order = Order::create(db, new_order()).await?;
    let id = order.id;
    db.after_commit(async move {
        balise::spawn(async move |db: Db| mark(db, id).await);
        Ok(())
    });
    Ok(NoContent)
}

#[post("/jobs/nested")]
async fn nested(db: Db) -> Result<NoContent> {
    balise::spawn(async move |db: Db| {
        let order = Order::create(db, new_order()).await?;
        let id = order.id;
        balise::spawn(async move |db: Db| mark(db, id).await);
        Ok(())
    });
    let _ = db;
    Ok(NoContent)
}
