//! The Order model: its table, `orders`, is created by the migrations in `migrations/`.

use balise::prelude::*;

/// Everyone's orders, until the app has users: then `#[model(owned_by = User)]`.
#[derive(Model)]
#[model(public)]
pub struct Order {
    pub id: OrderId,
    pub quantity: u32,
    /// In cents, so that no amount is ever rounded.
    pub unit_price_cents: i64,
    pub note: Option<String>,
    pub contact: String,
    pub status: OrderStatus,
    pub created_at: DateTime,
    pub updated_at: DateTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
pub enum OrderStatus {
    Pending,
    Cancelled,
}
