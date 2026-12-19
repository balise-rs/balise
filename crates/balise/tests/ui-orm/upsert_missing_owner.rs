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
#[unique(property)]
pub struct PropertyBudget {
    pub id: PropertyBudgetId,
    pub user: BelongsTo<User>,
    pub property: BelongsTo<Property>,
    pub amount: i64,
}

async fn by_property(db: Db, new: NewPropertyBudget) -> Result<PropertyBudget> {
    PropertyBudget::upsert(db, new, |b| b.property).await
}

async fn by_user_and_property(db: Db, new: NewPropertyBudget) -> Result<PropertyBudget> {
    PropertyBudget::upsert(db, new, |b| (b.user, b.property)).await
}

fn main() {
    let _ = (by_property, by_user_and_property);
}
