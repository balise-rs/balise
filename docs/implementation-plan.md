# Implementation plan

> **Temporary document.** This plan guides the first implementation of Balise and will be deleted once it is done. Nothing in the code or in the other documents may refer to it: no links, no phase numbers, no "see the plan". The design documents in `docs/` remain the reference.

Each step lists what is expected, where to find the design, and the decisions still open, if any.
Each step ends with a commit by the user (do not git add/commit/push without explicit demand).
After each step, the description is removed and replaced by a simple "Done !".

## 1. Foundations

### 1.1 Reserve the name
Done !

### 1.2 Repository, workspace, CI
Done !

### 1.3 Error code registry
Done !

### 1.4 Compile benchmark harness
Done !

## 2. Mock-up

### 2.1 Generated project layout
Done !

### 2.2 Handler, model, Input and Output
Done !

### 2.3 Reference project generator
Done !

### 2.4 Error in the logs and `balise check` output
Done !

### 2.5 MCP response
Done !

### 2.6 Review by agents
Done !

## 3. Core

### 3.1 Engine wrapper
Done !

### 3.2 Routing and route collection
Done !

### 3.3 Extractors, validation, Input and Output
Done !

### 3.4 Response and error format
Done !

### 3.5 Logs and events
Done !

### 3.6 Configuration and environments
Done !

### 3.7 Shared state, blocking, spawn
Done !

### 3.8 Uploads and per-route limits
Done !

### 3.9 Shutdown, health, panics
Done !

## 4. CLI

### 4.1 Launcher and `balise new`
Done !

### 4.2a The dev supervisor
Done !

### 4.2b `balise dev` in Docker
Done !

### 4.3 `balise check`
Done !

### 4.4 `routes`, `why`, `trace`, `explain`
Done !

### 4.5 Agent hooks and generated `AGENTS.md`
Done !

## 5. Agent experience

### 5.1 MCP server (read-only)
Done !

### 5.2 `llms.txt` and `balise explain api`
Done !

### 5.3 Hallucination traps
Done !

### 5.4 First agent evaluation
Done !

## 6. Data

### 6.1 Models and field types
Done !

### 6.2 Migrations
Done !

### 6.3 Queries and raw SQL
Done !
```
### 6.4 Writes and transactions
Implement the lazy transaction per request and per task, writes on locked rows, patch inputs, closure updates, atomic operations, bulk writes and the side effects after commit. Then the example resource, `orders`, keeps its rows in the database.
- More: [data.md](data.md#writes-and-transactions)
- `NewOrder` is generated with the model, with every field the application provides; `Order::create` and `create_many` insert and return the rows
- The transaction commits when the handler or the task returns `Ok`, and rolls back on `Err`, a timeout or a panic; the core and the engine only know generic hooks around a request and a task, which the ORM fills
- `Locked<Order>` from `.for_update()` on `get`, `.one()` and `.first()`; `update` and `delete` only on it, `CMP0035` otherwise; the deadlock code, with both locations when PostgreSQL names the other process
- `Patch<T>` exists; the `Input` derive generates `apply_to` for inputs with `#[input(model = …)]` and `Patch` fields, which applies them and only them
- SQLite gets one writer connection, held by a transaction, and `pool_size` reader connections
- `Db` becomes a task service (`FromTask`), each task with its own transaction; `db.transaction(…)` outside a request or a task, a savepoint inside; `db.independent()` (queued on SQLite); `db.after_commit`
- The example resource is a public model in the database, with its first migration frozen in the template; without the ORM, `balise new` generates no example
- The response files of `mockup/outputs/` checked end to end on the mock-up's routes: `DB0003` on `POST /orders` here, `DB0042` with `CurrentUser` in 8.4
- Also: the traps of other ORMs' writes (`save`, `create!`, `insert_into`) ([errors-and-logs.md](errors-and-logs.md#hallucination-traps))

### 6.5 Types and constraints
Implement the type mapping per engine, enums as text with `CHECK`, constraints declared in models, and the conversion of violations into errors naming the field. Inputs inherit model constraints.
- More: [data.md](data.md#types), [data.md](data.md#constraints)
- To decide: one vocabulary for model and input constraints, and an explicit input-to-model link ([data.md](data.md#open-questions)); `#[input(model = …)]`, which only checks that the model exists so far, applies the model's rules
- To decide: an exact decimal for amounts (`Decimal`, found by `search money`)
- Fields with a default: `with_<field>` on a `NewOrder`, which gives an `Insert<Order>` ([data.md](data.md#naming)), and the rewriting of E0560 on such a field (`.with_status(…)`) ([errors-and-logs.md](errors-and-logs.md#hallucination-traps))
- Unique constraints, a `409` naming the field on a violation, and `upsert` on a unique key ([data.md](data.md#bulk-writes-and-conflicts))

### 6.6 Relations and loading
Deduce relations from foreign keys, implement `.with()` and the loading strategies. Then try loading driven by `Output`, as an experiment.
- More: [data.md](data.md#relations)
- To decide: paginating a relation ([data.md](data.md#open-questions))
- `balise rename`, which renames a field in the model and in the code, and records the rename in the draft; errors that use the history of renames ([data.md](data.md#renames))
- Later, in dev: report a `.loaded()` on a relation loaded only in some branches ([data.md](data.md#loaded-data))

### 6.7 Pagination
Complete pagination: numbered pages, totals, `prev_cursor`, and `Page<T>` in the generated client.
- More: [data.md](data.md#pagination)

### 6.8 Factories and seeds
Derive factories from models and inputs, with reproducible seeds, the `dev` dataset and generated validation tests.
- More: [data.md](data.md#test-data)
- To decide: fresh database or rollback per test ([alternatives.md](alternatives.md))
- To decide: the verb to set factory fields, the same as `create` ([data.md](data.md#open-questions))
- `balise check` runs the data steps of migrations against a test database ([data.md](data.md#migrations-can-be-edited))
- `balise remove resource`, which removes a resource with its model, its migration in the draft and its seeds; where `balise generate` goes is still to plan
- Also: `balise test`, which starts the test database, then runs `cargo test` ([agent-experience.md](agent-experience.md#the-cli))
- Also: its part of the generated `AGENTS.md` and `.claude/settings.json`; tests check that every command for agents and every rule is there ([agent-experience.md](agent-experience.md#hooks))

## 7. Web

### 7.1 Type and route descriptions
Describe each route from the project's dev build: its parameters, its input and output types with their fields and rules (the model's included), its statuses, and the errors it can answer; and the models, the schema and the enabled modules. One description, generated by the derives and the route attributes, serves `balise introspect --resource` and its MCP tool, then the TypeScript generation. Nothing of it in production builds.
- More: [agent-experience.md](agent-experience.md#mcp)
- The derives and the extractors describe themselves through traits, with the types the compiler resolves, never the text of a signature; `introspect` and the TypeScript generation read the same description
- Without `dev`, what calls the descriptions is a stub, so the linker drops them; a test checks a release binary
- A route's errors: those of its extractors, and the `AppError` variants named in the handler's body ("raised by")
- `introspect` without argument: one line per route with its input, status and output; one line per resource beyond about 3,000 tokens

### 7.2 TypeScript generation and client
Generate types, route functions, limits and validation rules from the descriptions of 7.1. `balise check` fails when the client is out of date.
- More: [web.md](web.md#generated-client)
- To handle: case conversion generated per field, never on whole objects ([web.md](web.md#open-questions))
- Also: its part of the generated `AGENTS.md` and `.claude/settings.json`; tests check that every command for agents and every rule is there ([agent-experience.md](agent-experience.md#hooks))

### 7.3 React template and `@balise-rs/react`
Create the React template with a working example resource, and the adapter hooks over TanStack Query.
- More: [web.md](web.md#framework-adapter)
- To decide: hook names close to TanStack Query and consistent across hooks ([web.md](web.md#open-questions))

### 7.4 Forms and shared validation
Implement `useForm` with client-side validation from the generated rules and server errors placed under their fields.
- More: [web.md](web.md#forms)
- To handle: path parameters as `{ params: { shopId } }` in every hook ([web.md](web.md#open-questions))

### 7.5 Front end in the loop
Run TypeScript and lint in `balise check`, forward browser errors to the dev logs, forbid raw `fetch` to `/api`, add pages to the project map.
- More: [web.md](web.md#the-front-end-in-the-agent-loop)

### 7.6 Dependency security
Pin pnpm, set the 7-day release age, block install scripts, flag trust changes, and implement `balise add`.
- More: [web.md](web.md#dependency-security)

### 7.7 Realtime
Implement typed channels, SSE and WebSocket, bounded buffers, deferred publishing, and `useChannel`.
- More: [web.md](web.md#realtime)
- To handle: typed publishing, authorization re-checked when permissions change ([web.md](web.md#open-questions))

## 8. Auth

### 8.1 Sessions and CSRF
Implement cookie sessions and CSRF protection, with the token sent automatically by the generated client.
- More: [web.md](web.md#authentication-for-spas)
- To handle: session rotation at sign-in, revocation after a password reset, CSRF on the sign-in form ([web.md](web.md#open-questions))
- To decide: a middleware model or not, on Tower or in-house, from the cross-cutting needs met here (sessions, CSRF, rate limits) ([alternatives.md](alternatives.md))
- Also: its part of the generated `AGENTS.md` and `.claude/settings.json`; tests check that every command for agents and every rule is there ([agent-experience.md](agent-experience.md#hooks))

### 8.2 Mail
Implement the `mail` module: `Mailer`, a handler and task service, and its outbox in the database when the ORM is enabled, before the routes that send mails.
- More: [data.md](data.md#side-effects-after-commit)
- `mailer.send()` writes to `balise_outbox` in the request's transaction; a worker sends at least once, with retries and a stable `Message-ID`, claiming mails with `FOR UPDATE SKIP LOCKED`
- Without the ORM, mails are sent from memory after the request
- `Mailer` is a task service (`FromTask`)

### 8.3 Generated routes and pages
Generate sign-up, sign-in, sign-out, current user and password reset, with their pages when the project has a front end.
- More: [web.md](web.md#authentication-for-spas)
- To handle: Argon2 through `balise::blocking`, sign-up that does not reveal existing accounts ([web.md](web.md#open-questions))

### 8.4 `CurrentUser`
Implement the extractor for handlers and channels, and `useCurrentUser` on the front end.
- More: [application.md](application.md#parameters)
- `Order::owned_by(&user)` takes a `CurrentUser`, and the `DB0042` case of `mockup/outputs/` (another user's row) is checked end to end

## 9. Guided optimization

### 9.1 Dev instrumentation
Fingerprint queries and detect N+1, duplicates, writes in loops, over-fetching and open transactions during network calls. Translate `EXPLAIN` plans into plain words.
- More: [data.md](data.md#four-levels)
- The N+1 case of `mockup/outputs/` (`PERF0001`, with the query budget in the request line) passes at the renderer level and end to end

### 9.2 Static analysis and declared sizes
Report static candidates, promoted to warnings by `expected_rows` or by measurements.
- More: [data.md](data.md#expected-table-size)
- Raw SQL checked against the snapshot, without a database, and `db.raw_unscoped(reason, …)` required on an owned table ([data.md](data.md#raw-sql))
- A closure passed to `spawn` that captures the request's `db`, reported by `balise check` before it fails at run time ([data.md](data.md#side-effects-after-commit))

### 9.3 Budgets
Add `queries` and `response_size` to `budgets.toml` (which already holds `body_size` and `timeout`), budgets failing tests, and approval for increases.
- More: [agent-experience.md](agent-experience.md#budgets)
- Every test request checks its route's budget; no per-test assertion; raising a budget is a sensitive decision
- Also: `balise approve` and `balise approvals`, with this first type of sensitive decision; `balise explain budgets` ([agent-experience.md](agent-experience.md#sensitive-decisions))
- `balise migrate freeze --breaking` becomes a pending decision under the policy's `breaking_migration`; it is only recorded in the migration so far
- Also: its part of the generated `AGENTS.md` and `.claude/settings.json`; tests check that every command for agents and every rule is there ([agent-experience.md](agent-experience.md#hooks))

### 9.4 `balise audit` and audit at scale
Replay scenarios, rank findings, fill tables to their declared sizes with uneven distributions, and measure before and after fixes.
- More: [agent-experience.md](agent-experience.md#guided-optimization), [data.md](data.md#four-levels)
- Also: the end-of-task hook becomes `balise audit --hook`, which includes `check`
- Also: its part of the generated `AGENTS.md` and `.claude/settings.json`; tests check that every command for agents and every rule is there ([agent-experience.md](agent-experience.md#hooks))

### 9.5 Noise control
Implement `.accept()` with reasons and approval, reconsideration when sizes grow, the baseline, and `balise fix` for safe fixes.
- More: [data.md](data.md#keeping-the-signal-clean)

## 10. Production

### 10.1 `balise build` and production image
Build the binary with embedded assets and the multi-stage Dockerfile.
- More: [environments.md](environments.md#production-build)
- To decide: musl with mimalloc or glibc distroless ([alternatives.md](alternatives.md))
- To handle: `/tmp`, CA certificates and a non-root user in the image ([environments.md](environments.md#open-questions))
- Also: install the launcher without Rust: an install script (macOS, Linux, Windows), Homebrew, `cargo binstall`, from binaries published for each platform ([environments.md](environments.md#on-the-host))

### 10.2 The database in production
Add the setting that refuses to start when a migration is pending, for teams that migrate in a separate step, and TLS to the database. Migrations are applied at startup under an advisory lock since 6.2, and a release build refuses a draft.
- More: [environments.md](environments.md#running-in-production), [data.md](data.md#applying-migrations)

### 10.3 Findings summary and `./app report`
Aggregate findings by fingerprint in a bounded summary written to a fixed file, and export it with table sizes and context.
- More: [errors-and-logs.md](errors-and-logs.md#production-findings)

### 10.4 `balise audit --from-prod`
Import reports, track handled findings in the repository, and remind the agent at key moments.
- More: [agent-experience.md](agent-experience.md#production-feedback)

## 11. Measurement

### 11.1 Compile-time phase
Measure every compile lead on the reference project and settle the compile entries of the log of alternatives.
- More: [compilation.md](compilation.md#dedicated-phase)

### 11.2 Runtime benchmark
Build the scripted load benchmark and use it to settle the runtime entries.
- More: [alternatives.md](alternatives.md#how-entries-are-measured)

### 11.3 Agent evaluations on every release
Run the agent tasks headless on every release, on a fresh project, and have an agent read the transcripts; invented names feed the traps. Metrics compared between releases only once runs are numerous enough to mean something.
- More: [agent-experience.md](agent-experience.md#evaluating-the-agent-experience)

### 11.4 Settle the log of alternatives
Close every remaining entry with its measurement and update the design documents accordingly.
- More: [alternatives.md](alternatives.md)