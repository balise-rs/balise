//! `password_length` describes the password `password_hash` is the hash of: nowhere else.

use balise::prelude::*;

#[derive(Model)]
#[model(public)]
pub struct User {
    pub id: UserId,
    #[field(unique, password_length(min = 8))]
    pub username: String,
    pub password_hash: String,
}

fn main() {}
