# Changelog

What changed in each version of Balise, newest first, written for the people who build with it and for their agents. A section says what is new, what to change in a project, the new error codes and what is known not to work yet. Read the section of the version you move to; `balise explain <CODE>` explains any error code, and `balise explain api` prints the API of your project's version.

## 0.1.0-beta.1

This version ends the first implementation. Every crate the facade and the CLI depend on is now published, so the optional modules (`orm`, `auth`, `mail`, `http`) can be installed from crates.io for the first time. Balise is still a pre-release: its API can change between versions, and each change is written here.

Install the launcher with `cargo install balise --version '>=0.1.0-alpha'` (without `--version`, cargo skips pre-releases and finds nothing).

### What's new

**Database** (`orm` module, with `postgres` or `sqlite`)
- Models, relations and loading, queries, raw SQL that `balise check` reads against the schema, writes in lazy transactions, constraints, pagination, ids, dates, factories and seeds, and the removal of a resource.
- Migrations: the dev database follows the models, a draft migration is rehearsed on rows, `balise migrate freeze` freezes it, and migrations can run apart from the app.
- Aggregates: `sum`, `avg`, `min` and `max`, also over a calculation of columns.
- `unchanged_since` refuses a save made from an older copy of a row.
- `#[model(public, owned_by = User)]` for rows everyone reads and only their owner writes, and `Order::through(|o| o.shop).owned_by(&user)` for the children of a parent someone owns.
- A model's `#[field(fake = ...)]` gives a factory a value that meets a check over several fields.
- Values that PostgreSQL quotes in the cause of a data exception are replaced by `"***"`.
- Files can be stored and served.
- `balise add postgis` switches the dev database of a PostgreSQL project to the PostGIS image that `Point` and `Polygon` need, checks it, and puts the previous `compose.yaml` and image back if a step fails (`DEV0037` to `DEV0039`).
- `balise test` and the other commands that start the dev database wait, 30 s at most, for a `balise dev stop` that is still removing it (`DEV0040` past that), and `DEV0007` ends with the last lines of Docker's own output.

**Web and front end**
- The routes and types of the app generate a TypeScript client and a React template, with forms whose validation runs in the browser and on the server from the same `Input`.
- `useForm` keeps what a person typed when the server answers `409`, offers `form.conflict` with `keepMine()` and `takeCurrent()`, and reaches the fields of a list as `lines.${index}.product`.
- Server-sent events: typed channels, and a client that opens the new connection before closing the old one when a page's channels change, dropping events it already received.
- `refuse(..., message = ...)` gives a declared rule its own message, in the server, the client and the column's `CHECK`.
- `#[output(from = |row| ...)]` computes a field of an `Output` from its row, and a list view can count and sum a `HasMany`.
- `Map<T>` is a field for objects whose keys are not known.

**Sign-in, mail and other services**
- `auth`: sessions in a cookie kept in the database, CSRF protection, sign-in, ready routes and pages, and `CurrentUser`. Each session lookup is cached in memory for a short time (`session.cache`).
- `mail`: an outbox in the database, SMTP in production, mails captured in dev and in tests.
- `http`: `Http`, a handler parameter that calls another service with Balise's own client, faked in tests. An answer of the other service becomes an error with a `UPS` code (`AppError` accepts `502`, `503` and `504`).
- The settings of `auth`, `mail` and `http` are declared in the new `balise-settings` crate, so the CLI reads them without building the modules.

**Performance**
- Detectors for the usual performance problems, budgets, and `balise audit`, also from a production summary. The audit says when the rules of an untested route's input changed since the last audit.

**The CLI** (commands, which the MCP server offers as tools)
- New: `balise generate`, `add`, `remove`, `rename`, `schema`, `seed`, `test`, `build`, `migrate`, `audit`, `approvals`, `approve`, `fix`, `mails`, `page` and `call`.
- `balise call <METHOD> <path> [--as <user>] [--body '<json>']` calls a route of the running app, shows the mails the request queued, and every answer carries an `X-Request-Id`. The generated `.claude/settings.json` allows it.
- `balise page` acts on a page in a headless browser: `--fill`, `--click`, and `--session` to keep a session across `balise page` and `balise call`.
- `balise explain api --grep <word>` keeps the entries of a section that mention the word. `balise search` also finds the methods the derives write and each option of `#[field(...)]` and `#[input(...)]`.
- The client name of each route is in `balise introspect` and in the fix of `TS2339`.
- `balise check`, `balise test` and the reload of `balise dev` are faster.
- The error codes `CFG0008`, `DEP0003` and `DEP0009` have distinct titles (a test now keeps every title unique).

### Changed in the public API

The projects of `0.1.0-alpha.6` only had the crates of the chain (core, macros, engine, `balise` and the CLI): the modules above did not exist for them, so nearly all of the API is new and nothing was removed.

One signature changed: `PageParams::per_page()` returns `usize`, not `u32`. If your code passed it where a `u32` is expected, convert it (`u32::try_from(page.per_page())`); code that uses it with `.take(...)`, as `.skip(page.offset()).take(page.per_page())` does, needs no change.

Everything else in the API is an addition. `balise search <word>` finds what was added.

### New error codes

169 codes are new, none was removed or renamed. By family: `DB` 46, `CMP` 29, `DEV` 21, `CLI` 14, `DEP` 12, `PERF` 10, `UPS` 8, `AUTH` 6, `RT` 6, `MAIL` 4, `RUN` 4, `WEB` 3, `FILE` 2, `HTTP` 2, `SEC` 1 and `VAL` 1. `balise explain <CODE>` gives the cause, the fix and an explanation of any of them, such as `balise explain DB0049`.

### Known limits

The open entries of [docs/alternatives.md](docs/alternatives.md) that a user meets:
- The front end is React only: `--front vue` and `--front svelte` are refused with `CLI0006`.
- One version of an API at a time: two versions side by side wait for a real case.
- A sign-up by email and a reset request answer `204 No Content`; whether a client needs `202 Accepted` to tell them apart is open.
- The ORM has the types the reference project needs, and enums are stored as text with a `CHECK`: PostgreSQL-only types (full-text search, ranges) and native enums wait for a real case.
- `balise call` signs in without building the app again, and with `--as` an account whose email is not confirmed is signed in, with a note.
- A form that gets a `409` refreshes its row itself; a page that forgot to leaves it stale.
- Calling another service, a service that fails, and calculations inside an aggregate are in place but not yet measured with agents.
- Mails captured in dev, and the way rules and tests are written, were measured with Haiku only.
- The launcher is installed with `cargo install`, so it needs Rust; prebuilt binaries wait for a user who asks for them.

## Earlier versions

The `0.1.0-alpha` versions published only the crates of the chain: `balise-core`, `balise-macros`, `balise-engine`, `balise` (with the `balise` launcher) and `balise-cli`.

- **0.1.0-alpha.1** (2026-10-12): the launcher and `balise new`, which generates a project; `balise dev`, `check`, `routes`, `why` and `config`.
- **0.1.0-alpha.2** and **0.1.0-alpha.3** (2026-10-13): the MCP server, whose tools are the commands; `llms.txt`; the `AGENTS.md` and hooks of a generated project; hallucination traps that answer an invented name with the real one; `balise dev --native`; `.env`; safer Docker runs.
- **0.1.0-alpha.4** to **0.1.0-alpha.6** (2026-10-19): `--detach`, which waits for the app to answer; MCP tools that answer with raw text; documented validation rules; a better dev workflow.
