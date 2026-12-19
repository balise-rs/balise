use balise::prelude::*;

async fn read(http: Http) -> Result<String> {
    let name: String = http.get("https://api.example.com/name").json().await?;
    Ok(name)
}

fn main() {}
