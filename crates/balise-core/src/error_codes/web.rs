//! `WEB`: the front end, as `balise check` reads it and as its pages run in dev.

codes! {
    WEB0001 {
        title: "The API called without the generated client",
        message: "`{call}` calls the API at `{url}` without the generated client",
        fix: "Call the route through the generated client, which `frontend/src/balise/` exports: {how}.",
        explanation: r#"
The client in `frontend/src/balise/` is generated from the Rust types of the API: each route
is a function, `orders.get`, whose parameters, body and answer have the types of the
handler. A route renamed, a field changed, and `balise check` reports each page that no
longer follows, before anything runs. It also reads errors in Balise's format, and checks
files and rules before sending.

A `fetch` (or `axios`) written by hand to the API has none of that: a wrong path or field
is found in the browser, which an agent does not see. Nor has an `EventSource` opened by
hand on a channel: the client's subscriptions share one connection per page, reconnect, and
read events under the client's names. `balise check` reports each call whose URL is written
in the code and starts with the API base. URLs elsewhere, a link to a file
to download, and other servers are not concerned.

When the client cannot make the call, a comment on its line or the line above allows it,
with the reason: `// balise:allow WEB0001 the export streams a CSV`. `balise introspect`
lists the calls allowed, each one what the client lacks.
"#,
    }
    WEB0002 {
        title: "An error in the page",
        message: "The page `{page}` threw: {message}",
        fix: "Fix the front end's code at {location}; the event's `stack` field has the calls that led there.",
        explanation: r#"
In dev, the app adds a script to each page of the front end it serves: it sends the page's
uncaught errors and rejected promises that nothing handled to `balise dev`, where they are
logged with the page, and where the stack points in `frontend/src/` (the dev server's
source maps followed back). `balise logs --level error` shows them, as the API's errors.

The same error said again by the page is sent once. Nothing of it is in the production
build: the script is added by the dev server only.
"#,
    }
    WEB0003 {
        title: "A call to the API by hand allowed without a reason",
        message: "`balise:allow WEB0001` allows this call without saying why",
        fix: "Say what the generated client cannot do here, after the code: `// balise:allow WEB0001 the export streams a CSV`; or call the route through the client.",
        explanation: r#"
A call to the API written by hand is allowed only for what the generated client cannot do,
and the reason stays with it: `balise introspect` lists each one, so that it goes once the
client can. Without its reason, the allowance is refused, and the call with it.
"#,
    }
}
