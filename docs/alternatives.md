# Log of alternatives

Status: living document.

When two approaches seem equally good, the simpler one is implemented first and the other is recorded here, with what would decide between them. Entries are settled by measurement, not by opinion.

## How entries are measured

| Method | Measures | Where |
| --- | --- | --- |
| **Compile** | what users wait for, through the commands, on the reference project: `balise check`, a reload of `balise dev`, `balise test`, `balise build`, the first start | [compilation.md](compilation.md#benchmark) |
| **Runtime** | throughput, latency, memory, number of queries, lock duration, on a scripted load | runtime benchmark, to set up with the MVP |
| **Agents** | invented API names, habits from other frameworks, iterations to green, what is left unverified, read in the transcripts of real runs | agent evaluations ([agent-experience.md](agent-experience.md#evaluating-the-agent-experience)) |

An entry can need more than one method.

## Process

- To add an entry: date, topic, the option in place (A), the alternative (B), how it is measured, and what would decide.
- Compile entries are settled during the dedicated compile-time phase after the MVP ([compilation.md](compilation.md#results)). B replaces A only when it is faster beyond the noise (5 % and 0.1 s) without being slower elsewhere. Runtime and agent entries are settled once their benchmark or evaluation exists.
- When an entry is settled, update its status and link the result. A settled entry stays in the log, so the reason for a choice is never lost.

## Entries

Option A is the one implemented first.

### Engine

| Recorded | Topic | Option A | Option B | Measured by | Status |
| --- | --- | --- | --- | --- | --- |
| 2026-10-10 | Handler execution | Multi-threaded Tokio runtime (futures must be `Send`) | `spawn_local` on a runtime per core (no `Send` requirement) | Agents ("not Send" errors), runtime | to test |
| 2026-10-11 | API versions | One version at a time (`api.version`) | Several versions served side by side (`/api/v1` and `/api/v2`) | Agents, real needs | to test when a real case appears |
| 2026-10-11 | HTTP versions | HTTP/1.1 only, until built-in TLS | HTTP/2 (and h2c) from the start | Compile (dependencies), runtime (behind a proxy) | compile settled 2026-11-25: no cost measured, cold builds within 2 %, image +0.2 MB ([compilation.md](compilation.md#results)); runtime to test |
| 2026-10-10 | Middleware | Tower, internally | Small in-house model | Compile, runtime | settled 2026-10-25 by review: neither, a fixed pipeline and handler parameters ([decisions.md](decisions.md)) |
| 2026-10-25 | Protection against cross-site requests | `Sec-Fetch-Site`, then `Origin`, read by the server | A token kept in the session, sent by the generated client in a header | Agents and users (clients other than the generated one, pages of other origins); browsers without `Sec-Fetch-Site` | to test; A in place since 2026-10-25 |
| 2026-10-25 | Where sessions are kept | In the database, by the hash of their token | Signed cookies, with a version per user in the database to revoke them | Runtime (a query per request that reads the user), revocation | to test; A in place since 2026-10-25 |
| 2026-10-25 | Mails captured in dev | Records of the dev journal, read by `balise mails` without the dev server | A store in the dev server, relayed to the agent's tool | Agents (mails found, flows tested to their end) | to test; A in place since 2026-10-25 |
| 2026-10-10 | Handlers | Type erasure (`dyn`) after extraction | Fully monomorphized | Compile, runtime | to test with the runtime benchmark, which measures both |
| 2026-10-10 | Route collection | Distributed slices (`linkme`), behind Balise's registry module | Registration at startup (`inventory`), or an in-house linker-section module | Compile, reliability across linkers | settled 2026-11-25: A; B no faster at any command nor at startup ([compilation.md](compilation.md#results)) |
| 2026-10-12 | Multipart parsing | In-house streaming parser | `multer` | Compile (its dependencies in every project), runtime on large uploads, robustness on malformed bodies | compile settled 2026-11-25: no cost measured, cold builds within 2 % ([compilation.md](compilation.md#results)); runtime and robustness to test |
| 2026-10-12 | CLI and versions | A launcher running the CLI of the project's version | One CLI supporting a range of Balise versions | Maintenance cost, agents' errors on version mismatches | to test |
| 2026-10-12 | CLI arguments | Own parser, with codes and suggestions | `clap` | Quality of the help and errors for agents, maintenance | to test |
| 2026-10-13 | Watching files in dev | Reading file dates every 100 ms (300 ms until 2026-11-25) | System notifications (`notify`) | Reaction time, CPU on large projects, reliability through Docker mounts on macOS and Windows | to test |

### Application API

| Recorded | Topic | Option A | Option B | Measured by | Status |
| --- | --- | --- | --- | --- | --- |
| 2026-10-10 | Handler inputs | Typed parameters in the signature | A single `ctx` object | Agents | to test |
| 2026-10-11 | Extractor syntax | `id: Path<OrderId>`, unwrapped by the route macro: `id` is an `OrderId` in the body | Plain types with parameter attributes: `#[path] id: OrderId`, `#[body] input: CreateOrder` | Agents (confusion between the declared and the received type) | to test |
| 2026-10-10 | Handler names | Short verbs in the resource module (`orders::create`) | Verb and resource (`create_order`) | Agents | to test |

### Data

| Recorded | Topic | Option A | Option B | Measured by | Status |
| --- | --- | --- | --- | --- | --- |
| 2026-10-10 | Database drivers | tokio-postgres and rusqlite | sqlx-core | Compile, runtime, quality of errors to convert | to test with the runtime benchmark, which measures both |
| 2026-10-19 | PostgreSQL connection pool | Written in Balise, about a hundred lines: every wait, timeout and error is Balise's | deadpool-postgres | Runtime (under contention, broken connections), quality of errors | to test |
| 2026-10-10 | Query API | Closures over a column struct (`\|o\| o.quantity.gt(3)`) | Macro translating Rust expressions (`q!(o.quantity > 3)`) | Agents, compile | to test |
| 2026-10-10 | Loading for responses | Driven by the `Output` (`ShopView::query()`) | `.with()` only | Agents (adoption), runtime | experimental, dropped if not adopted |
| 2026-10-10 | Loading relations to many rows | One query with `IN (…)` per relation | Join | Runtime, at several volumes | to test |
| 2026-10-20 | Loading relations to one row (`order.shop`) | One query with `IN (…)` per relation, like relations to many rows | A join on the query of the rows: one query fewer, but the columns of the target repeated on each row, and nesting through joins | Runtime: queries and bytes read, with few and many rows sharing a target | to test |
| 2026-10-10 | Columns loaded | Only those used by the `Output` | Whole row | Runtime | to test |
| 2026-10-10 | Primary keys | UUIDv7, typed and prefixed | Auto-incremented integer | Runtime (index size, insert and join speed) | to test |
| 2026-10-10 | Transactions | Lazy transaction per request | Explicit transactions only | Runtime (cost, lock duration), agents (missing transactions) | to test |
| 2026-10-11 | Ownership enforcement | Compile-time `.owned_by()` in the ORM | Also PostgreSQL row-level security policies generated from `owned_by`, as defense in depth | Runtime (query cost), agents (bypasses caught) | to test |
| 2026-10-11 | Converting a page | Synchronous `.map(f)` only | `.try_map(f)` for fallible conversions | Agents (cases where a conversion can fail) | to test when a real case appears |
| 2026-10-11 | Bounded queries on a page's ids | `.unbounded(reason)` when filtering on `page.ids()` | An `is_in` on a page's ids counts as bounded | Agents (`.unbounded()` noise); compile left out on 2026-11-25: the bound is already a type parameter of every query, B adds no wait a user notices | to test |
| 2026-10-11 | Optional fields at creation | Generated `.with_<field>()` returning an `OrderInsert` | Default field values in Rust structs (`NewOrder { user, .. }`), once stable | Check when the language feature is stabilized, then agents | to test |
| 2026-10-11 | Concurrent edits by people | Row locks (`.for_update()`) only | Optimistic locking with `#[model(versioned)]` for models edited by several people at once | Agents, runtime (conflicts in long edits) | to test |
| 2026-10-11 | Thresholds for agent decisions | A policy per type: `human` or `agent` | Thresholds within a type (`agent_up_to = "2x"` for budgets, a minimum age for dependencies) | Agents (decisions taken), human review load | to test |
| 2026-10-10 | Test isolation | Fresh database per test, copied from a template | Transaction rolled back after each test | Runtime (test suite duration) | settled 2026-10-21: A, for what a rollback changes in the code tested ([decisions](decisions.md)). Measured on PostgreSQL 18 with a small schema: a copy in about 70 ms and its drop in about 190 ms (`WAL_LOG`, the default; `FILE_COPY`: 250 ms and 80 ms); SQLite under 1 ms. Copies of one template are made one at a time: about 30 ms of a suite per test whatever the threads, 31.8 s for 1,044 tests; since 2026-11-25, a copy is emptied and kept for the next test, 2.7 s ([decisions](decisions.md)) |
| 2026-10-20 | Amounts | Integer minor units (`total_cents: i64`), on both engines | `Decimal`, `numeric(p, s)` on PostgreSQL only, sent as a string in JSON | Agents (amounts written, rounding mistakes), a real case that needs fractions of a minor unit | to test |
| 2026-10-21 | Types of PostgreSQL only | `#[field(sql_type = "inet")]` on a `String`, converted as text | Typed wrappers, `balise::pg::{Citext, Inet, Interval, TsVector, Range<T>}`, with their operators (full-text search, overlapping ranges) | Agents (types asked for, operators needed), a real case | to test when a real case appears |
| 2026-10-21 | Enums in the database | Text with a `CHECK (x IN (…))`, on both engines | Native PostgreSQL enums, `#[enum(native)]`: smaller values, but `ALTER TYPE` to add one and none removed | Runtime (size, speed), migrations of real projects | to test when a real case appears |
| 2026-10-20 | Rules inherited from a model | Data the model's derive registers, read by field name when an input is checked; contradictions stop the startup | A hidden function per field, called by the input's derive: checked at compile time, but each field of the input that is not the model's must say so | Agents (fields marked or forgotten), runtime (cost of reading the rules) | to test |
| 2026-10-21 | Setting a factory's fields | `.set(\|o\| …)` on the row | A `NewOrder`-like literal with the factory's values as defaults | Agents (fields set, parents given) | to test |
| 2026-10-21 | Rules and tests | Rules checked from the declaration (`CMP0046`, `RUN0011`) | A test generated per rule of each input: the boundary value accepted, the value past it refused with its code and field | Agents (rules broken in practice), mistakes the generated tests would catch | to test |
| 2026-10-29 | Filling the template of an audit at scale | Statements of up to a thousand rows, on both engines | `COPY` on PostgreSQL | Runtime (time to fill a million rows) | to test |
| 2026-10-21 | Fake values | Balise's own word lists and generator | The `fake` crate: more kinds of values and locales, at the cost of seeds that change with its versions | Agents (realism asked for), stability of seeds | to test |

### Agent experience

| Recorded | Topic | Option A | Option B | Measured by | Status |
| --- | --- | --- | --- | --- | --- |
| 2026-10-10 | Hallucination traps | Hidden methods failing at compile time | Suggestions from `balise check` only | Agents | settled 2026-10-11 by review: A does not compile on stable; B, plus `on_unimplemented` for trait-bound cases ([decisions.md](decisions.md)) |
| 2026-10-29 | Scenarios of `balise audit` | The project's tests, which call the routes with consistent data | Scenarios written apart, or recorded from `balise dev` | Agents (routes no test calls, findings missed) | to test |
| 2026-10-13 | Source of `balise logs` and `trace` | A journal file written by the dev build | Recent events in the app's memory, served on a dev-only route | Agents (answers after a restart), dev overhead | settled 2026-10-13 by review: A ([decisions.md](decisions.md)) |
| 2026-10-13 | Engine of `balise check` | `cargo clippy`, with the project's lints | `cargo check` (`--no-clippy`), lints only with `--ci` | Compile (check time per edit), errors caught | settled 2026-11-25: A; B saves 0.1 s of the 1.15 s of a `balise check` after an edit, not worth the project's lints leaving the loop ([compilation.md](compilation.md#results)) |
| 2026-10-10 | Hook timing | `balise check` after each edit, or a light check (syntax of the edited file) | Once at the end of a task, `AGENTS.md` asking for a check after each coherent change | Agents (iterations, total time) | to test; B in place since 2026-10-13 |
| 2026-10-10 | Hook integration | `--hook` mode in the CLI, speaking each agent's hook protocol | Script in the project (`.claude/hooks/`) calling plain `balise check` | Agents (errors reaching the agent, false runs), on a real generated project | to test; A in place since 2026-10-13 |
| 2026-10-24 | Errors of `Db` in a route's description | Every error the ORM can answer to a request, on each route that takes `Db`; `introspect` says them once per resource | The ORM calls the handler's body names (`get` → `DB0042`, `create` → `DB0027`…) | Agents (errors handled, noise in `introspect`), generated client | to test; A in place since 2026-10-24 |
| 2026-10-25 | Hooks of the front end | Copied with the generated client (`frontend/src/balise/react.ts`) | A package, `@balise-rs/react`, with the Vite plugin and the lint configuration | Agents (imports written unaided), release time (the 7-day release age holds a package) | settled 2026-10-25 by review: A ([decisions.md](decisions.md)) |
| 2026-10-25 | Calls to the API by hand in the front end | Read by `balise check` in the source (`WEB0001`) | A rule in an ESLint configuration the template installs, run by `balise check` | Agents (calls caught, false positives), dependencies (typescript-eslint and its tree under the release age), check time | to test |
| 2026-10-25 | Where a generator writes outside a resource | Above lines the template leaves for it, `// balise:generate rows`; refused without them | After lines it recognizes, the last `use`, `</Routes>`, `let _ = db;` | Agents (projects where generation is refused, code edited around these lines) | to test; A in place since 2026-10-25 |
| 2026-10-25 | SSE connection when a page's channels change | Closed, then opened with the new list: events of the channels kept are missed in between | Opened with the new list, the old closed once it is subscribed: events of the channels kept may come twice | Agents and users (events missed or doubled, pages that subscribe often); WebSocket removes the choice | to test; A in place since 2026-10-25 |
| 2026-10-11 | Example resource in a new project | `orders` owned by the signed-in user, one model | (B) `orders` referencing a `Product` model, with a relation; (C) the relation shown in the docs only, not in the project | Agents: blind task "add a `Shop` that owns orders" on each variant, compare errors, invented names and conventions followed | to test |

### Environments and build

| Recorded | Topic | Option A | Option B | Measured by | Status |
| --- | --- | --- | --- | --- | --- |
| 2026-10-10 | Dev environment | Docker | Native | Compile (incremental loop), especially on macOS | on Linux, settled 2026-11-25: A; the same reload and `balise check`, Docker costs only at start, 49 s against 20 s cold and 4 s against 0.4 s warm ([compilation.md](compilation.md#results)); macOS to test |
| 2026-10-10 | Codegen backend in dev | LLVM | Cranelift (nightly) | Compile | blocked: Cranelift still needs nightly on 2026-11-25, and Balise uses stable only; to test once it ships on stable |
| 2026-10-10 | Production binary | musl with mimalloc | glibc in a distroless image | Runtime, image size | to test; A in place since 2026-11-24 |
| 2026-11-24 | Where `balise build`'s output is chosen | `build.output` in `balise.toml` | `[package.metadata.balise]` in `Cargo.toml`, the convention of cargo's tools | One file for Balise's settings, `balise explain config`, a variable | A in place since 2026-11-24 |
| 2026-11-24 | TLS between tokio-postgres and rustls | An adapter of Balise, on tokio-rustls | `tokio-postgres-rustls`, a crate of its own | Maintenance: a hundred lines against a dependency that follows rustls's versions late | A in place since 2026-11-24 |
| 2026-11-24 | Dependencies in the production build | Caches of BuildKit (`RUN --mount=type=cache`) for `target/` and the registry | cargo-chef: a layer of compiled dependencies, made from a recipe of the manifests | Build time in CI, where caches of BuildKit are not kept between runners unless exported | for builds on the user's machine, settled 2026-11-25: A, B slower in every case, 23.7 s against 6.3 s after a new dependency ([compilation.md](compilation.md#results)); in CI without kept caches, B rebuilds in 6.5 s against 20 s, plus importing its layer: to test with a CI template |
| 2026-10-10 | Production findings | In-memory summary by fingerprint, written periodically | No summary: report built from collected logs only | Runtime (overhead on requests), completeness of reports | to test |
| 2026-11-24 | Where production findings are kept | The database, `balise_findings`, which every instance adds to | A file per instance in `storage/`, merged by the report or the import | Deployments with several instances or disks that do not last (Kubernetes, Cloud Run, Fly.io, Heroku): one report sees all and survives redeploys; a file is lost with its disk | A in place since 2026-11-24 |
| 2026-10-24 | Descriptions out of builds without `dev` | What the macros write for them goes inside a macro of the facade that drops it unparsed | Always compiled, called through a function that is a stub without `dev`, and dropped by the linker | Compile (release build time) | settled 2026-10-24 by review: A, as factories ([decisions.md](decisions.md)) |
| 2026-10-12 | `config check` | A command of the app's binary: needs a build, one validation path | Validation in the `balise` CLI from `balise.toml` and the enabled features: no build | CI time, risk of the two paths diverging | to test |
| 2026-10-28 | Answer of a sign-up by email and of a reset request | `204 No Content`, with `NoContent` | `202 Accepted`, with a new response type: the mail does the rest | Agents (one type more), clients | to test if a client needs to tell them apart |
