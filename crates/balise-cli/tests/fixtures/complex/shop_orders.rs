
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
