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
Generate migrations from the models, apply them at startup, and keep the dev database up to date without losing it. First without a database (generation), then with the drivers (applying).
- More: [data.md](data.md#migrations-can-be-edited), [data.md](data.md#draft-migrations)
- One directory per migration, with its SQL and the snapshot of the schema after it; the draft in `migrations/draft/`, regenerated from the last frozen snapshot
- The diff: tables, columns, types, nullability, enum `CHECK`s, foreign keys, with SQL per engine (SQLite rebuilds the table); a new `NOT NULL` gives three steps with a data step to write
- Changes classified compatible or breaking; `breaking_migration` is decided at `balise migrate freeze`. An ambiguity fails with `--rename` / `--drop` to paste, recorded in the draft
- `balise migrate`, `balise migrate freeze`, `balise migrate --sql`; `balise dev` regenerates the draft after each build. Drift between the models and the last snapshot stops the startup and fails `balise check`; `balise check --ci` fails on a draft
- Drivers: tokio-postgres with a pool written in Balise, rusqlite on the blocking pool, behind the module's features; the CLI links none. The database URL becomes a secret setting of the `orm` module
- At startup: migrations embedded through a generated `build.rs`, a table of applied migrations with checksums, a PostgreSQL advisory lock, a summary before applying; a release build refuses a draft. In dev, the database moves forward by the diff from its recorded state, and is rebuilt only when it cannot
- Bridge `log` into Balise's events, and redact causes: a driver error can quote a row's values ([errors-and-logs.md](errors-and-logs.md#open-questions))
- `balise new` creates projects with the `orm` module (a `db` service in compose for PostgreSQL), and `balise schema` and `balise migrate` become commands for agents
- Also: its part of the generated `AGENTS.md` and `.claude/settings.json`, and the traps of other tools' migrations (`diesel migration`, `sqlx migrate`, hand-written `CREATE TABLE`); tests check that every command for agents and every rule is there ([agent-experience.md](agent-experience.md#hooks))

### 6.3 Queries and raw SQL
Implement the closure-based query builder, the terminal methods and the `.limit()` / `.unbounded()` rule. Add raw SQL checked against the snapshot.
- More: [data.md](data.md#queries)
- To decide: the verbs to read one row (`get`, `find`, `one`, `first`, `list`) ([data.md](data.md#open-questions))
- The typestate tracks only boundedness; filters keep the type ([decisions.md](decisions.md))
- The response files of `mockup/outputs/` (`DB0003`, `DB0042`), checked at the renderer level so far, are checked end to end on the mock-up's routes
- Data steps written in Rust in a migration, with `db.sql` and row structs checked against that migration's snapshot ([data.md](data.md#migrations-can-be-edited))
- Also: the traps of other ORMs' queries (`objects.filter`, `where`, `find_by`, `sqlx::query!`, Diesel's `filter`), and `#[doc(alias)]` on the query API ([errors-and-logs.md](errors-and-logs.md#hallucination-traps))

```rust
let orders = Order::query()
    .filter(|o| o.shop_id.eq(shop_id))
    .order_by(|o| o.created_at.desc())
    .page(db, page)
    .await?;
```

### 6.4 Types and constraints
Implement the type mapping per engine, enums as text with `CHECK`, constraints declared in models, and the conversion of violations into errors naming the field. Inputs inherit model constraints.
- More: [data.md](data.md#types), [data.md](data.md#constraints)
- To decide: one vocabulary for model and input constraints, and an explicit input-to-model link ([data.md](data.md#open-questions)); `#[input(model = …)]`, which only checks that the model exists so far, applies the model's rules
- To decide: an exact decimal for amounts (`Decimal`, found by `search money`)

### 6.5 Relations and loading
Deduce relations from foreign keys, implement `.with()`, `get_many` and the loading strategies. Then try loading driven by `Output`, as an experiment.
- More: [data.md](data.md#relations)
- To decide: paginating a relation ([data.md](data.md#open-questions))
- `balise rename`, which renames a field in the model and in the code, and records the rename in the draft; errors that use the history of renames ([data.md](data.md#renames))
- Later, in dev: report a `.loaded()` on a relation loaded only in some branches ([data.md](data.md#loaded-data))

### 6.6 Writes and transactions
Implement the lazy transaction per request, deferred side effects, patch inputs, closure updates, atomic operations, bulk writes and upsert.
- More: [data.md](data.md#writes-and-transactions)
- `NewOrder`, `Insert<Order>` and `with_<field>` are generated with the model ([data.md](data.md#naming))
- `Patch<T>` exists; the `Input` derive generates `apply_to` for inputs with `#[input(model = …)]`
- `Db` and `Mailer` become task services (`FromTask`), each task with its own connection
- Also: the traps of other ORMs' writes (`save`, `create!`, `insert_into`), and the rewriting of E0560 on a field with a default (`.with_status(…)`) ([errors-and-logs.md](errors-and-logs.md#hallucination-traps))
- Also: `Locked<Order>` from `.for_update()`, the deadlock code, `db.independent()` (queued on SQLite), the mail outbox, `db.after_commit`, `spawn(|db| …)` ([data.md](data.md#writes-and-transactions))

### 6.7 Pagination
Implement cursor pagination by default and numbered pagination, totals, limits and their per-route override, and `Page<T>` as a return type.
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

### 8.2 Generated routes and pages
Generate sign-up, sign-in, sign-out, current user and password reset, with their pages when the project has a front end.
- More: [web.md](web.md#authentication-for-spas)
- To handle: Argon2 through `balise::blocking`, sign-up that does not reveal existing accounts ([web.md](web.md#open-questions))

### 8.3 `CurrentUser`
Implement the extractor for handlers and channels, and `useCurrentUser` on the front end.
- More: [application.md](application.md#parameters)

## 9. Guided optimization

### 9.1 Dev instrumentation
Fingerprint queries and detect N+1, duplicates, writes in loops, over-fetching and open transactions during network calls. Translate `EXPLAIN` plans into plain words.
- More: [data.md](data.md#four-levels)
- The N+1 case of `mockup/outputs/` (`PERF0001`, with the query budget in the request line) passes at the renderer level and end to end

### 9.2 Static analysis and declared sizes
Report static candidates, promoted to warnings by `expected_rows` or by measurements.
- More: [data.md](data.md#expected-table-size)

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

### 10.2 Migrations under lock
Apply migrations at startup under an advisory lock, or refuse to start when one is pending, depending on configuration.
- More: [environments.md](environments.md#running-in-production)
- Only frozen migrations reach production; a release build refuses a draft ([data.md](data.md#draft-migrations))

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