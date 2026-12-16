use balise::prelude::*;

#[derive(JobArgs)]
struct Payload;

#[balise::job(schedule = "0 3 * *")]
async fn four_fields(_db: Db) -> balise::Result<()> {
    Ok(())
}

#[balise::job(schedule = "61 3 * * *")]
async fn bad_minute(_db: Db) -> balise::Result<()> {
    Ok(())
}

#[balise::job(schedule = "@daily")]
async fn shortcut(_db: Db) -> balise::Result<()> {
    Ok(())
}

#[balise::job(schedule = "0 0 30 2 *")]
async fn never(_db: Db) -> balise::Result<()> {
    Ok(())
}

#[balise::job(schedule = 3)]
async fn not_text(_db: Db) -> balise::Result<()> {
    Ok(())
}

#[balise::job(schedule = "0 3 * * *")]
async fn with_a_payload(_args: Payload, _db: Db) -> balise::Result<()> {
    Ok(())
}

fn main() {}
