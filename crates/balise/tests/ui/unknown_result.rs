use balise::prelude::*;

#[get("/orders")]
async fn list() -> u32 {
    1
}

#[post("/orders")]
async fn create() -> Created<String> {
    Created(String::new())
}

#[post("/orders/batch")]
async fn create_batch() -> Created<Vec<String>> {
    Created(Vec::new())
}

fn main() {}
