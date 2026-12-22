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

#[derive(Input)]
pub struct Town {
    pub name: String,
}

#[derive(Input)]
pub struct Communes {
    pub towns: Vec<Town>,
}

#[derive(Output)]
pub struct Towns {
    pub by_code: String,
    pub by_point: String,
}

/// One endpoint, called twice with different parameters.
#[get("/towns")]
async fn towns(http: Http) -> Result<Towns> {
    let url = "https://api.geo.example/communes";
    let by_code: Communes = http.get(url).query("codePostal", "75001").json().await?;
    let by_point: Communes = http
        .get(url)
        .query("lat", "48.8")
        .query("lon", "2.3")
        .json()
        .await?;
    let name = |found: Communes| found.towns.into_iter().next().map(|t| t.name).unwrap_or_default();
    Ok(Towns {
        by_code: name(by_code),
        by_point: name(by_point),
    })
}

#[derive(Input)]
pub struct AgentStatus {
    pub ok: bool,
}

#[derive(Output)]
pub struct AgentView {
    pub ok: bool,
}

#[derive(AppError)]
pub enum AgentError {
    #[error(
        status = 502,
        code = "AGT0001",
        message = "The agent showed another key",
        fix = "Verify the agent's new key fingerprint and update it."
    )]
    KeyChanged,
    #[error(
        status = 503,
        code = "AGT0002",
        message = "The agent is unreachable",
        fix = "Check that the agent is running and reachable."
    )]
    Unreachable,
}

/// A service trusted by the fingerprint of its public key, reacting differently to a key
/// change (`UPS0011`) and an unreachable service (`UPS0001`).
#[get("/agent")]
async fn agent(http: Http) -> Result<AgentView> {
    let status: AgentStatus = http
        .get("https://agent.local:8443/status")
        .pinned("sha256:77bb9dc202a09f08ef9fbe1350616770ef576aae99715e30a7048776af1e0409")
        .json()
        .await
        .map_err(|err| match err.code() {
            "UPS0011" => AgentError::KeyChanged.into(),
            "UPS0001" => AgentError::Unreachable.into(),
            _ => err,
        })?;
    Ok(AgentView { ok: status.ok })
}

#[derive(Input)]
pub struct Metric {
    pub cpu: u32,
}

#[derive(Output)]
pub struct Watched {
    pub cpu: Vec<u32>,
    pub stopped_by: Option<String>,
}

/// Follows a stream of server-sent events, opening it once more after a cut.
#[get("/metrics")]
async fn metrics(http: Http) -> Result<Watched> {
    let url = "https://agent.local:8443/metrics";
    let mut cpu = Vec::new();
    let mut last = String::new();
    let mut stopped_by = None;
    for _ in 0..2 {
        let mut events = http.get(url).last_event_id(&last).max_event(64).events().await?;
        let error = loop {
            match events.next().await {
                Ok(Some(event)) => cpu.push(event.json::<Metric>()?.cpu),
                Ok(None) => break None,
                Err(error) => break Some(error),
            }
        };
        last = events.last_event_id().unwrap_or_default().to_string();
        let cut = error.as_ref().is_some_and(|error| error.code() == "UPS0013");
        stopped_by = error.map(|error| error.code().to_string());
        if !cut {
            break;
        }
    }
    Ok(Watched { cpu, stopped_by })
}
