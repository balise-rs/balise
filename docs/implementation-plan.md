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
Done !

### 6.5 Constraints
Done !

### 6.6 Relations and loading
Done !

### 6.7 Pagination
Done !

### 6.8 Types
Done !

### 6.9 Factories and seeds
Done !

### 6.10 Removing a resource and checking data steps
Done !

### 6.11 Test client
Done !

## 7. Web

### 7.1 Type and route descriptions
Done !

### 7.2 TypeScript generation and client
Done !

### 7.3 React template and `@balise-rs/react`
Done !

### 7.4 `balise generate`
Done !

### 7.5 Forms and shared validation
Done !

### 7.6 Front end in the loop
Done !

### 7.7 Dependency security
Done !

### 7.8a Realtime on the server
Done !

### 7.8b Realtime on the client
Done !

## 8. Auth

### 8.1 Sessions and CSRF
Done !

### 8.2 Mail
Done !

### 8.3a Users and sign-in
Done !

### 8.3b Generated routes and pages
Done !

### 8.4 `CurrentUser`
Done !

## 9. Guided optimization

### 9.1 Dev instrumentation
Done !

### 9.2 Static analysis and declared sizes
Done !

### 9.3 Budgets
Done !

### 9.4 `balise audit` and audit at scale
Done !

### 9.5 Noise control
Done !

## 10. Production

### 10.1 `balise build` and production image
Done !

### 10.2 The database in production
Done !

### 10.3 Findings summary and `./app report`
Done !

### 10.4 `balise audit --from-prod`
Done !

## 11. Measurement

### 11.1 Compile-time phase
Done !

### 11.2 Runtime benchmark
Done !

### 11.3 Agent evaluations on every release
Run the agent tasks headless on every release, on a fresh project, and have an agent read the transcripts; invented names feed the traps. Metrics compared between releases only once runs are numerous enough to mean something.
- More: [agent-experience.md](agent-experience.md#evaluating-the-agent-experience)

### 11.4 Features the agent evaluations ask for
What the first evaluations found missing, where agents either stopped or worked around Balise.

#### 11.4.1 Aggregates on queries
Done !

#### 11.4.2 Serve a stored file
Done !

#### 11.4.3 The guard of an `all_owners` decision
Done !

#### 11.4.4 The generated client from `balise new`
Done !

#### 11.4.5 Rehearse a draft migration on rows
Done !

#### 11.4.6 Render a page headlessly
Done !

#### 11.4.7 Aggregates over an expression
`.sum(db, |o| o.quantity.times(o.unit_price_cents))`: both stats-endpoint runs added a stored `total_cents` column, a migration and a `check` to sum a product of two columns, or would have needed `raw_unscoped`.

#### 11.4.8 Factories that meet `check` rules
A factory meets the rules of each field, not a `check` that ties several fields together (`DB0030`, then `.set` in every test). Satisfy the `check`, or let the model give a field's fake value (`#[field(fake = …)]`).

#### 11.4.9 Computed fields in an `Output`
A field of a view that is not a field of its model, `has_photo` from `photo: Option<StoredFile>`: agents dropped `#[output(from = …)]` for a hand-written `From`, and every new field was then added in two places.

#### 11.4.10 The owner of a parent reads its children
A shop's owner reads the orders placed in their shop, each order still its customer's: a scope through a relation, `Order::through(|o| o.shop).owned_by(&user)`, instead of `all_owners` and a check by hand that a person approves (`DEV0022`). Every shop-owner run ended there.

#### 11.4.11 Everyone reads, the owner writes
`#[model(public)]` with an owner: rows everyone reads, which only their owner changes, and `balise generate resource --public --owner`. Agents chose `--public` and repeated the owner's check by hand in each route that writes, each with an error of its own.

#### 11.4.12 Owned relations in messages and search
`CMP0039` shows only a `HasMany` in its fix, not how to load a `BelongsTo` to an owned model, and `owned_through` has no entry of `balise search` of its own.

#### 11.4.13 Call a route on the running app
`balise call <METHOD> <path> [--as <user>] [--body '<json>']`, and its MCP tool: signed in as a user of the dev database as `balise page --as` is, it answers with the status, the body and the `request_id`. Agents called signed-in routes with curl, a cookie file and a sign-in first, and most never checked a route on the running app.

#### 11.4.14 Call another service
How a route reads an API of another site: no HTTP client, no search entry (`reqwest`, `http client`, `fetch`), Balise's JSON not public (`Input::from_json`), and what to answer when the service fails, which `AppError` cannot say (4xx only, `CMP0011`). Both currency runs stopped or parsed JSON by hand.

#### 11.4.15 Keep the values a save refused
On a `409` (`DB0049`), `useForm` shows the row as it is now and keeps what the person typed beside it, as Opus wrote by hand; Haiku's page lost it.

#### 11.4.16 What `balise search` does not find
The methods derives write (`apply_to`, `fake`), and words agents searched for in vain: `http client`, `api key`, `Bearer`, `token`.

#### 11.4.17 Undocumented answers
What deleting a parent that still has children answers, next to `on_delete`; that `CurrentUser` is a confirmed user, while `TestApp::sign_in_as` skips the confirmation.

#### 11.4.18 The client's name of a route
`introspect` gives each route's name in the TypeScript client, and a `TS2339` on a route object says where the route is: `orders.shopOrders`, from `src/orders/mod.rs`.

#### 11.4.19 Part of a section of the API
`balise explain api <section> --grep <word>`: agents piped a 30 KB section through grep again and again.

#### 11.4.20 Events of the channels a page keeps
When a page changes its channels, the connection opens with the new list before the old one closes, and each event carries a number per channel, so that the client drops those it already has: none missed, none twice (the log of alternatives, "SSE connection when a page's channels change").

### 11.5 Settle the log of alternatives
Close every remaining entry with its measurement and update the design documents accordingly.
- More: [alternatives.md](alternatives.md)

#### 11.5.1 Entries left for a run of their task
Their tasks are written in `tools/agent-eval/tasks/`, not run yet: `just eval --tasks email-confirmation,order-lines,order-rules`, Haiku and Opus, about 3 USD.
- Mails captured in dev: `email-confirmation` now asks to try the flow on the running app, where every earlier run stopped at the tests.
- Bounded queries on a page's ids: `order-lines`, a list that counts the lines of the orders of its page.
- Rules and tests: `order-rules`, rules added to a model, and whether a broken one is seen.

#### 11.5.2 Write the status of the entries the evaluation held
Read on 2026-12-02 from the evaluation of 22 runs (`~/.local/share/balise-evals/d364ff7-dirty-1796153775/summary.md`, table Entries) and settled with A by review, their status not written yet in `alternatives.md`: CLI arguments, Handler execution, Handler inputs, Extractor syntax, Handler names, Query API, Optional fields at creation, Amounts, Rules inherited from a model (its agent part), Setting a factory's fields, Hook timing, Errors of `Db` in a route's description (`DB0049` was missing, now listed), Calls to the API by hand in the front end, Where a generator writes outside a resource. Each gets its runs, held / problem, and what changed since.

#### 11.5.3 The entries no evaluation measures
Settle by review, or say what would measure them: CLI and versions, `config check`, Where `balise build`'s output is chosen, TLS between tokio-postgres and rustls, Where production findings are kept, Where sessions are kept (the delay before a revocation counts, to weigh). Those "to test when a real case appears" (API versions, Converting a page, Types of PostgreSQL only, Enums in the database, the answer of a sign-up by email) stay open by design; Codegen backend in dev stays blocked until Cranelift is on stable.

#### 11.5.4 The results in the design documents
A Results section in `agent-experience.md`: what the evaluations of 2026-12-02 measured, entry by entry, with what each changed, and the tasks of `tools/agent-eval/tasks/` with the entry each looks at (`tools/agent-eval/entries.md`).

#### 11.5.5 Review
Every entry has a status that says how it was settled, with a link to its measurement; the design documents say what is in place, not what was planned.


## 12. Clean-up

- Check all error codes coherence and potential duplicates
- Identify potential left over temporary ressoruces
- Review the template and example project
- Compose and release notes
- ?