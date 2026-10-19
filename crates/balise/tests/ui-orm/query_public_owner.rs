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

async fn shops(db: Db, user: UserId) -> Result<Option<Shop>> {
    Shop::owned_by(Owner::trusted(user, "the session's user"))
        .query()
        .first(db)
        .await
}

fn main() {
    let _ = shops;
}
