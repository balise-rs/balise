# Compilation
 
Status: draft. The benchmark and its results exist; the rest describes the target design.
 
An agent works in a loop: edit, compile, read errors, fix. Compile time sets the speed of that loop, so it is treated as a feature of Balise, measured like one.
 
## What we control
 
The framework is compiled once and cached, but its generics and macros expand inside the user's code, at every compilation. Balise's design decides a large part of the user's compile time.
 
In the framework's design:
 
- Handlers are monomorphized only up to parameter extraction, then type-erased behind one boxed interface ([engine.md](engine.md#handling-a-request)).
- The public API has few generic types, and users never declare generics ([application.md](application.md)).
- Macros (routes, `Input`, `Output`, models) generate as little code as possible and call into functions compiled in Balise's crates.
- Heavy logic lives in Balise's crates, compiled once, not in code generated inside the user's project.

In the generated project:
 
- The agent loop runs `balise check`, which uses `cargo clippy` (a `cargo check` that also applies the lints), in its own `target/check` folder, twice: with `dev` and the tests, then the production build, with neither (the code under `cfg(not(any(test, feature = "dev")))` compiles only there). A full build happens only when the app is started.
- Dependencies are optimized in dev; the user's code is not. Debug info is reduced to line tables.
- The default linker is kept: rust-lld is already the default on Linux x86_64 since Rust 1.90.
- `target/` and the Cargo registry are Docker volumes, so restarts do not recompile ([environments.md](environments.md#dev-with-docker)).
- Changing the front end never recompiles Rust ([web.md](web.md)).
- Optional, not default: a shared cache (sccache), and the Cranelift backend, which requires nightly.

Out of our control: the amount of code the agent writes and the dependencies it adds.
 
## Benchmark
 
What counts is what a user waits for: a command that runs long, a reload, a build, a start. The time to build Balise's own workspace counts for nothing; the time to compile its dependencies counts, since users pay it at their first `balise dev` and in every cold `balise build`. The response time of the app's pages and endpoints is measured by the runtime benchmark ([runtime.md](runtime.md)).

- **Reference project**: the project `balise new` creates with every module, its `orders` resource copied 8 times, plus `users` and `auth`: 48 routes and 9 models, a realistic ratio. Generated from the template of `balise new`, which tests keep compiling, so it evolves with the API and with what users start from. It has no channel, because the template has none ([alternatives.md](alternatives.md#environments-and-build)).
- **Tracking**: in CI, on every commit to `main`, the compilations of the commands are measured, kept in the CI cache and compared with the previous commit. A slowdown of more than 10% and more than 0.1 s is flagged as a warning, never as a failure: timings vary between runs, more on shared runners.
- Contributors report the difference for any change touching macros or public generics ([AGENTS.md](../AGENTS.md)).

### Measures

`compile-bench commands` runs the commands themselves, through the CLI, as a user does. It needs Docker; PostgreSQL runs in a container of its own. An edit is timed from the moment the file is written to the moment the new version answers, so the supervisor's polling counts.

| Scenario | Measures |
| --- | --- |
| `new` | `balise new` |
| `new_ready_docker`, `new_ready_native` | from a new project to its first answer in `balise dev`, in Docker and on this machine |
| `check_cold` | the first `balise check` |
| `check_after_body`, `check_after_field`, `check_after_model` | `balise check` after editing a handler body, an `Input`, a model |
| `dev_docker_cold`, `dev_native_cold` | the first `balise dev`, its volumes or `target/` empty |
| `reload_docker_after_*`, `reload_native_after_*` | from an edit to the new version answering, the same three edits |
| `dev_docker_restart`, `dev_native_restart` | `balise dev` started again with nothing to rebuild |
| `check_docker_after_body` | `balise check` in the dev container, on a machine without Rust |
| `test_after_body` | `balise test` after an edit |
| `build_cold`, `build_after_body`, `build_after_dependency` | `balise build` with its cache of BuildKit empty, after an edit, after a new dependency |
| `image_mb` | the size of the production image |
| `start_with_migrations`, `start` | the production image, from `docker run` to `/ready`, on an empty database, then on one up to date |

`compile-bench measure` runs only the compilations of `balise check` (clippy with `dev` and the tests, then clippy without either, in `target/check`) and of `balise dev` (a build with `dev`), cold and after the same edits, without Docker or a database: what CI runs.

Cold scenarios run once. Edit scenarios run once to warm up, then five times; the median is kept. On the same version, two runs differ by 4% at most, 10% for the first start in Docker, which downloads; a lead counts when it changes a scenario by more than 5% and 0.1 s.

### Tooling

- `bench/compile-bench` generates the reference project and measures a project:
  - `cargo run --release -p compile-bench -- generate target/bench/reference [--resources N]` runs `balise new` (PostgreSQL, sign-in by email, mail, no front end) with Balise taken from the repository, then copies its `orders` resource once per resource, renamed (`Order` → `Invoice`, `ORD0001` → `INV0001`…), with the rest of the project as is. The front end is left out.
  - `cargo run --release -p compile-bench -- measure <project> [--runs N] [--baseline FILE] [--out FILE]` measures the compilations and compares with a previous result.
  - `cargo build --release -p balise-cli -p compile-bench`, then `target/release/compile-bench commands <project> [--only new,check,native,docker,build,start] [--runs N] [--baseline FILE] [--out FILE]` measures the commands. It freezes the project's migration first, as `balise build` requires, and uses the ports 3456, 3457 and 55433.
- The project marks where to edit with comment lines, inserted by the generator in the reference project: `// bench:body` inside a handler body, `// bench:field` inside an `Input` struct, `// bench:model` inside a model, after its id. A public field is added at each marker, so these structs must never be built with a literal without `..` (struct update); the model's has a default, so that new rows are written without it.
- To compare a lead, measure it in a worktree against a worktree of the code before it: a checkout of its own makes Docker's builds slower (its context, the CLI built in the container), so the main checkout is no baseline.

## Results

Measured on 2026-11-25, on the reference project, Linux x86_64, 24 threads, Rust 1.99.0.

| Scenario | Time |
| --- | --- |
| `new` | 0.22 s |
| `new_ready_native` | 19 s |
| `new_ready_docker` | 47 s, of which 28 s before the supervisor starts: the image, and the CLI built in the container from the checkout, which a published version installs once in the image instead |
| `check_cold` | 14.2 s with the build with `dev` already there; 30.6 s (29.3 to 30.6, n=5) on a project nothing was built in: the check and the build with `dev` then compile every proc macro and build script twice, in two folders, and run one after the other, almost |
| `check_after_body`, `_field`, `_model` | 0.73 s, 0.76 s, 1.04 s (1.15 s, 1.21 s, 1.54 s before the app was built while clippy runs) |
| `dev_native_cold`, `dev_docker_cold` | 19.6 s, 48.7 s |
| `reload_native_after_body`, `_field`, `_model` | 0.94 s, 1.00 s, 1.87 s (1.42 s, 1.44 s, 2.17 s before the supervisor polled faster); in Docker, the same within 4% |
| `dev_native_restart`, `dev_docker_restart` | 0.11 s, 3.8 s |
| `check_docker_after_body` | 0.97 s |
| `test_after_body` | 3.1 s |
| `build_cold`, `build_after_body`, `build_after_dependency` | 20.6 s, 6.7 s, 7.5 s |
| `image_mb` | 17.3 MB |
| `start_with_migrations`, `start` | 0.32 s, 0.24 s |

Leads measured, each against its own baseline, settled in the [log of alternatives](alternatives.md):

| Lead | Effect |
| --- | --- |
| Routes collected by `inventory` instead of `linkme` | none beyond the noise, at any command or at startup |
| HTTP/2 (`h2`, and `hyper-util`'s server for both versions) | none beyond the noise on cold builds (within 2%); image +0.2 MB |
| `multer`'s dependencies | none beyond the noise on cold builds (within 2%) |
| The production build in `balise check`: a second clippy, with neither `dev` nor the tests, in the same `target/check` (#84) | cold 12.9 s to 15.7 s (+2.8 s); after an edit, `body` 0.39 s to 0.66 s, `field` 0.45 s to 0.71 s, `model` 0.52 s to 0.85 s (median of five, one run each, 2026-12-07); a dev clippy after a production one, and the reverse, check only the project's crate: the dependencies are not rebuilt |
| `cargo check` instead of clippy in `balise check` | 0.07 to 0.13 s less per check after an edit (6 to 10%) |
| cargo-chef instead of the caches of BuildKit, `docker build` alone | 23 s cold against 19.8 s, 6.5 s after an edit against 5.5 s, 23.7 s after a new dependency against 6.3 s; in CI without kept caches, 6.5 s against 19.8 s, plus importing the layer of dependencies |
| The same in CI, measured 2026-11-30: a builder without cache for each build, as a new runner, its layers exported and imported (`--cache-to`, `--cache-from`) | after an edit, 18 s against 32 s, the steps before cargo imported in both; the caches of BuildKit are not exported, the dependencies built again (22.3 s); cargo-chef's layer of dependencies is 152 MB compressed, read and extracted in 2.5 s from a local disk |
| sqlx 0.9 in place of tokio-postgres and rusqlite: the drivers, TLS and Tokio alone, built cold with the template's profiles | 31.9 s against 28.4 s, 37.5 s against 35.4 s in release; 151 crates against 88; SQLite's C takes most of both |
| The supervisor's pass over the files, which it makes every 100 ms | 0.5 ms for 400 files, 3.5 ms for 4,000, 49 ms for 40,000, the same through a mount into a container (Linux); 8.7 ms for 4,000 before reading each entry's type from its directory, without a `stat` more |
| The `dev` feature (descriptions, fakes, instrumentation) | 0.035 s per clippy and 0.06 s per build after an edit, 3 to 4% of a `balise check` or a reload |

### Issue #14: what a user waits for, 2026-12-05

Measured on this machine (24 threads, governor `powersave`), interleaved when two variants were compared. The reload, `balise test` and the TypeScript check are medians with their spread.

| Change | Before | After |
| --- | --- | --- |
| The supervisor reads the files every 25 ms and settles after 40 ms, not 100 and 150 (reload on a new project, native, n=12 each) | 562 ms (535 to 599) | 411 ms (387 to 436) |
| `balise test` leaves the dev database alone when it runs, is healthy and is on the image `compose.yaml` names: `compose ps` (0.12 s), not `compose up --wait` (0.67 s even then); the image check (`compose config --images db`, #131) adds 0.06 s (48 to 77 ms, n=4), and the container is recreated when the image differs (reference project, Docker, n=4 each) | 1.65 s (1.58 to 1.67) | 1.20 s (1.16 to 1.23) |
| `balise check` of a project with a React front end, on a Linux host with pnpm and the packages: TypeScript runs on the host (0.1 to 0.3 s), not in a temporary container (`compose build` 1.1 s, `run` 0.7 s, install and `tsc` 2.6 to 3.0 s) (n=5 each) | 4.5 s (4.36 to 4.63) | 0.95 s (0.88 to 1.04) |
| `idna_adapter` 1.1.0 in the lockfiles, not 1.2: without the ICU4X crates, 28 less (reference project, cold, n=3) | `build` 21.0 s, `clippy` 13.9 s | `build` 17.9 s, `clippy` 11.7 s |

The first `balise check` of a project is two cold builds. A project nothing was built in: 30.6 s. The same with the build with `dev` there (what `check_cold` measures): 13 s.

Measured and not taken (the [log of alternatives](alternatives.md) says why):

| Lead | Effect | Why not |
| --- | --- | --- |
| The proc macros and their libraries (`syn`, `proc-macro2`, `quote`, `balise-macros`, `async-trait`…) at `opt-level = 0` in the template | cold `build` 21.0 s to 17.0 s, cold `clippy` 13.9 s to 11.0 s, first `balise check` of a new project 30.6 s to 21.2 s | after an edit, `check` 0.38 to 0.41 s, 0.41 to 0.44 s, 0.48 to 0.52 s, `build` 0.60 to 0.64 s (two runs of five each, interleaved): 7 to 8 % slower, beyond the 4 % two runs of one version differ by, since the macros expand the project's code unoptimized |
| Dependencies at `opt-level = 1` in the template | cold `build` 21.0 s to 17.0 s (14.3 s with the proc macros at 0), first `balise check` 30.6 s to 18.5 s (with them at 0) | one Argon2 hash of a sign-in in dev, 19 MiB and two passes: 17 ms to 24 ms (median of ten, +41 %), against a limit of 3 % |
| `[profile.release] lto = "off"` in the template | `build` after an edit 3.6 s to 2.55 s native, cold release 17.0 s to 14.2 s | not settled: the runtime benchmark could not tell a loss of 2 to 3 %; other builds ran on the machine (load of 40 to 56 on 24 threads) and the governor is `powersave`, with which [runtime.md](runtime.md#noise) measures run-to-run differences of 60 to 230 %. To measure with the governor on `performance`, then adopt if the loss is within 3 % |

Where the time of the loop went, after an edit of a handler body, and what changed:

- `balise check` took 1.15 s: clippy 0.4 s, then a build with `dev` 0.6 s to read the app's schema, routes and descriptions, then four more calls to cargo that found nothing to build, 70 ms each. The app is now built while clippy runs, and asked once for each: 0.73 s.
- A reload took 1.4 s: the change was seen 0.24 s after the file was written (files read every 300 ms, then 150 ms to settle), the build and the draft migration took 0.66 s, and `Ready` was said 0.33 s after the app stopped, the supervisor checking that it accepts connections once per pass. Files are now read every 100 ms, and an app starting is asked every 10 ms: 0.94 s. After an edit of a model, the draft migration rewritten builds the app a second time, since it embeds it.
