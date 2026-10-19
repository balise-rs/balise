use balise::prelude::*;

#[derive(Enum)]
pub enum WithData {
    Pending(u32),
}

#[derive(Enum)]
pub enum Numbered {
    Pending = 1,
}

#[derive(Enum)]
pub struct NotAnEnum;

fn main() {}
