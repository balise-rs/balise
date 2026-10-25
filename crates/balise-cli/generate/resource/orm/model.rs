//! The {{Model}} model: its table is created by the draft migration, which `balise dev`
//! writes from it.

use balise::prelude::*;

/// Everyone's {{resource_words}}, until the app has users: then `#[model(owned_by = User)]`.
#[derive(Model)]
#[model(public{{table}})]
pub struct {{Model}} {
    pub id: {{Model}}Id,
    // Rules declared once: a `CHECK` of the database, and checked in every input linked to
    // the model with `#[input(model = {{Model}})]`.
    #[field(length(min = 1, max = 200))]
    pub name: String,
    pub created_at: DateTime,
    pub updated_at: DateTime,
}
