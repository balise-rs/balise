//! The /{{resource}} routes.

mod api;
#[cfg(test)]
mod tests;

use balise::prelude::*;

use api::{{Model}}View;

#[get("/{{resource}}")]
async fn list() -> Vec<{{Model}}View> {
    Vec::new()
}
