use balise::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
pub enum Mode {
    Live,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
pub enum Phase {
    Draft,
    Live,
}

#[derive(Model)]
#[model(public)]
#[unique(property, when(phase = Mode::Live))]
pub struct Photo {
    pub id: PhotoId,
    pub property: BelongsTo<Property>,
    pub is_cover: bool,
    pub note: String,
    pub deleted_at: Option<DateTime>,
    pub phase: Phase,
}
#[derive(Model)]
#[model(public)]
pub struct Property {
    pub id: PropertyId,
}

fn main() {}
