use balise::prelude::*;

#[derive(Input)]
struct UpdateShop {
    logo: StoredFile,
}

#[derive(Output)]
struct ShopView {
    logo: Option<StoredFile>,
}

fn main() {}
