//! The User model: who signs in, with a username. Its table, `users`, is created by the
//! migrations in `migrations/`. It belongs to the app: add its fields here. `#[auth::user]`
//! checks those sign-in reads, and gives `User::authenticate` and `CurrentUser`, the handler
//! parameter of the signed-in user.

use balise::prelude::*;

#[auth::user]
#[derive(Model)]
#[model(public)]
pub struct User {
    pub id: UserId,
    /// In lowercase, as sign-in compares it.
    #[field(unique, length(min = 3, max = 32))]
    pub username: String,
    /// From `balise::auth::hash_password`, never the password. A model is never sent: it
    /// never leaves the server.
    #[field(password_length(min = 8, max = 128))]
    pub password_hash: String,
    pub created_at: DateTime,
    pub updated_at: DateTime,
}
