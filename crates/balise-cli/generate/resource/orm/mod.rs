//! The /{{resource}} routes.

mod api;
pub(crate) mod model;
#[cfg(test)]
mod tests;

use balise::prelude::*;

use api::{Create{{Model}}, Update{{Model}}, {{Model}}View};
use model::{New{{Model}}, {{Model}}, {{Model}}Id};

#[get("/{{resource}}")]
async fn list(page: PageParams, db: Db) -> Result<Page<{{Model}}View>> {
    let {{resource}} = {{Model}}::query().order_by(|r| r.created_at.desc());
    Ok({{resource}}.page(db, page).await?.map({{Model}}View::from))
}

#[get("/{{resource}}/{id}")]
async fn get(id: Path<{{Model}}Id>, db: Db) -> Result<{{Model}}View> {
    Ok({{Model}}::get(db, id).await?.into())
}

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
