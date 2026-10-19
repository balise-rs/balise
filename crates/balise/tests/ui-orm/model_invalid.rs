use balise::prelude::*;

#[derive(Model)]
pub struct User {
    pub id: UserId,
}

#[derive(Model)]
pub struct NoId {
    pub name: String,
}

#[derive(Model)]
pub struct TooLarge {
    pub id: TooLargeId,
    pub total: u64,
}

#[derive(Model)]
pub struct Stamped {
    pub id: StampedId,
    pub created_at: String,
}

#[derive(Model)]
pub struct Undecided {
    pub id: UndecidedId,
    pub user: BelongsTo<User>,
}

#[derive(Model)]
#[model(owned_by = User)]
pub struct NoOwnerField {
    pub id: NoOwnerFieldId,
}

#[derive(Model)]
#[model(prefix = "Bad")]
pub struct BadPrefix {
    pub id: BadPrefixId,
}

fn main() {}
