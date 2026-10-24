use balise::prelude::*;

#[derive(Input)]
struct Search {
    #[input(min = 10, max = 5)]
    limit: u32,
}

#[derive(Input)]
struct Page {
    #[input(default = 0, min = 1)]
    number: u32,
}

#[derive(Input)]
struct Sort {
    #[input(length(min = 3), default = "ab")]
    by: String,
}

fn main() {}
