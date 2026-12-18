use balise::prelude::*;

#[derive(Input)]
pub struct TooBig {
    #[input(min = 300)]
    pub level: u8,
}

#[derive(Input)]
pub struct Negative {
    #[input(max = -1)]
    pub count: u32,
}

#[derive(Input)]
pub struct Fraction {
    #[input(min = 1.5)]
    pub stock: i64,
}

#[derive(Input)]
pub struct Whole {
    #[input(min = 5.0)]
    pub whole: Option<i32>,
}

#[derive(Input)]
pub struct Edge {
    #[input(max = 128)]
    pub small: i8,
}

fn main() {}
