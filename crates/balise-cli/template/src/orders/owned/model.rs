//! The Order model: its table, `orders`, is created by the migrations in `migrations/`.

use balise::prelude::*;

use crate::users::model::User;

/// The orders of each user: a user reads and changes theirs only, `Order::owned_by(&user)`.
#[derive(Model)]
#[model(owned_by = User)]
pub struct Order {
    pub id: OrderId,
    /// Its owner: set from the signed-in user, `user.owner()`, never from an input.
    pub user: BelongsTo<User>,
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
