use balise::prelude::*;

#[derive(Model)]
pub struct Item {
    pub id: ItemId,
    #[field(max = 70000)]
    pub quantity: Option<u16>,
}

fn main() {}
