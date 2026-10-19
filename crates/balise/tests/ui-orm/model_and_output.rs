use balise::prelude::*;

#[derive(Model, Output)]
pub struct Account {
    pub id: AccountId,
    pub password_hash: String,
}

fn main() {}
