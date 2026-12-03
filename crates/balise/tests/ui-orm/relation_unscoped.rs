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

// A scope chosen compiles, for one row as for many.
async fn scoped(db: Db, user: UserId) -> Result<Vec<Review>> {
    Review::query()
        .with(|r| r.order.owned_by(Owner::trusted(user, "a test")))
        .limit(20)
        .all(db)
        .await
}

fn main() {
    let _ = scoped;
    let _ = (shop, reviews);
}
