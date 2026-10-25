//! Inputs, outputs and errors of the /{{resource}} routes: the contract with the front end.

use balise::prelude::*;

use super::model::{{{Model}}, {{Model}}Id};

/// Checked with the rules of `{{Model}}`, field by field.
#[derive(Input)]
#[input(model = {{Model}})]
pub struct Create{{Model}} {
    pub name: String,
}

#[derive(Input)]
#[input(model = {{Model}})]
pub struct Update{{Model}} {
    pub name: Patch<String>,
}

#[derive(Output)]
#[output(from = {{Model}})]
pub struct {{Model}}View {
    pub id: {{Model}}Id,
    pub name: String,
    pub created_at: DateTime,
}
