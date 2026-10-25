use balise::prelude::*;
use balise::test::*;

use super::Me;

#[balise::test]
async fn a_session_follows_the_requests_of_a_test(app: TestApp) -> Result<()> {
    let me: Me = app.get("/accounts/me").send().await.json();
    assert_eq!(me.user, None);
    app.post("/accounts/ann/sign-in").send().await.assert_status(204);
    let me: Me = app.get("/accounts/me").send().await.json();
    assert_eq!(me.user.as_deref(), Some("ann"));
    app.post("/accounts/sign-out").send().await.assert_status(204);
    let me: Me = app.get("/accounts/me").send().await.json();
    assert_eq!(me.user, None);
    Ok(())
}
