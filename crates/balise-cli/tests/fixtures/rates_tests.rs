use balise::prelude::*;
use balise::test::*;

const RATES: &str = "https://api.frankfurter.dev/v1/latest";

#[balise::test]
async fn the_rates_are_read_from_the_service(app: TestApp) -> Result<()> {
    app.fake_http(RATES)
        .json(json!({ "base": "EUR", "date": "2026-12-03", "rates": { "USD": 1.25 } }));
    let res = app.get("/rates").send().await;
    res.assert_status(200);
    res.assert_json_includes(json!({ "usd": 1.25 }));
    let calls = app.http_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].url(), "https://api.frankfurter.dev/v1/latest?base=EUR");
    Ok(())
}

#[balise::test]
async fn a_service_that_is_down_is_a_502(app: TestApp) -> Result<()> {
    app.fake_http(RATES).status(503).empty();
    let res = app.get("/rates").send().await;
    res.assert_status(502);
    assert_eq!(res.error().code(), "UPS0002");
    app.fake_http(RATES).timeout();
    let res = app.get("/rates").send().await;
    res.assert_status(504);
    assert_eq!(res.error().code(), "UPS0003");
    Ok(())
}

#[balise::test]
async fn a_call_nothing_fakes_fails(app: TestApp) -> Result<()> {
    let res = app.get("/rates").send().await;
    res.assert_status(500);
    assert_eq!(res.error().code(), "UPS0008");
    Ok(())
}

#[balise::test]
async fn one_endpoint_answers_by_its_query(app: TestApp) -> Result<()> {
    const GEO: &str = "https://api.geo.example/communes";
    app.fake_http(GEO)
        .query("codePostal", "75001")
        .json(json!({ "towns": [{ "name": "Paris" }] }));
    app.fake_http(GEO)
        .query("lat", "48.8")
        .query("lon", "2.3")
        .json(json!({ "towns": [{ "name": "Lutetia" }] }));
    let res = app.get("/towns").send().await;
    res.assert_status(200);
    res.assert_json_includes(json!({ "by_code": "Paris", "by_point": "Lutetia" }));
    let calls = app.http_calls();
    assert_eq!(calls[0].query("codePostal"), Some("75001"));
    assert_eq!(calls[1].query("lat"), Some("48.8"));
    assert_eq!(calls[1].query("codePostal"), None);
    Ok(())
}

#[balise::test]
async fn a_call_with_other_parameters_names_them(app: TestApp) -> Result<()> {
    app.fake_http("https://api.geo.example/communes")
        .query("codePostal", "69001")
        .json(json!({ "towns": [] }));
    let res = app.get("/towns").send().await;
    res.assert_status(500);
    assert_eq!(res.error().code(), "UPS0008");
    Ok(())
}
