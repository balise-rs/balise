use balise::prelude::*;

#[derive(Model)]
#[model(public)]
pub struct Shop {
    pub id: ShopId,
    pub name: String,
    pub open: bool,
}

async fn names(db: Db) -> Result<i64> {
    Shop::query().sum(db, |s| s.name).await
}

async fn open(db: Db) -> Result<Option<bool>> {
    Shop::query().max(db, |s| s.open).await
}

fn main() {
    let _ = (names, open);
}
