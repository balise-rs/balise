use balise::prelude::*;

#[derive(JobArgs)]
struct Payload;

#[balise::job]
fn not_async(args: Payload) -> balise::Result<()> {
    Ok(())
}

#[balise::job]
async fn no_payload() -> balise::Result<()> {
    Ok(())
}

#[balise::job]
async fn returns_nothing(args: Payload) {}

#[balise::job]
async fn generic<T>(args: Payload) -> balise::Result<()> {
    Ok(())
}

#[balise::job(attempts = 0)]
async fn no_attempts(args: Payload) -> balise::Result<()> {
    Ok(())
}

#[balise::job(timeout = "soon")]
async fn bad_duration(args: Payload) -> balise::Result<()> {
    Ok(())
}

#[balise::job(retries = 3)]
async fn unknown_option(args: Payload) -> balise::Result<()> {
    Ok(())
}

#[balise::job(unique = true)]
async fn unique_with_value(args: Payload) -> balise::Result<()> {
    Ok(())
}

#[balise::job(unique, unique)]
async fn duplicate_unique(args: Payload) -> balise::Result<()> {
    Ok(())
}

#[balise::job(concurrency = 0)]
async fn zero_concurrency(args: Payload) -> balise::Result<()> {
    Ok(())
}

#[balise::job(concurrency = 101)]
async fn high_concurrency(args: Payload) -> balise::Result<()> {
    Ok(())
}

#[balise::job(concurrency = "1")]
async fn text_concurrency(args: Payload) -> balise::Result<()> {
    Ok(())
}

#[balise::job(concurrency = 1, concurrency = 2)]
async fn duplicate_concurrency(args: Payload) -> balise::Result<()> {
    Ok(())
}

#[balise::job(rate = "0/m")]
async fn zero_rate_count(args: Payload) -> balise::Result<()> {
    Ok(())
}

#[balise::job(rate = "10/0s")]
async fn zero_rate_period(args: Payload) -> balise::Result<()> {
    Ok(())
}

#[balise::job(rate = "10")]
async fn missing_rate_period(args: Payload) -> balise::Result<()> {
    Ok(())
}

#[balise::job(rate = 10)]
async fn non_text_rate(args: Payload) -> balise::Result<()> {
    Ok(())
}

#[balise::job(rate = "1/m", rate = "2/m")]
async fn duplicate_rate(args: Payload) -> balise::Result<()> {
    Ok(())
}

fn main() {}
