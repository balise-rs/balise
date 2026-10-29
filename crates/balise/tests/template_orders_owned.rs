//! The orders table of the template's example when the project has users: each order owned
//! by one. In a test binary of its own: the models of a binary are its tables.

#[allow(dead_code)]
#[path = "../../balise-cli/template/src/users/email/model.rs"]
mod user_model;

/// Where the orders' model finds `User`, as in a project.
mod users {
    pub mod model {
        pub use crate::user_model::*;
    }
}

#[allow(dead_code)]
#[path = "../../balise-cli/template/src/orders/owned/model.rs"]
mod model;

mod template_parts;

#[test]
fn the_template_orders_owned_follow_their_model() {
    template_parts::check(&[("orders-owned", &|table| table == "orders")]);
}
