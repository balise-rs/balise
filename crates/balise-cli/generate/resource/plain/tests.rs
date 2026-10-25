//! Tests of the {{resource_words}}: `app: TestApp` calls the routes, in the process.

use balise::test::*;

use super::api::{{Model}}View;

#[balise::test]
async fn the_{{resource}}_are_listed(app: TestApp) {
    let res = app.get("/{{resource}}").send().await;
    res.assert_status(200);
    let {{resource}}: Vec<{{Model}}View> = res.json();
    assert!({{resource}}.is_empty());
}
