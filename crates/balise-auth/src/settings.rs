//! The settings of the `auth` module, declared in `balise-settings`.

pub(crate) use balise_settings::auth::*;

/// Whether sign-up by email takes the password, `auth.sign_up = "password"`, or the link of
/// its confirmation mail leads to a page where the user chooses it, `"link"`, the default:
/// nobody can then choose the password of an account whose mailbox is someone else's.
pub fn password_at_sign_up() -> bool {
    balise_settings::auth::password_at_sign_up()
}
