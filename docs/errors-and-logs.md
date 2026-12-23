# Errors and logs

Status: implemented. The open question at the end is still open.

Everything Balise reports, at compile time or at runtime, follows one format that both a human and an agent can act on. This document defines that format. For how errors become HTTP responses, see [engine.md](engine.md#response-format).

## Goals

- **Actionable**: every error says what happened, where in the user's code, and how to fix it.
- **Stable**: a code means the same thing forever, so agents, docs and searches can rely on it.
- **One source, two renderings**: each event is produced once, as structured data, then rendered for humans or machines.
- **Nothing escapes the format by default**: output from dependencies is captured and re-emitted (principle 4 in [architecture.md](architecture.md)).

## Anatomy of an error

| Field | Example |
| --- | --- |
| Code | `DB0042` |
| Title | `Query returned no row` |
| Message | `No Order with id ord_01JB8XQ5` |
| Location | `src/orders/mod.rs:27`, in `orders::get` |
| Fix | `Check the id the client sent. When a missing row is a normal case, read it with .first(db) on a query, which returns an Option: by id, Shop::query().filter(\|s\| s.id.eq(id)).first(db).` |
| Doc | `balise explain DB0042` |
| Request ID | `req_7f3a2c` (runtime errors only) |
| Cause | the original error, kept in full |

The location always points to application code, never to the framework or a dependency.

## Codes

A code is an area prefix and four digits.

| Prefix | Area |
| --- | --- |
| `CMP` | compile-time errors raised by Balise macros and `balise check` |
| `CFG` | configuration |
| `CLI` | the `balise` command: arguments, versions, project creation |
| `HTTP` | routing, connections, protocol |
| `VAL` | input validation |
| `FILE` | uploads |
| `DB` | database and ORM |
| `DEP` | dependencies: what pnpm refuses, and the protections of `pnpm-workspace.yaml` |
| `DEV` | the dev environment: `balise dev`, its builds, the app it runs |
| `AUTH` | authentication and permissions |
| `JOB` | durable background jobs: retries, jobs given up, jobs nobody declares, payloads that cannot be read |
| `UPS` | another service a route calls: unreachable, error status, too slow, answer not understood, credentials refused |
| `RT` | realtime (WebSocket, SSE) |
| `PERF` | performance warnings (N+1, slow query, blocked event loop…) |
| `RUN` | the life of the process: startup checks, shared state, panics, crashes, shutdown |
| `WEB` | the front end: what `balise check` finds in it, and its pages' errors in dev |
| `EXT` | errors from outside Balise that it could not classify |

`balise check` also reports the codes of rustc (`E0308`) and of TypeScript (`TS2322`) as they are; `TS` is reserved for them.

Applications define their own codes with `#[derive(AppError)]` and their own prefix (`ORD0001`), see [application.md](application.md#errors).

Rules:

- A code is never reused or renumbered. A retired code stays in the registry, and its explanation points to its replacement.
- Every code is declared once, in a registry in the source with one file per area: code, title, message template, fix, explanation. Messages and `balise explain` read it directly; there is no separate doc page.
- The same registry holds topics (`pagination`, `budgets`, `config`…), one file per topic, for `balise explain <topic>` and the `explain` MCP tool.
- A validation failure has one code for the response, `VAL0001`, and one code per field in `fields`, by cause: missing (`VAL0004`), wrong type (`VAL0005`), rule not met (`VAL0006`). Each field also says which rule failed (`rule`) and with which bounds (`params`), so that the front end can show its own text in another language: it translates by `rule` and `params`, never by matching the English `message` ([web.md](web.md#messages-in-another-language)). The rule names and their params are as stable as the codes: they are added, never renamed, and `balise explain VAL0006` lists them. An error whose message states arguments carries them as `params` (texts, by name); a `5xx` hides them in production like its message. Logs, `fix`, `cause` and the CLI stay in English: they are for the agent.
- A test fails if a code is raised anywhere without being in the registry.
- `EXT0001` wraps anything Balise could not classify. It always keeps the original message.

## Events

Errors, warnings and ordinary logs are all events with the same fields:

| Field | Always | Notes |
| --- | --- | --- |
| `time` | yes | UTC, RFC 3339 |
| `level` | yes | `error`, `warn`, `info`, `debug`, `trace` |
| `message` | yes | |
| `code` | errors and warnings | |
| `request_id` | inside a request | |
| `handler` | inside a request | e.g. `orders::create` |
| `location` | errors and warnings | file and line in application code |
| `fix` | errors and warnings | |
| `cause` | errors with an original cause | the original error, in full |
| other fields | no | structured key-value pairs |

Every response, a success as well as an error, carries the request's ID in the `X-Request-Id` header, the one of the logs and of an error's `request_id`: `balise trace <request_id>` takes it, and `balise call` shows it.

Each request produces one summary event when it ends, at `info`: method, path, handler, status, duration, number of queries, request ID, and the codes of any error or warning.

- **`5xx`**: the server failed. An `error` event with location, fix and cause, then the request's summary.
- **`4xx`**: the client sent something wrong; the server did its job. No separate event: the summary carries the code, the detail and the location. A bot probing ids does not fill the logs with errors.
- **Logs may say more than the response.** A `404` on another user's row says so in the logs; the response only says the row was not found.

Application code logs through `balise::log` (`info!`, `warn!`…), which produces the same events, with the request's ID and handler. The engine keeps the current request per task, so the core needs no runtime. `println!` is flagged by `balise check`.

## Renderings

The format depends on the environment and can be overridden with `log.format` in `balise.toml`.

Dev (terminal, colored):

```
12:01:58  GET /api/orders → request req_51e07a (orders::list returned 200 in 4 ms with 1 query)
12:02:11 ERROR DB0003  Cannot reach the database at db:5432
         at src/orders/mod.rs:31 in orders::create, request req_7f3a2c
         cause: connection refused (os error 111), 3 attempts in 5 s
         fix: Check that the database is running (`balise dev` starts it) and that DATABASE_URL points to it.
         more: balise explain DB0003
12:02:11  POST /api/orders → request req_7f3a2c (orders::create returned 500 in 5004 ms with 0 queries)
12:03:40  GET /api/orders/ord_01JB8XQ5 → request req_9b21e0 (orders::get returned 404 in 3 ms with 1 query)
          DB0042  No Order with id ord_01JB8XQ5 for usr_01JB7K2M: it belongs to another user
          at src/orders/mod.rs:26 in orders::get
          fix: Use an id from GET /api/orders. If a missing row is expected, use `Order::find`, which returns an Option.
          more: balise explain DB0042
```

- A request line reads as a sentence: path, request ID, then what the handler returned, how fast, with how many queries.
- The request ID of an event is on its `at` line, so it can be matched to its request when requests interleave.
- Every `fix:` line is followed by `more: balise explain CODE`. JSON lines carry the `code` field instead.
- Times are UTC in both renderings, so a dev line and a production line can be compared directly.
- The query count appears only when the `orm` module counts queries, in every build; without it, the line ends with the duration. A request past its budget of queries says it, `with 21 queries, budget 10`, as do `query_budget` in JSON.
- The codes of the warnings raised for the request end the line, `; warning PERF0001`, and fill `warnings` in JSON. A `PERF` finding is shown in full once per process; the requests that repeat it only name it.
- A request that no handler answers (`404`, `405`) reads `(no handler, 404 in 1 ms)`, with the code and fix below.
- A `4xx` with field errors lists them under the request line, one per line (`contact: VAL0006 must be an email address`), and in a `fields` object in JSON, the same as in the response.
- The path is logged without its query string, which can carry secrets (`?token=…`). Headers are never logged.
- Logs go to stdout. The format and the minimum level come from the configuration; both renderers are pure functions of the event, and the engine is the only place that logs a request.

Colors carry the level (red for errors and `5xx`, yellow for warnings and `4xx`, dim for `2xx`). With `NO_COLOR`, or when the output is not a terminal, the text is the same without them.

Test and prod (one JSON object per line, on stdout):

```json
{"time":"2026-10-11T12:02:11.478Z","level":"error","code":"DB0003","message":"Cannot reach the database at db:5432","handler":"orders::create","location":"src/orders/mod.rs:31","fix":"Check that the database is running (`balise dev` starts it) and that DATABASE_URL points to it.","cause":"connection refused (os error 111), 3 attempts in 5 s","request_id":"req_7f3a2c"}
{"time":"2026-10-11T12:02:11.479Z","level":"info","message":"POST /api/orders 500","method":"POST","path":"/api/orders","status":500,"handler":"orders::create","duration_ms":5004,"queries":0,"code":"DB0003","request_id":"req_7f3a2c"}
```

## Capturing other output

| Source | Handling |
| --- | --- |
| `tracing` events from delegated crates | captured and re-emitted in Balise's format |
| crates that use `log` | bridged to the same subscriber |
| errors from delegated crates | converted to Balise codes when recognized, `EXT0001` otherwise |
| raw `stdout` / `stderr` lines (a `println!` in a dependency, a C library) | in dev, the CLI wraps each foreign line in an `EXT0001` event; in prod they pass through unchanged |

## Sensitive data

- Headers `Authorization`, `Cookie` and `Set-Cookie` are never logged.
- `Input` fields marked `#[input(secret)]`, and any field whose name contains `password`, `token` or `secret`, are replaced by `***` in logs and error messages. The same rule applies to the fields of `balise::log`.
- Query strings are never logged.
- Database URLs are logged without their password.
- A database error's cause is its code and message, never the values of a row: PostgreSQL's detail (`Key (email)=(…) already exists`) is dropped, SQLite's messages name columns, and a value a message quotes (a data exception, SQLSTATE class 22: `invalid input syntax for type integer: "***"`) is replaced by `***`, a type's name kept. A `4xx` is logged without its cause, and a `5xx`'s is left out of production's responses. A panic's message is the application's own text.

## Compile-time errors

The agent meets most errors at compile time. Balise improves them at four levels.

1. **Custom trait errors.** Balise's traits carry `#[diagnostic::on_unimplemented]`, so a wrong handler parameter or return type produces a Balise message instead of a generic trait-bound error.
2. **Macro errors.** Route and model macros check their input and point to the exact line: unknown parameter type, two `Body` parameters, a `Path` count that doesn't match the route.
3. **`balise check`.** It runs `cargo clippy`, which also applies the project's lints, reads the compiler's JSON diagnostics, and enriches the ones that involve Balise:
   - unknown method or type: the closest Balise API, its doc, and the MCP tool to call;
   - "future is not Send": the variable held across `.await` and how to fix it;
   - a resource folder whose module is not declared in `main.rs`: its routes are never compiled, so nothing else would report them missing;
   - a private field or type used from another module (E0616, E0603): the `pub` to add, and where;
   - every diagnostic gets the same rendering as runtime errors; the ones Balise recognizes get a `CMP` code, the others keep rustc's (`E0308`), which agents know, or their lint's name (`unused_variables`). `balise explain E0308` shows rustc's explanation, so one command explains every code, and Balise can add its own words to some;
   - the location is where the fix goes, which is not always where rustc points: a query without an owner is reported at `Order::query()`, not at `.page()`;
   - paths inside Balise or the registry are dropped, and the output ends with one summary line: errors and warnings, then the findings of the baseline, known and not shown ([data.md](data.md#keeping-the-signal-clean));
   - without Rust on the machine, it runs in the dev container (the running one, or a temporary one) and says so, since it is slower.

```
error CMP0033  The rows of `Order` belong to their owners: say whose before reading them
      at src/orders/mod.rs:15 in orders::list

         15 │     let mut query = Order::query()
            │                     ^^^^^ whose rows?
         16 │         .order_by(|o| o.created_at.desc());

      fix: Start with `Order::owned_by(owner)` to read one owner's rows, or with
           `Order::all_owners("reason")` for an admin screen or a job.
      more: balise explain CMP0033

✗ 1 error · 0 warnings · 2 known findings (`balise audit`)
```

`balise audit --hook`, at the end of a task, prints a short form on stderr with exit code 2: the number of problems and the first ten, each with its location and fix ([agent-experience.md](agent-experience.md#hooks)); `balise check --json` gives the same data to tools and MCP. `balise check --ci` also checks formatting and the release build, and fails on warnings.
4. **Generated lints.** The generated `Cargo.toml` turns `deprecated` and `clippy::await_holding_lock` into errors. Its `clippy.toml` disallows `std::sync::Mutex` and `RefCell` (`CMP0024`), `println!`, `eprintln!` and `dbg!` (`CMP0025`), `std::thread::spawn` and `tokio::spawn` (`CMP0026`) in application code, each with the reason and its code, so plain `cargo clippy` explains them too; `balise check` also rejects `static mut`, which no lint reports where it is declared.

### Hallucination traps

Agents often write names they know from other frameworks (Axum's `Json`, Django's `objects.filter`, Laravel's `response()->json`, Rails' `save`). Two mechanisms catch them:

- **`balise check` rewrites the compiler's errors.** rustc reports an unknown name, method or attribute with no room for a custom message. `balise check` reads its JSON output, recognizes the names in its list of traps, and replaces the error with `CMP0021`: where the name comes from, and what to write instead.

  ```
  error CMP0021  Balise has no `into_inner()`: it comes from Axum and Actix Web
        at src/orders/mod.rs:24 in orders::get
        fix: Balise gives `Path<T>`, `Query<T>` and `Body<T>` unwrapped: write `id: Path<u32>`
             and use `id` itself, without `.0`, `.into_inner()` or a `Path(id)` pattern.
        more: balise explain CMP0021
  ```

  Each trap says what kind of name it is, read from rustc's message: a crate (`tracing`), a type (`Json`), a derive (`Validate`), an attribute (`#[validate]`), a macro (`info!`), a method (`into_inner()`), a field (`.0`). `info!` is a trap as a macro, never as a variable of the project. Two mistakes rustc reports without a name are recognized by what they underline: a `Path(id)` pattern (E0532) and `.0` on a parameter (E0610). Every name a trap's fix gives exists in Balise, which a test checks.
- When the crate of another framework is a dependency, its types resolve: a handler parameter or return type from it keeps its code (`CMP0006`, `CMP0007`), with the trap's fix.

- The same rewriting covers predictable mistakes on Balise's own types: `NewOrder { status: OrderStatus::Paid, … }` gives rustc's E0560 ("no field `status`"), rewritten as `CMP0037`, "`NewOrder` has no field `status`: it has a default", with the fix `.with_status(…)`. A field that a migration renamed (E0609, E0560, E0026 on the model, its `NewOrder`, its columns or its relations) is rewritten as `CMP0041`, "`Order` has no field `size`: it was renamed to `height` in migration 0007", read from the renames the migrations record.
- **`#[diagnostic::on_unimplemented]`**, stable in Rust, for a few targeted cases where a trait bound is involved: a handler parameter or return type Balise does not accept, a model returned from a handler. Those messages show up in `cargo check` and in the editor too.

The list of traps started from what agents trained on other frameworks write (Axum, Actix Web, Rocket, Poem, Salvo, serde, validator, tracing, anyhow, thiserror, lazy_static, dotenv), and grows with agent evaluations ([agent-experience.md](agent-experience.md#evaluating-the-agent-experience)). The ORM's traps (`save`, `objects.filter`…) come with the ORM, since their fix must name an API that exists. `balise search` answers with the same traps, and `balise explain api` and `llms.txt` list them.

Words people use for a name that its doc does not say (`upload` for `File`, `mutex` for `Shared`) are `#[doc(alias = …)]` on the item, rustdoc's own mechanism: the index of `balise search` reads them.

## Production findings

Production warnings are rarely read. Instead of hoping someone does, the production binary keeps a summary of what matters to the agent, and a command exports it with its context.

### The summary

- In memory, a production server counts the events useful to an agent **by fingerprint**: events with a code from warnings up (errors, panics, `PERF` warnings such as a blocked event loop), and requests over their budget, as `PERF0010` at their handler. A request's summary line is not counted apart: it repeats the events of its handler. Information, 4xx answers included, is not a finding.
- A fingerprint is the code, the place in application code (`src/orders/mod.rs:31`, or the handler when the event has no location), and the shape of its query when the event names one.
- Each fingerprint keeps its number of occurrences, first and last time seen, and one example: the last occurrence as the JSON log wrote it, so the summary never says more than the logs ([Sensitive data](#sensitive-data)).
- **No duplicates**, since a fingerprint appears once.
- **Bounded without rotation**: 300 fingerprints. Past it, the one seen the fewest times, the oldest of them, makes room: a burst of one-off errors replaces itself, the frequent ones stay. Arriving at the wrong moment never shows an empty summary hiding a pile of errors.
- **In the database, with the `orm` module**: every minute, and once at shutdown, each instance adds what it counted to the table `balise_findings`, created by its first write. Every instance of every version adds to the same table, so the summary survives restarts and redeploys, whatever the instances' disks. A write that fails, the database down for instance, leaves the counts to the next one: the errors of an outage are kept once it ends. Only what a process counted while the database was down is lost if it dies then; its logs still have it.
- **Without the `orm` module**, an app has no summary: nothing it has is shared or durable, and its errors are in its logs.
- Dev and test builds count nothing: dev has its journal, tests their own assertions.

The cost is a lock taken on warnings and errors only. It is measured in the [log of alternatives](alternatives.md).

### The report

`./app report`, a command of the binary in every build, writes one JSON object on stdout, and its own events on stderr. It runs where the app's environment is, nothing else is needed: the user runs it when the agent asks, and gives the file to the agent.

```
docker exec shop /app/shop report > report.json
docker run --rm -e DATABASE_URL shop:latest report > report.json
kubectl exec deploy/shop -- /app/shop report > report.json
```

It holds:

- the date, the environment, the app's name, version and commit (given by `balise build`; `null` for a binary built otherwise), and Balise's version;
- every setting, its value and where it comes from, secrets as `***`;
- the findings of every instance, the most frequent first;
- the database, with the `orm` module: its engine and version; each model's table with its real rows beside its `expected_rows`, and on PostgreSQL its size and its scans; the indexes never used since the statistics were reset (PostgreSQL), and those likely missing: a table of at least 100,000 rows read mostly by scanning it whole; the 10 most expensive queries when `pg_stat_statements` is enabled, as it normalizes them (values replaced by `$1`), or how to enable it. SQLite keeps no statistics of indexes or queries, which the report says.

A part the database refuses, for lack of permission for instance, says why, and the others are kept; the exit code is then `1`.

### Back in the dev loop

`balise audit --from-prod report.json` imports a report ([agent-experience.md](agent-experience.md#production-feedback)). What has been fixed or accepted is recorded in the repository, in `.balise/prod-findings.toml`, so the next import shows only the findings nobody handled, and those that come back in a version that has their fix. Production does not need to know what was handled. A report is refused when it cannot be read (`CLI0025`) or comes from another app (`CLI0026`).

## Panics and crashes

A panic in a handler becomes a `500`, and in a task stops the task, with one `RUN0006` event: where the panic was raised, and the application's frames, the others folded.

```
14:02:11 ERROR RUN0006  `orders::get` panicked: called `Option::unwrap()` on a `None` value
         at src/orders/mod.rs:31 in orders::get, request req_7f3a2c
         backtrace:
           orders::find  src/orders/model.rs:12
           orders::get  src/orders/mod.rs:31
           … 14 frames outside the application
         fix: Fix the code at the location shown: a panic is a bug, such as an `unwrap()` on a value that can be missing. Return an error with `?` for what can fail.
         more: balise explain RUN0006
```

A panic Balise raises for a bug of the code has its own code instead: reading a relation that was not loaded is `DB0032`, at the line that reads it, with its fix; an integer beyond 2⁵³ in a response is `RUN0012`. Its message starts with the code, which the event takes, so a test shows it too.

A panic that cannot be caught leaves a crash report, published by the next start (`RUN0007`). Details: [engine.md](engine.md#panics-and-supervision).
