# Engine
 
Status: implemented. The open question at the end is still open.
 
This document covers what Balise does underneath application code: crate structure, startup, routing, request handling, errors, and process lifecycle. For what application code looks like, see [application.md](application.md).
 
## Own or delegate
 
The engine applies principle 7 from [architecture.md](architecture.md):
 
Owned by Balise:
 
- routing, extractors, validation, file uploads;
- error types, codes, log format;
- configuration;
- startup, shutdown, supervision in dev;
- diagnostics: crash reports, backtraces, request traces.
Delegated:
 
- HTTP parsing and connections: hyper;
- async runtime: Tokio;
- TLS and crypto: rustls;
- database wire protocols: drivers ([data.md](data.md)).
A delegated dependency is never re-exported by the facade and never appears in a public type, a user-facing error message, or the docs given to agents. If a delegated component causes trouble, we fix it upstream first and replace it only if that is justified.
 
## Crates and profiles
 
```
balise            facade, the only dependency of a project
balise-core       routing, extractors, errors, logs, config
balise-macros     procedural macros: routes, derives
balise-engine     hyper / Tokio wrapper, startup, shutdown
balise-realtime   WebSocket, SSE, pub/sub
balise-ts         TypeScript client generation, for the CLI
balise-orm        ORM                       feature `orm`
balise-auth       authentication            feature `auth`
balise-mail       sending mail              feature `mail`
balise-http       calling other services    feature `http`
balise-jobs       durable background jobs   feature `jobs`, needs `orm`
balise-settings   settings of the modules    read by the CLI, which links it
balise-cli        the `balise` binary       separate, installed on the host
```

There is no crate for dev tooling: each crate that has instrumentation holds it behind its own `dev` feature, which the facade's `dev` enables, and the MCP server is in `balise-cli`.
 
Profiles:
 
- `base` (default): core, engine, realtime, TypeScript generation.
- `full`: `base` plus every optional module.
- `dev`: enabled by `balise dev`, which builds with `--features dev`. A plain `cargo build` does not have it, and release builds never do. `test` is enabled the same way by `balise test`.
Rules:
 
- The core and the facade assume `base` is present and never assume an optional module.
- Optional modules plug into extension points defined by the core (traits). An integration between two optional modules, such as auth storage in the ORM, compiles only when both features are enabled.
- CI runs `cargo hack check --feature-powerset --depth 2` plus a list of real-world combinations.
## Startup
 
`balise::run!()` does the following, in order:
 
1. Load configuration from environment variables and `balise.toml`, then validate it (see [Configuration](#configuration)).
2. Install the log subscriber, including the `log` bridge, so every event uses Balise's format.
3. Install Balise's panic hook, then publish the crash reports left by previous runs, if any (`RUN0007`).
4. Build the routing table from the routes collected at compile time.
5. Create shared state: database pool, the values of `#[balise::state]` functions, pub/sub hub. Check that every `State<T>` a route reads exists.
6. Apply pending migrations under a lock, or refuse to start, depending on configuration ([data.md](data.md)).
7. Run the functions of `#[balise::startup]`, one after the other, each in a transaction; one that fails stops the startup (`RUN0013`). The dev dataset is loaded before them.
8. Start listening, then report ready on `/ready`.

`/health` (the process runs) and `/ready` (it accepts traffic) are served at the root, outside the API base, for orchestrators. A route that would take one of them, possible only when `api.prefix` is `/`, stops the startup (`HTTP0014`): `/ready` must keep failing during a shutdown, which an application's handler would not do. Their requests are logged at `debug` only: a probe every few seconds would drown the other lines.
The application is built once. Nothing above runs again per request.

`balise::run!()` is synchronous and never returns: it creates Tokio's multi-threaded runtime itself, so application code has no `#[tokio::main]` and no `Result` in `main`. A fatal error at startup (the port is taken: `HTTP0001`) is reported with its code, and the process exits with a non-zero code.

The server speaks HTTP/1.1, what reverse proxies use towards the app, and the app in dev towards the front end's dev server. HTTP/2 comes with built-in TLS.
 
## Configuration
 
Strict in dev, fail at startup in prod for what matters, never fail at runtime.
 
| Problem | Dev | Prod |
| --- | --- | --- |
| Invalid or missing setting that affects security or data (TLS, CORS, secrets, database URL, auth) | startup fails | startup fails |
| Invalid setting with a safe default (log level, pool size, compression, timeouts) | startup fails | default used, warning logged at startup and on `/health` |
| Unknown key (likely a typo) | startup fails, nearest valid key suggested | ignored, warning logged with the nearest valid key |
 
- Balise never falls back silently on a setting that affects security or data. A service that starts in an unsafe state is worse than one that does not start.
- Failing at startup in prod does not cause downtime: during a rolling deployment, the orchestrator keeps the previous version running because the new one never becomes ready.
- `balise config check --env prod` runs the same validation without starting the app, so CI catches a bad production config before deployment. It is never more lenient than a startup: every problem is an error, and each module says what it needs in production (`mail.from`, `app.url` with sign-in by email, a database URL), with the same code the startup gives. A secret the deploy gives (`SMTP_URL`, `DATABASE_URL`) cannot be seen from there: when it is not set, it is listed, not an error; when it is set, it is checked. Every problem is an error, even those that only warn when production starts. When the configuration is valid, it lists each setting's effective value and where it comes from: a variable, `balise.toml`, or the default; a secret's value is never shown.
- At runtime, nothing in configuration can make a request fail: everything is validated once, at startup. The one exception is a `Secret` of the app's own settings that is not set in dev or test, where the app starts and the route that reads it answers `CFG0016`; in production it is required at startup. The values of the app's settings are kept with the shared states, so that each test has its own (`app.setting`), never a process-wide variable.
## Routing
 
The router is Balise's own, entirely: its answers (`404`, `405`, `balise why`) are part of what the agent sees.

- Each route attribute (`#[get]`, `#[post]`…) registers the handler in a compile-time collection. There is no central router to maintain. The collection is a static array filled by the linker (`linkme`), hidden behind Balise's own registry module: nothing runs before `main`, and the mechanism can be replaced without touching the macros or application code.
- At startup, routes go into a tree of path segments that is never modified afterwards. The API base comes from configuration: `api.prefix` (`/api` by default), followed by `/v{api.version}` when a version is set. Route attributes never include it.
- A static segment wins over a parameter: `/orders/new` is tried before `/orders/{id}`. When a path matches several routes, the first one in that order that accepts the method is chosen; when none does, the answer is `405` (`HTTP0008`) with an `Allow` header.
- Every `GET` route (and `/health` and `/ready`, not `#[channel]` subscriptions) also answers `HEAD`: guards, extractors and the handler run as for `GET`, `Content-Length` is kept (from the serialized body or, for `StoredFile`, from `stat` without reading the file), and the response body is omitted. `Allow` on `405` includes `HEAD` wherever `GET` is allowed; `balise routes`, `balise introspect` and the generated client list only declared routes.
- Paths are strict: `/orders/` is not `/orders`. Parameters are whole segments (`{id}`), percent-decoded.
- Startup fails if two handlers claim the same method and path shape (`/orders/{id}` and `/orders/{order_id}` are the same), with `HTTP0009` naming both handlers and their locations.
- The route macro also checks the handler's signature at compile time: unknown parameter type, two `Body` parameters, a `Path` count that does not match the route, `page(…)` on a handler without `PageParams`, an `Input` with files read by `Query`. Each case has its own error message.
## Handling a request
 
1. The engine accepts the connection and parses the request (hyper underneath, invisible to the application).
2. Balise assigns a request ID and starts a log span.
3. The router finds the handler, or answers `404` / `405`.
4. A request that may change something, sent by a page of another site, is refused: `403` `SEC0001` ([web.md](web.md#authentication-for-spas)). Then the route's timeout starts, which covers everything after this step.
5. The guards of the route's module run, the outermost first: a `#[balise::guard]` function of the module or of a module above it, its parameters extracted as a handler's, its error the response. Then extraction builds the parameters in three stages, whatever the order of the signature: the services (`CurrentUser`, `Db`…), then `Path`, `Query` and `PageParams` (each stage in the order of the signature, so several path values keep theirs), then the body. A visitor without a session is answered `401` before its path or query says anything, so a private route does not tell the shape of its ids, and a request that a cheaper parameter rejects is answered before a byte of its body is read. A path value of the wrong type answers `404` (`HTTP0010`), a body that is not a JSON object `400` (`VAL0002`), another content type `415` (`VAL0003`), a body over the limit `413` (`HTTP0011`, read no further than the limit), and validation errors `422` (`VAL0001`) with a code and a message per field, without calling the handler. Every request gets an identifier (`req_7f3a2c`), in every error body and in logs.
6. The handler runs.
7. The result is converted into a response. Errors become responses with their code (see below).
8. The request is logged once, with its duration, status, query count, and request ID.
### No middleware

The pipeline above is fixed, and an application adds no step to it. What other frameworks do in middleware is a step of the pipeline, set in `balise.toml` (logs, request ids, timeouts, refusing other sites' requests), or a parameter of the handler (`Db`, `Sessions`, the current user), whose errors the description of the route lists: `balise routes`, `balise introspect` and the generated client's codes know every answer a route can give, which a middleware's would escape. Routes that all need a check, all of `src/admin/` an administrator, declare it once: a guard, `#[balise::guard] async fn admins_only(user: CurrentUser, db: Db) -> Result<()>` in the module, which runs before every route and channel of the module and of the modules under it. It takes services only (the path, the query and the body are each route's), and the description of each route lists its parameters and errors as if its handler had them, with its name: `balise routes` shows `after admin::admins_only`. A handler that needs the user too takes `user: CurrentUser` again: the session is read once a request.

### Response format
 
- Successful responses carry the `Output` as plain JSON, with no envelope. The HTTP status comes from the return type (`Created<T>` is `201`, `NoContent` is `204`…), never from a number in application code.
- Error responses always use the same body:
```json
{
  "error": {
    "code": "VAL0001",
    "message": "Invalid fields: contact",
    "fields": { "contact": { "code": "VAL0006", "rule": "email", "params": {}, "message": "must be an email address" } },
    "request_id": "req_7f3a2c"
  }
}
```
 
`fields` appears only for validation errors, with one code per field: missing (`VAL0004`), wrong type (`VAL0005`) or rule not met (`VAL0006`). Each field also says which `rule` failed and its `params`, so that an app can show its own text in another language ([web.md](web.md#messages-in-another-language)); `message` stays the English fallback. An error whose message states arguments (`An order has at most {max} lines`) carries them as `params`, texts by name, beside `message`; it is left out when there are none. In dev, the body adds `location`, `fix` and `cause`. In prod, a `5xx` keeps its status with only a generic code (`HTTP0500`), a generic message and the request ID; a `4xx` keeps its code and message.
 
Why a typed return rather than a response object built in the handler: the output type is known at compile time, so Balise can generate TypeScript types, check each route's shape, and describe it through MCP. A response object (`Response::ok(json)`) would hide the shape until runtime and open a second way to signal errors. Success or failure is carried by the HTTP status; the generated TypeScript client exposes it to the front end as `{ ok: true, data }` or `{ ok: false, error }`, so no envelope is needed on the wire.
 
### Per-route limits
 
Every route has its own body size limit and timeout, deduced from its signature like its [budgets](agent-experience.md#budgets):
 
- a route without files gets the defaults: `limits.body_size` (2 MB) and `limits.timeout` (30 s);
- a route that accepts files gets the sum of its declared files (`max_size` × `max_count`) plus `limits.body_size` for the other fields, and a timeout longer by the time those files take at 1 MB/s;
- a route meant to receive more or to take longer, such as a bulk import, sets `body_size` or `timeout` in `budgets.toml`, under the handler's name. Raising them is a sensitive decision, like any budget. A `body_size` below the route's declared files stops the startup (`CFG0011`): one place says how large an upload can be.

```toml
# budgets.toml
["imports::create"]
body_size = "20MB"
timeout = "2m"
```

The global limit is never raised for one route's sake. A body over the limit answers `413` (`HTTP0011`), with the limit in the message. When the timeout runs out, the handler is cancelled: a client still sending its body gets `408` (`HTTP0012`), otherwise the answer is `503` (`HTTP0013`).

`budgets.toml` is embedded by `balise::run!()` like `balise.toml`, and required like it, even with only comments: cargo only rebuilds for files that already exist, so an optional file created later would be ignored until the next change of code. A section naming no handler (`CFG0009`), an unknown budget or an invalid value (`CFG0010`) stops the startup; `config check` reports them too.

File bodies are streamed to `<storage.dir>/.uploads` as they arrive, never held in memory, with the disk writes on the blocking pool. Each file is checked while it is written: its size against `max_size`, stopping as soon as it is passed (`FILE0001`); its count (`FILE0003`); its first bytes against the declared types (`FILE0002`), not its name or `Content-Type` header; text types as UTF-8 to the end. A file not stored by the handler is deleted with the request. The multipart parser is Balise's own ([alternatives.md](alternatives.md)).

A handler that returns a `StoredFile` answers with the file: the engine looks for it on the blocking pool before the request is logged, so that one missing is a `500` (`FILE0007`) in its line, then sends it in chunks of 64 KB read on the blocking pool, never held in memory, with its `Content-Length`. Its bytes do not count in the route's `response_size`, which measures what Balise writes: its size was limited when it was uploaded.

Handlers are monomorphized up to extraction, then type-erased behind one boxed interface. This keeps compile times down without losing compile-time checks on parameters.
 
## Execution model
 
- One long-lived process, on Tokio's multi-threaded runtime.
- Request-scoped values (parameters, connection, transaction) are dropped at the end of the request.
- Process-scoped values (config, pool, state) live until shutdown. State is created at startup by `#[balise::state]` functions, registered like routes, and stored by type; every `State<T>` a route reads is checked before the server listens. Mutable state uses `Shared<T>`, backed by an async lock that is not poisoned by a panic.
- `balise::blocking` runs CPU-heavy work on Tokio's blocking pool, with the request's context so its logs keep their request. Work cannot be moved off the event loop automatically: in dev, every poll of a handler or task is timed, and one longer than 10 ms is reported with the handler (`PERF0002`). When more than half of that step was Balise's own work (building or reading rows, reading a body or a query, writing the response or JSON from another service), it is `PERF0012` instead, which names the call and its line: the app has nothing to move to `balise::blocking`. `balise-core::watch` times that work apart, per poll, so a wait is never counted: a channel's source that waits, or a job held by its limit, is not reported. `PERF0012` never blocks the end-of-task hook. On Linux, a step the system took off its core is counted by the time it ran, so a busy machine, which delays any step, reports nothing; a step that blocks and is also preempted is missed, never reported wrongly. Elsewhere the time is the wall clock. The production binary has no such timing. `create_many` builds its rows and reads them back at most 500 at a time and yields between statements, so a batch of any size stays under the threshold. A timing finding blocks the end-of-task hook only if the previous audit had it too or, on a first sighting, it reproduces when the tests that raised it run again alone; otherwise it is a note, said once. An audit never calls a finding fixed when the project's sources did not change: it is "not reproduced".
- `balise::spawn` runs background tasks: an `async` closure whose parameters are services (`FromTask`, like `FromRequest` for handlers). It starts once the request that called it has committed and succeeded (a task: once it returns `Ok`), and not at all if it fails. It inherits the request's context for its logs; its error or panic is logged with the line of `spawn`. The task gets its own `Db`, with the same transaction rules as a request ([data.md](data.md#side-effects-after-commit)).
- **A handler runs to the end even if the client disconnects**: hyper drops the future on disconnection, so Balise runs each handler in its own task, and only the response is discarded.
- **A route's timeout cancels the handler.** A timeout is a cancellation: the transaction rolls back, but external calls already sent are not undone. Without that, the timeout would protect from nothing. The client gets `503` (`HTTP0013`), or `408` (`HTTP0012`) if it was still sending its body.
## Errors
 
- One error type, `balise::Error`, carries an HTTP status, a stable code, a message, a fix, where it was raised in application code, and the original cause. It does not implement `std::error::Error`, so `?` converts any other error into it; the location comes from `#[track_caller]` on the conversion, without a backtrace.
- Applications return their own errors only through `#[derive(AppError)]`: there are no ad hoc constructors (`Error::conflict("…")`), which would carry neither a code nor a fix. Two variants with the same code stop the startup (`RUN0002`).
- Codes are grouped by area: `HTTP`, `VAL` (validation), `DB`, `AUTH`, `CFG`, `EXT`; applications add their own through `#[derive(AppError)]`.
- Errors from delegated dependencies that Balise recognizes (hyper, I/O, drivers) are converted to Balise errors with their own codes. Anything unrecognized becomes `EXT0001`, which keeps the original message.
- Connection errors caused by the client (a closed connection, bytes that are not HTTP) are `debug` events with `HTTP0002`: they are not errors of the server.
- In dev, error responses include the location, the cause and the suggested fix. In prod, a `5xx` is a generic `HTTP0500` with the request ID, and the full error goes to the logs.
Full error and log format: [errors-and-logs.md](errors-and-logs.md).
 
## Panics and supervision
 
- A panic is caught where it happens: in a handler, the request answers `500`; in a task, the task stops; in `balise::blocking`, it continues in the caller. Either way, one `RUN0006` event says where the panic was raised (the line of the `unwrap()`, thanks to `#[track_caller]`) and shows the application's frames, the others folded. A panic in a `#[balise::state]` function stops the startup with `RUN0005`.
- Balise's panic hook replaces Rust's message on stderr for the panics it catches. It captures the backtrace only when a panic happens: requests pay nothing for it.
- Shared state uses locks that are not poisoned, so one panic does not break the requests that follow.
- `panic = "abort"` in a profile is a compile error (`CMP0019`): one panic would stop every request in progress.
- A panic Balise cannot catch stops the process: one in a thread started by hand, or a second one while the first unwinds (in a `Drop`). The hook writes a crash report to `<storage.dir>/.balise/crashes/` before the process stops; the next start publishes it (`RUN0007`) and deletes it. When several instances share the folder, the first to start publishes them.
- Stack overflows and memory exhaustion leave no time to write anything: the process stops with Rust's message on stderr.
  - in dev, the CLI supervises the server, restarts it, and shows that message;
  - in prod, the orchestrator (Docker, systemd, Kubernetes) restarts the process and keeps its output.
## Diagnostics
 
Delegated dependencies do the work below the facade, so an agent debugging a routing or network problem will be tempted to investigate them. Balise makes its own path shorter than that one:
 
- No error, log, or crash report names a delegated crate. Network and connection errors carry `HTTP` or `EXT` codes with their own explanation.
- Backtraces show the application's frames, from the one that panicked, and fold every run of other frames into one line (`… 14 frames outside the application`). Balise reads them from the standard library's text form. A new project's release profile keeps no line tables: in production, the panic keeps its location and each frame its function, without its line, for a binary five times smaller. Dev builds keep them. A release build that keeps them names some frames without their path (`explode`): those are the application's by their file, in the project.
- `balise why <METHOD> <path>` explains a `404` or `405`: the routes that almost match and why they don't.
- `balise trace <request_id>` (also an MCP tool) shows what happened to a request in dev: routing decision, extracted parameters and limits, then its events; queries come with the ORM. It reads the dev journal ([environments.md](environments.md#dev-with-docker)).
- The generated `AGENTS.md` tells agents to debug through these tools and never inside dependencies.
This cannot stop an agent from opening `Cargo.lock` or a dependency's source, but nothing points it there.
 
## Shutdown
 
On `SIGTERM`, or Ctrl-C:
 
1. `/ready` starts failing, so load balancers stop sending traffic.
2. The server stops accepting connections; open connections close once their request in progress is answered. A connection upgraded to another protocol is not waited for. Subscriptions to channels are closed at once, with `RT0004`: they never end by themselves ([web.md](web.md#realtime)). The sources of channels (`Channel::fed_by`) are cancelled then, not waited for.
3. Requests in progress and background tasks (`balise::spawn`, and the jobs a worker is running, which stops taking new ones) finish, for `shutdown.timeout` at most (10 s by default). What is left then is cut and reported (`RUN0008`).
4. The pool closes and the process exits with `0`.

The orchestrator must wait longer than `shutdown.timeout` before it kills the process. `balise dev` gives the generated `compose.yaml` a `stop_grace_period` of `shutdown.timeout` plus 5 s, read from `balise.toml` at each start and written in `.env` for `docker compose` by hand, since Docker's default (10 s) leaves no margin; Kubernetes waits 30 s by default.
## Defaults
 
| Setting | Default |
| --- | --- |
| Request timeout | 30 s; routes with files: plus their declared size at 1 MB/s; per route: `timeout` in `budgets.toml` |
| Body size limit | 2 MB; routes with files: computed from the declared file sizes; per route: `body_size` in `budgets.toml` |
| Queries, checked by tests | 10 to read, 20 to write; per route: `queries` in `budgets.toml` |
| Response size, checked by tests | 256 KB, 1 MB for a list, none without a body; per route: `response_size` in `budgets.toml` |
| Page size | 20 items, 100 at most; per route: `page(default = …, max = …)` on its attribute |
| Database query timeout | 10 s |
| Shutdown timeout | 10 s (`shutdown.timeout`) |
| Health endpoints | `/health` (process alive), `/ready` (ready for traffic), at the root |
 
All defaults can be changed in `balise.toml`.
 
## The `dev` feature
 
Compiled only in dev builds. A binary built with `dev` refuses to start with `BALISE_ENV=prod`.
 
- The dev journal, written for `balise logs` and `balise trace`, and the binary's `routes`, `why <METHOD> <path>` and `describe` commands, for `balise routes`, `balise why` and `balise introspect`, and the MCP tools of the same names that `balise mcp` serves on the host ([agent-experience.md](agent-experience.md#mcp)).
- Detailed instrumentation: N+1 detection, query plans, blocked event loop.
- A line for each step of each job and the next run of each schedule, said by the worker where it happens, nothing polled; "queued", "done" and "cancelled" wait for the commit, through the ORM's `Db::__on_commit` ([application.md](application.md#following-jobs-in-dev)).
- Detailed error pages.
- The page `/__balise/mails`: the mails the app sent, captured in the dev journal, never sent ([web.md](web.md#mail)).
- Every request outside the API base passed to the front end's dev server, on the port `balise dev` gives in `BALISE_DEV_FRONT_PORT`, WebSocket upgrades included; `HTTP0016` when it does not answer ([web.md](web.md#dev-server)).
## Open questions

Settled since: handlers run on Tokio's multi-threaded runtime, and routes are collected with distributed slices (`linkme`); see the [log of alternatives](alternatives.md#engine).

- Readiness checks: `/ready` only says the process accepts traffic. Modules such as the database pool will add their checks; whether an application can add its own (a service it cannot work without) is decided when a real case appears.
