//! The /orders routes: the example resource. Remove it with `balise remove resource orders`.

mod api;
pub(crate) mod model;
#[cfg(test)]
mod tests;

use balise::prelude::*;

use api::{CreateOrder, OrderError, OrderFilters, OrderView, UpdateOrder};
use model::{NewOrder, Order, OrderId, OrderStatus};

#[get("/orders")]
async fn list(page: PageParams, filters: Query<OrderFilters>, db: Db) -> Result<Page<OrderView>> {
    let mut orders = Order::query().order_by(|o| o.created_at.desc());
    if let Some(status) = filters.status {
        orders = orders.filter(|o| o.status.eq(status));
    }
    Ok(orders.page(db, page).await?.map(OrderView::from))
}

#[get("/orders/{id}")]
async fn get(id: Path<OrderId>, db: Db) -> Result<OrderView> {
    Ok(Order::get(db, id).await?.into())
}

#[post("/orders")]
async fn create(input: Body<CreateOrder>, db: Db) -> Result<Created<OrderView>> {
    let order = Order::create(
        db,
        NewOrder {
            quantity: input.quantity,
            unit_price_cents: input.unit_price_cents,
            note: input.note,
            contact: input.contact,
        },
    )
    .await?;
    balise::log::info!(order_id = order.id, "Order created");
    Ok(Created(order.into()))
}

#[patch("/orders/{id}")]
async fn update(id: Path<OrderId>, input: Body<UpdateOrder>, db: Db) -> Result<OrderView> {
    let order = Order::get(db, id).for_update().await?;
    order.unchanged_since(input.updated_at)?;
    if order.status == OrderStatus::Cancelled {
        return Err(OrderError::Cancelled.into());
    }
    Ok(order.update(db, |o| input.apply_to(o)).await?.into())
}

#[delete("/orders/{id}")]
async fn delete(id: Path<OrderId>, db: Db) -> Result<NoContent> {
    Order::get(db, id).for_update().await?.delete(db).await?;
    Ok(NoContent)
}
