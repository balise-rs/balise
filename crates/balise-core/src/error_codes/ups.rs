//! The `http` module: another service a route calls, and what it answers when it fails.
//! Messages name the host only, never the URL: a key often travels in its query.

codes! {
    UPS0001 {
        title: "Service unreachable",
        message: "`{host}` cannot be reached: {cause}",
        fix: "Check the host in the URL, that the service is up, and that it is reachable from where the app runs: DNS, firewall, and its TLS certificate for `https` (if it uses its own certificate rather than a public authority, pin its public key with `.pinned(\"sha256:…\")`).",
        explanation: r#"
The app could not open a connection to a service it calls with `http`: the name does not
resolve, nothing listens at that address, the connection was cut, or the TLS handshake
failed (an expired or unknown certificate). The request never reached the service, and the
route answers `502`: the failure is the service's or the network's, not the client's.

An unpinned call only trusts certificates signed by public authorities (Mozilla's list), so
calling a service with its own certificate fails here too. Trust such a service per call by
pinning the SHA-256 fingerprint of its public key with `.pinned("sha256:…")`.

In production the response body is the generic `HTTP0500`, with the `502` status; the code,
the host and the cause are in the logs.
"#,
    }
    UPS0002 {
        title: "Service answered an error",
        message: "`{host}` answered {status}",
        fix: "A `5xx` is the service failing: see its status page, and show the user a message that says to try again. A `4xx` means the request is wrong: its path, its parameters or its body. A `429` means the app calls it too often: keep its answers instead of asking each time.",
        explanation: r#"
The service answered with a status that is not a success, and the route asked for its body
(`.json()` or `.text()`), or opened an event stream with `.events()`, which needs a `200`. The route answers `502`. A route that has its own answer for such
a status, a `404` meaning "no such rate", reads the response of `.send()` and looks at its
`status()` first.

A `401` or a `403` is `UPS0005`, and a `3xx` is `UPS0009`. In production the response body
is the generic `HTTP0500`, with the `502` status; the code, the host and the status are in
the logs.
"#,
    }
    UPS0003 {
        title: "Service too slow",
        message: "`{host}` did not answer within {limit}",
        fix: "Check that the service is up. If it is slow by nature, give the call more time: `http.timeout` in `balise.toml` for every call, or `.timeout(Duration::from_secs(30))` on this one.",
        explanation: r#"
The service did not connect, answer or finish its answer in time. `http.connect_timeout`
(5 seconds by default) bounds the connection, and `http.timeout` (10 seconds) the whole
call, or the `.timeout()` of the request. The route answers `504`. For `.events()`, this time
bounds opening the stream only; a silence on an open stream is `UPS0014`.

A route is itself limited by `limits.timeout`: a call cannot outlast it.
"#,
    }
    UPS0004 {
        title: "Service answer not understood",
        message: "`{host}` answered something the route cannot read: {cause}",
        fix: "Compare the `Input` of the route with what the service documents: a field of another type, a missing one, an answer whose root is a list where `T` is an object (read it as `Vec<T>`), or an answer that is not JSON (an error page of a proxy). If the service may answer an empty body or `null`, for what it does not have, read it as `Option<T>`: `None` then. Unknown fields and rules are ignored. With `.events()`, the service must answer `text/event-stream`, in UTF-8: check the URL; for `event.json()`, check the data of that event.",
        explanation: r#"
`.json::<T>()` reads the answer as `T`: an `Input`, a `Vec` of them when the root of the
answer is a list, a `JsonValue`, or an `Option` of one of them. For an `Input`, it reads the types, not the rules, and a
field that `T` does not declare is ignored. The answer is not valid JSON, is not an object
where `T` expects one (or not a list where `T` is a `Vec`), or has a field of another type or
without a value. The route answers `502`: the service does not answer what it promised.

The cause lists each field that did not fit; for a `Vec`, it starts with the position of the
item, `item 3: `price` must be a number`. A field that is sometimes absent is an `Option<T>`.
A `JsonValue` accepts any root, and fails only for text that is not JSON: use it when the
shape of the answer is not known, and read it with `value["a"]["b"].as_str()`.

An empty body (no byte, or only whitespace), with a `200` or a `204`, fails too, for a
`JsonValue` and a `Vec` as well. A service that answers so when it has nothing is read as an
`Option`: `let risks: Option<Risks> = http.get(url).json().await?` is `None` for an empty
body or a `null`, and `Some` otherwise. A status that is not a success stays an error.

For an event stream, the same code says that `.events()` got a `200` that is not
`text/event-stream`, that the stream holds bytes that are not UTF-8, or that
`event.json::<T>()` cannot read the data of an event.
"#,
    }
    UPS0005 {
        title: "Service refused the credentials",
        message: "`{host}` refused the credentials: {status}",
        fix: "Check the key or token the route sends: that it is set in this environment (`balise.toml` or its environment variable), that it has not expired, and that it may call this path.",
        explanation: r#"
The service answered `401` or `403`. The app is not allowed to call it, so the failure is
the app's configuration, not the user's request: the route answers `502`, never the `401`
that would make a client sign in again. The key is never in the message nor in the logs.
"#,
    }
    UPS0006 {
        title: "Answer too large",
        message: "`{host}` answered more than {limit}",
        fix: "If the answer is meant to be that large, give the call `.max_size(bytes)`, or raise `http.max_response` in `balise.toml` for every call; otherwise ask the service for less: a filter, a page, fewer fields.",
        explanation: r#"
An answer is read into memory, so it is bounded by `http.max_response` (5 MB by default), or
by the `.max_size(bytes)` of the call, which replaces it for that call, larger or smaller. A
service that sends more is cut off, and the route answers `502`.
"#,
    }
    UPS0007 {
        title: "Invalid service URL",
        message: "The URL cannot be called: {reason}",
        fix: "Write the URL with its scheme and host: `https://api.example.com/v1/latest`. `http` and `https` are the schemes called.",
        explanation: r#"
The URL given to `http.get(…)` is not an absolute `http://` or `https://` URL with a host.
It is a mistake in the code, or in the setting the URL is read from, so the route answers
`500`. The message does not repeat the URL: it may hold a key.
"#,
    }
    UPS0008 {
        title: "No fake for this call",
        message: "A test called `{method} {target}`, which no fake answers{detail}",
        fix: "Declare the answer before the request: `app.fake_http(\"{target}\").json(json!({ … }))`, with `.query(\"name\", \"value\")` for each parameter the call must send. If `fake_http` does not exist, the test is built without the `test` feature of `balise`: a project from `balise new` has it in its dev-dependencies. A test never reaches the network.",
        explanation: r#"
In a test, `http` never opens a connection. `app.fake_http(url)` declares what a service
answers, with `.json(…)`, `.text(…)`, `.status(…)`, `.timeout()` or `.unreachable()`; a call
with no fake fails with this error instead of calling the real service, also when the
test is built without the `test` feature of `balise`, where `fake_http` does not exist.

A fake matches when its URL (without query, the case of the host and a default port do not
matter), its method (any, unless `.method(…)`) and each of its `.query(name, value)` match
the call. The call's query is decoded and may hold more parameters than the fake asks for.
A fake without `.query(…)` answers every call of its URL. Among the fakes that match, the
`.once()` ones answer first, the oldest first; then the one that asks for the most
parameters, the newest among equals. A fake replaces an older one only with the same URL,
the same method and the same `.query(…)` set.

The message gives the names of the parameters the call sent, never their values, and the
parameters the fakes of the URL ask for: a value that differs, or a parameter that is
missing, is the usual cause. `app.http_calls()` gives the calls the app made, and
`call.query("name")` a parameter of one.
"#,
    }
    UPS0009 {
        title: "Service answered a redirect",
        message: "`{host}` answered {status}, which is not followed",
        fix: "Redirects are followed only up to `http.max_redirects` (0 by default, at most 10): raise it in `balise.toml` or with `BALISE_HTTP_MAX_REDIRECTS`. A `3xx` without a `Location` header, or a chain longer than 10, is not a redirect Balise can follow: read it with `.send()`.",
        explanation: r#"
The service answered with a `3xx` status, and the route asked for its body (`.json()`,
`.text()` or `.bytes()`) or for its events (`.events()`). Balise follows a `301`, `302`, `303`, `307` or `308` that has a
`Location` header, and only up to `http.max_redirects`: `0` by default, so no redirect is
followed, and a file served behind a redirect fails with this code. Each hop is a call of its
own; the headers that carry a key are not sent to another host or over a less secure scheme.

The code also covers the answers that are never followed: a `300` or a `304`, a `3xx`
without a `Location`, and a chain longer than the limit, which stops at its last `3xx`. The
route answers `502`. To read such an answer, call `.send()` and read `response.status()` and
`response.header("location")`.
"#,
    }
    UPS0010 {
        title: "Fakes used up",
        message: "A test called `{method} {target}` {count} times; its fakes answered {answered}",
        fix: "Declare one more answer, or end with a fake without `.once()` to answer all later calls: `app.fake_http(\"{target}\").json(json!({ … }))`.",
        explanation: r#"
`app.fake_http(url).once()` declares the answer of one call: the `.once()` fakes of a URL
answer its calls in the order declared, each once. This call came after all of them had
answered, and no fake without `.once()` is left to answer it, so it fails instead of
repeating the last answer: a route that calls a service more often than the test expects
is a finding, not something to hide.

Either the route calls the service once too often, or the test declares too few answers.
End the list with a fake without `.once()` for the answer of all later calls. A fake
without `.once()` does not discard the `.once()` fakes still waiting, so it can be declared
after them.
"#,
    }
    UPS0011 {
        title: "Service showed another key",
        message: "`{host}` showed another key than the pinned one",
        fix: "Compare the key the service showed (in the cause) with the one expected. If the change is legitimate, give the call the new fingerprint; otherwise investigate the server at that address. Nothing of the request was sent.",
        explanation: r#"
The call pinned the expected SHA-256 fingerprint of the service's public key with
`.pinned("sha256:…")`, and during the TLS handshake the service presented a certificate
with another public key. Balise closed the connection before sending any part of the HTTP
request, so headers, bearer tokens and the body never reached the peer.

This error is distinct from `UPS0001` (unreachable or untrusted certificate on an unpinned
call) so the app can react differently to a key change versus an unreachable service:
branch on `error.code() == "UPS0011"` to map it to an `AppError` of the app's own. The
route answers `502`. In production the response body is the generic `HTTP0500` with the
`502` status; the code, the host and the server's key fingerprint are in the logs.
"#,
    }
    UPS0012 {
        title: "Invalid pinned key",
        message: "The pinned key cannot be used: {reason}",
        fix: "Pass the SHA-256 fingerprint of the service's public key (SPKI) as `sha256:` followed by 64 hexadecimal characters, and call an `https://` URL.",
        explanation: r#"
`.pinned(…)` accepts a fingerprint of the form `sha256:` followed by 64 hexadecimal
characters (case-insensitive, without colons), matching the SHA-256 digest of the leaf
certificate's DER-encoded SubjectPublicKeyInfo (SPKI), and requires an `https://` URL.

Print the fingerprint of a PEM certificate with OpenSSL (then prefix `sha256:`):

```sh
openssl x509 -in cert.pem -pubkey -noout | openssl pkey -pubin -outform der | openssl dgst -sha256
```

The mistake is in the code or in the stored fingerprint, so the route answers `500` before
opening any connection. The message never repeats the given string, in case a secret was
passed by mistake.
"#,
    }
    UPS0013 {
        title: "Event stream cut",
        message: "The event stream from {host} was cut: {cause}",
        fix: "Open the stream again from the last event received, `.last_event_id(id)` with the `events.last_event_id()` of the cut stream, after a pause (`events.retry()` when the service gives one). If cuts come at regular intervals, a proxy between the app and the service closes long connections: raise its timeout.",
        explanation: r#"
The connection of a stream opened with `.events()` was closed or reset before the service
finished its answer: the service stopped, restarted or crashed, or something on the way cut
it. It is not the normal end of a stream, for which `events.next()` returns `Ok(None)`.

Balise never reconnects by itself: the app decides whether and when to open the stream
again, and can show meanwhile that the service is lost. A service that neither sends chunks
nor a length, and ends its answer by closing a plain `http` connection, cannot be told apart
from one that was cut: it ends normally.
"#,
    }
    UPS0014 {
        title: "Event stream silent",
        message: "`{host}` sent nothing on the event stream for {limit}",
        fix: "Check that the service is up, then open the stream again. If it is quiet by nature, give it more time: `http.idle_timeout` in `balise.toml` for every stream, or `.idle_timeout(Duration::from_secs(300))` on this one; or have it send a comment line (`: ping`) more often.",
        explanation: r#"
A stream opened with `.events()` has no total time, but it may not stay silent: when no byte
arrives for `http.idle_timeout` (60 seconds by default), or the `.idle_timeout()` of the
request, while `events.next()` waits, the connection is taken for dead and closed. Any byte
counts, a comment line kept as a heartbeat too.
"#,
    }
    UPS0015 {
        title: "Event too large",
        message: "`{host}` sent an event larger than {limit}",
        fix: "If events are meant to be that large, give the call `.max_event(bytes)`, or raise `http.max_event` in `balise.toml` for every stream; otherwise ask the service for less, and check that the URL is one of an event stream.",
        explanation: r#"
A stream opened with `.events()` has no total size, but each event is held in memory until
it is complete, so its data is bounded by `http.max_event` (1 MB by default), or the
`.max_event(bytes)` of the request. A single line much longer than that, a comment too, is
refused the same way. The connection is closed.
"#,
    }
    UPS0016 {
        title: "Held call never made",
        message: "`during_call` waited for a call to `{url}`, which the request never made: it answered {status}",
        fix: "Check that the URL is the one the route calls, without its query, and that the request gets that far: a status that is not a success often means it stopped before the call. A call made later, by a delayed job or a retry, is not one of this `send()`.",
        explanation: r#"
`.during_call(url, …)` on a test request pauses the first call this `send()` makes to `url`
(its handler, the tasks it spawned, the jobs due at once) and runs the closure while it
waits. The request ended, its tasks too, without calling `url`, so the closure never ran and
the test would check nothing: it fails instead.

The scheme and the path must match, the host and its default port as for `fake_http`; the
method and the query do not matter. A job queued with `enqueue_in`, or retried later, runs
with `app.jobs().run()`, not in `send()`, and cannot be held. A request sent by the closure
of another `during_call` is held only by its own.
"#,
    }
}
