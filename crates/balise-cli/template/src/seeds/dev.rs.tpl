//! The `dev` dataset: what the dev database holds from the first run, so that each screen
//! shows credible data. The same rows each time it is loaded.

use balise::prelude::*;
{{#if example}}
use crate::orders::model::Order;
{{/if}}
#[balise::seed]
async fn dev(db: Db) -> Result<()> {
{{#if example}}    Order::fake().create_many(db, 20).await?;
{{/if}}{{#if no_example}}    // One line per model: `Order::fake().create_many(db, 20).await?;`
    let _ = db;
{{/if}}    Ok(())
}
