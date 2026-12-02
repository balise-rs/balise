use balise::prelude::*;

#[derive(Model)]
#[model(public)]
pub struct Shop {
    pub id: ShopId,
    pub name: String,
}

async fn rename(db: Db, id: ShopId, read: DateTime) -> Result<Shop> {
    let shop = Shop::get(db, id).for_update().await?;
    shop.unchanged_since(read)?;
    shop.update(db, |s| s.name = "Corner".to_string()).await
}

fn main() {
    let _ = rename;
}
