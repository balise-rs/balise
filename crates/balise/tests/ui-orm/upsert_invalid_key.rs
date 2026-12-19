use balise::prelude::*;

#[derive(Model)]
#[model(public)]
pub struct User {
    pub id: UserId,
    #[field(unique)]
    pub email: String,
}

#[derive(Model)]
#[model(public)]
pub struct Property {
    pub id: PropertyId,
    pub name: String,
}

#[derive(Model)]
#[model(owned_by = User)]
#[unique(user, reference)]
pub struct Order {
    pub id: OrderId,
    pub user: BelongsTo<User>,
    pub reference: String,
    pub quantity: u32,
}

#[derive(Model)]
#[model(public)]
#[unique(property, when(is_cover = true))]
pub struct Photo {
    pub id: PhotoId,
    pub property: BelongsTo<Property>,
    pub is_cover: bool,
}

#[derive(Model)]
#[model(owned_through = order)]
#[unique(sku)]
pub struct Line {
    pub id: LineId,
    pub order: BelongsTo<Order>,
    pub sku: String,
}

#[derive(Model)]
#[model(public)]
#[unique(shop, day)]
pub struct Report {
    pub id: ReportId,
    pub shop: String,
    pub day: String,
    pub total: i64,
}

async fn non_unique(db: Db, new: NewOrder) -> Result<Order> {
    Order::upsert(db, new, |o| o.quantity).await
}

async fn partial_key(db: Db, new: NewPhoto) -> Result<Photo> {
    Photo::upsert(db, new, |p| p.property).await
}

async fn owned_through_missing_parent(db: Db, new: NewLine) -> Result<Line> {
    Line::upsert(db, new, |l| l.sku).await
}

async fn duplicate_columns(db: Db, new: NewReport) -> Result<Report> {
    Report::upsert(db, new, |r| (r.shop, r.shop)).await
}

fn main() {
    let _ = (
        non_unique,
        partial_key,
        owned_through_missing_parent,
        duplicate_columns,
    );
}
