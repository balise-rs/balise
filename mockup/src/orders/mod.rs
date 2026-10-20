//! Orders of the signed-in user.

mod api;
mod model;
#[cfg(test)]
mod tests;

use balise::prelude::*;

use api::{CreateOrder, OrderError, OrderFilters, OrderView, UpdateOrder};
pub use model::{NewOrder, Order, OrderId, OrderStatus};

#[get("/orders")]
async fn list(filters: Query<OrderFilters>, page: PageParams, user: CurrentUser, db: Db) -> Result<Page<OrderView>> {
    let mut query = Order::owned_by(&user)
        .query()
        .order_by(|o| o.created_at.desc());
    if let Some(status) = filters.status {
        query = query.filter(|o| o.status.eq(status));
    }
    Ok(query.page(db, page).await?.map(OrderView::from))
}

#[get("/orders/{id}")]
async fn get(id: Path<OrderId>, user: CurrentUser, db: Db) -> Result<OrderView> {
    Ok(Order::owned_by(&user).get(db, id).await?.into())
}

#[post("/orders")]
async fn create(input: Body<CreateOrder>, user: CurrentUser, db: Db) -> Result<Created<OrderView>> {
    let order = Order::create(db, NewOrder {
        user: user.owner(),
        quantity: input.quantity,
        note: input.note,
    })
    .await?;
    Ok(Created(order.into()))
}

#[patch("/orders/{id}")]
async fn update(id: Path<OrderId>, input: Body<UpdateOrder>, user: CurrentUser, db: Db) -> Result<OrderView> {
    let order = Order::owned_by(&user).get(db, id).for_update().await?;
    Ok(order.update(db, |o| input.apply_to(o)).await?.into())
}

#[delete("/orders/{id}")]
async fn delete(id: Path<OrderId>, user: CurrentUser, db: Db) -> Result<NoContent> {
    Order::owned_by(&user).get(db, id).for_update().await?.delete(db).await?;
    Ok(NoContent)
}

#[post("/orders/{id}/cancel")]
async fn cancel(id: Path<OrderId>, user: CurrentUser, db: Db) -> Result<OrderView> {
    let order = Order::owned_by(&user).get(db, id).for_update().await?;
    if !order.is_pending() {
        return Err(OrderError::NotPending.into());
    }
    let order = order.update(db, |o| o.status = OrderStatus::Cancelled).await?;
    Ok(order.into())
}
