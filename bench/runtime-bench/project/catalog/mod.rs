//! The relations runtime-bench measures: each order's lines (to many rows), and the product
//! of each line (to one row), loaded with the orders.

pub(crate) mod model;

use balise::prelude::*;

use crate::orders::model::{Order, OrderId};
use crate::users::model::CurrentUser;
use model::{OrderLine, OrderLineId, Product, ProductId};

#[derive(Output)]
#[output(from = Product)]
pub struct ProductView {
    pub id: ProductId,
    pub name: String,
    pub price_cents: i64,
}

#[derive(Output)]
#[output(from = OrderLine)]
pub struct LineView {
    pub id: OrderLineId,
    pub quantity: u32,
}

#[derive(Output)]
#[output(from = OrderLine)]
pub struct LineProductView {
    pub id: OrderLineId,
    pub quantity: u32,
    pub product: ProductView,
}

#[derive(Output)]
#[output(from = Order)]
pub struct OrderLinesView {
    pub id: OrderId,
    pub quantity: u32,
    pub created_at: DateTime,
    pub lines: Vec<LineView>,
}

#[derive(Output)]
#[output(from = Order)]
pub struct OrderProductsView {
    pub id: OrderId,
    pub quantity: u32,
    pub created_at: DateTime,
    pub lines: Vec<LineProductView>,
}

/// The last 20 orders of the user, each with its lines.
#[get("/bench/lines")]
async fn lines(user: CurrentUser, db: Db) -> Result<Vec<OrderLinesView>> {
    let orders = Order::owned_by(&user)
        .query()
        .order_by(|o| o.created_at.desc())
        .with(|o| o.lines.limit(10))
        .limit(20)
        .all(db)
        .await?;
    Ok(orders.into_iter().map(Into::into).collect())
}

/// The same orders, each line with its product.
#[get("/bench/products")]
async fn products(user: CurrentUser, db: Db) -> Result<Vec<OrderProductsView>> {
    let orders = Order::owned_by(&user)
        .query()
        .order_by(|o| o.created_at.desc())
        .with(|o| o.lines.limit(10).with(|l| l.product))
        .limit(20)
        .all(db)
        .await?;
    Ok(orders.into_iter().map(Into::into).collect())
}

/// One order, its lines and their products.
#[get("/bench/orders/{id}")]
async fn order(id: Path<OrderId>, user: CurrentUser, db: Db) -> Result<OrderProductsView> {
    let order = Order::owned_by(&user)
        .get(db, id)
        .with(|o| o.lines.limit(10).with(|l| l.product))
        .await?;
    Ok(order.into())
}
