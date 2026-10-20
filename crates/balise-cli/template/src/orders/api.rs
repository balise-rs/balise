//! Inputs, outputs and errors of the /orders routes: the contract with the front end.

use balise::prelude::*;

use super::model::{Order, OrderId, OrderStatus};

#[derive(Input)]
#[input(model = Order)]
pub struct CreateOrder {
    #[input(default = 1, min = 1, max = 100)]
    pub quantity: u32,
    #[input(min = 1)]
    pub unit_price_cents: i64,
    #[input(length(max = 500))]
    pub note: Option<String>,
    #[input(email)]
    pub contact: String,
}

#[derive(Input)]
#[input(model = Order)]
pub struct UpdateOrder {
    #[input(min = 1, max = 100)]
    pub quantity: Patch<u32>,
    #[input(length(max = 500))]
    pub note: Patch<Option<String>>,
}

#[derive(Input)]
pub struct OrderFilters {
    pub status: Option<OrderStatus>,
}

#[derive(Output)]
#[output(from = Order)]
pub struct OrderView {
    pub id: OrderId,
    pub quantity: u32,
    pub unit_price_cents: i64,
    pub note: Option<String>,
    pub contact: String,
    pub status: OrderStatus,
    pub created_at: DateTime,
}

#[derive(AppError)]
pub enum OrderError {
    /// Cancelled orders are kept for the history, and cannot change.
    #[error(
        status = 409,
        code = "ORD0001",
        message = "This order is cancelled",
        fix = "Create a new order instead of changing a cancelled one."
    )]
    Cancelled,
}
