//! Security: what the server refuses to protect its users, whatever the route.

codes! {
    SEC0001 {
        title: "A cross-site request refused",
        message: "`{method} {path}` was sent by a page of another site, `{origin}`: refused",
        fix: "When the page is the app's own, served from another origin, add that origin to `security.trusted_origins` in `balise.toml`. Otherwise nothing to fix: a page of another site may not change data with the user's cookies.",
        explanation: r#"
A browser sends the user's cookies with every request to the app, whichever page makes it:
a page of another site could post a form to `/api/orders`, and the order would be made in
the user's name (cross-site request forgery, CSRF).

Every request that may change something (any method but `GET`, `HEAD` and `OPTIONS`) is
refused with this code when the browser says it comes from another site: by its
`Sec-Fetch-Site` header, which every current browser sends, or else by its `Origin`, when it
is not the app's host. A request with neither, from `curl` or another server, carries no
user's cookies by itself, and is let through. This is what OWASP recommends: nothing for the
client to send, no token to keep, and the sign-in form protected as the rest.

A front end served from another origin than the API, `https://app.example.com` for
`https://api.example.com`, is named in `security.trusted_origins`, origins separated by
commas.
"#,
    }
}
