//! Tests of the {{resource_words}}. Each `#[balise::test]` has a database of its own, with the
//! schema of the migrations and no rows: `db: Db` reads and writes it, `app: TestApp` calls
//! the routes on it. The factories fill it.

use balise::prelude::*;
use balise::test::*;

use super::api::{Create{{Model}}, {{Model}}View};
use super::model::{{Model}};

#[balise::test]
async fn {{a}}_{{model}}_is_created_through_the_api(app: TestApp, db: Db) -> Result<()> {
    let input = Create{{Model}}::fake().set(|i| i.name = "First".into());
    let res = app.post("/{{resource}}").body(input).send().await;
    res.assert_status(201);
    let {{model}}: {{Model}}View = res.json();
    assert_eq!({{model}}.name, "First");
    assert_eq!({{Model}}::get(db, {{model}}.id).await?.name, "First");
    Ok(())
}

#[balise::test]
async fn an_empty_name_is_refused(app: TestApp) {
    let res = app.post("/{{resource}}").body(json!({ "name": "" })).send().await;
    res.assert_status(422);
    assert_eq!(res.error().fields(), [("name", "VAL0006")]);
}
