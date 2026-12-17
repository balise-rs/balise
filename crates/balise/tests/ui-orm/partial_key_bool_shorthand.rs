use balise::prelude::*;

#[derive(Model)]
#[model(public)]
#[unique(property, when(is_cover))]
pub struct Photo {
    pub id: PhotoId,
    pub property: BelongsTo<Property>,
    pub is_cover: bool,
}
#[derive(Model)]
#[model(public)]
pub struct Property {
    pub id: PropertyId,
}

fn main() {}
