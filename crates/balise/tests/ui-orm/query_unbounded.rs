use balise::prelude::*;

#[derive(Model)]
#[model(public)]
pub struct Shop {
    pub id: ShopId,
    pub name: String,
}

async fn every_shop(db: Db) -> Result<Vec<Shop>> {
    Shop::query().all(db).await
}

fn main() {
    let _ = every_shop;
}
