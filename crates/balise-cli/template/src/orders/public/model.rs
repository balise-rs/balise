//! The Order model: its table, `orders`, is created by the migrations in `migrations/`.

use balise::prelude::*;

/// Everyone's orders, until the app has users: then `#[model(owned_by = User)]`.
#[derive(Model)]
#[model(public)]
pub struct Order {
    pub id: OrderId,
    // Rules declared once: a `CHECK` of the database, and checked in every input linked to
    // the model with `#[input(model = Order)]`.
    #[field(min = 1, max = 100)]
    pub quantity: u32,
    /// In cents, so that no amount is ever rounded.
    #[field(min = 1)]
    pub unit_price_cents: i64,
    #[field(length(max = 500))]
    pub note: Option<String>,
    #[field(email, length(max = 254))]
    pub contact: String,
    #[field(default = OrderStatus::Pending)]
    pub status: OrderStatus,
    pub created_at: DateTime,
    pub updated_at: DateTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
pub enum OrderStatus {
    Pending,
    Cancelled,
}
