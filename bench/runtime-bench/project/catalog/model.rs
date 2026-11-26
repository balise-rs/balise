//! What the orders contain: products, and the lines of each order.

use balise::prelude::*;

use crate::orders::model::Order;

/// What an order line refers to: shared by the lines of many orders.
#[derive(Model)]
#[model(public)]
pub struct Product {
    pub id: ProductId,
    pub name: String,
    pub price_cents: i64,
    pub created_at: DateTime,
}

/// One product of an order, its quantity: the order's owner's.
#[derive(Model)]
#[model(owned_through = order)]
pub struct OrderLine {
    pub id: OrderLineId,
    #[field(on_delete = cascade)]
    pub order: BelongsTo<Order>,
    pub product: BelongsTo<Product>,
    pub quantity: u32,
    pub created_at: DateTime,
}
