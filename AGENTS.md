# AGENTS.md — developing Balise

Balise is a Rust web framework designed to be used by coding agents. This file is for agents working on the framework itself. 
Big picture: [docs/architecture.md](docs/architecture.md).

## Repository layout

```
crates/
  balise/           facade: the only dependency of user projects; its `balise` binary is the launcher
  balise-core/      routing, extractors, errors, logs, config
  balise-macros/    procedural macros (routes, derives)
  balise-engine/    hyper / Tokio wrapper
  balise-realtime/  WebSocket, SSE, pub/sub
  balise-ts/        TypeScript client generation, used by the CLI
  balise-orm/       ORM (feature `orm`)
  balise-auth/      auth (feature `auth`)
  balise-mail/      mail (feature `mail`)
  balise-http/      calls to other services (feature `http`)
  balise-jobs/      durable background jobs (feature `jobs`, on top of `orm`): the queue table, `Jobs`, the worker, the schedules (cron, time zones with `jiff`)
  balise-settings/  the settings of auth, mail, http and jobs, declared apart so that the CLI reads them without building the modules
  balise-cli/       the versioned CLI: commands, MCP server (its tools are the commands), project templates
bench/              benchmarks: compile time and commands (compile-bench), response times (runtime-bench)
tools/              repository tooling (release-age, release: `just publish <version>`, popular: `cargo run -p popular`, freshness: `just freshness`, agent-eval: `just eval`)
docs/               architecture.md and one document per component
```

There is no crate for dev tooling: it sits behind a `dev` feature in the crates that have instrumentation (`balise-engine`, `balise-orm`, `balise-auth`, `balise-mail`, `balise-http`, `balise-jobs`), which the facade's `dev` enables, and the MCP server is in `balise-cli`.

## Rules

1. **Own what the agent sees, delegate what it doesn't.** No type from a delegated dependency (hyper, Tokio, rustls, drivers) in the facade's public API or in a user-facing error message.
2. **One way to do things.** Don't add an API variant for a use case that is already covered.
3. **No generics or lifetimes for users to declare.** If an API requires them, rethink it.
4. **Every visible error has a stable code** (`DB0042`), a cause, a location, a suggested fix, and an explanation shown by `balise explain`. `EXT0001` is only for errors Balise cannot classify: a known situation gets its own code, and a code's fix must match every cause it covers.
5. **The core never assumes an optional module.** Cross-module integrations compile only when both features are enabled.
6. **Nothing dev-only in the production binary**: all dev tooling goes behind the `dev` feature.
7. **The public API is the same in every build.** No public API changes availability with the build profile, except dev and test tooling (MCP, instrumentation, `TestApp`, factories, seeds).
8. **No warning on correct code.** A detection that fires on code that is correct in most cases is not a warning: the right pattern becomes the default, or goes into the types. Warnings are for what is rare and almost always a real problem. A reminder is shown once.
9. **Equivalent choices**: if two approaches are equally good, implement the simpler one and record the other in the log of alternatives ([docs/alternatives.md](docs/alternatives.md)).

## Before submitting a change

```
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo hack check --feature-powerset --depth 2
cargo run -q -p freshness
```

`just check` runs them all. The last one fails a month after the last pass over the versions the repository pins (`dependencies-checked.toml`): `just freshness report` lists each with the latest one; raise them, regenerate what follows them, run the checks, then `just freshness done`.

- Stable toolchain only.
- If the public API changes: update `docs/application.md`, then regenerate the index of `balise search` and `llms.txt`, which tests keep equal to the source: `UPDATE_API_INDEX=1 cargo test -p balise-cli`.
- If the API of the template changes (its routes, or what Balise adds to them): regenerate the client of each of its variants, which a test keeps equal to the generation: `UPDATE_TEMPLATE_CLIENT=1 cargo test -p balise-cli --test project a_new_project_starts_with_the_client`.
- If a command or a rule for agents changes: update the generated `AGENTS.md` (`crates/balise-cli/template/AGENTS.md.tpl`); tests fail until it names every command for agents and every rule of `clippy.toml`.
- If the change touches macros or public generics: run the compile-time benchmark and report the difference in the description.

## Language

Everything is in English: code, identifiers, comments, commit messages, and documentation.