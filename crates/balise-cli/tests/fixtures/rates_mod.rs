//! A route that reads the rates of another service.

use balise::prelude::*;

#[cfg(test)]
mod tests;

#[derive(Input)]
pub struct Rates {
    pub base: String,
    pub rates: Map<f64>,
}

#[derive(Output)]
pub struct RatesView {
    pub usd: f64,
}

#[get("/rates")]
async fn rates(http: Http) -> Result<RatesView> {
    let rates: Rates = http
        .get("https://api.frankfurter.dev/v1/latest")
        .query("base", "EUR")
        .json()
        .await?;
    Ok(RatesView {
        usd: rates.rates.get("USD").copied().unwrap_or_default(),
    })
}
