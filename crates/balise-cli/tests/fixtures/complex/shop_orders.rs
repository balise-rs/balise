
/// The orders of a shop, under it.
#[derive(Output)]
#[output(from = crate::orders::model::Order)]
pub struct ShopOrder {
    pub id: crate::orders::model::OrderId,
    pub quantity: u32,
}

#[get("/shops/{shop_id}/orders")]
async fn orders(shop_id: Path<ShopId>, page: PageParams, db: Db) -> Result<Page<ShopOrder>> {
    Shop::get(db, shop_id).await?;
    let orders = crate::orders::model::Order::query().order_by(|o| o.created_at.desc());
    Ok(orders.page(db, page).await?.map(ShopOrder::from))
}

/// The orders of a shop, as they are made.
#[channel("/shops/{shop_id}/orders/live")]
async fn live_orders(shop_id: Path<ShopId>, db: Db) -> Result<Channel<ShopOrder>> {
    Shop::get(db, shop_id).await?;
    Ok(Channel::open())
}

/// One line of a restock.
#[derive(Input)]
pub struct RestockLine {
    #[input(length(min = 1))]
    pub product: String,
    #[input(min = 1)]
    pub quantity: u32,
}

/// What a shop orders again: a list of lines, each with its own rules.
#[derive(Input)]
pub struct Restock {
    pub note: Option<String>,
    pub lines: Vec<RestockLine>,
}

#[post("/shops/{shop_id}/restock")]
async fn restock(shop_id: Path<ShopId>, input: Body<Restock>, db: Db) -> Result<NoContent> {
    Shop::get(db, shop_id).await?;
    let _ = input;
    Ok(NoContent)
}
