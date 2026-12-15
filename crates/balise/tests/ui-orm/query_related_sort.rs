use balise::prelude::*;

#[derive(Model)]
#[model(public)]
pub struct User {
    pub id: UserId,
}

#[derive(Model)]
#[model(public)]
pub struct Shop {
    pub id: ShopId,
    pub orders: HasMany<Order>,
    pub vouchers: HasMany<Voucher>,
}

#[derive(Model)]
#[model(public)]
pub struct Order {
    pub id: OrderId,
    pub shop: BelongsTo<Shop>,
    pub paid: bool,
    pub created_at: DateTime,
}

#[derive(Model)]
#[model(owned_by = User)]
pub struct Voucher {
    pub id: VoucherId,
    pub user: BelongsTo<User>,
    pub shop: BelongsTo<Shop>,
    pub expires_at: DateTime,
}

// A boolean has no smallest value.
fn unordered() {
    let _ = Shop::query().order_by(|s| s.orders.min(|o| o.paid).asc());
}

// The rows of an owner are read for an owner, as `.with()` has it.
fn unscoped() {
    let _ = Shop::query().order_by(|s| s.vouchers.min(|v| v.expires_at).asc());
}

// What compiles: the rows of the relation, a filter, a scope.
fn fine(owner: Owner<User>) {
    let _ = Shop::query().order_by(|s| s.orders.min(|o| o.created_at).asc());
    let _ = Shop::query().order_by(|s| {
        s.orders
            .filter(|o| o.paid.eq(true))
            .max(|o| o.created_at)
            .desc()
    });
    let _ = Shop::query().order_by(|s| s.vouchers.owned_by(owner).min(|v| v.expires_at).asc());
}

fn main() {
    let _ = (unordered, unscoped);
    let _ = fine;
}
