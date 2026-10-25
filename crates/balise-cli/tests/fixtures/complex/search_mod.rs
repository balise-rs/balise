//! A search across what the app holds, read as its text is typed.

use balise::prelude::*;

use crate::orders::model::{Order, OrderId};

#[derive(Input)]
pub struct SearchQuery {
    pub q: String,
}

#[derive(Output)]
pub struct Hit {
    pub order: OrderId,
    pub label: String,
}

#[get("/search")]
async fn find(query: Query<SearchQuery>, db: Db) -> Result<Vec<Hit>> {
    let orders = Order::query()
        .filter(|o| o.contact.contains(&query.q))
        .limit(10)
        .all(db)
        .await?;
    Ok(orders
        .into_iter()
        .map(|o| Hit {
            order: o.id,
            label: o.contact,
        })
        .collect())
}
