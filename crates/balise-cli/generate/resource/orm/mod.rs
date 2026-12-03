//! The /{{resource}} routes.

mod api;
pub(crate) mod model;
#[cfg(test)]
mod tests;

use balise::prelude::*;
{{#if users}}
use crate::users::model::CurrentUser;{{/if}}
use api::{Create{{Model}}, Update{{Model}}, {{Model}}View};
use model::{New{{Model}}, {{Model}}, {{Model}}Id};
{{#if owned}}
#[get("/{{resource}}")]
async fn list(page: PageParams, user: CurrentUser, db: Db) -> Result<Page<{{Model}}View>> {
    let {{resource}} = {{Model}}::owned_by(&user)
        .query()
        .order_by(|r| r.created_at.desc());
    Ok({{resource}}.page(db, page).await?.map({{Model}}View::from))
}

#[get("/{{resource}}/{id}")]
async fn get(id: Path<{{Model}}Id>, user: CurrentUser, db: Db) -> Result<{{Model}}View> {
    // Another user's is a `404`, as if it did not exist.
    Ok({{Model}}::owned_by(&user).get(db, id).await?.into())
}

#[post("/{{resource}}")]
async fn create(
    input: Body<Create{{Model}}>,
    user: CurrentUser,
    db: Db,
) -> Result<Created<{{Model}}View>> {
    let new = New{{Model}} {
        user: user.owner(),
        name: input.name,
    };
    Ok(Created({{Model}}::create(db, new).await?.into()))
}

#[patch("/{{resource}}/{id}")]
async fn update(
    id: Path<{{Model}}Id>,
    input: Body<Update{{Model}}>,
    user: CurrentUser,
    db: Db,
) -> Result<{{Model}}View> {
    let {{model}} = {{Model}}::owned_by(&user).get(db, id).for_update().await?;
    Ok({{model}}.update(db, |r| input.apply_to(r)).await?.into())
}

#[delete("/{{resource}}/{id}")]
async fn delete(id: Path<{{Model}}Id>, user: CurrentUser, db: Db) -> Result<NoContent> {
    {{Model}}::owned_by(&user)
        .get(db, id)
        .for_update()
        .await?
        .delete(db)
        .await?;
    Ok(NoContent)
}
{{/if}}{{#if public}}
#[get("/{{resource}}")]
async fn list(page: PageParams, db: Db) -> Result<Page<{{Model}}View>> {
    let {{resource}} = {{Model}}::query().order_by(|r| r.created_at.desc());
    Ok({{resource}}.page(db, page).await?.map({{Model}}View::from))
}

#[get("/{{resource}}/{id}")]
async fn get(id: Path<{{Model}}Id>, db: Db) -> Result<{{Model}}View> {
    Ok({{Model}}::get(db, id).await?.into())
}
{{/if}}{{#if open}}
#[post("/{{resource}}")]
async fn create(input: Body<Create{{Model}}>, db: Db) -> Result<Created<{{Model}}View>> {
    let {{model}} = {{Model}}::create(db, New{{Model}} { name: input.name }).await?;
    Ok(Created({{model}}.into()))
}

#[patch("/{{resource}}/{id}")]
async fn update(id: Path<{{Model}}Id>, input: Body<Update{{Model}}>, db: Db) -> Result<{{Model}}View> {
    let {{model}} = {{Model}}::get(db, id).for_update().await?;
    Ok({{model}}.update(db, |r| input.apply_to(r)).await?.into())
}

#[delete("/{{resource}}/{id}")]
async fn delete(id: Path<{{Model}}Id>, db: Db) -> Result<NoContent> {
    {{Model}}::get(db, id).for_update().await?.delete(db).await?;
    Ok(NoContent)
}
{{/if}}{{#if signed}}
// Writing needs a signed-in user, any of them: `CurrentUser` answers the others `401`. When
// only some may write, such as staff, check it in a guard.
#[post("/{{resource}}")]
async fn create(
    input: Body<Create{{Model}}>,
    _signed_in: CurrentUser,
    db: Db,
) -> Result<Created<{{Model}}View>> {
    let {{model}} = {{Model}}::create(db, New{{Model}} { name: input.name }).await?;
    Ok(Created({{model}}.into()))
}

#[patch("/{{resource}}/{id}")]
async fn update(
    id: Path<{{Model}}Id>,
    input: Body<Update{{Model}}>,
    _signed_in: CurrentUser,
    db: Db,
) -> Result<{{Model}}View> {
    let {{model}} = {{Model}}::get(db, id).for_update().await?;
    Ok({{model}}.update(db, |r| input.apply_to(r)).await?.into())
}

#[delete("/{{resource}}/{id}")]
async fn delete(id: Path<{{Model}}Id>, _signed_in: CurrentUser, db: Db) -> Result<NoContent> {
    {{Model}}::get(db, id).for_update().await?.delete(db).await?;
    Ok(NoContent)
}
{{/if}}{{#if written}}
// Everyone reads; writing needs a signed-in user, and only the one who wrote a row changes it:
// reading through `owned_by` finds theirs only, and answers `404` for another user's.
#[post("/{{resource}}")]
async fn create(
    input: Body<Create{{Model}}>,
    user: CurrentUser,
    db: Db,
) -> Result<Created<{{Model}}View>> {
    let new = New{{Model}} {
        user: user.owner(),
        name: input.name,
    };
    Ok(Created({{Model}}::create(db, new).await?.into()))
}

#[patch("/{{resource}}/{id}")]
async fn update(
    id: Path<{{Model}}Id>,
    input: Body<Update{{Model}}>,
    user: CurrentUser,
    db: Db,
) -> Result<{{Model}}View> {
    let {{model}} = {{Model}}::owned_by(&user).get(db, id).for_update().await?;
    Ok({{model}}.update(db, |r| input.apply_to(r)).await?.into())
}

#[delete("/{{resource}}/{id}")]
async fn delete(id: Path<{{Model}}Id>, user: CurrentUser, db: Db) -> Result<NoContent> {
    {{Model}}::owned_by(&user)
        .get(db, id)
        .for_update()
        .await?
        .delete(db)
        .await?;
    Ok(NoContent)
}
{{/if}}
