//! Inputs and outputs of the /auth routes: the contract with the front end.

use balise::prelude::*;

use crate::users::model::{User, UserId};

#[derive(Input)]
pub struct SignUp {
    #[input(length(min = 3, max = 32))]
    pub username: String,
    #[input(secret, length(min = 8, max = 128))]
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
