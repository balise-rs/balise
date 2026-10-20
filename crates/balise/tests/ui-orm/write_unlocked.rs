use balise::prelude::*;

#[derive(Model)]
#[model(public)]
pub struct Shop {
    pub id: ShopId,
    pub name: String,
}

#[derive(Input)]
#[input(model = Shop)]
pub struct UpdateShop {
    pub name: Patch<String>,
    pub city: Patch<String>,
}

async fn rename(db: Db, id: ShopId) -> Result<Shop> {
    let shop = Shop::get(db, id).await?;
    shop.update(db, |s| s.name = "Corner".to_string()).await
}

async fn close(db: Db, id: ShopId) -> Result<()> {
    let shop = Shop::get(db, id).await?;
    shop.delete(db).await
}

fn main() {
    let _ = (rename, close);
}
