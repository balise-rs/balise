# Changelog

What changed in each version of Balise, newest first, written for the people who build with it and for their agents. A section says what is new, what to change in a project, the new error codes and what is known not to work yet. Read the section of the version you move to; `balise explain <CODE>` explains any error code, and `balise explain api` prints the API of your project's version.

## 0.2.0

The first version without a pre-release suffix: `cargo install balise` installs the launcher, with no `--version`. Balise is still before 1.0: its API can change between versions, and each change is written here.

### What's new

**Commands of the app**
- `#[balise::command]` declares work that a person or a script starts on the machine, such as an import, a repair or an export (#171): `async fn import_prices(args: ImportPrices, db: Db, console: Console) -> Result<()>`. Its arguments are a struct with `#[derive(CommandArgs)]`: `file: String` is `<file>`, `limit: Option<u32>` is `--limit 10`, `dry_run: bool` is `--dry-run`, `tag: Vec<String>` is `--tag a --tag b`. Its writes commit when it returns `Ok`. `console.line(…)` writes its result on stdout; `console.ask(…)` and `console.confirm(…)` ask a question, before the first write. Run it with `./app import-prices prices.csv` in production and `balise run import-prices prices.csv` in dev; `./app --help`, or `balise run` alone, lists them. In tests: `app.command(&["import-prices", "prices.csv"]).run().await`.
- With the `auth` module, `./app user create` creates an account and `./app user password` changes a password and ends its sessions (#170), even when sign-up is closed. They ask for what is missing at a terminal; in a script, the password is read from stdin with `--password-stdin`, never from an argument. In dev: `balise run user create`.
- `#[field(password_length(min = 8, max = 128))]` on `password_hash` declares the password's length once, on the user model (#170). The inputs with `#[input(model = User)]` inherit it on their `password`.

**Cargo workspaces**
- A project can be a member of a Cargo workspace (#173). Paths are given relative to the project, and the build and lockfile folders are the ones cargo says. `balise dev` rebuilds after a change in a crate the project depends on by a path, and `balise audit` counts those crates (#177); the crates of `[patch]` are not followed.
- The dev container sees the project's folder only, so it cannot build a member that inherits from its workspace or depends on a crate outside its folder (`DEV0046`): use `balise dev --native`. On PostgreSQL, `test`, `audit`, `seed`, `jobs` and `run` then use this machine's cargo when `DATABASE_URL` is set (#177), and `seed` refuses a database that is not on this machine (`DEV0047`).

**Routes, views and data**
- `#[output(given)]` marks a field of a view that its row does not hold, such as an exact count (#101). The view then has no `From<Model>` and is built by `OrderRow::from(order, count)`, so no route can leave the value out.
- A route can return `Created<Vec<T>>`, a `201` with a list (#109).
- SQL written by hand in the draft migration is never erased (#126): where `balise migrate` would have dropped it, it stops with `DB0058`. Its place is the end of the draft, under `-- sql: written by hand`, which `balise migrate --sql` adds.
- `owned_by(&owner)` with an `Owner` has its own error, `CMP0067`: an `Owner` is `Copy`, and one serves for several rows (#96).
- The docs say how to read a row that may be gone, `.query().filter(|s| s.id.eq(id)).first(db)` (#135), how to have both the text and the JSON of a service's answer, `send()` (#63), and when to declare an `Input` or read a `JsonValue` for it (#176).

**Front end**
- `balise test` and `balise audit` run the front-end tests, the `test` script of `frontend/package.json` (#127). A new project has vitest. `balise test price` filters both sides, and `--only front` or `--only back` runs one.
- `form.validate(["name", "address"])` checks some fields of a `useForm` only, for a form in steps, and sends nothing (#105).
- `form.field("unitPriceCents", { format, parse })` shows a value in another form than the one it sends, such as euros for cents (#106).

**Tests**
- The value of `json!` can be changed (#62): `body["quantity"] = json!(0)`, `body.remove("contact")`. A helper returns it as a `JsonValue`.
- `app.http()` gives the app's `Http`, to test a function that takes one without writing a route for it (#125).

**CLI**
- `balise page` does more of what a person does: `--drag "<from> -> <to>"`, `--wait 1s` and a click at a point, `--click "canvas@50%,50%"` (#74); `--dialog accept`, `dismiss` or `accept=<text>` for the dialogs of the page, all listed in the report (#73); `--click "Delete#2"` for the second of several controls of one name (#72).
- `balise call` sends request headers, `--header 'Name: value'` (or `-H`) and `--bearer <token>` (#124).
- The note that a command ran in the dev container for lack of Rust is only given when Rust is missing (#178).
- The generated `.claude/settings.json` no longer has the `Write(…)` rules, which never matched: the `Edit(…)` ones protect the files (#121).

### To change in a project

- **A computed field that only holds a place no longer compiles** (`CMP0008`): `#[output(from = |_| 0)]`, `|_| None` and other empty values written out. Make it `#[output(given)]`, and build the view with `OrderRow::from(order, count)` instead of `order.into()`.
- **A draft migration with SQL by hand outside its place** stops `balise migrate` and `balise dev` (`DB0058`). Move that SQL to the end of the draft, under a line that is exactly `-- sql: written by hand`.
- **A `test` script already in `frontend/package.json`** is now run by `balise test` and `balise audit`, and its failure is theirs. Without one, add front-end tests with `"test": "vitest run --passWithNoTests"` and `balise add npm vitest --dev`.
- **To use `user create` and `user password`**, declare the password's length on the user model, on `password_hash`; until then they stop (`AUTH0013`), and the app serves as before. Then put `#[input(model = User)]` on the inputs that take a new password and drop their own `length`.
- `json!` now sorts the keys of its objects: a test that compares its text finds them in alphabetical order.

No type or function was removed from the public API.

### New error codes

20 codes are new, none was removed or renamed: `AUTH` 6 (`AUTH0008`–`AUTH0013`), `CFG` 5 (`CFG0019`–`CFG0023`), `CMP` 4 (`CMP0067`–`CMP0070`), `DEV` 3 (`DEV0045`–`DEV0047`), `DB` 1 (`DB0058`), `RUN` 1 (`RUN0014`).

## 0.1.0-beta.4

### What's new

**Jobs**
- `#[balise::job(unique)]` keeps one pending run per payload (#143): while an equal payload is queued, waiting for a retry or running, `enqueue`, `enqueue_in` and `enqueue_at` add nothing and return the id of the pending job. A request made while the job runs is dropped too, so that run may have read older data. With `schedule`, a tick is skipped while the previous run is pending or running. Retrying a job given up while an equal one is pending is refused (`JOB0012`).
- `#[balise::job(concurrency = 1, rate = "10/m")]` limits how many runs of a job execute at once (1 to 100) and how often they start (`"5/s"`, `"100/h"`, `"10/30s"`, over a rolling window), across all the instances of the app (#142). A run held by a limit stays queued: it uses no attempt and does not block other jobs. In tests, `send()` respects the rate and leaves the excess pending; `app.jobs().run()` runs it without waiting.
- `balise dev` says each step of each job (queued, started, done, held by a limit, cancelled) and the next run of each schedule (#145). `balise logs --job <name|id>` follows one, and `balise jobs` shows a job that waits for its next attempt as `retrying`. Production builds and tests say none of these lines.

**Calls to other services**
- `Http` reads a stream of server-sent events (#164): `let mut events = http.get(url).events().await?`, then `events.next().await?` gives one `HttpEvent` at a time, with `name()`, `id()`, `data()` and `json::<T>()`. A stream has no total time nor size, but a longest silence (`http.idle_timeout`, 60 s) and a largest event (`http.max_event`, 1 MB). A cut, a silence and an event too large each have their code (`UPS0013` to `UPS0015`). Balise never reconnects: the app does, with `.last_event_id(id)`. In tests, `app.fake_http(url).events()` fakes a stream with `FakeEvent`, ended by `.end()`, `.cut()` or `.silent()`.
- `.pinned("sha256:<64 hex>")` trusts an `https://` service by the fingerprint of its public key instead of the public authorities, for one that makes its own certificate (#163). Another key is `UPS0011`, and nothing of the request is sent; an invalid fingerprint or an `http://` URL is `UPS0012`. In tests, `.key("sha256:…")` gives a fake its key.
- `.json::<Option<T>>()` reads an empty body or a `null` as `None`, for a service that answers nothing when it has nothing (#78). A `T`, a `Vec<T>` and a `JsonValue` still fail on an empty body (`UPS0004`), and the fix now names `Option<T>`.

**Realtime**
- A channel can declare the work that feeds it (#165): `Ok(Channel::fed_by(async move |channels: Channels| { … }))` instead of `Channel::open()`. Balise starts this source with the first subscriber, shares it between all of them, and stops it `realtime.source_linger` (10 s) after the last one leaves. What it publishes is sent at once. It must depend on the channel's path only, never on who subscribes. Balise does not restart a source: one that fails closes its subscriptions with its error, one that returns closes them with `RT0007`. Each instance of the app runs its own. In tests: `app.sources()`, `live.close()` and `live.error()`.

**Inputs**
- The `Input` trait is exported beside its derive, so that an app can write a helper for any input, `async fn get<T: Input>(http: Http, url: &str) -> Result<T>` (#79). No API of Balise asks for a generic. A type without the derive, in such a helper, a `Body<T>` or a `Query<T>`, is now `CMP0066`, with the fix.

**Testing**
- `.during_call(url, async || { … })` on a test request holds its first call to `url` while the closure runs (#81): it tests a write that lands while the request waits for a service, with no sleep and no thread. A request that never makes the call fails the test (`UPS0016`).
- The docs of a test request's `body` and of `fields()` name the forms to use (#136): `CreateOrder::fake()`, changed with `.set(…)`, for a valid body, `json!({ … })` for one to refuse, `field("quantity")` for the error of a field.

**CLI, template and docs**
- `balise add module <name>` turns on `mail`, `http`, `jobs` or `auth` (#151), the inverse of `balise remove module`: the feature in `Cargo.toml`, the settings (`--from` for `mail`), the allowed commands, the tables in the draft migration and the blocks of `AGENTS.md`. When it refuses, nothing is written (`CLI0033` to `CLI0036`). It writes no code of the app.
- In a new project with users, the pages for signed-in users sit under one guarded layout route in `App.tsx`, with its own line `{/* balise:generate guarded routes */}` (#157). `balise generate resource` writes there the pages that need a user, instead of wrapping each in `<RequireUser>`.
- Time that Balise itself spends on the event loop is reported as `PERF0012`, which names the call, no longer as `PERF0002`, whose fix did not apply (#149). It never blocks `balise audit --hook`.
- `balise explain api` has three more sections: `realtime` (channels), `calls` (`Http`) and `fakes` (fake services in tests).
- The table of settings in `docs/environments.md` lists every setting (#41): 17 were missing, among them those of `realtime`, `session`, `auth` and `mail`.

**Repository tooling only, nothing for projects**
- `just publish` pushes the branch and the tag to `origin` as well as to the public remote, and recommends the agent evaluation of the version it published instead of offering to run it (#46).
- Two tests no longer depend on the load of the machine or on the order of the log (#159, #162). The variable that gives the tests their PostgreSQL is now `TEST_BALISE_POSTGRES`, no longer `BALISE_TEST_POSTGRES`.

### To change in a project

- **With the `jobs` module, a migration is needed**: a new table, `balise_job_rates`, and a new column, `balise_jobs.unique_key`, with their indexes. `balise dev` adds them to the draft migration, and so does `balise migrate`. Apply it before the worker of the new version starts, which matters with `database.migrations = "separate"`.
- **Before the next `balise generate resource` whose pages need a user**, add the guarded route to `App.tsx`, and import `Outlet` from `react-router` and `RequireUser` from `./pages/auth/RequireUser`. Without its line, the command refuses (`CLI0019`) and writes nothing. Existing pages keep working as they are.

  ```tsx
  <Route element={<RequireUser><Outlet /></RequireUser>}>
    {/* balise:generate guarded routes */}
  </Route>
  ```

- A script that reads the JSON of `balise jobs` finds the state `retrying` for a job that failed and waits for its next attempt.

Nothing was removed from the public API.

### New error codes

14 codes are new, none was removed or renamed: `UPS` 6 (`UPS0011`–`UPS0016`), `CLI` 4 (`CLI0033`–`CLI0036`), `CMP` 1 (`CMP0066`), `JOB` 1 (`JOB0012`), `PERF` 1 (`PERF0012`), `RT` 1 (`RT0007`).

## 0.1.0-beta.3

### What's new

- `just test-postgres` and the Docker build test no longer leave an anonymous volume behind: their container is removed with `docker rm -fv` (#161). The generated `AGENTS.md` now says that `balise test` and `balise dev` leave their containers running, and that `balise dev stop --volumes` removes a project's containers, network and volumes before its folder or worktree is deleted. Repository tooling and documentation only; no API or error code changes.
- `balise dev` passes the settings the app declares with `#[derive(Settings)]` to the `app` container (#123): a `Secret` such as `BALISE_CRON_TOKEN` set in the shell or in `.env` no longer answers `CFG0016`. After each build, `balise dev` writes the names of the variables (and `<NAME>_FILE` for a secret), with no value, in `.balise/dev/compose.app.yaml`, which the `.env` block makes compose read (`COMPOSE_FILE`, `compose.override.yaml` kept when it exists); compose resolves each value itself, from the shell, else from `.env`. `compose.yaml` is not changed. The names are known after a build, so a project that declares its first setting needs one `balise dev start` after it (the supervisor says so once, as does the fix of `CFG0016`). `balise describe` lists the variables in a new `variables` array. No new error code; no change to make in an existing project.
- `balise dev` no longer keeps serving an empty stylesheet after a script rewrites it (#141). A script that empties a file, then writes it, a few ms apart, while a page is open: Vite's watcher read the file between the two events, kept `const __vite__css = ""` and dropped the second event, so the styles were missing until the file was touched; a second rewrite did not help. The template's `vite.config.ts` now sets `server.watch.awaitWriteFinish`, so the file is read once its size stops changing (about 100 ms later). In an existing project, add to `server` in `frontend/vite.config.ts`: `watch: { awaitWriteFinish: { stabilityThreshold: 100, pollInterval: 25 } },`. No API or error code change.
- `balise test`, `balise audit` and the other commands that start the dev database no longer fail with `DEV0007` while PostgreSQL recovers right after `balise dev stop` (#129). When `up --wait` fails and the `db` container is still running without being healthy, they wait for it, 120 s at most, saying so on stderr; past that, the new `DEV0044`. A container that exited keeps Docker's own error. `balise new` now writes `stop_grace_period: 60s` and `start_period: 120s` on `db`, so a stop lets PostgreSQL finish its checkpoint and no recovery is needed: copy those two lines into the `db` service of an existing `compose.yaml`.
- An `upsert` on columns that match no full unique key of the model—including an owned model's key that leaves out the owner (`owned_by` or `owned_through`), a non-unique column, or a partial `when(…)` key—is now a compile-time error, `CMP0065`, instead of compiling and failing at runtime with `500` `DB0031` (#139). `balise check` names the missing key fields (with the owner included) and suggests `#[unique(…)]`. Valid keys—omitting the owner in the closure, permuting a composite key's columns, or upserting on a single `#[field(unique)]`—compile as before.
- In production with the `auth` module, an `http://` `app.url` outside bare loopback (`localhost`, `127.0.0.1`, `[::1]`) now fails both `balise config check --env prod` and production startup with `AUTH0007` (#130). Because production sessions use a `Secure` `__Host-balise_session` cookie (and `__Host-balise_device`), browsers drop it on pages served over HTTP and later requests stay anonymous (`401` `AUTH0004`); subdomains such as `*.localhost` are refused too, while dev, test, unset `app.url` (outside email sign-in's `AUTH0006`) and projects without `auth` are unchanged. The docs of `Sessions`, `app.url`, `AUTH0004`, `AUTH0006` and the generated `AGENTS.md` state the HTTPS requirement.
- An app can declare extra services in `compose.yaml` that `balise dev` starts and `balise build` builds (#66). `balise dev` and `balise dev start` start every service of `compose.yaml` except `browser` (which stays lazy for `balise page`; Compose's `profiles:` opts a service out of both `balise dev` and `balise build`), `balise dev status` and `balise dev start` report the other services (`Services:` line and `services` JSON array), and `balise dev stop` stops them all. Under `build.output = "image"`, `balise build` builds every extra service with a `build:` section after the app image, named from its `image:` repository or `<app>-<service>` and tagged `:latest` and `:<commit>` (a service with `image:` only is a third-party sidecar and is not built; under `build.output = "binary"`, extra services are skipped and reported as `build.output is binary`). A failed extra service build is `CLI0032` (naming the service). The template's `compose.yaml` documents the pattern, `.dockerignore` excludes `/services/`, and the app passes each service's URL as a `#[derive(Settings)]` variable. Not in this version: `balise logs --service`, `balise add service`, image pushing or multi-arch builds, and `balise dev --native` orchestration of extras.
- `balise page` renders as a device and takes a screenshot (#71): `--phone` (390×844 with a safe area of 47 at the top and 34 at the bottom), `--width` and `--height` (200 to 4000), `--theme dark`, `--timezone Europe/Paris` and `--safe-area top=47,bottom=34`. Without them the window is 1280×800, light, in this machine's time zone (the browser's container is in UTC), and the first line of every report says the size, scheme, time zone and safe area the page measured, so a report always says what it was rendered with; what `--phone` sets is replaced by what `--width`, `--height` or `--safe-area` give. `--inspect <selector>` (and `--style height,top`) gives the box and computed style of the first 5 matches, and `--screenshot` writes a PNG of the window to `.balise/dev/screenshots/` and says its path. The CLI now drives the browser through its DevTools protocol for these (a client of its own, no new dependency). New codes: `DEV0041` (`--inspect` matched nothing, or is not a selector), `DEV0042` (the browser refused a command, or the connection failed), `DEV0043` (the browser cannot emulate a safe area). Not in this version: a screenshot of the whole page, only the window.
- A form no longer stays silent behind the browser's own validation (#104): with `type="url"`, `type="email"`, `required`, `min`, `max` or `pattern`, the browser checks them before `onSubmit`, so with an invalid value the submit never reaches `form.submit` and no message shows. The forms `balise new` and `balise generate resource` write, the template's pages and the docs carry `<form noValidate onSubmit={form.submit}>`, and the generated `AGENTS.md` and the `useForm` comment say to add it. A form of your own needs `noValidate` for the same reason. Documentation and templates only; no API or error code changes.
- The docs of `#[output(from = …)]` say that a loaded `HasMany` becomes a `Vec` of views (#107): `lines: Vec<LineView>` from `lines: HasMany<Line>`, with no loop written by hand, as `BelongsTo` already became its view. The `Output` entry of `balise explain api` and `balise search` now shows it, with an example of an order whose lines are owned through it (`owned_through = order`). Documentation only; no API, error code or migration changes.
- `.index_by(key)`, `.group_by(key)`, `Indexed` and `Grouped` are in the `query` section of `balise explain api` (#99): `balise explain api query --grep group` finds them; they left the `data` section. The docs now say that `take` removes the value and needs `&mut`, so the value is bound with `let mut`. Docs only; no API or error code changes.
- `fake_http` answers every method, not only `GET` (#80): `get`, `post`, `put`, `patch` and `delete` all get the fake unless `.method("POST")` limits it, and a POST's body is read back with `app.http_calls()[0].body()`. The guide and the generated AGENTS.md show a POST example. No API or error code change.
- `balise search "Vec<File>"` and `balise search max_count` now say that `max_size` and `types` are required on a `File` field and `max_count` on a `Vec<File>`, with `CMP0017` as the error of a missing one (#110). Documentation only; no API or error code changes.
- A test checks whether a stored file still exists (#112): `app.file_exists(&photo)` on `TestApp` is `true` for a regular file at the file's path in the storage, `false` for nothing or a directory. After `send()` the files of deleted or replaced rows are already gone, so a test asserts `!app.file_exists(&photo)` instead of rebuilding the path from `BALISE_STORAGE_DIR`. Test tooling only; no error code, no migration.
- The tests of the facade no longer share files between runs (#118): the SQLite test databases and the temporary storage directories of `balise-core` carry the process id in their name, as the storage of files already did (#147), so two `cargo test` at once, from two worktrees or one checkout, do not delete each other's databases or files. A test fails if a test binary stores a file without naming the storage first. Repository tests only; no API or error code changes.
- `just test-postgres` runs from several worktrees at once (#152): each run starts its own PostgreSQL container under its own name and a free port Docker picks, runs the tests against it and removes it when it ends, fails or is interrupted. It no longer waits forever for a container that died: it gives up after 2 minutes and prints the container's logs. Repository tooling only; no API or error code changes.
- A `min` or `max` that does not fit the field's type is a coded compile error, `CMP0063`, with a fix and `balise explain` (#117): `#[input(min = 300)]` on a `u8`, or `min = 1.5` (or `5.0`) on an integer. `Option<…>` is looked through; a type alias keeps the Rust compiler's error.
- A unique key that holds for some rows only (#111): `#[unique(property, when(is_cover = true))]` allows one cover photo per property and any number of others; `#[unique(slug, when(deleted_at = None))]` frees the slug of a deleted row. `when(…)` is the last item of `#[unique(…)]` or `#[index(…)]`; its conditions, separated by commas, must all hold; each is `field = value` or `field != value` with `true`, `false`, `None` or a variant of an enum (`Status::Archived`), checked against the field's type by the compiler. It is a partial index on both engines (`CREATE UNIQUE INDEX … WHERE …`), carried in `schema.json` as `"when"` (snapshots without it load as before) and followed by a column renamed. A second row that meets the condition is `409` `DB0027`: "A `Photo` with this `property` already exists while `is_cover` is true", with a field error on the key's fields and on the boolean or enum fields of the condition (params gain `when` for a partial key). A partial key is not a key to `upsert` on (`DB0031`). Adding one to a table is a breaking change like any unique key, and fails to apply where rows already break it: fix them in a data step first. `!=` on an optional field keeps the rows where it is empty. Not in this version: numbers or text as values, `<`, `>`, `or`, raw SQL. No new error code.
- The name of any key or index over 63 bytes, which PostgreSQL cuts without telling, is cut by Balise to 54 bytes and a hash of the whole name, so that a violation finds its key (#153): a full unique key on several long columns was a `500` instead of the `409` `DB0027`. Partial keys were cut already; full keys and plain indexes are now too. A project that already has such a key or index gets, in its next draft, a rename of it (`ALTER INDEX … RENAME TO …` on PostgreSQL, drop and create on SQLite), which is not a breaking change: run `balise migrate` after `balise draft`. Names of 63 bytes or less do not change.
- In dev, a frozen migration that the dev rows refuse no longer stops `balise dev` with `DB0014` (#86). When a migration that arrives frozen (after a merge) breaks a `NOT NULL`, `UNIQUE`, `FOREIGN KEY` or `CHECK` constraint on rows written under the draft, the dev database is rebuilt, as it is when its migrations changed: the warning names the migration and the constraint, says its rows are lost, and the `dev` seed loads again. Production, a draft that fails, and a frozen migration that fails for another reason are unchanged (`DB0013`, `DB0014`). The explanation of `DB0014` says so, and how to delete the dev database by hand.
- `balise remove module <name>` turns off an optional module: `mail`, `http`, `jobs` or `auth` (#69). It takes the name out of the `features` of `balise` in `Cargo.toml`, the module's tables out of `balise.toml` (`[mail]`, `[env.prod.mail]`, `mail.from = …` in `[env.…]`), the commands it allows out of `.claude/settings.json`, and its tables out of the draft migration, read from the app as `remove resource` does: a table a frozen migration created is dropped by the draft, and freezing that is not a breaking change (#93); the rows go with the table. It refuses, before writing anything, a module the project does not use (`CLI0028`), code that uses the module's API (`CLI0029`, each `file:line`; the command never rewrites your code), `orm`, its drivers and `realtime`, which are not modules to turn off, whatever else is on (`CLI0030`), and a manifest whose `features` it cannot edit by reading one line (`CLI0031`). The generated `AGENTS.md` now has each paragraph that exists only because of a module between `<!-- balise:module mail -->` and `<!-- /balise:module mail -->` lines, which the command cuts; for a file without the marks (a project from before this version) nothing is cut, and the command lists the lines that name the module, to edit by hand. Add a module by hand as before; `balise add module` is not in this version.
- `balise check` reports the settings of a module the project does not enable (`CFG0001`, with the line of `balise.toml` and the fix `balise remove module <name>`), and the unknown settings `balise config check --env dev` finds, which `balise dev` refuses to start with.
- A file an ORM update replaces or clears no longer stays on the disk (#116): `shop.update(db, |s| s.logo = Some(new))`, `s.logo = None`, a bulk `.update(db, |s| s.logo.set(file))` / `.clear()` and `upsert` write the old path to `balise_file_trash` in the same transaction, as a delete does, and the worker removes it after the commit; a failed request keeps the file. A path another row still holds is kept, and a file written back unchanged is left alone. A route that calls `old.delete()` before the update keeps working. Not covered: raw SQL, and the orphans left by updates before this version (no sweep yet). No new error code.
- `balise dev start` and `balise dev status` wait for the front end: "The app runs" is said once its dev server listens, not when the API answers. Its install is said as it runs (`Front end: installing its packages`, pnpm's lines, `packages installed in N s`), `Front end: ready on port N` says it listens, and `pnpm run dev` shows what pnpm prints when it installs again. A front end that fails to install or stops (`DEV0016`, `DEV0017`, `DEV0018`, `DEV0021`) is the failure of `start` and `status`; past 90 s they say what it still does. `balise page` answers at once, `DEV0027`, while the front end is starting, with why. `balise audit` no longer counts the `HTTP0016` of a page asked before the front end was ready, nor after it failed.

- A field retyped in place no longer fails with an invalid cast (#132). A `Json<T>` field that becomes a `Point` or a `Polygon` (`jsonb` to `geography`), and the way back, is converted as GeoJSON, with a comment line above the `ALTER` saying so; the draft writes it the same on every `balise check`, `balise dev` and `balise migrate`. A row whose JSON is not GeoJSON still fails with `DB0014`, whose explanation points to the new-column route. A change between types that PostgreSQL has no cast for (a `uuid` and an integer, a `bool` and a `DateTime`, a `jsonb` and a date…) is refused by `balise check` and `balise migrate` before anything runs, with `DB0057` and the steps: another column (`#[field(column = "…")]`), `balise migrate --drop`, and the rows converted under `-- before drop:`. SQLite rebuilds the table and is not concerned.
- A long task commits its progress (#57): `db.commit().await?` in a `balise::spawn` task, a job or a `#[balise::startup]` function commits what was written so far and goes on; the next write starts a new transaction. An import writes a batch, updates its progress row and commits, so a request reads "n rows done" while it runs, a failure keeps the earlier batches (only the last, uncommitted one rolls back), and on SQLite the writer is free between batches. `after_commit` work, mail and job wake-ups, and `db.independent()` inserts given so far run at the commit; a file an update replaced before it is removed after it. `balise::spawn` children and realtime messages still wait for the task's final `Ok`. A row locked with `.for_update()` before a commit is no longer locked after it: read it again. A job that committed and then fails is retried with its earlier batches kept, so make it resumable (a progress row says where it stopped). In a request (`DB0055`) and inside `db.transaction` (`DB0056`) it is refused, and outside a task or request, where every write commits at once, it does nothing.
- Durable background jobs, the `jobs` module (`jobs` feature, which needs `orm`; `balise new` enables it in every project with a database). `balise::spawn` is lost on a restart and never retried; a job is not. Declare one with `#[balise::job] async fn read_listing(args: ReadListing, db: Db, http: Http) -> Result<()>`, its payload a struct with `#[derive(JobArgs)]`, and queue it with `jobs.enqueue(ReadListing { … })` (`enqueue_in`, `enqueue_at`) from a handler or another job, with `jobs: Jobs`. The job is written in the request's transaction, run by a worker once it commits, and run again after a restart or a failure: 5 attempts, waits of 30 s doubled up to an hour, 10 minutes per attempt (`[jobs]` in `balise.toml`, or `#[balise::job(attempts = 6, backoff = "30s", timeout = "2m")]`). What the job writes, its removal from the queue and the jobs it enqueues commit together, so a chain of jobs loses no step; what it does to an outside service may be done twice, so make it safe to repeat. A job that fails every time is kept in `balise_jobs` with its error (`jobs.failed()`, `jobs.retry(&id)` for a route of your own; `balise jobs`, `balise jobs retry <id>` in dev, and the `jobs` tool). In tests, `send()` has run the jobs its request queued; `app.jobs().run().await` runs the delayed ones and the retries without waiting. Use a job when losing the work on a restart matters, `spawn` for work that is fine to lose.
- Jobs that run by themselves: `#[balise::job(schedule = "0 3 * * *")] async fn refresh_all(db: Db, jobs: Jobs) -> Result<()>`, a cron expression of five fields (lists, ranges, steps, `jan`-`dec`, `mon`-`fri`), read when the app compiles (`CMP0062`), with no payload (`CMP0060`). It runs in the time zone of the new setting `jobs.timezone` (`UTC` by default; `Europe/Paris`; a zone that does not exist stops the startup and fails `balise config check`, `JOB0009`), once per period whatever the number of instances, and the runs missed while the app was down are made up for by one. At summer time, a time the clock skips runs once, at the time the gap moves it to, and a time it repeats runs once, the first time. A test calls the function; `balise jobs` lists the schedules with their next run. The table `balise_job_schedules` is new: `balise migrate`.
- Cancel a queued job (#144): `enqueue`, `enqueue_in` and `enqueue_at` now return the job's id (`Result<String>`; `.await?;` callers compile as before, but a function that ends with `jobs.enqueue(…).await` as its `Result<()>` needs `?` and `Ok(())`), and `jobs.cancel(&id)` removes a job that is queued, waiting for its time or a retry, or given up, in the request's transaction. An unknown, malformed or finished id is `JOB0010` (`404`); a job a worker is running is `JOB0011` (`409`), since a cancel does not stop an attempt. In dev, `balise jobs cancel <id>` and the `jobs` tool's `cancel` action do the same.
- Not in this version: a limit of jobs at once or a rate limit per function, a unique job.
- Add the module to an existing project: `"jobs"` to the features of `balise` in `Cargo.toml`, then `balise migrate` for the tables `balise_jobs` and `balise_job_schedules`.
- A field error says which rule failed: `rule` (`required`, `length`, `unique`…) and `params` (`{ min: 8, max: 128, unit: "characters" }`) beside `code` and the English `message`, on the wire and in the client's own checks. An error whose message states arguments (your `AppError`'s `{max}`, `HTTP0015`) carries them as `params`. `TestError::field(name)` gives `code()`, `rule()`, `param()` and `message()`.
- `configure({ messages })` in the generated client shows the app's own text, in any language, for every error the client builds; `undefined` keeps the English. Balise ships no translations. Rule names and params are stable like codes; `balise explain VAL0006` lists them.
- A write that breaks a `refuse` without an input (`Contact::create`, an `update`) is still `422`, `DB0030`, but its field error is now the one an input gives: `VAL0006`, rule `refuse`, with the declared message and params, not the SQL of the column's `CHECK` (#40); `localize()` applies to both. Its message quotes the rule as declared. A `min`, a `length` or a `check = "…"` that breaks shows its SQL as before.
- `balise search` has an entry for each option of `#[model(…)]`, `#[relation(by = …)]`, `#[unique(…)]` and `#[index(…)]`, as it has for `#[field(…)]` and `#[input(…)]`: `balise search owned_by`, `table`, `prefix`, `public`, `owned_through`, `expected_rows`, `by`, `unique`, `index` (#39). `#[unique(a, b)]` and `#[index(a, b)]` are `unique::columns` and `index::columns`, found by `unique` and `index` too. `#[model(table = "x")]` is searched as written.
- `#[input(at_least_one(url, content))]`, on an `Input`, requires one of several optional fields (#82): "a link or the pasted text" is declared, not checked in the handler, and the form learns of it before sending. When none is given (absent, `null`, `""` or an empty list; whitespace is a value), each field of the group without another error is `422`, `VAL0006`, rule `at_least_one` with `{ fields }` (the wire names), and says `is required unless `content` is given`. It can be repeated; the fields are `Option<…>` with no default, not `Patch` nor files (`CMP0008` otherwise). The generated client checks it too. No new code: `balise explain VAL0006` lists it. Not in this version: the same rule on a model.
- Nothing is removed or reworded: `code`, `message` and `fields` are as before. Known gap: the reason of `VAL0009` is still English.

- A batched import no longer reports `PERF0004` or `PERF0002` (#122). An insert of 10 rows or more in one statement is never counted as a write in a loop; `create_many` inserts 500 rows per statement, builds its rows and reads them back a few hundred at a time and yields in between, so a batch of any size stays under the threshold. Rows inserted one at a time, or `create_many` of fewer than 10 rows per iteration, are still reported.
- `balise audit` keeps a digest of the project's sources in `last.json`: a finding gone with the sources unchanged is shown as "not reproduced", never "fixed", and a known one stays in `perf-baseline.toml`. The end-of-task hook blocks on `PERF0002` only if the previous audit had it too or, on a first sighting, it shows again when the tests that raised it run again alone, one at a time; otherwise it is a note, said once. The JSON of the audit lists `not_reproduced` under `changes`.
- Repository tooling only, nothing for projects: the tests of the `balise` crate no longer write fake files into `crates/balise/storage/` (#147). Each test binary points the storage of files at a directory of its own under the system temporary directory before storing anything, so the place no longer depends on which test runs first.

- `balise dev` no longer writes a draft migration or a client from a binary that its sources have left behind (#91). It takes the state of `src/`, `migrations/` and the root files before the build, and if they changed during it (a `git pull`, a checkout), it skips the draft, the client and the restart, says `Rebuilding: files changed during the build`, and builds again; the previous app keeps running. The draft that `balise dev` writes itself is absorbed, and every other change made during a build is kept for the next one instead of being lost; an edit of the draft's SQL still rebuilds. Before, a draft written from the old models undid the migration that had just arrived, and the client lost enum variants.
- `DB0004` says when the draft looks left over from a build on older models (it undoes the last frozen migration, or starts from another one): `balise migrate` replaces it, so does deleting `migrations/draft/`. The draft's `schema.json` now records the migration it starts from (`"base"`); drafts without it still load.
- `JsonValue` is JSON of any shape (#61): a field of an `Input`, an `Output` and a model (the column of a `Json<T>`), what `.json::<JsonValue>()` reads from a service whatever its root, and `JsonValue` in the generated client. Read it without a panic, `parcel.geometry["coordinates"][0].as_array()`, with `get`, `at`, `as_str`, `as_i64`, `as_u64`, `as_f64`, `as_bool`, `as_array` and `is_null`; build it with `JsonValue::object`, `array` and `From`; `JsonValue::parse(&text)?` reads text of any root (`VAL0010`), and `json!` in tests builds the same type. `Polygon` already reads a GeoJSON `Polygon` and `MultiPolygon`: `JsonValue` is for any other shape. `.json::<Vec<T>>()` reads an answer whose root is a list of `Input`s (#128), tolerating undeclared fields and rules like any `.json()`; an object where a list is expected, or an item that does not fit (`item 3: …`), is `UPS0004`. The bound of `.json()` is now the hidden trait `Upstream`: nothing to change in a project.

### New error codes

32 codes are new, none was removed or renamed: `DB` 3 (`DB0055`–`DB0057`), `JOB` 11 (`JOB0001`–`JOB0011`), `CMP` 6 (`CMP0060`–`CMP0065`), `CLI` 5 (`CLI0028`–`CLI0032`), `DEV` 4 (`DEV0041`–`DEV0044`), `VAL` 1 (`VAL0010`), `UPS` 1 (`UPS0010`), `AUTH` 1 (`AUTH0007`).

## 0.1.0-beta.2

### What's new

**Database, geography and files**
- `Point` and `Polygon` columns backed by PostGIS, with GeoJSON serialization, generated client types, spatial filters, distance and area queries, and factories that draw around a reference point (`CMP0057`, `CMP0058`, `DB0051` to `DB0053`, `VAL0009`).
- `balise new --db postgis` creates a PostgreSQL project on the PostGIS image, and `balise add postgis` switches an existing PostgreSQL project's dev database to PostGIS, checks it, and rolls back if a step fails (`DEV0037` to `DEV0039`).
- `Http` can download bytes directly into a `StoredFile`, validating accepted file types (`FILE0009`, `FILE0010`), and deleting a row removes its stored files after the transaction commits, cascades included (`FILE0011`).
- Bulk updates can set an optional column to `NULL` with `.clear()` (`DB0054` on a required field).
- Removing a module after the first frozen migration now drops its tables without being refused as a breaking change.
- Unique and database constraint errors report nested input paths (`listing.url`) and no longer name an owner field that a form does not carry.
- `min` and `max` bounds wider than `i32` (such as on `i64` fields) compile and preserve their literal text in column `CHECK` constraints.

**Application, tasks and configuration**
- `#[derive(Settings)]` and `Secret` let an app declare and read its own settings and secrets from `balise.toml` and environment variables (`CFG0013` to `CFG0018`); `balise build` lists the app's own secrets in the `docker run` command it prints.
- `#[balise::startup]` runs async startup functions with access to services such as `Db` before the server begins serving (`CMP0059`, `RUN0013`).
- `balise::sleep` provides an async sleep for background tasks and tests, and tasks spawned during a request start only after the request commits.
- `Headers` service lets a guard or handler read request headers and compare bearer tokens in constant time.
- `DateTime::days_from_now`, plus documentation for parsing and formatting `Date` and `DateTime` as text.
- `balise config check --env prod` runs every enabled module's production configuration checks.

**Web, inputs and front end**
- `#[input(rename = "...")]` reads an `Input` field from a different JSON key, query parameter or form part, and `#[input(fake = ...)]` sets a field's value in `Input::fake()`.
- Services (`CurrentUser`, `Db`…) run before `Path`, `Query` and `PageParams`, so unauthenticated requests answer `401` even with a malformed id or query.
- `useForm` sends `null` when a nullable `Patch` field is cleared, including inside nested inputs and lists.
- A generated client call aborted by an `AbortSignal` returns `HTTP0017` instead of rejecting, so client calls never throw.
- A redirect that `Http` does not follow returns `UPS0009`.

**Testing and CLI**
- `balise check` compiles the production build as well, and reports a warning (`DEV0034` to `DEV0036`) when TypeScript could not run instead of silently reporting 0 errors.
- `balise new --auth username` no longer enables the `mail` module.
- `balise add` counts npm package age in seconds as pnpm does, names a too-recent transitive package (`DEP0013`), and reports when a dependency is already approved.
- `balise test` and other commands that start the dev database wait up to 30 s for a `balise dev stop` that is still removing it (`DEV0040` past that), and `DEV0007` ends with the last lines of Docker's own output.
- `PERF0002` measures thread CPU time instead of wall-clock time so machine load does not trigger false reports, and `balise audit` runs tests with `BALISE_SEED=1`.
- In tests, `fake()` numbers unique-key fields on model-linked inputs to avoid collisions, and a later `fake_http` on the same URL replaces an earlier one.

### Changed in the public API

Nothing was removed from the public API. All new types, attributes and methods are additions (`balise explain api` now groups them under `http`, `files`, `app`, `settings`, `tasks`, `data`, `query`, `geo`, `write` and `test`).

Two behavioral changes may affect existing code or tests:
- Handlers check service parameters (`CurrentUser`, `Headers`, `Db`…) before parsing `Path`, `Query` and `PageParams`, so unauthenticated requests with invalid path/query arguments now return `401` rather than `400`/`422`.
- Aborting a generated TypeScript client call resolves with `{ ok: false, error: { code: "HTTP0017", ... } }` instead of rejecting the promise.

### New error codes

28 codes are new, none was removed or renamed. By family: `DEV` 7 (`DEV0034`–`DEV0040`), `CFG` 6 (`CFG0013`–`CFG0018`), `DB` 4 (`DB0051`–`DB0054`), `CMP` 3 (`CMP0057`–`CMP0059`), `FILE` 3 (`FILE0009`–`FILE0011`), `DEP` 1 (`DEP0013`), `HTTP` 1 (`HTTP0017`), `RUN` 1 (`RUN0013`), `UPS` 1 (`UPS0009`) and `VAL` 1 (`VAL0009`).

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
