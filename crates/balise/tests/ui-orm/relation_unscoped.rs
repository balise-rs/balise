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
}

#[derive(Model)]
#[model(owned_by = User)]
pub struct Order {
    pub id: OrderId,
    pub user: BelongsTo<User>,
    pub shop: BelongsTo<Shop>,
}

#[derive(Model)]
#[model(public)]
pub struct Review {
    pub id: ReviewId,
    pub order: BelongsTo<Order>,
}

async fn shop(db: Db, id: ShopId) -> Result<Shop> {
    Shop::get(db, id).with(|s| s.orders.limit(20)).await
}

async fn reviews(db: Db) -> Result<Vec<Review>> {
    Review::query().with(|r| r.order).limit(20).all(db).await
}

fn main() {
    let _ = (shop, reviews);
}
