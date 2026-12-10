use balise::prelude::*;

#[derive(Input)]
struct WrongTypeFake {
    #[input(fake = "not a number")]
    quantity: u32,
}

fn main() {}
