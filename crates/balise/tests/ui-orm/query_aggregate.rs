use balise::prelude::*;

#[derive(Model)]
#[model(public)]
pub struct Shop {
    pub id: ShopId,
    pub name: String,
    pub open: bool,
    pub quantity: i32,
    pub weight: f64,
}

async fn names(db: Db) -> Result<i64> {
    Shop::query().sum(db, |s| s.name).await
}

async fn open(db: Db) -> Result<Option<bool>> {
    Shop::query().max(db, |s| s.open).await
}

async fn mixed(db: Db) -> Result<f64> {
    Shop::query().sum(db, |s| s.quantity.times(s.weight)).await
}

async fn written(db: Db) -> Result<i64> {
    Shop::query().sum(db, |s| s.quantity.times(s.name)).await
}

fn main() {
    let _ = (names, open, mixed, written);
}
