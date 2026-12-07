#[balise::startup]
fn not_async() -> balise::Result<()> {
    Ok(())
}

#[balise::startup]
async fn returns_nothing() {}

#[balise::startup(now)]
async fn with_argument() -> balise::Result<()> {
    Ok(())
}

fn main() {}
