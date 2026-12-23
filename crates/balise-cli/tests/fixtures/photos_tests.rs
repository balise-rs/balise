use balise::prelude::*;
use balise::test::*;

const PHOTO: &str = "https://photos.example.com/house.jpg";
const JPEG: &[u8] = b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01\x02\xfe\x80";

#[balise::test]
async fn a_photo_downloaded_by_a_request_is_served(app: TestApp) -> Result<()> {
    app.fake_http(PHOTO).bytes("image/jpeg", JPEG);
    let res = app.get("/photos/now").send().await;
    res.assert_status(200);
    assert_eq!(res.raw_body(), JPEG);
    Ok(())
}

#[balise::test]
async fn a_photo_downloaded_by_a_task_is_there_when_the_request_returns(app: TestApp) -> Result<()> {
    app.fake_http(PHOTO).bytes("image/jpeg", JPEG);
    app.post("/photos/later").send().await.assert_status(204);
    let res = app.get("/photos/last").send().await;
    res.assert_status(200);
    assert_eq!(res.raw_body(), JPEG);
    assert_eq!(app.http_calls().len(), 1);
    Ok(())
}

#[balise::test]
async fn a_function_is_tested_with_the_http_of_the_app(app: TestApp) -> Result<()> {
    app.fake_http(PHOTO).bytes("image/jpeg", JPEG);
    let photo = super::download(&app.http()).await?;
    assert!(app.file_exists(&photo));
    assert_eq!(app.http_calls().len(), 1);
    Ok(())
}

#[balise::test]
async fn a_download_that_fails_says_why(app: TestApp) -> Result<()> {
    app.fake_http(PHOTO).bytes("image/jpeg", &[0u8; 2048]);
    let res = app.get("/photos/now").send().await;
    assert_eq!((res.status(), res.error().code()), (502, "UPS0006"));
    app.fake_http(PHOTO).bytes("text/html", b"<html>gone</html>");
    let res = app.get("/photos/now").send().await;
    assert_eq!((res.status(), res.error().code()), (500, "FILE0009"));
    app.fake_http(PHOTO).status(404).empty();
    assert_eq!(app.get("/photos/now").send().await.error().code(), "UPS0002");
    app.fake_http(PHOTO).timeout();
    assert_eq!(app.get("/photos/now").send().await.error().code(), "UPS0003");
    // A task that fails is logged, and stores nothing.
    app.post("/photos/later").send().await.assert_status(204);
    app.get("/photos/last").send().await.assert_status(404);
    Ok(())
}
