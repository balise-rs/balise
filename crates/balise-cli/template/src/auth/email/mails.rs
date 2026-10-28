//! The mails of sign-up and password reset: their words belong to the app. Each holds a
//! link that works once, from `user.link(db, purpose)`.

use balise::prelude::*;

pub fn confirm_email(to: &str, link: &str) -> Mail {
    Mail {
        to: to.to_string(),
        subject: "Confirm your email".into(),
        text: format!(
            "Hello,\n\nFollow this link to confirm your email and finish signing up:\n\n{link}\n\nIf you did not sign up, ignore this mail: nothing happens without the link."
        ),
        html: None,
    }
}

pub fn already_signed_up(to: &str, link: &str) -> Mail {
    Mail {
        to: to.to_string(),
        subject: "You already have an account".into(),
        text: format!(
            "Hello,\n\nSomeone tried to sign up with this email, which already has an account. If it was you, sign in; if you forgot your password, choose a new one here:\n\n{link}\n\nIf it was not you, ignore this mail: your account has not changed."
        ),
        html: None,
    }
}

pub fn reset_password(to: &str, link: &str) -> Mail {
    Mail {
        to: to.to_string(),
        subject: "Choose a new password".into(),
        text: format!(
            "Hello,\n\nFollow this link to choose a new password; it works once:\n\n{link}\n\nIf you did not ask for it, ignore this mail: your password has not changed."
        ),
        html: None,
    }
}
