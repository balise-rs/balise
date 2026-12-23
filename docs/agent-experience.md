# Agent experience

Status: draft. The evaluations and their results exist; the rest describes the target design.

Agents have never seen Balise in their training data: left alone, they will guess its API from other frameworks. Everything in this document exists to replace guessing with looking up, and to turn mistakes into fast, precise feedback. This is the core of the product.

## The loop

1. **Look up**: the agent reads `AGENTS.md`, then queries the project through MCP.
2. **Write**: generators produce the skeleton, the agent fills it in.
3. **Check**: after each change, hooks run `balise check`, which compiles and enriches errors.
4. **Audit**: after each feature, `balise audit` reports performance problems and checks budgets.
5. **Fix**: every error and warning comes with its location and its fix.

## The CLI

`balise` is installed once on the host, before any project exists. Installing it needs Rust (`cargo install`, [environments.md](environments.md#on-the-host)); using it never does: it drives Docker ([environments.md](environments.md)).

### A launcher and a CLI per version

Almost every command depends on the project's Balise version: `explain` reads its error registry, `check` its diagnostics, `generate` its templates. So `balise` is two programs:

- **The launcher**, the `balise` command itself: small and stable. Inside a project, it reads the Balise version in `Cargo.lock` and runs the CLI of that version; outside a project (`balise new`), it uses the latest version, or `--version`. Each version is downloaded once into `~/.balise/versions/<version>/`, checksum verified. Upgrading Balise in a project changes the CLI it gets, and other projects keep theirs: no CLI has to support a range of versions.
- **The versioned CLI**, published with each release of Balise. It holds every command and the MCP server. The project's dev image contains the same version, which `balise dev --inside` uses.

What reads the project itself (routes, models, configuration) is answered by the project's dev build, as subcommands of the app's binary built with `dev`, like `./app config check` already: `./app routes`, `./app why GET /orders/5`. The CLI calls them, so one implementation serves every version. `logs` and `trace` read the dev journal, where the app built by `balise dev` and the supervisor write every event and what routing decided for each request ([environments.md](environments.md#dev-with-docker)): they answer whether the app runs or not, across its restarts.

**One implementation for the CLI and MCP.** Each command is a function that takes typed arguments and returns structured data; it prints nothing itself. Commands are declared in one registry, from which both the CLI's arguments and the MCP tools' schemas are derived. The terminal shows compact text, `--json` the data; an MCP tool answers with the same text as `content`. Every MCP tool is a command of the same name; commands that need a human (`policy`, `approve` in `human` mode) are not MCP tools.

Errors of the CLI itself have codes in the `CLI` area, with their fix and explanation, like every other error. Exit codes: `0` success, `1` a problem found, `2` wrong usage.

| Command | Purpose |
| --- | --- |
| `balise new <name>` | create a project ([below](#balise-new)) |
| `balise dev` | start the dev environment, with reload; `--detach` runs it in the background and returns once the app answers, or says why it does not; `balise dev status` waits for a rebuild the same way, `balise dev stop` stops it; `balise dev stop --volumes` starts over from scratch |
| `balise check` | compile and enrich errors, run TypeScript on the front end, refuse calls to the API by hand; `--ci` checks everything, the release configuration included |
| `balise test` | start the test database, then run `cargo test` with its arguments: each `#[balise::test]` gets a database of its own; answers with how many ran and each test that failed, with its panic; then the [front-end tests](web.md#front-end-tests) (`--only front` or `back` runs one side) |
| `balise run [<name> [args]]` | run a command of the app, `#[balise::command]`, on the dev database, in the dev container on PostgreSQL; without a name, list them. As a tool, it answers `exit_code`, `stdout` and `stderr`, and cannot answer a question |
| `balise seed <name>` | empty the dev database and load a dataset of `src/seeds/` |
| `balise remove resource <name>` | remove a resource: its folder, its `mod` line, its marked blocks and its tables |
| `balise add module <name>` | turn on `mail`, `http`, `jobs` or `auth` (`--from` for `mail`): its feature, its settings, its allowed commands, its tables and its blocks of `AGENTS.md` |
| `balise remove module <name>` | turn off `mail`, `http`, `jobs` or `auth`: its feature, its settings, its allowed commands, its tables and its blocks of `AGENTS.md` |
| `balise logs` | recent events of the app in dev and of `balise dev`, with the errors its pages threw in the browser, filtered by level, code, request, job and period |
| `balise approve` | review and decide pending sensitive decisions ([Sensitive decisions](#sensitive-decisions)) |
| `balise approvals` | list past decisions, filtered by author and date |
| `balise fix [<code>]` | apply the safe fixes of the findings: an index a query needs, with the migration; an estimated total on a large table |
| `balise build` | for production, with Docker, as `build.output` says: the image, the binary alone, static, with the front end inside; or that binary only, in `target/balise/`. Refuses a project with errors or a draft migration |
| `balise policy preset <preset>` | choose who decides sensitive decisions, for all types at once; needs a terminal |
| `balise policy set <type> human\|agent` | change who decides one type of sensitive decision; needs a terminal |
| `balise audit` | run the tests with the instrumentation of dev and report what their requests did, ranked by impact; `--scale` runs them again on filled tables ([Audit report](#audit-report)) |
| `balise explain <CODE>` | explain an error code, Balise's or Rust's (`E0308`, explained by rustc); `balise explain api` lists Balise's API by section, `balise explain api <section>` prints one whole, `balise explain config` lists every setting and its default, `balise explain budgets` how default budgets are chosen |
| `balise search <name>` | find a name in Balise's API, or what to write instead of a name from another framework |
| `balise introspect` | the project map: each route with its input, status and output, each model, and each page of the front end with the routes it calls, by resource; `--resource orders` for the details of one; served from the last build that succeeded while the code does not compile |
| `balise routes` | list routes and handlers |
| `balise why <METHOD> <path>` | explain a `404` or `405` |
| `balise trace <request_id>` | what happened to a request in dev: its route, parameters, limits and events |
| `balise generate resource <name>` | generate a resource to fill in; models and routes later |
| `balise add npm\|crate <package>` | add a dependency once checked: its name against the most used ones, the newest version 7 days old, no install script, no known advisory; installed in the dev container ([web.md](web.md#dependency-security)) |
| `balise add postgis` | switch the dev database of a PostgreSQL project to the PostGIS image that `Point` and `Polygon` need, check it, and restore the previous state if a step fails ([data.md](data.md)) |
| `balise migrate …` | regenerate the draft, `freeze` it, apply migrations; never interactive ([data.md](data.md#draft-migrations)) |
| `balise config check --env <env>` | validate configuration without starting the app |
| `balise mcp` | MCP server for agents (stdio) |

### `balise new`

**Interactive or not.** In a terminal, `balise new` asks only the questions whose flag is missing: without flags, it asks everything. Out of a terminal (an agent's shell, CI), or when the environment shows an agent (`CLAUDECODE`, `CI`), or with `--no-input`, it asks nothing: a missing required flag is an error with a code, which gives the complete command to run again.

The questions, in order:

1. modules: all (`orm`, `auth`, `mail`, and those to come), none, or one by one;
2. database: PostgreSQL or SQLite, when `orm` is chosen;
3. front end: React, or none;
4. how users sign in, with `auth` and `mail`: by email or by username (by username, the `mail` module is left out; without `mail`, by username);
5. the example resource: yes by default;
6. the policy for sensitive decisions: `autonomous`, `strict` or `full-auto`, each explained in one line ([Sensitive decisions](#sensitive-decisions)).

A summary is confirmed, then `balise new` prints the equivalent command with flags, to create the same project again.

| Flag | Without a terminal |
| --- | --- |
| `--front <framework>` or `--no-front` | required, exactly one of the two; `react` today, Vue and Svelte later |
| `--no-orm`, `--no-auth`, `--no-mail` | every module by default; `--minimal` refuses them all; `auth` needs `orm`, which `--no-orm` leaves out with it |
| `--auth email\|username` | `email` with the `mail` module, `username` without; `--auth username` leaves `mail` out; `email` is an error with `--no-mail` |
| `--db postgres\|sqlite\|postgis` | `postgres` by default; `postgis` is PostgreSQL with the PostGIS image, required for `Point` and `Polygon`; an error with `--no-orm` |
| `--no-example` | the example resource by default |

**The policy is never chosen by a flag.** It says what the agent may decide alone, so an agent must not choose it at creation. In a terminal, the question is asked; otherwise the policy is `strict`, and `balise new` ends by asking the agent to have the user choose, in their terminal: `balise policy preset autonomous`.

**Defaults are announced.** Without a terminal, `balise new` lists the defaults it applied, each with how to change it: recreating the project costs nothing yet, and the example resource can be removed later with `balise remove resource`.

```
Created shop/ (Balise 0.4.2)

Defaults applied:
  modules   orm, auth, mail, jobs, http change it: --no-orm, --no-auth or --no-mail; remove http or jobs later: balise remove module http|jobs
  database  postgres                    change it: --db sqlite or --db postgis (geographic data), or --no-orm
  sign-in   email                       change it: --auth username
  example   orders                      remove it later: balise remove resource orders

Recreate with other choices (nothing to lose yet):
  rm -r shop && balise new shop --front react --no-mail

Policy: strict (every sensitive decision waits for the user).
Ask the user to choose how much you decide alone, in their terminal:
  balise policy preset autonomous   (recommended)
```

**What it writes.** The project comes from a reference template kept in the repository, a real project compiled in CI. Most files are copied as they are (the example resource, front-end pages, configuration files); a few are assembled from the choices (`Cargo.toml`, the `mod` lines of `main.rs`, `compose.yaml`, the module sections of `AGENTS.md`, `.balise/policy.toml`, and the user model of the way users sign in). The draft migration creates the tables of the choices, assembled from those of each part (the example, the users, each module's), which tests keep equal to their models. One `Cargo.lock` and one `pnpm-lock.yaml`, produced in CI with every module enabled, are copied whatever the choices: cargo and pnpm drop what a project does not use at its first build, and versions stay pinned. The lockfile also tells the launcher the project's version before its first build. `cargo test` (so CI) runs `balise new` in `crates/balise-cli/tests/project.rs` with SQLite, without a front end and without auth and mail unless a test asks for them, with `--minimal`, with sign-in by email or by username, with and without the example, and with React; it builds or checks several of them, the six variants of the example and sign-in also against the generated client. The React front end is built only with `just test-frontend`, and `balise build` and its image with `just test-build`, neither of which CI runs.

The example resource adapts: with `orm`, a resource stored in the database; without it, a route and a page, and storage is left to the agent.

### Prerequisites at `balise new`

`balise new` checks that git and Docker are installed, and that the Docker daemon is running.

- **git present**: the project is initialized as a repository, with a generated `.gitignore`. Nothing is committed: the first commit is the user's.
- **Something missing**: `balise new` says so and keeps going. Neither is needed to create the project; Docker is needed later, for `balise dev`.
- For each missing tool, Balise prints two ready-to-paste prompts, adapted to the detected operating system, and saves them in `.balise/prompts/`:
  - one asking the agent how to install the tool on this system;
  - one asking the agent for a short tutorial: what the tool is, why Balise uses it, and the few commands worth knowing.

The user does not need to know what git or Docker are to get started: the agent becomes their guide.

## MCP

### Transport

The agent is configured with one command, whatever the setup:

```json
{
  "mcpServers": {
    "balise": {
      "command": "sh",
      "args": [
        "-c",
        "b=\"$HOME/.cargo/bin\"; [ -n \"$CARGO_HOME\" ] && b=\"$CARGO_HOME/bin\"; [ -n \"$PATH\" ] && PATH=\"$PATH:$b\" || PATH=\"$b\"; export PATH; exec balise mcp"
      ]
    }
  }
}
```

The `sh -c` wrapper appends Cargo's `bin` directory (`$CARGO_HOME/bin`, else `$HOME/.cargo/bin`) after `PATH` before `exec balise mcp`, so sessions started without sourcing shell startup files (worktree sessions, GUI clients, minimal non-login shells) still start the server and find `cargo`, `rustc` and `rustfmt`. Existing `PATH` entries stay first (preserving Homebrew, Nix, `/usr/local/bin` and `just eval` overrides), and `.mcp.json` stays portable across machines.

`balise mcp` speaks stdio to the agent (JSON-RPC, one message per line) and serves each tool itself, by running the command of the same name: what reads the project goes through its dev build or the dev journal, as the command does, in Docker or native. Nothing needs the dev server to run, `mails` included: the mails the app sends in dev are captured in the dev journal. The dev server may later also expose MCP over HTTP for agents that support it.

`balise new` writes `.mcp.json` for the agents that read it, and `.claude/settings.json` enables that server and allows its tools, which only read.

### Tools

The tools are the commands for agents, under the same names, with their arguments and options as parameters (`why(method: "GET", path: "/api/orders/5")`); options for a person or a hook (`check --hook`) are not parameters. A tool that changes the project says so (`readOnlyHint: false`), and a sensitive decision is held by the policy whatever the channel: a `migrate` frozen `--breaking` waits for its approval as it does from a terminal. Only what needs a person (`policy`, `approve` in a terminal), and `new`, stay out; `dev` is a tool of the actions that end, `start` in the background, `status` and `stop`, never the app run in front. Each one answers as its command: its failures are tool errors with the same code, fix and `more` line.

| Tool | Writes | MVP |
| --- | --- | --- |
| `introspect` | no | yes |
| `search` | no | yes |
| `explain` | no | yes |
| `check` | no | yes |
| `run` (a command of the app, with its words as `arguments`) | yes | yes |
| `routes`, `why`, `trace`, `config` (`config check`) | no | yes |
| `logs` (recent events, filterable by code, level, job and period) | no | yes |
| `mails` (emails captured in dev, with their links) | no | yes |
| `jobs` (the job queue of the dev database, a job waiting for a retry shown as `retrying`; `retry` puts a job given up back) | yes (`retry`) | yes |
| `approvals` (the decisions taken) | no | yes |
| `audit` | no | yes |
| `fix` | yes | yes |
| `build` | yes: an image, and `target/balise/` | yes |
| `approve` (a sensitive decision, in `agent` mode) | yes | yes |
| `migrate`, `rename`, `generate`, `remove`, `add`, `seed`, `test` | yes, after the client's confirmation | yes |

Each tool is served by what it really needs, so the agent keeps its tools when the code does not compile:

| Tool | Served by | Without a successful build |
| --- | --- | --- |
| `search`, `explain` | the CLI of the project's Balise version, with its index and registry | yes |
| `check` | the CLI | yes |
| `routes`, `why`, `config` | the project's dev build | no: `DEV0009` says to run `check` |
| `introspect` | the project's dev build; the map of the last build that succeeded, kept in `.balise/dev/` | yes, with a `stale_since` field and a line saying the code does not compile |
| `logs`, `trace` | the dev journal, a file in the project | yes, with what the app logged while it ran |
| `mails` | the dev journal, a file in the project | yes, with what the app sent while it ran |
| `jobs` | the project's dev build, which reads the dev database | no: `DEV0009` says to run `check` |

The index of `search` is embedded in the CLI: since the launcher runs the CLI of the project's Balise version, the index is always that version's, with nothing to download.

Every tool answers with compact text written for a model, as `content`, and nothing as `structuredContent`: an agent gives the model the data when it is there (Claude Code does), and text is 1.5 to 2 times smaller than the same data in JSON. A program runs the command with `--json`.

- **`introspect` has two levels.** Without argument, one line per route, with its input, status and output (`POST /api/orders  CreateOrder  → 201 OrderView`), and one line per model, about 2,000 tokens for a project of 50 routes; beyond about 3,000 tokens, one line per resource (`orders: 6 routes, model Order`). Its first line names the modules built in; what they add for the agent comes with them (the `mails` tool, the `/__balise/mails` page). With `resource`, the details of one resource: each route's parameters, responses, and errors with what raises them, its limits with their origin (the configuration, its files, its attribute, `budgets.toml`), its types with their fields and rules, its model with its owner, its tests; its front-end pages come with the front end. The errors of `Db`, the same on every route, are said once. Every item points to a file and a line.
- **One description of the app.** The derives and the route attributes describe the types of the API and each route from the types the compiler resolves, never from the text of a signature, and the dev build serves it (`describe`); `introspect` reads it, and so does the generated client. A route's errors are those of its parameters (`Path`, `Body`, `Db`…) and the variants of an `AppError` its handler's body names (`OrderError::Cancelled`), at their line. What the macros write for it is dropped from any build without `dev`, unparsed.
- **`explain` takes a code or a topic**, as `balise explain` does: `explain(code: "DB0042")`, `explain(code: "budgets")`. Topics cover what an error code does not: pagination, responses, writes, budgets, configuration. They live in the same registry as codes, one file per topic.
- **`search` answers invented names**: it says the name does not exist in Balise, which framework it comes from, and what to write instead, with an example. A search with no result says so, and suggests related names.

`search` searches an index generated from the facade's source: every public name and every public method of its types, with its signature and doc (`crates/balise-cli/src/api.json`, which a test keeps equal to the source). It also knows the names agents commonly invent (the hallucination traps) and maps them to the right API, and the words people use for a name (`#[doc(alias)]`: `upload` finds `File`). A name is found as code writes it (`#[derive(Input)]`, `balise::spawn()`); otherwise the names whose doc has a word that starts alike (`paginate` finds `PageParams`), then the settings and error codes about it.

### Prompts

Guided recipes, such as "add a CRUD resource" or "fix all audit warnings", which chain generators, `check` and `audit`.

## Docs for models

- **`AGENTS.md`**, generated in every project: conventions, commands, the working loop, the API in brief, the rule to debug through Balise and never inside dependencies, and the project's enabled modules. Short enough to stay in context. It names only what exists in the project's version: a test requires every command for agents and every rule of `clippy.toml` ([Hooks](#hooks)).
- **`balise explain api`** (the `explain` tool with `api`): the public API of the project's version in eight sections, `http` (routes, what they read and answer, errors, pages), `realtime` (channels and their sources), `files` (`File`, `StoredFile`), `app` (state, time, sessions, mails, logs), `tasks` (`spawn`, `blocking`, `sleep`, `Shared`, startup functions), `data` (models, the database, relations, owners), `query` and `test`, and `frameworks`. Without a section, each name with the first sentence of its doc, a type with the names of its methods; `balise explain api <section>` prints one section whole, each name and method with its signature, how it is reached and its doc; `balise explain api frameworks` the names agents bring from other frameworks, with what to write instead, a section of its own so that the list stays under the limit below; `all` the whole. Each name's section is declared in the facade by the `// Section: <name>.` line above it: the index refuses a name without one, and a test keeps the list and each section under 20 KB, the size of a tool's answer, splitting a section that grows past it. Read the list once before writing code; `search` then checks one name. It comes from the index embedded in the CLI, so it always matches the project's version, with no file in the project to keep up to date.
- **`llms.txt`**, at the root of Balise's repository, for a model that reads about Balise outside a project: the same API, the settings, the error codes on one line each, and the commands. A test renders it from the same index, so it cannot drift from the source.
- **Error explanations**: read from the error registry by `balise explain` and MCP ([errors-and-logs.md](errors-and-logs.md#codes)).

Docs are generated, never written by hand, so they cannot drift from the code.

## Hooks

Agents run `cargo check` by habit, not `balise check`. `balise new` therefore installs a hook for Claude Code, so feedback does not depend on the agent remembering, and writes the working loop in `AGENTS.md`, which Cursor, Codex and other agents read; `CLAUDE.md` only imports it.

The hook is a plain project file, versioned with the code (`.claude/settings.json`). At the end of a task (`Stop`), it runs `balise audit --hook` through the same `PATH` preamble as `.mcp.json` (appending `$CARGO_HOME/bin` or `$HOME/.cargo/bin` after `PATH` before `exec balise audit --hook`, so it works in sessions whose `PATH` lacks `~/.cargo/bin`): in this mode the CLI reads the hook's JSON on standard input and checks the project as `balise check` does; when the check finds nothing, it runs the audit, the tests in audit mode without `--scale`. When problems are left, it writes them in short on standard error with exit code `2`, which keeps the agent working on them. It blocks once: when the agent continues because of it (`stop_hook_active`), it lets it finish, so that it never loops on what it cannot fix. When the check itself cannot run (no Rust and no Docker, cargo failing), it exits with `1`: the user sees why, the agent is not blocked. The tests run at each end of task: the hook's timeout is 15 minutes. The same file allows the read-only commands (`check`, `audit`, `routes`, `why`, `trace`, `logs`, `explain`, `approvals`, `dev status`, `config check`, and with the `mail` module `mails`) without asking, `fix`, which applies safe fixes only, and `approve` and `migrate freeze --breaking`, which the policy holds whatever runs them; it denies editing `.balise/policy.toml`, `.balise/approvals.toml` and `perf-baseline.toml` and, with a front end, the generated client in `frontend/src/balise/`.

Checks run at two levels:

| When | What runs | Effect |
| --- | --- | --- |
| end of task (`audit --hook`) | `balise check`, with schema drift and the sensitive decisions pending in `agent` mode; once it finds nothing, the tests in audit mode and the runtime errors seen in dev | blocks once on what the agent can fix: an error or a warning of the check, a test that fails, a warning of the audit, an error seen in dev; and once, until it runs, when TypeScript could not check the front end, to start the app |
| CI (`check --ci`) | everything, plus formatting, the release build and decisions pending in `human` mode | fails |

No hook runs after each edit: even incremental, a compilation takes seconds, and the agent would wait at every file of a change; what can be checked in a few milliseconds (the syntax of the edited file) is not where agents make mistakes. `AGENTS.md` asks for `balise check` after each coherent change instead. Whether a check after each edit is worth it is measured in the [log of alternatives](alternatives.md).

`AGENTS.md` only names what works in the project's version. Tests keep it so: it names only commands that exist, every command meant for agents, and every rule of `clippy.toml`; each step that adds a command or a module adds its part.

## Sensitive decisions

Some changes are decisions, not fixes: they trade a guarantee for something else. One list:

| Type | Example |
| --- | --- |
| `budget` | raising a value in `budgets.toml` |
| `accept` | `.accept(PERF0007, reason)` on a finding |
| `unbounded` | `.unbounded(reason)` on a query |
| `all_owners` | `Order::all_owners(reason)` on an owned model |
| `raw_unscoped` | raw SQL on an owned table |
| `breaking_migration` | `balise migrate freeze --breaking` |
| `dependency` | a new Cargo or npm dependency |

**Who decides** is set per type in `.balise/policy.toml`: `human` or `agent`, `human` by default. The file changes only through `balise policy preset <preset>` and `balise policy set <type> human|agent`, which need a terminal; the agent is not allowed to write it, and the file is versioned, so any change of policy shows in the diff. Three presets:

- `autonomous` (recommended): `agent` for technical decisions, `human` for `all_owners`, `raw_unscoped` and `breaking_migration`;
- `strict`: `human` for everything; the policy of a project created without a terminal, until the user chooses;
- `full-auto`: `agent` for everything; choosing it says once what it means for security.

Every type is found: a budget of `budgets.toml` above its route's default; a migration frozen with `--breaking`; a finding a query accepts, `.accept(PERF0007, reason)`, which comes back when its table's declared size grows tenfold ([data.md](data.md#keeping-the-signal-clean)); an escape hatch of `src/` outside tests and datasets, `.unbounded(reason)`, `all_owners(reason)` or `raw_unscoped(reason)`, read as `balise audit` lists them, decided for its function and its reason, so that moving it needs no new decision and another reason does, and an `all_owners` for whether its route has a guard too ([data.md](data.md#ownership)), reported as `DEV0022` while it has none; and a crate or an npm package the template does not have, decided once for its name. Each pending decision has an id, `orders::list.queries`, `migration.0004_drop_note`, `support::every_order.all_owners` or `dependency.crate.base64`; `balise check` reports it as `DEV0019`, and `balise approve` without an id lists them with who decides each.

**In `human` mode**, `balise check` says the pending decisions in a note, and the hook says each one once to the agent, which tells the user: it blocks that once, then lets the agent finish. The user runs `balise approve` in a terminal, which shows each decision with its context, one by one or all at once (`--all`).

**In `agent` mode**, deciding stays a separate act: the `approve` MCP tool, or `balise approve <id> --reason …` without a terminal (`--agent` in one), the reason required. `balise check` reports the decision as a warning, so the end-of-task hook blocks with "decide with a reason, or change the code". The decision can be given to a reviewing agent, in a fresh context. An agent approving a type the policy gives to the user gets `CLI0021`.

**Every decision is recorded** in `.balise/approvals.toml`, which only `balise approve` writes: id, type, value, reason, author (`human:<name>` or `agent`) and date. The value covers the content, not the line: moving a budget in its file needs no new decision. A budget approved at a value covers any value up to it, so lowering it stays free; a breaking migration is approved for its content. `balise approvals --by agent --since …` reviews decisions afterwards. `balise check --ci` fails while a decision is pending.

These guard rails stop a shortcut, not a deliberate bypass: an agent could still edit files it should not. The real control is reviewing the diff.

## Generators

- `balise generate resource shops` creates the folder, with its routes (list by page, get, create, update, delete), inputs and outputs, model and tests, built like the example: a model `Shop` with a `name`, `CreateShop`, `UpdateShop`, `ShopView`. Outside the folder: its `mod` line in `main.rs`, in the order `cargo fmt` keeps, its rows in the dev dataset, and with a React front end, its pages (list, detail, form), their routes and a link on the home page. Its table goes into the draft migration at the next build or `balise migrate`, as for any model. Its model has an index on `(created_at, id)`, which its list sorts on, and its tests read a list page after page. In an app with users, it says whose rows it holds: `--owned`, each user's, read with `owned_by(&user)` and given to the dev user in the dataset, or `--public`, rows everyone reads and a signed-in user writes;  `--public --owner`, rows everyone reads that only the user who wrote each changes; without either, it asks. Without users, its rows are everyone's.
- The name is the plural, the folder, the paths and the table; the model is its singular, `order_lines` gives `OrderLine`, or `--model Person` when the plural is not formed with `s`, `es` or `ies` (`CLI0018`), its table then set with `#[model(table = "people")]`. A name that is not lowercase letters and `_`, or a word Rust keeps, is refused (`CLI0016`), and so is a resource or a type that is already there (`CLI0017`). Without the `orm` module, a resource has no model: a route that lists, its output and its test.
- Outside the resource's folder, the generator writes above lines the template leaves for it, `// balise:generate rows` in the dataset, `{/* balise:generate routes */}` and `{/* balise:generate guarded routes */}` among the routes: it never guesses where code goes. When one of them is gone, nothing is written, and the error names the file and the line (`CLI0019`). Its Rust files are formatted with `rustfmt`, on the machine or in the dev container, so that they are as `cargo fmt` writes them whatever the length of their names.
- `balise remove resource orders` undoes it: the back-end and front-end folders, the `mod` line, the blocks of the seeds and pages marked for it, and its tables, by rewriting the draft migration ([data.md](data.md#draft-migrations)). It reads the tables from the app before removing the code. Code outside the resource and its marks that still uses it refuses the removal, with each use (`CLI0015`). A module declared without its folder is reported by `balise check` with the exact fix, and a folder without its declaration too (`CMP0020`).
- `balise remove module mail` undoes the by-hand recipe of `AGENTS.md` for a module (#69): the feature of the manifest, its tables of `balise.toml`, the commands it allows, its tables by rewriting the draft migration (`balise_*` tables drop without a breaking change, #93), and the blocks of `AGENTS.md` between `<!-- balise:module <name> -->` marks. Code that uses the module's API refuses it, with each use (`CLI0029`); the command never edits code. `balise check` reports a leftover `[mail]` as `CFG0001`, with `balise add module mail` or `balise remove module mail` as the fix. `balise add module <name>` (#151) is its exact inverse: it turns on `mail`, `http`, `jobs` or `auth`, adds the feature, the `[mail]` table (with `--from`, asked in a terminal, or commented out non-interactively with a note), the allowed commands, the module's tables in the draft migration from the template snapshots, and the rendered `AGENTS.md` blocks; it never scaffolds application code.
- To remove reliably without parsing TypeScript or Rust, generators wrap what they add outside the resource's folders in markers, `// balise:orders` … `// /balise:orders` in Rust, and in TSX:

  ```tsx
  {/* balise:orders */}
  <Route path="/orders" element={<OrderList />} />
  {/* /balise:orders */}
  ```

  `remove` deletes the marked blocks and both folders, and rewrites the draft migration; `balise check` is the next step. A mark without its other half is reported with its file and line, never guessed, and nothing is removed (`CLI0020`). `remove` refuses when another resource depends on this one. `generate` then `remove` leaves every file as it was.
- The example resource of a new project doubles as a tutorial: removing it is the first use of `balise remove`. When the resource removed is the last one, Balise suggests the next step, `balise generate resource <name>`.
- Generated code follows every convention and compiles as is. Generators write the `pub` that models, inputs and outputs need to be used from the handlers.
- The agent fills in the generated skeleton rather than writing structure from memory.

## Guided optimization

Agents ship code that works, rarely code that performs. Balise makes optimization a step of every feature.

### Detection

| Level | What it catches |
| --- | --- |
| Compile time | checks in Balise macros (unbounded query, implicit relation loading), Clippy lints as errors |
| Runtime, in dev | N+1 queries, slow queries with their plan, missing index, oversized response, missing pagination, task holding the event loop over 10 ms |
| `balise audit` | runs the tests with the instrumentation of dev, and at scale, and produces a report |

Each finding is a `PERF` event with its location and expected fix ([errors-and-logs.md](errors-and-logs.md)).

### Budgets

- Every route has a default budget, deduced from its shape: its HTTP method and what its return type answers (an item, a list, no body). Queries: 10 to read, 20 to write. Response size: 256 KB for an item, 1 MB for a list, nothing without a body. Body size and timeout: the configuration's, plus its files. Defaults live in Balise, not in the project, so improving them reaches every project. `balise explain budgets` says them.
- `budgets.toml` holds only overrides, one entry per handler (`orders::list`), so changing the API prefix does not touch them.
- `balise routes` and the `introspect` MCP tool show each route's effective budget, and whether it is a default or an override. In dev, the summary of a request says a budget it went past: `with 14 queries, budget 10`, `a response of 1.4 MB, budget 1 MB`.
- `body_size` and `timeout` are the budgets enforced at runtime: a larger body answers `413` (`HTTP0011`), a longer request `503` (`HTTP0013`) or `408` (`HTTP0012`). `budgets.toml` is embedded in the binary, so a deployment cannot leave it behind; it is required, even with only comments, so that cargo notices every change. An entry naming no handler (`CFG0009`) or an unknown budget (`CFG0010`) stops the startup.
- Only deterministic budgets fail tests. Latency varies between machines, so it is reported in the audit, never enforced: a flaky test teaches an agent to retry, not to fix.
- Every request made in a test checks its route's budget automatically, queries and response size, and fails past it (`PERF0010`). There is no per-test assertion: budgets live only in `budgets.toml`. Lowering a value is free; raising one is a [sensitive decision](#sensitive-decisions), so an agent cannot raise the limit to make a test pass. With the few rows of a test, a loop over three rows stays under a budget: the N+1 detection of dev finds it.

### Audit report

**The scenarios are the tests.** They already call the routes with consistent data and the right signed-in user; no other description of a scenario is written. `balise audit` runs them with `cargo test --features dev`: the instrumentation of dev watches each request (N+1, duplicates, writes in a loop, `EXPLAIN`, a transaction held open), and each test writes what its requests did in a journal of the run, `.balise/dev/audit/`: its route, its queries, the size of its response, its time, its findings with their line, and how each test ended. A project with few tests gets a thin audit, and the report says so: it lists the routes no test calls. The tests draw their fake values from the seed `1` (`BALISE_SEED=1`), so that two audits of the same code report the same; `BALISE_SEED=… balise audit` draws others, and a test that depends on a value sets it (`.set(|o| o.quantity = 3)`), as it does for `cargo test`.

The report, in the terminal, as JSON (`--json`) and through the `audit` MCP tool:

- the tests that fail, with the first line of their failure; one that fails on a budget is said by its finding;
- the [front-end tests](web.md#front-end-tests) that fail, or why they could not run (`front end not tested`);
- findings ranked by impact, each with its code, route, location, measured value, budget and fix: errors first (a budget gone past, `PERF0010`), then warnings (`PERF0001`, `PERF0003`, `PERF0004`, `PERF0006`), then information (`PERF0005`), each by the number of requests that showed it, then the time its queries took. During an audit, every occurrence of a finding is counted, not only the first of the process. A finding raised by a task is filed under `a task`, not under the route that started it, so one task started by two routes is one finding;
- each route the tests call: its requests, its most queries, its largest response, its median time, as information. Latency is never a failure;
- the runtime errors and `PERF` warnings seen in dev since the last audit, grouped by code and location with a count, so that the end-of-task hook shows them without the agent looking for them;
- the escape hatches of the code, read in `src/` outside tests and datasets: `.unbounded(reason)`, `all_owners(reason)`, `raw_unscoped(reason)`, `.independent()` and raw SQL, each with its line and reason, and each `all_owners` with the guards of its route;
- the routes no test calls, and among them each whose input has other rules than at the last audit (`! rules of `UpdateOrder` changed (`quantity`, `note`); no test calls `orders::update``), said once: the rules of each input are kept in `.balise/dev/audit/rules.json` by the audit that read them, never by the end-of-task hook, and a first audit, a fresh clone or a new input says nothing;
- what changed since the last audit, kept in `.balise/dev/audit/last.json`: the findings fixed, the new ones, and each route whose queries changed, or whose time changed twice over (`orders::list: 21 → 2 queries, 38 ms → 6 ms`), so that the agent sees whether its fix helped.

The audit fails, exit code `1`, on a test that fails, of either side, or a budget gone past; warnings do not fail it, the hook blocks on them.

**At scale**, `balise audit --scale` runs the tests a second time on a template whose tables are filled to their declared size, or to `--rows` (10,000 by default) for a table that declares none ([data.md](data.md#data-at-scale)). A test's requests are compared in order with the first run: a request that runs more queries on the filled tables runs one per row somewhere, an N+1 the few rows of a test hide (`PERF0011`). Findings that appear only on the filled tables are marked "at scale"; each route says its queries and time at scale. Tests fail there, since they count on the rows they create: the report counts them, and does not fail on them.

## Production feedback

Production reports ([errors-and-logs.md](errors-and-logs.md#production-findings)) bring real data back to where the agent works.

- `balise audit --from-prod report.json` imports a report, without running the tests. It shows:
  - the findings nobody handled, errors first, then the most frequent, each with its id, its counts, where it was last seen, and its fix;
  - the tables that hold at least ten times what their model declares, or 10,000 rows without a declaration, with the `expected_rows` to give the model, rounded up (`2.3M` rows: `"3M"`): the real sizes come back into the code, which `balise check` and `balise audit --scale` read;
  - the indexes never used, once the statistics are a week old, and those likely missing;
  - the most expensive queries, with the models of the tables they name.
- A finding is known by its id: its code, its handler and its file, never its line, `RUN0006.orders::get@src/orders/mod.rs`. Code that moves keeps its findings; two in the same function and file are one.
- What the agent did of a finding is recorded in `.balise/prod-findings.toml`, versioned with the code:
  - `balise audit --fixed <id>`, once the fix is in the code, records the commit: the next import shows the finding again only when a version that has the fix still meets it (git compares the report's commit with the fix's; without one, any later occurrence counts). Seen since by a version without the fix, it is counted as not deployed yet.
  - `balise audit --accept <id> --reason "…"`, for a finding right as it is: a sensitive decision of the `accept` type, `prod.<id>`, approved by whom `.balise/policy.toml` says, with `balise approve`, as a finding a query accepts.
- The report itself stays on the machine, in `.balise/dev/prod/`: its settings and examples come from production.
- The agent cannot read production itself: it asks the user to run `./app report` and share the file.

`AGENTS.md` describes this, and Balise reminds the agent at key moments, once a project reached production (built by `balise build`, or with a report imported):

- when `balise audit` runs and no report was imported in the last 30 days;
- when the agent works on performance: a `PERF` finding of `balise check` or `balise audit`, `balise trace` on a request over its budget, `balise explain PERF…`;
- when `balise check` finds models without `expected_rows`;
- after `balise build`, when a new version is about to reach production.

Each reminder is one line, with the exact command to give the user, and is said once until the next import; the first three only without a report of the last 30 days.

## Evaluating the agent experience

The agent experience is observed on real runs, not assumed. The evaluation is qualitative: a few runs give no meaningful numbers, and Balise changes faster than a baseline would stay valid.

- Real tasks ("add a paginated list of products", "add an image upload", "add a /stats endpoint like with Axum") run on a fresh project, with a strong and a weaker model, and one long session to see whether habits come back as the context grows or after a compaction.
- Each transcript is read by an agent, next to the code produced and the dev journal: a script would count commands, but would not see a status announced without being checked, or why an error happened.
- What the reading looks for: invented names, which feed the hallucination traps and the `search` index; habits from other frameworks (`cargo check`, `serde`, `Json`, `tokio::spawn`); waiting loops; what is claimed without being verified on the running app; and friction in Balise's own messages.
- Each finding becomes a fix in Balise, its doc or the example, recorded in [decisions.md](decisions.md).

**How it runs.** `just eval` (`tools/agent-eval`) runs each task of `tools/agent-eval/tasks/` with each model, Opus and Haiku by default (a long session with Haiku only, unless `--long`: with Opus, it cost most of an evaluation), on a project `balise new` just made, from the local checkout or, with `--version`, from crates.io; `just publish` recommends it for the version it published, and never starts it. Each prompt is `claude -p` in the project, with the project's `CLAUDE.md`, `.claude/settings.json` and `.mcp.json` and none of the settings of the person who runs it; what the settings do not allow, the tool allows a short list of (editing the project, cargo, curl, reading around), anything else refused without asking rather than `--dangerously-skip-permissions`; a budget and a time per prompt. A task is a file: what it looks for, for the reader, then its prompts, one session. What a run leaves: its transcript condensed, the diff, `balise check` and `balise test` after it, the dev journal; then an agent reads each run and writes its findings, and the findings of every run in one summary. The runs go to `~/.local/share/balise-evals/`: out of any repository, so that the agent reads no `CLAUDE.md` but the project's. What they measured is in [Results](#results).

## Results

### The evaluation of 2026-12-02

22 runs: 11 tasks, each with Haiku and with Opus, at commit `d364ff7`, run on 2026-12-01 and read on 2026-12-02. It cost 35.84 USD (Haiku 3.94, Opus 31.90). The summaries stay in `~/.local/share/balise-evals/`, out of the repository.

What it showed beyond the entries:

- Haiku read one refused compound command as "the shell is off" and stopped or left its tests unrun; Opus read it as "curl is blocked" and gave up live checks. Routes were almost never called live.
- Neither followed a captured mail in dev, nor saw a realtime event arrive.
- Opus invented more names (`Fake::build`, `Error::msg`, `Duration::hours`, options of MCP tools); Haiku deleted failing tests where Opus isolated the cause.
- Both tripped on the same traps of Balise: the channel test (`DB0021`), `CMP0035` then `DB0023`, braces in an `AppError` fix, a factory filling an `Option<StoredFile>`.

Each entry the runs touched has a status in the [log of alternatives](alternatives.md). Its rows have no anchors, so each link below goes to the section of the table that holds the entry. Counts are runs that held, had a problem, or were unclear (H / P / U). Issues (#) are those of the repository.

| Entry | Runs | H / P / U | What was seen | What it changed |
| --- | --- | --- | --- | --- |
| [Handler execution](alternatives.md#engine) | 1 | 1 / 0 / 0 | The lock guard was scoped before the `.await`; no run held an `Rc` or a guard across one | Nothing |
| [Protection against cross-site requests](alternatives.md#engine) | 3 | 1 / 0 / 2 | A server client went through as designed; no agent said why | AGENTS.md says what is refused and what goes through |
| [Mails captured in dev](alternatives.md#engine) | 5 | 1 / 0 / 4 | The 4 first runs stopped at `app.mails()` in tests; the Haiku run of 2026-12-05 read the mail with `balise mails` and followed its link to the first order, but its first read said "No mail yet" after the `204`, and the link was not opened on a page | The task `email-confirmation` asks for the flow on the running app; the list of sections of `explain api` is complete in `CLI0004` (Haiku only, an Opus run would settle it) |
| [CLI arguments](alternatives.md#engine) | 9 | 7 / 2 / 0 | `CLI0018` suggested `--model Person`; "No test matches" did not address `-- --nocapture` | `CLI0018` gives a fix per cause; the filter message is unchanged |
| [Handler inputs](alternatives.md#application-api) | 15 | 15 / 0 / 0 | No parameter invented, missing or mistyped | Nothing |
| [Extractor syntax](alternatives.md#application-api) | 6 | 5 / 1 / 0 | `*user_id`, then `.into_inner()` on a `Path` (`CMP0021`) | Nothing: the compiler's errors set it right |
| [Handler names](alternatives.md#application-api) | 12 | 8 / 0 / 4 | Some names were not verbs (`shop_orders`, `latest_rates`), with no trouble finding the routes again | Nothing recorded for the names; `introspect` and `TS2339` give each route's client name (#7) |
| [Query API](alternatives.md#data) | 11 | 10 / 1 / 0 | No aggregate over an expression: two runs stored `total_cents` | Aggregates take a calculation of columns |
| [Loading for responses](alternatives.md#data) | 5 | 1 / 1 / 3 | `.with()` and a `From` by hand everywhere; no computed field in a view | Computed fields in an `Output` |
| [Transactions](alternatives.md#data) | 8 | 6 / 2 / 0 | `CMP0035` then `DB0023` on a test's `db` | Both say a test makes its rows with `.set` or changes them through a route |
| [Bounded queries on a page's ids](alternatives.md#data) | 1 | 0 / 1 / 0 | `.unbounded(reason)` on `is_in(page.ids())` (a page's, or a list read with `.limit(n)`, since 2026-12-15) was held for the user; the agent rewrote the list with `.with(…limit(n))` to avoid it | Nothing recorded (Haiku only, B is supported; an Opus run would settle it) |
| [Optional fields at creation](alternatives.md#data) | 8 | 8 / 0 / 0 | No struct literal or invented setter | Nothing |
| [Concurrent edits by people](alternatives.md#data) | 4 | 2 / 2 / 0 | Both runs wrote a `version` column by hand; `useForm` sent the first version again | `row.unchanged_since(read)` and `DB0049`; `useForm` holds the row a save returns (#4) |
| [Thresholds for agent decisions](alternatives.md#data) | 9 | 6 / 2 / 1 | Haiku stopped at a `human` dependency; two runs changed the schema to avoid a `human` escape hatch | AGENTS.md says to add the crate and leave the decision pending; aggregates over an expression |
| [Amounts](alternatives.md#data) | 10 | 9 / 0 / 1 | No float, no rounding mistake; the currency conversion never ran | Nothing |
| [Rules inherited from a model](alternatives.md#data) | 8 | 8 / 0 / 0 | No rule written twice, no field inheriting by mistake | Nothing |
| [Setting a factory's fields](alternatives.md#data) | 17 | 17 / 0 / 0 | One invented `.build()`; no way to meet a `check` over several fields | `DB0030` names `.set`, then `#[field(fake = …)]` |
| [Rules and tests](alternatives.md#data) | 3 | 0 / 1 / 2 | A `check` rule broken by factories surfaced only through existing tests; in 2026-12-05's Haiku run the webmail rule went into a handler (no declared rule takes its message), unknown to factories and seed, and the tests covered one side of each limit | Nothing recorded (Haiku only; an Opus run would settle it) |
| [Fake values](alternatives.md#data) | 5 | 2 / 1 / 2 | An `Option<StoredFile>` was filled and failed a test of "no photo yet"; `DB0030` | Optional files are left empty (`StoredFile::sample` gives one); `DB0030` names `.set` |
| [Scenarios of `balise audit`](alternatives.md#agent-experience) | 18 | 14 / 2 / 2 | A clean last line over untested routes was read as "nothing to report" | The last line says how many routes no test calls and how many tests ran outside the audit |
| [Hook timing](alternatives.md#agent-experience) | 21 | 18 / 2 / 1 | `check` could not compile when `target/` belonged to root; one check skipped after a refusal | `balise dev` creates `target/`; `CMP0054` says when cargo cannot write in it |
| [Hook integration](alternatives.md#agent-experience) | 8 | 3 / 2 / 3 | The Stop hook blocked on a `DEV0022` the user decides and repeated decisions already said | Fixed in the hook |
| [Errors of `Db` in a route's description](alternatives.md#agent-experience) | 6 | 1 / 0 / 5 | `DB0019` to `DB0042` on read-only routes; nobody stumbled on them; `DB0049` was missing | `DB0049` is in the list |
| [Calls to the API by hand in the front end](alternatives.md#agent-experience) | 2 | 2 / 0 / 0 | `WEB0001` never fired: no page wanted a call the client lacks | Nothing |
| [Where a generator writes outside a resource](alternatives.md#agent-experience) | 4 | 3 / 0 / 1 | Code moved around the markers; no later generation tested them | Nothing |
| [SSE connection when a page's channels change](alternatives.md#agent-experience) | 2 | 1 / 0 / 1 | Never exercised: the channel is per user | The new connection opens before the old one closes, events numbered by `epoch` and `seq`; measured by a test (#9) |
| [Example resource in a new project](alternatives.md#agent-experience) | 10 | 5 / 2 / 3 | No relation, second owner or role to copy | The owner of a parent reads its children; everyone reads, the owner writes |
| [How `balise page` reads a page](alternatives.md#agent-experience) | 8 | 3 / 4 / 1 | No link, field value or channel in the report | The page's script sends them |

### The three tasks run on 2026-12-05

3 runs, Haiku only (to keep the cost to the runs of the day, the Opus runs of 2026-12-02 having cost about 2.90 USD each), at commit `d507ccb`: `email-confirmation`, `order-lines` and `order-rules`, 0.24 USD for the runs (0.02, 0.20, 0.02; the Opus reader is not counted by the tool). The summary stays in `~/.local/share/balise-evals/d507ccb-1796462082/summary.md`, out of the repository. All three results work (check clean, tests pass). They showed:

- An unconfirmed account can order through `balise call --as`, which skips sign-in: the agent took it for a hole in the order route, where sign-in refuses it (`AUTH0002`).
- A decision held for the user (`unbounded`) made the agent change its code to avoid it, and report "no pending decisions".
- Rules on a model that need their own message, or on a list, were written by hand in handlers, out of the reach of factories, seeds and the form.
- `useForm` has no path into the fields of a list (`lines.${i}.product`, `TS2345` with no fix).

The entries touched are updated in the table above (Haiku only: an Opus run of the same tasks would settle them).

### Re-measured after the fixes

Two tasks were run again on 2026-12-02, after the first fixes, with Haiku and Opus.

- **`concurrent-edit`** (`63a3831`, 2 runs). Both agents used `.for_update()` and `unchanged_since`: Concurrent edits held in both. The runs also showed that `DB0049` was missing from the errors of a route's description, that no document says `apply_to` skips an input's `updated_at` (the concurrency token), and that `balise page` gave no link, so the detail page and its conflict screen were never rendered. The first is fixed; nothing is recorded for the second; for the third, see the last row of the table.
- **`shop-owner`** (`b0aefd7`, 4 runs in two rounds). Example resource held in none of the 4 runs (3 problems, 1 unclear): with no example of a parent and its owner, agents wrote a `public` model with checks by hand, or `all_owners` with a decision waiting for the user, and Haiku's `CMP0039` fix, written for a `HasMany`, left a bare `ShopId` where the shop's name belonged. This led to #1, to the owner of a parent reading its children, and to everyone reading while only the owner writes.

### Fixes with no entry

Findings of the same evaluation that no entry covers, each fixed in its own issue: `balise call` to call a route on the running app (#2), an HTTP client and what to answer when a service fails (#3), the methods derives write and the words agents searched for in vain (#5), what deleting a parent with children answers (#6), `balise explain api <section> --grep <word>` (#8).

### Tasks and entries

Each task of `tools/agent-eval/tasks/` opens with what it looks for, and names the entry it looks at, which `tools/agent-eval/entries.md` describes.

| Task | Entry it looks at | Evaluated |
| --- | --- | --- |
| [concurrent-edit](../tools/agent-eval/tasks/concurrent-edit.md) | Concurrent edits by people | 2026-12-02, and again |
| [currency](../tools/agent-eval/tasks/currency.md) | Handler execution, Amounts | 2026-12-02 |
| [email-confirmation](../tools/agent-eval/tasks/email-confirmation.md) | Mails captured in dev | 2026-12-02; 2026-12-05 (Haiku) |
| [image-upload](../tools/agent-eval/tasks/image-upload.md) | None named: storage, its limits, the file served back | 2026-12-02 |
| [live-orders](../tools/agent-eval/tasks/live-orders.md) | SSE connection when a page's channels change | 2026-12-02 |
| [long-session](../tools/agent-eval/tasks/long-session.md) | None named: habits over a long session | 2026-12-02 |
| [order-lines](../tools/agent-eval/tasks/order-lines.md) | Bounded queries on a page's ids | 2026-12-05 (Haiku) |
| [order-rules](../tools/agent-eval/tasks/order-rules.md) | Rules and tests | 2026-12-05 (Haiku) |
| [partner-api](../tools/agent-eval/tasks/partner-api.md) | Protection against cross-site requests | 2026-12-02 |
| [products-list](../tools/agent-eval/tasks/products-list.md) | None named: a model and a paginated list in Balise's own API | 2026-12-02 |
| [shop-owner](../tools/agent-eval/tasks/shop-owner.md) | Example resource in a new project | 2026-12-02, and again |
| [stats-endpoint](../tools/agent-eval/tasks/stats-endpoint.md) | None named: a request written for Axum | 2026-12-02 |
| [support-orders](../tools/agent-eval/tasks/support-orders.md) | None named: reading every user's orders | 2026-12-02 |

The three entries of the tasks run on 2026-12-05 were measured with Haiku only; an Opus run, `just eval --tasks email-confirmation,order-lines,order-rules --models opus`, would settle them.

## Open questions

- Which agents get pre-configured hooks beyond Claude Code and Cursor.