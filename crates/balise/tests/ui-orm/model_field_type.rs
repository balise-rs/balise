use balise::prelude::*;

#[derive(Model)]
pub struct Basket {
    pub id: BasketId,
    pub items: std::collections::HashMap<String, u32>,
}

fn main() {}
