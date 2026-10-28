//! The users table of the template, when users sign in by email. In a test binary of its own:
//! the models of a binary are its tables.

#[allow(dead_code)]
#[path = "../../balise-cli/template/src/users/email/model.rs"]
mod model;

mod template_parts;

#[test]
fn the_template_users_follow_their_model() {
    template_parts::check(&[("users-email", &|table| table == "users")]);
}
