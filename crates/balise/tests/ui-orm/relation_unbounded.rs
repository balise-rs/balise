use balise::prelude::*;

#[derive(Model)]
#[model(public)]
pub struct Shop {
    pub id: ShopId,
    pub orders: HasMany<Order>,
}

#[derive(Model)]
#[model(public)]
pub struct Order {
    pub id: OrderId,
    pub shop: BelongsTo<Shop>,
}

async fn shop(db: Db, id: ShopId) -> Result<Shop> {
    Shop::get(db, id).with(|s| s.orders).await
}

fn main() {
    let _ = shop;
}
