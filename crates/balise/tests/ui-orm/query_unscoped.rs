use balise::prelude::*;

#[derive(Model)]
#[model(public)]
pub struct User {
    pub id: UserId,
}

#[derive(Model)]
#[model(owned_by = User)]
pub struct Order {
    pub id: OrderId,
    pub user: BelongsTo<User>,
}

async fn one_order(db: Db, id: OrderId) -> Result<Order> {
    Order::get(db, id).await
}

async fn some_orders(db: Db) -> Result<Vec<Order>> {
    Order::query().limit(10).all(db).await
}

fn main() {
    let _ = (one_order, some_orders);
}
