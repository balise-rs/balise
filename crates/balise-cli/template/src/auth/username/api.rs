//! Inputs and outputs of the /auth routes: the contract with the front end.

use balise::prelude::*;

use crate::users::model::{User, UserId};

/// Linked to the model: the rules of `username` and of the password are declared there.
#[derive(Input)]
#[input(model = User)]
pub struct SignUp {
    pub username: String,
    #[input(secret)]
    pub password: String,
}

#[derive(Input)]
pub struct SignIn {
    pub username: String,
    #[input(secret)]
    pub password: String,
}

/// The signed-in user, as the front end sees it: never the model, which holds the hash of
/// the password.
#[derive(Output)]
#[output(from = User)]
pub struct CurrentUserView {
    pub id: UserId,
    pub username: String,
}
