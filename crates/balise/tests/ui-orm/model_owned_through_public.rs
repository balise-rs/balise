use balise::prelude::*;

#[derive(Model)]
pub struct Shop {
    pub id: ShopId,
}

#[derive(Model)]
#[model(owned_through = shop)]
pub struct Shelf {
    pub id: ShelfId,
    pub shop: BelongsTo<Shop>,
}

fn main() {}
