use balise::test::*;

#[balise::test]
async fn a_form_sends_its_fields_and_files(app: TestApp) {
    let res = app
        .post("/logos")
        .field("caption", "New")
        .file("logo", TestFile::sample("logo.png"))
        .file("documents", TestFile::sample("a.pdf"))
        .file("documents", TestFile::sample("b.csv"))
        .send()
        .await;
    res.assert_status(200);
    res.assert_json_includes(json!({
        "caption": "New",
        "logo": "logo.png image/png",
        "documents": ["application/pdf", "text/csv"],
    }));
}

#[balise::test]
async fn the_limits_of_a_route_are_tested_with_its_files(app: TestApp) {
    let large = TestFile::sample("logo.png").size(2048);
    let res = app.post("/logos").file("logo", large).send().await;
    assert_eq!(res.error().code(), "FILE0001");

    let not_png = TestFile::new("logo.png", "just text");
    let res = app.post("/logos").file("logo", not_png).send().await;
    assert_eq!(res.error().code(), "FILE0002");

    let mut request = app.post("/logos").file("logo", TestFile::sample("logo.png"));
    for _ in 0..3 {
        request = request.file("documents", TestFile::sample("a.pdf"));
    }
    assert_eq!(request.send().await.error().code(), "FILE0003");
}

#[balise::test]
async fn a_test_checks_whether_a_stored_file_exists(app: TestApp) {
    let file = balise::StoredFile::sample("logo.png");
    assert!(app.file_exists(&file));
    std::fs::remove_file(file.absolute()).unwrap();
    assert!(!app.file_exists(&file));
    // A directory in its place is not a file.
    std::fs::create_dir(file.absolute()).unwrap();
    assert!(!app.file_exists(&file));
}

#[test]
#[should_panic(expected = "`logo.svg` has no extension of a type Balise checks: .png, .jpg")]
fn an_unknown_extension_says_the_known_ones() {
    let _ = TestFile::sample("logo.svg");
}
