use balise::prelude::*;
use balise::test::*;

#[balise::test]
async fn a_welcome_mail_is_sent(app: TestApp) -> Result<()> {
    app.post("/welcome/ann@example.com").send().await.assert_status(204);
    let mails = app.mails().await;
    assert_eq!(mails.len(), 1);
    assert_eq!(mails[0].to, "ann@example.com");
    assert_eq!(mails[0].subject, "Welcome");
    assert_eq!(mails[0].links(), ["https://app.test/start?for=ann@example.com"]);
    Ok(())
}
