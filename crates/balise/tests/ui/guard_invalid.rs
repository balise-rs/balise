use balise::prelude::*;

#[derive(Input)]
struct Filters {
    status: Option<String>,
}

#[balise::guard]
fn not_async() -> Result<()> {
    Ok(())
}

#[balise::guard]
async fn reads_the_query(filters: Query<Filters>) -> Result<()> {
    let _ = filters;
    Ok(())
}

#[balise::guard]
async fn returns_nothing() {}

fn main() {}
