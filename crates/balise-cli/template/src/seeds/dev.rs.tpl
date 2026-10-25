//! The `dev` dataset: what the dev database holds from the first run, so that each screen
//! shows credible data. The same rows each time it is loaded.

use balise::prelude::*;
{{#if example}}// balise:orders
use crate::orders::model::Order;
// /balise:orders
{{/if}}// balise:generate imports

#[balise::seed]
async fn dev(db: Db) -> Result<()> {
    // One line per model, between the marks of its resource, which `balise remove resource`
    // takes away with it. `balise generate resource` writes its lines above
    // `balise:generate rows`.
{{#if example}}    // balise:orders
    Order::fake().create_many(db, 20).await?;
    // /balise:orders
{{/if}}    // balise:generate rows
    let _ = db;
    Ok(())
}
