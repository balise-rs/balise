//! An input with each rule, for the rules of the client and of the API to be compared.

#[cfg(test)]
mod tests;

use balise::prelude::*;

#[derive(Input)]
pub struct Check {
    #[input(min = 1, max = 100)]
    pub quantity: u32,
    #[input(length(min = 2, max = 5))]
    pub name: String,
    #[input(email)]
    pub email: Option<String>,
    #[input(url)]
    pub website: Option<String>,
    #[input(one_of("small", "large"))]
    pub size: Option<String>,
    #[input(length(max = 3))]
    pub note: Option<String>,
    #[input(refuse(ends_with("@gmail.com"), message = "must be a work address"))]
    pub work: Option<String>,
    pub address: Place,
    #[input(min = -5)]
    pub count: Option<i64>,
}

#[derive(Input)]
pub struct Place {
    #[input(length(max = 4))]
    pub zip: Option<String>,
    pub city: String,
}

#[post("/checks")]
async fn check(input: Body<Check>) -> NoContent {
    let _ = input;
    NoContent
}
