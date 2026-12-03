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
}

#[derive(Model)]
#[model(owned_by = User)]
pub struct Order {
    pub id: OrderId,
    pub user: BelongsTo<User>,
    pub shop: BelongsTo<Shop>,
    pub quantity: u32,
}

fn public_parent(user: &User) {
    let _ = Order::through(|o| o.shop).owned_by(Owner::trusted(user.id, "a test"));
}

fn not_a_reference() {
    let _ = Order::through(|o| o.quantity);
}

fn public_model() {
    let _ = Shop::through(|s| s.id);
}

fn main() {
    let _ = (public_parent, not_a_reference, public_model);
}
