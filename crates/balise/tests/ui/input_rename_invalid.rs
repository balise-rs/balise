use balise::prelude::*;

#[derive(Input)]
struct EmptyRename {
    #[input(rename = "")]
    ban_id: String,
}

#[derive(Input)]
struct TwiceRename {
    #[input(rename = "banId", rename = "ban_id")]
    ban_id: String,
}

#[derive(Input)]
struct DuplicateWireExplicit {
    #[input(rename = "banId")]
    first: String,
    #[input(rename = "banId")]
    second: String,
}

#[derive(Input)]
struct DuplicateWireImplicit {
    ban_id: String,
    #[input(rename = "ban_id")]
    other: String,
}

#[derive(Input)]
struct CamelClash {
    ban_id: String,
    #[input(rename = "banId")]
    other: String,
}

fn main() {}
