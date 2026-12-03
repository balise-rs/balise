//! Tests of the {{resource_words}}. Each `#[balise::test]` has a database of its own, with the
//! schema of the migrations and no rows: `db: Db` reads and writes it, `app: TestApp` calls
//! the routes on it{{#if users}}, signed in with `app.sign_in_as(&user)`{{/if}}. The factories fill it.

use balise::prelude::*;
use balise::test::*;

use super::api::{Create{{Model}}, {{Model}}View};
use super::model::{{Model}};{{#if users}}
use crate::users::model::User;{{/if}}
{{#if open}}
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
async fn {{resource}}_are_listed_by_page_newest_first(app: TestApp, db: Db) -> Result<()> {
    {{Model}}::fake().create_many(db, 3).await?;
    let res = app.get("/{{resource}}").query("per_page=2").send().await;
    res.assert_status(200);
    let first: Page<{{Model}}View> = res.json();
    assert_eq!(first.items.len(), 2);
    assert!(first.items[0].created_at >= first.items[1].created_at);
    let next = first.next_cursor.expect("a page after the first");
    let res = app.get("/{{resource}}").query(&format!("per_page=2&cursor={next}")).send().await;
    let second: Page<{{Model}}View> = res.json();
    assert_eq!(second.items.len(), 1);
    assert!(second.next_cursor.is_none());
    Ok(())
}

#[balise::test]
async fn an_empty_name_is_refused(app: TestApp) {
    let input = Create{{Model}}::fake().set(|i| i.name = String::new());
    let res = app.post("/{{resource}}").body(input).send().await;
    res.assert_status(422);
    assert_eq!(res.error().fields(), [("name", "VAL0006")]);
}
{{/if}}{{#if signed_or_written}}
#[balise::test]
async fn {{a}}_{{model}}_is_created_by_a_signed_in_user(app: TestApp, db: Db) -> Result<()> {
    let input = Create{{Model}}::fake();
    let res = app.post("/{{resource}}").body(input).send().await;
    res.assert_status(401);
    let ann = User::fake().create(db).await?;
    app.sign_in_as(&ann).await;
    let input = Create{{Model}}::fake().set(|i| i.name = "First".into());
    let res = app.post("/{{resource}}").body(input).send().await;
    res.assert_status(201);
    let {{model}}: {{Model}}View = res.json();
    assert_eq!({{Model}}::get(db, {{model}}.id).await?.name, "First");
    Ok(())
}

#[balise::test]
async fn {{resource}}_are_listed_by_page_newest_first(app: TestApp, db: Db) -> Result<()> {
    {{Model}}::fake().create_many(db, 3).await?;
    let res = app.get("/{{resource}}").query("per_page=2").send().await;
    res.assert_status(200);
    let first: Page<{{Model}}View> = res.json();
    assert_eq!(first.items.len(), 2);
    assert!(first.items[0].created_at >= first.items[1].created_at);
    let next = first.next_cursor.expect("a page after the first");
    let res = app.get("/{{resource}}").query(&format!("per_page=2&cursor={next}")).send().await;
    let second: Page<{{Model}}View> = res.json();
    assert_eq!(second.items.len(), 1);
    assert!(second.next_cursor.is_none());
    Ok(())
}

#[balise::test]
async fn an_empty_name_is_refused(app: TestApp, db: Db) -> Result<()> {
    let ann = User::fake().create(db).await?;
    app.sign_in_as(&ann).await;
    let input = Create{{Model}}::fake().set(|i| i.name = String::new());
    let res = app.post("/{{resource}}").body(input).send().await;
    res.assert_status(422);
    assert_eq!(res.error().fields(), [("name", "VAL0006")]);
    Ok(())
}
{{/if}}{{#if owned}}
#[balise::test]
async fn {{a}}_{{model}}_is_created_through_the_api(app: TestApp, db: Db) -> Result<()> {
    let ann = User::fake().create(db).await?;
    app.sign_in_as(&ann).await;
    let input = Create{{Model}}::fake().set(|i| i.name = "First".into());
    let res = app.post("/{{resource}}").body(input).send().await;
    res.assert_status(201);
    let {{model}}: {{Model}}View = res.json();
    let stored = {{Model}}::owned_by(&ann).get(db, {{model}}.id).await?;
    assert_eq!(stored.name, "First");
    Ok(())
}

#[balise::test]
async fn {{resource}}_are_listed_by_page_newest_first(app: TestApp, db: Db) -> Result<()> {
    let ann = User::fake().create(db).await?;
    {{Model}}::fake().owned_by(&ann).create_many(db, 3).await?;
    // Another user's are not listed.
    {{Model}}::fake().create(db).await?;
    app.sign_in_as(&ann).await;
    let res = app.get("/{{resource}}").query("per_page=2").send().await;
    res.assert_status(200);
    let first: Page<{{Model}}View> = res.json();
    assert_eq!(first.items.len(), 2);
    assert!(first.items[0].created_at >= first.items[1].created_at);
    let next = first.next_cursor.expect("a page after the first");
    let res = app.get("/{{resource}}").query(&format!("per_page=2&cursor={next}")).send().await;
    let second: Page<{{Model}}View> = res.json();
    assert_eq!(second.items.len(), 1);
    assert!(second.next_cursor.is_none());
    Ok(())
}

#[balise::test]
async fn another_users_{{model}}_is_not_found(app: TestApp, db: Db) -> Result<()> {
    let theirs = {{Model}}::fake().create(db).await?;
    let ann = User::fake().create(db).await?;
    app.sign_in_as(&ann).await;
    let res = app.get(&format!("/{{resource}}/{}", theirs.id)).send().await;
    res.assert_status(404);
    Ok(())
}

#[balise::test]
async fn {{resource}}_are_for_signed_in_users(app: TestApp) {
    let res = app.get("/{{resource}}").send().await;
    res.assert_status(401);
}
{{/if}}{{#if written}}
#[balise::test]
async fn another_users_{{model}}_is_read_by_everyone_and_changed_by_its_owner_only(
    app: TestApp,
    db: Db,
) -> Result<()> {
    let theirs = {{Model}}::fake().create(db).await?;
    let res = app.get(&format!("/{{resource}}/{}", theirs.id)).send().await;
    res.assert_status(200);
    let ann = User::fake().create(db).await?;
    app.sign_in_as(&ann).await;
    let input = Create{{Model}}::fake().set(|i| i.name = "Changed".into());
    let res = app.patch(&format!("/{{resource}}/{}", theirs.id)).body(input).send().await;
    res.assert_status(404);
    let res = app.delete(&format!("/{{resource}}/{}", theirs.id)).send().await;
    res.assert_status(404);
    Ok(())
}
{{/if}}
