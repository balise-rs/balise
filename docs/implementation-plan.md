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
Build what the generated routes stand on: passwords, the user model, sign-in with its limits, and `balise new` with the modules.
- More: [web.md](web.md#authentication-for-spas)
- Two ways to sign in, chosen by `balise new`: by email, which needs the `mail` module, or by username and password, without mail
- Passwords hashed with Argon2id through `balise::blocking`, hashed again at sign-in when the parameters change
- `#[auth::user]` on the app's `User` model: checks its fields, and gives `User::authenticate(db, identifier, password)`, with the same error and time whether the account exists or not
- Failed sign-ins counted per identifier, not per IP address; a device that signed in before keeps its own count, so that an attack on an account does not lock its owner out
- A first `CurrentUser` for handlers, by id, or `401`
- `balise new`: the modules, `--auth email|username`, the `User` model in `src/users/`

### 8.3b Generated routes and pages
Generate sign-up, email confirmation, sign-in, sign-out, current user and password reset, in `src/auth/`, with their pages when the project has a front end.
- More: [web.md](web.md#authentication-for-spas)
- To handle: sign-up by email that does not reveal existing accounts ([web.md](web.md#open-questions)); by username, a name taken is said, as everywhere
- One-time tokens for confirmation and reset, the app's public URL for their links, and requests for a reset limited per address
- Also: the `auth` part of the generated `AGENTS.md` and `.claude/settings.json`; tests check that every command for agents and every rule is there ([agent-experience.md](agent-experience.md#hooks))

### 8.4 `CurrentUser`
Complete the extractor, for channels too, and `useCurrentUser` on the front end.
- More: [application.md](application.md#parameters)
- `Order::owned_by(&user)` takes a `CurrentUser`, and the `DB0042` case of `mockup/outputs/` (another user's row) is checked end to end
- A parameter declared once on a module for all its routes, `#[guard(AdminUser)]` on `src/admin/`, listed in each route's description as if its handler had it: what middleware would do elsewhere, without a route forgotten ([engine.md](engine.md#no-middleware))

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
- `.with_estimated_total()` on PostgreSQL, suggested for `.with_total()` on a large table ([data.md](data.md#expected-table-size))

### 9.3 Budgets
Add `queries` and `response_size` to `budgets.toml` (which already holds `body_size` and `timeout`), budgets failing tests, and approval for increases.
- More: [agent-experience.md](agent-experience.md#budgets)
- Every test request checks its route's budget; no per-test assertion; raising a budget is a sensitive decision
- Also: `balise approve` and `balise approvals`, with this first type of sensitive decision; `balise explain budgets` ([agent-experience.md](agent-experience.md#sensitive-decisions))
- `balise migrate freeze --breaking` becomes a pending decision under the policy's `breaking_migration`; it is only recorded in the migration so far
- Then the commands for agents that change the project become MCP tools together (`migrate`, `rename`): a sensitive decision is held by the policy, whatever the channel; only the commands that need a person stay out ([agent-experience.md](agent-experience.md#tools))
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
- Also: the descriptions of 7.1 cost about 0.05 s per incremental check in dev builds (+35 % on the web variant with `dev`, nothing without it): try generating less code per field and per route

### 11.2 Runtime benchmark
Build the scripted load benchmark and use it to settle the runtime entries.
- More: [alternatives.md](alternatives.md#how-entries-are-measured)

### 11.3 Agent evaluations on every release
Run the agent tasks headless on every release, on a fresh project, and have an agent read the transcripts; invented names feed the traps. Metrics compared between releases only once runs are numerous enough to mean something.
- More: [agent-experience.md](agent-experience.md#evaluating-the-agent-experience)
- Loading driven by `Output` (`ShopView::query()`), built when the evaluations show agents forgetting `.with()` or loading too much ([data.md](data.md#loading-driven-by-the-output-experimental))

### 11.4 Settle the log of alternatives
Close every remaining entry with its measurement and update the design documents accordingly.
- More: [alternatives.md](alternatives.md)