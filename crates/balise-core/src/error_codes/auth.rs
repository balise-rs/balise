//! `AUTH`: the `auth` module: sign-in refused, requests that need a signed-in user, and the
//! links of its mails.

codes! {
    AUTH0001 {
        title: "Wrong identifier or password",
        message: "Wrong {identifier} or password",
        fix: "Check the {identifier} and the password, then sign in again.",
        explanation: r#"
`User::authenticate(db, identifier, password)` gives this error when no user has this
identifier, and when the password is not theirs: the same answer, in the same time, so that
nobody can learn which accounts exist by trying addresses or names.

The identifier is compared as sign-up writes it: without spaces around it, in lowercase.
Each failure is counted for this identifier: too many of them and sign-in is refused for a
while, `AUTH0003`.
"#,
    }
    AUTH0002 {
        title: "An email not confirmed yet",
        message: "The email of this account is not confirmed yet",
        fix: "Follow the link of the mail sent at sign-up; it can be sent again by signing up again with the same email.",
        explanation: r#"
When users sign in with their email, an account is used once its email is confirmed: sign-up
sends a mail with a link, and following it confirms the email and signs in. Until then,
`User::authenticate` refuses the account, even with the right password: the address could
be someone else's.

`app.sign_in_as` in a test does not give it: it skips sign-in. Neither does `--as` of
`balise call` and `balise page`: they open a session for an account whose email is not
confirmed, which no customer has, and say so in a `note:` under the first line of their
answer. What such an answer shows is not what a real sign-in gives.

This error is only given with the right password, so it tells nothing to someone who does
not know it.
"#,
    }
    AUTH0003 {
        title: "Too many failed sign-ins",
        message: "Too many failed sign-ins for this {identifier}: try again in {wait}",
        fix: "Wait {wait}, then sign in again; after a forgotten password, reset it.",
        explanation: r#"
Failed sign-ins are counted for each identifier, whether an account has it or not, over the
last 24 hours. After `auth.max_failures` of them (10 by default), the identifier is refused
for `auth.lockout` (15 minutes by default), and twice as long after each further series:
guessing a password takes years, whatever the number of addresses an attacker uses. The
response has `Retry-After`, in seconds.

A browser that signed in to this account before keeps a count of its own, through a cookie:
someone attacking an account does not lock its owner out of it.
"#,
    }
    AUTH0004 {
        title: "Not signed in",
        message: "This request needs a signed-in user",
        fix: "Sign in first; a front end sends the request with the session's cookie, from the same site.",
        explanation: r#"
A handler that takes `user: CurrentUser` runs for a signed-in user only: without a session,
or with one that ended (signed out, revoked, or unused for `session.idle`), the request is
answered `401` with this code before the handler runs.

The session is a cookie, which the browser sends with the requests of the app's own pages;
a test signs in with `app.sign_in_as(&user)`, or with the app's sign-in route, and its later
requests keep the cookie.

In production the cookie is `Secure` (`__Host-balise_session`), so on a page served over
HTTP browsers drop it and every request after sign-in arrives without a session (`AUTH0007`).
"#,
    }
    AUTH0005 {
        title: "A link that no longer works",
        message: "This link is not valid: it expired, was used, or a newer one replaced it",
        fix: "Ask for a new link: sign up again with the same email to confirm it, or ask for a password reset.",
        explanation: r#"
The links of the mails that confirm an email and reset a password hold a token that works
once: `User::redeem(db, purpose, token)` refuses it after it is used, after
`auth.confirm_ttl` (24 hours by default) or `auth.reset_ttl` (1 hour), and once a newer link
of the same purpose was sent to the same user, so that only the last mail counts. The
database keeps the token's hash only.

At most 3 links of each purpose are sent to a user in an hour: past them, `user.link`
gives none, and no mail goes, so that nobody can fill a mailbox by asking again.
"#,
    }
    AUTH0006 {
        title: "No public URL for the links of mails",
        message: "The links of mails cannot be written in production: `app.url` is not set",
        fix: "Set the address users open the app at in `balise.toml`, `[app] url = \"https://shop.example.com\"`, or in the variable `BALISE_APP_URL`.",
        explanation: r#"
When users sign in by email, the mails that confirm an email and reset a password hold a
link to a page of the app: `app.url`, then `/confirm-email` or `/reset-password`. The
address is never taken from a request, whose `Host` an attacker chooses: a link to their
site would carry the token to them.

In dev and tests it is `http://localhost` and the app's port; in production, the app does
not start without it, and it must use `https://` outside `localhost` (`AUTH0007`).
"#,
    }
    AUTH0007 {
        title: "Production session requires HTTPS",
        message: "`app.url` is `{url}`, which uses HTTP: production sessions need HTTPS",
        fix: "Serve the app over HTTPS (for example behind a reverse proxy that terminates TLS) and set `app.url` in `balise.toml`, `[app] url = \"https://shop.example.com\"`, or in `BALISE_APP_URL`.",
        explanation: r#"
In production, the session cookie is `__Host-balise_session` with `Secure` (and the device
cookie is `__Host-balise_device` with `Secure`). On a page served over HTTP, browsers drop
the cookie: sign-up and sign-in appear to succeed, then every later request arrives without
a session and answers `401` (`AUTH0004`). Mail links written from `app.url` would also
carry single-use tokens over HTTP.

Serve the app over HTTPS—for example behind a reverse proxy that terminates TLS—and set
`app.url` (or `BALISE_APP_URL`) to that `https://` address.

Bare loopback addresses (`http://localhost`, `http://127.0.0.1`, `http://[::1]`) are
allowed for local checks of a production build, though not all browsers keep a `Secure`
cookie on `http://localhost`; subdomains such as `*.localhost` are refused. In dev and
tests the cookie is `balise_session` without `Secure`.
"#,
    }
}
