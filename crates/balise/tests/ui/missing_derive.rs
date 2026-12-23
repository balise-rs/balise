use balise::prelude::*;

struct Plain {
    name: String,
}

#[post("/bodies")]
async fn body(input: Body<Plain>) -> NoContent {
    let _ = input;
    NoContent
}

#[get("/queries")]
async fn query(input: Query<Plain>) -> NoContent {
    let _ = input;
    NoContent
}

async fn read<T: Input>(http: Http) -> Result<T> {
    http.get("https://api.example.com/plain").json::<T>().await
}

async fn helper(http: Http, other: Http) -> Result<()> {
    let _: Plain = read(other).await?;
    // The answer's own message, which says more, stays.
    let _: Vec<Plain> = http.get("https://api.example.com/plain").json().await?;
    Ok(())
}

fn main() {}
