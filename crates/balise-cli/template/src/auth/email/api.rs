//! Inputs, outputs and errors of the /auth routes: the contract with the front end.

use balise::prelude::*;

use crate::users::model::{User, UserId};

/// Linked to the model: the rules of `email` and of the password are declared there.
#[derive(Input)]
#[input(model = User)]
pub struct SignUp {
    pub email: String,
    /// With `auth.sign_up = "password"` only: otherwise, it is chosen from the mail's link.
    #[input(secret)]
    pub password: Option<String>,
}

#[derive(Input)]
#[input(model = User)]
pub struct ConfirmEmail {
    /// The `token` of the link.
    pub token: String,
    /// With `auth.sign_up = "link"` only: the password chosen now.
    #[input(secret)]
    pub password: Option<String>,
}

#[derive(Input)]
pub struct SignIn {
    pub email: String,
    #[input(secret)]
    pub password: String,
}

#[derive(Input)]
pub struct RequestPasswordReset {
    #[input(email, length(max = 254))]
    pub email: String,
}

#[derive(Input)]
#[input(model = User)]
pub struct ResetPassword {
    /// The `token` of the link.
    pub token: String,
    #[input(secret)]
    pub password: String,
}

#[derive(Output)]
pub struct AuthSettings {
    /// Whether sign-up takes the password: `auth.sign_up = "password"`.
    pub password_at_sign_up: bool,
}

/// The signed-in user, as the front end sees it: never the model, which holds the hash of
/// the password.
#[derive(Output)]
#[output(from = User)]
pub struct CurrentUserView {
    pub id: UserId,
    pub email: String,
}

#[derive(AppError)]
pub enum AuthError {
    /// Sign-up takes it with `auth.sign_up = "password"`; otherwise, the confirmation does.
    #[error(
        status = 422,
        code = "USR0001",
        message = "A password is needed",
        fix = "Send `password`, from 8 to 128 characters."
    )]
    PasswordNeeded,
}
