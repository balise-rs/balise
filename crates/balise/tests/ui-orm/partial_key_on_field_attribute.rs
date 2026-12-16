use balise::prelude::*;

#[derive(Model)]
#[model(public)]
pub struct Photo {
    pub id: PhotoId,
    #[field(unique, when(is_cover = true))]
    pub property: String,
    pub is_cover: bool,
}

fn main() {}
