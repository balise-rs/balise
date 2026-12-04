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
