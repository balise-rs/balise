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
- Loading driven by `Output` (`ShopView::query()`), built when the evaluations show agents forgetting `.with()` or loading too much ([data.md](data.md#loading-driven-by-the-output-experimental))
- With it, over-fetching in dev instrumentation: columns loaded that the `Output` never reads, a finding once a query can load fewer ([data.md](data.md#four-levels))

### 11.4 Features the agent evaluations ask for
What the first evaluations found missing, where agents either stopped or worked around Balise.

#### 11.4.1 Aggregates on queries
Done !

#### 11.4.2 Serve a stored file
`StoredFile` is a model column, with `read()` and `delete()`. A handler returning a `StoredFile` streams it with its stored type, an `ETag` and `Cache-Control: private`, behind the route's guards; the generated client gives the URL of such a route for an `<img src>`. A `StoredFile` is never an `Output` field: its path stays on the server. No `Range` and no download name yet.

#### 11.4.3 The guard of an `all_owners` decision
`check`, `audit` and `approve` show the guards of the route next to each `all_owners` decision, or that it has none; an `all_owners` without a guard is a warning. Its doc says it protects in the app, not in the database.

#### 11.4.4 The generated client from `balise new`
The template holds the generated client of each of its variants (sign-in, example), which a test keeps equal to the generation, so that an agent reads the API a page imports before `check` or `dev` has run.

#### 11.4.5 Rehearse a draft migration on rows
`balise migrate freeze` first fills a temporary database at the last frozen schema with rows made from its `schema.json` (types, nulls, foreign keys), applies the draft in a transaction, and refuses to freeze when a constraint fails, saying which and why.

#### 11.4.6 Render a page headlessly
`balise page <path> --as <user>`, and an MCP tool: the page's text, its console errors and its API calls with their status. A dev-only route signs the browser in as the user; the script `balise dev` adds to pages sends the page's text once the network is idle. The browser is a `browser` service of `compose.yaml`, a headless Chromium image pinned by digest, started on the first use.

### 11.5 Settle the log of alternatives
Close every remaining entry with its measurement and update the design documents accordingly.
- More: [alternatives.md](alternatives.md)