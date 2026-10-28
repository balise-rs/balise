//! `AUTH`: the `auth` module: sign-in refused, and requests that need a signed-in user.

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
a test signs in with the app's sign-in route, and its later requests keep the cookie.
"#,
    }
}
