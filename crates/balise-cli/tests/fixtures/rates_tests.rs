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

#[balise::test]
async fn a_pinned_service_checks_the_fakes_key(app: TestApp) -> Result<()> {
    const AGENT: &str = "https://agent.local:8443/status";
    const KEY_A: &str = "sha256:77bb9dc202a09f08ef9fbe1350616770ef576aae99715e30a7048776af1e0409";
    const KEY_B: &str = "sha256:d8cae5245b6a62301cb6dd2247c5edfda34ced3d9d620c73dc42d45e6e2d67a0";

    app.fake_http(AGENT).key(KEY_A).json(json!({ "ok": true }));
    let res = app.get("/agent").send().await;
    res.assert_status(200);
    res.assert_json_includes(json!({ "ok": true }));

    app.fake_http(AGENT).key(KEY_B).json(json!({ "ok": true }));
    let res = app.get("/agent").send().await;
    res.assert_status(502);
    assert_eq!(res.error().code(), "AGT0001");

    app.fake_http(AGENT).unreachable();
    let res = app.get("/agent").send().await;
    res.assert_status(503);
    assert_eq!(res.error().code(), "AGT0002");

    // An unpinned route calling a fake that declares a key fails with UPS0001.
    app.fake_http(RATES).key(KEY_A).json(json!({ "base": "EUR", "rates": { "USD": 1.2 } }));
    let res = app.get("/rates").send().await;
    res.assert_status(502);
    assert_eq!(res.error().code(), "UPS0001");
    Ok(())
}

const METRICS: &str = "https://agent.local:8443/metrics";

fn metric(cpu: u32) -> FakeEvent {
    FakeEvent::json(json!({ "cpu": cpu })).name("metric")
}

#[balise::test]
async fn a_cut_stream_is_reopened_after_its_last_event(app: TestApp) -> Result<()> {
    app.fake_http(METRICS)
        .once()
        .events()
        .event(metric(12).id("1"))
        .cut();
    app.fake_http(METRICS).events().event(metric(15).id("2")).end();
    let res = app.get("/metrics").send().await;
    res.assert_status(200);
    res.assert_json_includes(json!({ "cpu": [12, 15] }));
    let calls = app.http_calls();
    assert_eq!(calls[0].header("last-event-id"), None);
    assert_eq!(calls[0].header("accept"), Some("text/event-stream"));
    assert_eq!(calls[1].header("last-event-id"), Some("1"));
    Ok(())
}

#[balise::test]
async fn a_stream_can_fall_silent_or_send_too_much(app: TestApp) -> Result<()> {
    app.fake_http(METRICS).events().event(metric(1)).silent();
    let res = app.get("/metrics").send().await;
    res.assert_json_includes(json!({ "cpu": [1], "stopped_by": "UPS0014" }));
    let long = FakeEvent::text(&"x".repeat(65));
    app.fake_http(METRICS).events().event(long).end();
    let res = app.get("/metrics").send().await;
    res.assert_json_includes(json!({ "stopped_by": "UPS0015" }));
    Ok(())
}

#[balise::test]
async fn a_stream_is_refused_like_a_call(app: TestApp) -> Result<()> {
    for (status, code) in [(401, "UPS0005"), (429, "UPS0002"), (302, "UPS0009")] {
        app.fake_http(METRICS).status(status).empty();
        let res = app.get("/metrics").send().await;
        res.assert_status(502);
        assert_eq!(res.error().code(), code);
    }
    app.fake_http(METRICS).json(json!({ "cpu": 1 }));
    assert_eq!(app.get("/metrics").send().await.error().code(), "UPS0004");
    app.fake_http(METRICS).unreachable();
    assert_eq!(app.get("/metrics").send().await.error().code(), "UPS0001");
    app.fake_http(METRICS)
        .key("sha256:77bb9dc202a09f08ef9fbe1350616770ef576aae99715e30a7048776af1e0409")
        .events()
        .end();
    assert_eq!(app.get("/metrics").send().await.error().code(), "UPS0001");
    // Text written as the service would send it is read the same way.
    app.fake_http(METRICS)
        .bytes("text/event-stream", b"data: {\"cpu\": 7}\n\n");
    let res = app.get("/metrics").send().await;
    res.assert_json_includes(json!({ "cpu": [7], "stopped_by": null }));
    Ok(())
}
