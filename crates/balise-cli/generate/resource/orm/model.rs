//! The {{Model}} model: its table is created by the draft migration, which `balise dev`
//! writes from it.

use balise::prelude::*;
{{#if owned}}
use crate::users::model::User;

/// The {{resource_words}} of each user: a user reads and changes theirs only,
/// `{{Model}}::owned_by(&user)`.
#[derive(Model)]
#[model(owned_by = User{{table}})]
pub struct {{Model}} {
    pub id: {{Model}}Id,
    /// Its owner: set from the signed-in user, `user.owner()`, never from an input.
    pub user: BelongsTo<User>,
{{/if}}{{#if written}}
use crate::users::model::User;
{{/if}}{{#if public}}
/// Everyone's {{resource_words}}{{public_words}}. The list reads the newest first: the index
/// serves its order, rows of the same time sorted by id.
#[derive(Model)]
#[model({{public_attr}}{{table}})]
#[index(created_at, id)]
pub struct {{Model}} {
    pub id: {{Model}}Id,
{{/if}}{{#if written}}    /// Who wrote it, and alone changes it: set from the signed-in user, `user.owner()`, never
    /// from an input.
    pub user: BelongsTo<User>,
{{/if}}    // Rules declared once: a `CHECK` of the database, and checked in every input linked to
    // the model with `#[input(model = {{Model}})]`.
    #[field(length(min = 1, max = 200))]
    pub name: String,
    pub created_at: DateTime,
    pub updated_at: DateTime,
}
