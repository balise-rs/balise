# {{name}}

A web application built with Balise, a Rust web framework designed for coding agents.
Its API is not in your training data: never guess it.{{#if example}} `src/orders/` is an example
resource that uses most of it: read it before writing a resource, and once the app no
longer needs it, remove it with `balise remove resource orders`.{{/if}}

## Looking up

Look up what you are about to use; never guess a name:

- `balise explain api`: Balise's API, each name with what it is for, by section;
  `balise explain api http` (`realtime`, `files`, `app`, `commands`, `calls`, `tasks`, `data`, `rules`, `query`,
  `write`, `test`) a section whole, each name with its signature and doc, `--grep <word>` only the
  entries that mention the word. `balise explain api frameworks` lists the names of other
  frameworks (Axum, serde, sqlx…) that Balise does not have, with what to write instead.
  Read the list once before writing code that uses Balise, and a section before using its
  names.
- `balise search <name>`: a name of Balise's API with its doc, or what to write instead of a
  name from another framework (`Json`, `Router`, `tokio`); or a word (`page`, `file`).
- `balise introspect`: the map of the project: each route with its input, status and output,
  its name in the TypeScript client (`orders.list`) and each model{{#if front}}, and each page with the routes it calls{{/if}}. `balise introspect --resource orders`: one
  resource in detail, with its types' fields and rules, the errors of each route, its
  limits{{#if front}}, its pages{{/if}} and its tests.

These, and the commands below, are also the tools of the `balise` MCP server (`.mcp.json`),
under the same names: use the tools when you have them.

## Working loop

1. After each coherent change, run `balise check` instead of `cargo check`: it also runs the
   project's lints, compiles the production build too (code without `dev` or tests){{#if front}}, and
   checks TypeScript on the front end (a warning `DEV0034` to `DEV0036` and `front end not checked` on its last line mean it did NOT run: fix that before saying the front end passes){{/if}}, and gives each problem its code, where to fix it and how. When you finish a task, `balise audit` runs on its own, after `balise check`,
   and blocks on what is left.
2. An unclear error code, Balise's (`HTTP0003`), Rust's (`E0308`){{#if front}} or TypeScript's (`TS2339`){{/if}}:
   `balise explain <CODE>`.
   Every setting of `balise.toml`: `balise explain config` for Balise's, `balise config check` for the app's own.
3. Check what you changed on the running app: `balise check` sees neither a wrong status nor
   a wrong value. `balise dev start` (the `dev` tool, `action: "start"`) starts the app and
   every extra service declared in `compose.yaml` (except `browser`) and returns once the app
   answers, pages included when there is a front end, or with why it does not (it does not build,
   it stopped, the front end does not install); then call the routes you
   changed. After a change, `balise dev status` waits for the rebuild the same way and reports
   the other running services too.
   `balise dev stop` stops them all. `balise test` and `balise dev` leave their containers running; before deleting a project folder or a worktree, run `balise dev stop --volumes`, which removes its containers, network and volumes.{{#if front}} What a person does on a page (type, press a button{{/if}}{{#if mail_front}}, follow
   a mail's link{{/if}}{{#if front}}) is tested with `balise page --fill … --click …`, not only through the API.{{/if}}
4. Once a feature works, test it, then run `balise test` instead of `cargo test`: it starts
   the test database first{{#if front}}, and runs the front-end tests after{{/if}}.
5. Then run `balise audit`: it runs the tests with the instrumentation of dev and reports
   what their requests did, the most frequent first, each with its line and its fix: a
   budget gone past, a query in a loop, a full scan; the routes no test calls, with those whose input has other rules since the last audit, said once (write the test that calls them); the errors
   seen in `balise dev` since the last audit; and what changed since then, so that you see
   whether a fix helped. Fix each warning{{#if orm}}: `balise fix` applies the fixes that are
   safe, an index a query needs with its migration, an estimated total on a large table{{/if}}.{{#if orm}} `balise audit --scale` runs the tests again on
   tables filled to their declared size (`--rows 100000` for the others), and reports the
   queries that grow with the rows.{{/if}}
6. When the user asks for a release, `balise build` builds the production image with
   Docker: the binary alone{{#if front}}, the front end inside{{/if}}, plus one image for each
   extra service of `compose.yaml` (except `browser`) that has a `build:` section; with
   `build.output = "binary"` in `balise.toml`, that binary only, in `target/balise/` (extra
   services skipped). It refuses a project with errors{{#if orm}}, and the draft migration: freeze it first, `balise
   migrate freeze`{{/if}}.{{#if orm}}
7. You never read production yourself: ask the user to run the binary's `report` command
   where the app runs, `docker exec <container> /app/<name> report > report.json`, and to
   give you the file. `balise audit --from-prod report.json` imports it: the findings of
   every instance nobody handled, errors first, each with its id and its fix; the tables
   larger than their models declare, with the `expected_rows` to give them; the indexes
   never used and those likely missing; the most expensive queries. Once a fix is in the
   code, `balise audit --fixed <id>`; a finding right as it is, `balise audit --accept <id>
   --reason "…"`, a decision like the others. The next import shows a finding again only
   when it comes back in a version that has its fix. Balise reminds you, once, when a
   report would help.{{/if}}

## Layout

```
src/
  main.rs         declares one module per resource and starts the app; nothing else goes here
  orders/         one folder per resource
    mod.rs        handlers
    api.rs        inputs, outputs and errors: the contract with clients
    model.rs      data and state
    tests.rs      its tests, declared with `#[cfg(test)] mod tests;`
{{#if auth}}  users/          the `User` model: who signs in
  auth/           sign-up, sign-in and sign-out routes, the app's to adapt
{{/if}}{{#if orm}}  seeds/          the datasets of the dev database: `dev.rs` is loaded in a new one
migrations/       written by Balise from the models: never by hand, except data steps and `-- sql: written by hand`
build.rs          builds the app again when a migration changes
{{/if}}{{#if front}}frontend/
  src/balise/     the client of the API, generated: never edited by hand
  src/pages/      the pages, one folder per resource
  src/App.tsx     the routes of the pages
{{/if}}balise.toml       configuration, the app's own settings too; secrets come from environment variables, never from here
budgets.toml      per-handler budgets (`queries`, `response_size`, `body_size`, `timeout`)
clippy.toml       what application code does not use: `balise check` reports it
.balise/          the user's decisions (`policy.toml`) and approvals: never edited by hand
```

A new resource starts with `balise generate resource <name>`, its name in the plural
(`shops`; `--model Person` when the plural is irregular): its folder with its routes,
inputs and outputs{{#if orm}}, model{{/if}} and tests, its `mod` line{{#if orm}}, its rows in the dev dataset{{/if}}{{#if front}}, and
its pages in the front end{{/if}}, which compile and pass their tests as they are. Then fill it in,
rather than writing a resource from memory.{{#if auth}} It says whose rows it holds: `--owned`, each
user's, or `--public`, rows everyone reads and a signed-in user writes; `--public --owner`, rows
everyone reads and only the user who wrote each changes (`#[model(public, owned_by = User)]`: read
with `Post::get(db, id)`, write through `Post::owned_by(&user)`, never by checking the user by
hand); writes only some users may make, such as staff, are checked in a guard.{{/if}} Outside its folder, what it writes is between
`balise:<name>` marks, above the `balise:generate` lines it writes at: keep both.{{#if front}}
The one in `Home.tsx` is optional: without it, no link is added. Its pages are in English: rewrite
their text to your app's language.{{/if}}

`balise remove resource <name>` removes a resource: its folder, its `mod` line{{#if orm}}, its
lines in the datasets, between `// balise:<name>` and `// /balise:<name>`, and its tables
from the draft migration{{/if}}{{#if front}}, its pages and their routes{{/if}}. It refuses while other code uses it, and
says where. `balise add module <name>` turns on `mail`, `http`, `jobs` or `auth` (`--from` for `mail`);
`balise remove module <name>` turns one off: its feature in
the manifest, its settings in `balise.toml`, its tables{{#if orm}} (in the draft migration, so its rows go){{/if}} and its blocks of this
file, between `<!-- balise:module <name> -->` marks; it refuses while code uses its API, and says where.
It lists the lines of this file that still name the module: edit them by hand.

### Extra services

To run a sidecar or companion service alongside the app (a PDF renderer, a headless browser of
the app's own, a cache…), declare it in `compose.yaml`; place custom service code in a top-level
`services/<name>/` folder (ignored by the app's `.dockerignore`). Every service of `compose.yaml`
except `browser` (reserved for `balise page`) starts with `balise dev` and `balise dev start`,
appears in `balise dev status`, and stops with `balise dev stop`; Compose's `profiles:` keeps a
service out of both `balise dev` and `balise build`. With `build.output = "image"`, `balise build`
also builds every extra service that has a `build:` section (named from its `image:` repository, or
`<app>-<service>`). Pass a service's URL to the app as a `#[derive(Settings)]` variable in `app`'s
`environment:` (e.g. `BALISE_RENDER_URL=http://render:8080`), never as a constant.

## API in brief

- `use balise::prelude::*;` brings what handlers use.
- A route is an `async fn` with `#[get("/orders/{id}")]`, `#[post(…)]`, `#[put(…)]`,
  `#[patch(…)]` or `#[delete(…)]`, found on its own once its module is declared in `main.rs`.
  Paths never include the API prefix: `#[get("/orders")]` is served at `/api/orders`.
- Parameters: `Path<T>`, `Query<T>` and `Body<T>` where `T` derives `Input`; `page: PageParams`;
  `State<T>` for shared state; `RequestId`; `Headers` (`headers.bearer()`, `headers.get("x-api-key")`, `headers.bearer_is(cron.token.expose())`); a struct of settings (below).
- A value that changes between deployments or environments (a service's address, a token, a switch such as "sign-up open") is a setting, never a constant, and never `std::env::var`:
  `#[derive(Settings)] #[settings(section = "cron")] pub struct Cron { pub token: Secret, pub render_url: String, #[setting(default = "30s")] pub render_timeout: Duration, pub notify: Option<String> }`.
  It is a parameter of a handler, a guard, a task or a startup function: `cron: Cron`; `cron.token.expose()` is the secret's text (its `Debug` is `***`). A field without a default that is not an `Option` is required (`CFG0014`); a `Secret` is required in production only, and is never written in `balise.toml`. Values: `[cron] render_url = "…"` in `balise.toml`, `[env.prod.cron]` for one environment (`[env.test.cron]` for tests), or the variable `BALISE_CRON_RENDER_URL` (`BALISE_CRON_TOKEN`, or `BALISE_CRON_TOKEN_FILE`, for a secret). The derive writes `Clone` and `Debug`: do not derive them. `balise config check` lists them with where each is declared. In dev, set a variable in the shell or in `.env`, then run `balise dev start`: it passes the variables the app declares to its container. A test sets one for itself, never with `std::env::set_var`: `app.setting("cron.token", "s3cret")`.
- Return a struct that derives `Output`, a `Vec` of them, `Created<T>` (or `Created<Vec<T>>`), `NoContent`,
  `Redirect` or a `StoredFile`, or `Result<…>` of one of these: the status comes from the type. Errors are an
  enum that derives `AppError`, each variant with
  `#[error(status = 404, code = "ORD0001", message = "…", fix = "…")]`.
- A check that every route of a module needs (an administrator, a member of a team): one
  `#[balise::guard] async fn admins_only(…) -> Result<()>` in its `mod.rs`, taking services
  only. It runs before every route and channel of the module and of the modules under it,
  its error refusing the request, and the description of each route lists it. Never repeat
  the check in each handler.{{#if auth}} A role is a field of the user, and the routes it opens are
  a module of their own:

  ```rust
  // src/users/model.rs, then `balise migrate`
  #[field(default = false)]
  pub staff: bool,

  // src/support/mod.rs, with `use crate::users::model::{CurrentUser, User};`
  #[balise::guard]
  async fn staff_only(user: CurrentUser, db: Db) -> Result<()> {
      match User::get(db, user.id).await?.staff {
          true => Ok(()),
          false => Err(SupportError::NotStaff.into()),
      }
  }

  // a test, and `.with_staff(true)` on the user of the dev dataset
  let staff = User::fake().set(|u| u.staff = true).create(db).await?;
  app.sign_in_as(&staff).await;
  ```
{{/if}}
- Shared state: a `#[balise::state]` function returning `Shared<T>`, read with
  `State<Shared<T>>` and `.read().await` or `.write().await`.
- Logs: `balise::log::info!(order_id = id, "Order {id} paid")`, and `debug!`, `warn!`,
  `error!`: fields first, then the message.
- Background work: `balise::spawn(async move |…| { … })`; blocking code: `balise::blocking(|| …)`;
  to wait (pacing calls, a retry), in a task: `balise::sleep(duration).await`.
- Work a person or a script starts on the machine (import a file, repair rows, recompute
  totals, export data) is a command of the app, not a route nor a startup function:
  `#[balise::command] async fn import_prices(args: ImportPrices, db: Db, console: Console) ->
  Result<()>`, with a doc comment, which is its description; `use balise::Console;`. Its
  arguments are a struct with `#[derive(CommandArgs)]` (a unit struct for none), each field
  written one way: `file: String` is `<file>`, `limit: Option<u32>` is `--limit 10`,
  `dry_run: bool` is `--dry-run`, `tag: Vec<String>` is `--tag a --tag b`. Its name is the
  function's in kebab-case: `balise run import-prices prices.csv` in dev (from the project's
  root), `docker exec <container> /app/<name> import-prices /data/prices.csv` in production;
  `balise run` alone lists them. `console.line(…)` writes its result on stdout;
  `console.ask(…)` and `console.confirm(…)` ask at a terminal, before the first write
  (`CFG0021`), so give a flag such as `--yes` for a script. Its writes commit when it returns
  `Ok` (`db.commit()` between batches of a long one). It runs beside the app: jobs and mails
  it queues leave when the app runs, and what it publishes on a channel reaches no page. Never
  take a secret as an argument. A test runs one with
  `app.command(&["import-prices", "tests/prices.csv"]).run().await`, then `.assert_code(0)`,
  `.stdout()`, and `.answer("y")` before `.run()` for each question.
{{#if orm}}<!-- balise:module jobs -->
- Spawn or job: if losing the work on a restart matters (it must happen, be retried when a
  service is down, or wait), use a job; use `balise::spawn` for best-effort work that is fine to
  lose. A job is `#[balise::job] async fn read_listing(args: ReadListing, db: Db, http: Http) ->
  Result<()>`, its payload a struct with `#[derive(JobArgs)]` (text, numbers, ids, dates, enums,
  `Option`, `Vec`; a unit struct for none), one job per payload type. Queue it from a handler or
  another job with `jobs: Jobs`: `jobs.enqueue(ReadListing { listing })` (also `enqueue_in(payload,
  duration)` and `enqueue_at(payload, when)`), awaited, written in the request's transaction, so a
  failed request queues nothing, and run once it commits, after a restart too. An `Err`, a panic or a
  time out rolls back the attempt's writes and runs it again, 5 times with waits that double from
  30 s (`#[balise::job(attempts = 6, backoff = "30s", timeout = "2m", concurrency = 1, rate = "10/m", unique)]`,
  or the `[jobs]` settings); then it is given up (`JOB0003`) and kept with its error. `concurrency`
  (1 to 100) caps simultaneous runs of that job across all instances, and `rate` (`"<count>/<period>"`,
  rolling window, e.g. `"10/m"`, `"5/s"`, `"10/30s"`) caps how often it starts without burning
  attempts. With `unique`, queueing an equal payload
  while a run is pending or running skips adding a row and returns the pending job's id (a request
  made while the job runs is dropped, so the run may have read older data; `schedule` + `unique`
  skips a tick while a previous run is pending or running). What it writes to the database is done
  once; what it does to an outside service may be done twice, so make that safe to repeat. Split
  long work into jobs, each enqueueing the next: a step that failed restarts alone. Do not rename a
  job's function while jobs are queued. A job that runs by itself has `schedule`, a cron of five
  fields, in `jobs.timezone` (`UTC` by default): `#[balise::job(schedule = "0 3 * * *")] async fn
  refresh_all(db: Db, jobs: Jobs) -> Result<()>`, no payload, one run per period whatever the number
  of instances, the runs missed while the app was down made up for by one; a test calls its
  function. `jobs.failed()` and `jobs.retry(&id)` serve a "Retry"
  button in a route of the app. `enqueue` returns the job's id: store it, and `jobs.cancel(&id)`
  removes the job while it waits (`JOB0011` if a worker runs it now). In tests, `send()` has run the jobs it queued; `app.jobs().run().await`
  runs the delayed ones and the retries without waiting, `.pending()` and `.failed()` read what is
  left. Call a job's function directly to test its body.
<!-- /balise:module jobs -->
{{/if}}- Work to do when the app starts, such as resuming what a restart interrupted:
  `#[balise::startup] async fn resume(db: Db) -> Result<()>`, run on every start, in every
  instance, before the first request; write it to be safe to repeat, and claim a row before
  working on it. An error stops the app (`RUN0013`). Tests and `balise seed` do not run it.
- Realtime, when the user asks for it: a channel is an `async fn shop_orders` with
  `#[channel("/shops/{shop_id}/orders")]` returning `Result<Channel<E>>`, `E` the `Output` of
  its events, its error refusing the subscription; publish with `channels: Channels` and
  `channels.publish(shop_orders(shop_id), event)`, sent once the request succeeds. Clients
  send through routes. In tests, `app.subscribe(path).await`, then `.next().await`.
- Mails, with the `"mail"` feature of the `balise` dependency, added when the user asks for
  it. Without the module (`Mailer` does not compile), turn it on with
  `balise add module mail` (with `--from "App <no-reply@example.com>"` when the sender is
  known). Then `mailer: Mailer`, then `mailer.send(Mail { to, subject, text, html })`, awaited, sent
  once the request succeeds. In dev they are captured, never sent: `balise mails`; in tests,
  `app.mails().await`. To turn it off again: `balise remove module mail`.
<!-- balise:module http -->
- Another service (the `"http"` feature, already in this project): `http: Http`, then
  `let rates: T = http.get(url).query("base", "EUR").bearer(&key).json().await?`, `T` an
  `Input` (its types are read, its rules and fields it does not declare are not); `Map<T>` is an
  object of any keys, `{"USD": 1.08}`; `JsonValue` is any JSON, read with `value["a"][0].as_str()`
  (`.json::<JsonValue>()` takes any root, `Vec<T>` a root list of `Input`s). Declare only the
  fields you read, not the whole answer: the others are ignored. A declared one that changes type, or is
  required and goes missing (removed, renamed), is `UPS0004`; a missing `Option<T>` field is not an error.
  Use `JsonValue` to declare none, for an answer stored or passed on as it came, or whose shape varies: a
  missing key is then `null`, not an error. An empty body fails
  (`UPS0004`): if a service answers one, or `null`, when it has nothing, read `Option<T>`. Read keys from settings (`#[derive(Settings)]`), never write them in the code.
  A service that fails is a `502`, or a `504` when too slow, with a `UPS` code (`balise explain
  UPS0002`); `http.timeout` (10 s) bounds a call. A service with its own certificate is trusted per
  call with `.pinned("sha256:<64 hex>")` (SPKI SHA-256, `https://` only; wrong key is `502`
  `UPS0011` before sending the request, malformed pin or `http://` is `500` `UPS0012`). A route that
  answers on a status itself reads `.send().await?` and `response.status()`; also to get both
  `response.text()?` and `response.json::<T>()?` from one call. A stream of
  server-sent events is read one by one, in a `balise::spawn` task:
  `let mut events = http.get(url).events().await?;` then `while let Some(event) =
  events.next().await? { … }` (`event.name()`, `event.json::<T>()`); a cut is `UPS0013`, and the app
  reopens with `.last_event_id(…)`. In tests nothing
  reaches the network: `app.fake_http(url).json(json!({ … }))` (any method, `.method("POST")`
  limits it), `.status(503).empty()`, `.timeout()`, `.key("sha256:…")` to check `.pinned(…)`,
  `.query("codePostal", "75001")` to answer by parameter, `.once()` to answer one call, in order,
  and `app.http_calls()` (`call.query("name")`); a stream is faked with
  `.events().event(FakeEvent::json(json!({ … }))).end()` (or `.cut()`, `.silent()`); a call with no fake fails with `UPS0008`, one
  after its `.once()` fakes `UPS0010`. A test calls a function that takes `&Http`, such as the body
  of a task, with `&app.http()` (`app.http()` when it takes `Http` by value): no route is needed. To write while a request waits for a service,
  `.during_call(url, async || { … })` on it, before `.send()` (`UPS0016` if it never calls it). An `AppError` may
  be a `502`, `503` or `504` for a service the route depends on.
  JSON kept as text is read by `from_json_text(&text)?` on any `Input`.
<!-- /balise:module http -->

{{#if orm}}## Data

- A model is a struct with `#[derive(Model)]`, stored in a table: its first field is its id,
  `pub id: ShopId,` (an alias the derive writes), and `shop: BelongsTo<Shop>` refers to
  another model. `balise schema` shows each table with the SQL type of each column.
- Field types: text, integers up to `i64`, `bool`, `f64`, `DateTime`, `Date`, `Time`, enums
  that derive `Enum`, `Option` of them; `Json<T>` for a document, `T` deriving `Input` and
  `Output`, or `JsonValue` for a document of any shape. Amounts are integers of minor units: `price_cents: i64`, never `f64`.
- A file kept with a row: an `Input` field `#[input(max_size = "2MB", types("image/png"))]
  logo: File`, then `input.logo.store("shops/logos").await?`, a `StoredFile` the model holds,
  `pub logo: Option<StoredFile>`. A route that returns it sends the file, behind its guards;
  an `Output` never holds it{{/if}}{{#if orm_front}}, a page shows it with
  `<img src={shops.logo.url({ params: { id } })} />`{{/if}}{{#if orm}}. Replacing or clearing it with an update trashes the old file after the commit: no `old.delete()` needed.
- A handler that reads the database takes `db: Db`. By id: `Shop::get(db, id).await?` (none:
  `404`). A row that may be gone: `Shop::query().filter(|s| s.id.eq(id)).first(db)`, an
  `Option`; never `let Ok(..)` or `.ok()` on `get`, which drops every other error too.
  Otherwise `Shop::query()`, with `.filter(|s| s.name.eq(name))` and
  `.order_by(|s| s.created_at.desc())` (by a value of another table, never in Rust after reading
  the rows: `.order_by(|p| p.visits.filter(|v| v.starts_at.gte(now)).min(|v| v.starts_at).asc())`,
  a `HasMany` of the model, `.owned_by(owner)` first when its rows have owners; the rows without
  one come last, and a cursor pages it), ending with `.page(db, page)` for a list (a
  `Page<T>` with `next_cursor` and `prev_cursor`, turned into a page of views with
  `.map(f)`; `.with_total()` after it counts the list), `.page_numbered(db, page)` for a
  screen with page numbers (a `NumberedPage<T>`), `.one(db)`, `.first(db)` (an `Option`),
  `.count(db)`, or `.limit(n).all(db)`. Over the rows a query matches, its owner's too:
  `.sum(db, |o| o.quantity)` (an `i64`, `0` for none), `.avg(…)`, `.min(…)`, `.max(…)` (an
  `Option`).
- A model `owned_by` its users says whose rows first, then reads them the same way:
  `Order::owned_by(owner).get(db, id)`, `Order::owned_by(owner).query()`, or
  `Order::all_owners("reason").query()` for an admin screen. Nothing in the database stops
  `all_owners`: the guard of its route decides who reads the rows, and a route without one
  is a warning (`DEV0022`). The owner of a parent reads its children with no `all_owners`:
  `Order::through(|o| o.shop).owned_by(&user).query()` reads the orders of the shops the user
  owns, each order still its customer's.
- Relations: `shop: BelongsTo<Shop>` holds the id, `order.shop.id()`; its other side,
  `orders: HasMany<Order>` on `Shop`, has no column. Load them with the rows, one query each:
  `.with(|o| o.shop)` on a query or a `get`, then `order.shop.loaded()` (`&Shop`). A
  `HasMany` is bounded like a query: `.with(|s| s.orders.order_by(…).limit(20))`, or
  `.unbounded("reason")`; to an owned model, it says whose: `s.orders.owned_by(owner)`.
  Reading a relation not loaded panics (`DB0032`): it never runs a query. A view with
  `#[output(from = Order)]` turns a loaded `shop` into its `ShopView` field, a loaded `HasMany`
  such as `lines` into a `Vec<LineView>` field (no loop written by hand), or, loaded or not, a
  relation into its id, `shop: ShopId`. A field the model does not have is computed from the row, on the
  field: `#[output(from = |order| order.photo.is_some())] has_photo: bool`, not a conversion written by hand.
  A count or a sum over a `HasMany` is such a field,
  `#[output(from = |order| order.lines.loaded().len() as u64)] line_count: u64`, a display
  value: a relation loaded with `.limit(n)` stops at `n`. An exact one comes from the grouped
  query below: the field is `#[output(given)] line_count: u64`, and
  `.map(…)` builds `OrderRow::from(order, lines.take(order.id).len() as u64)`: given values in
  declaration order, and no `order.into()`. A field only one route has goes in a view of its
  own. Never fill a plain `Output` field by field.
- What goes with a page and is not a relation: read it in one query with
  `.filter(|o| o.user.is_in(users.ids())).unbounded("at most 100 users of 20 orders")`,
  `.all(db)`, then `.group_by(|o| o.user.id())` (or `.index_by(…)` for one each), and
  `take(user.id)` in `.map(…)` (`take` removes the value and needs `&mut`: `let mut orders = …`). `users` is a page, or a list read with `.limit(n)`: a `Vec` has
  `.ids()` too. That `.unbounded` is no decision for the user: the page or the list
  bounds it. Do not swap it for a `.with(…limit(n))` that truncates what you count.
- What a query cannot say: `db.sql::<T>("SELECT …", (param,))` with `#[derive(Row)]` on `T`;
  `balise check` reads it against the models. On a table whose rows have an owner, it says
  why it reads them without that scope: `db.raw_unscoped("reason").sql::<T>(…)`.
- Declare how many rows a table will hold, `#[model(expected_rows = "1M")]` (`"500"`,
  `"250k"`): from 100k, `balise check` warns about a query no index serves, and a list
  counts with `.with_estimated_total()`, not `.with_total()`.
- Rules and constraints go on the model's fields, once: `#[field(min = 1, max = 100)]`,
  `length(max = 500)`, `email`, `unique`, `default = …`, `on_delete = cascade`
  (the default, `restrict`, refuses to delete a parent with children: `409` `DB0029`),
  `check = "…"`; `#[unique(a, b)]` and `#[index(a, b)]` on the model, and `when(is_cover = true)` as the
  last item of either when the key holds for some rows only (one cover per property). An input with
  `#[input(model = Shop)]` inherits the rules of the fields of the same name; it can add
  rules, never loosen them. A violation is an error naming the field (`409`, `422`).
- One of several optional fields: `#[input(at_least_one(url, content))]` on the `Input`
  (`Option<…>` fields); when none is given, each says `422` `VAL0006` on the field, never in
  the handler.
- Which rule reaches the client: `min`, `max`, `length`, `email`, `url`, `one_of`,
  `at_least_one` and `refuse` are checked on an input, answered `422` `VAL0006` on the field, and written to `rules.ts`,
  so a form shows them next to the field; `check = "…"` is SQL, for the database only, never
  evaluated by an input, the client or the factory (`422` `DB0030`, with the SQL). A rule with
  a message a customer reads, such as refusing free webmail addresses, is declared on the
  field, never in the handler: `#[field(refuse(ends_with("@gmail.com", "@yahoo.com"), message
  = "must be a work address"))]` (`equals`, `starts_with`, `ends_with`, `contains`, ignoring
  ASCII case, texts in ASCII; the message continues the field's name). The factory and the seed then draw
  values it lets through. `length` counts the items of a `Vec` too: "at least one line, at
  most 50" is `#[input(length(min = 1, max = 50))] lines: Vec<…>`, `422` `VAL0006`
  on `lines`.
- Insert: `Shop::create(db, NewShop { … }).await?`, `NewShop` written by the derive with
  every field but `id`, the timestamps and those with a default, set with
  `NewShop { … }.with_<field>(value)`. Insert or update on a unique key:
  `Shop::upsert(db, NewShop { … }, |s| s.name)`. Change or delete a row once locked:
  `let shop = Shop::get(db, id).for_update().await?;` then `shop.update(db, |s| s.name = name)`
  or `shop.delete(db)`; a patch input: `shop.update(db, |s| input.apply_to(s))`. A row
  several people edit from a form: its input also takes the `updated_at` the page read, and
  `shop.unchanged_since(input.updated_at)?` refuses a save from an older copy before the
  update (`balise explain DB0049`).
- Counters and bulk changes in SQL, without a lock:
  `Shop::query().filter(|s| s.id.eq(id)).update(db, |s| s.visits.increment(1))`.
  What is taken only when there is enough, a stock or a balance, is one such query with its
  condition, never a read then a write: `.filter(|p| p.id.eq(id)).filter(|p|
  p.stock.gte(quantity)).update(db, |p| p.stock.decrement(quantity))`, which gives how many
  rows changed; `0` is not enough, an error of `api.rs` that rolls back the request's writes.
  Emptying an optional column on many rows is `.update(db, |m| m.read_at.clear())`.
- A request's writes are one transaction, committed when the handler returns `Ok` and rolled
  back on an error. A task (`balise::spawn(async move |db: Db| …)`) has its own; never
  capture the request's `db` in it. A task starts once its request has committed, and not at
  all if the request fails: it reads what the request wrote, with no wait. A long import is
  a task, a job or a `#[balise::startup]` function that writes a batch and a progress row, then
  calls `db.commit().await?`: the progress is visible and a failure keeps the earlier batches
  (refused in a request and inside `db.transaction`; make a job that commits resumable).
- In dev, a request line ending with `; warning PERF0001` names a slow pattern of its
  queries, shown in full above it once: a query in a loop, the same rows read twice, a write
  per row, a transaction waiting without a query. Apply its fix, at its line. A `PERF0005`
  full scan is information: add the index it names when the table will hold many rows.
- The models are the source of the schema: never write `CREATE TABLE`, `ALTER TABLE`, or a
  migration of another tool. `balise dev` writes the draft migration
  (`migrations/draft/up.sql`) after each build, and applies it to the dev database, which
  keeps its rows. Outside `balise dev`: `balise migrate`.
- Rename a field with `balise rename shops.name title`: it renames it in the model and
  records the rename in the draft, which keeps the data; `balise check` then shows each use
  of the old name. A field renamed by hand, or removed, is a question asked as an error:
  answer it with `balise migrate --rename shops.name=title`, or `--drop shops.name`.
- A new required field of a table with rows: write the `UPDATE` that fills it under the
  `-- write:` line of the draft, then delete that line. What a dropped field or table holds
  moves under its `-- before drop:` line, before the drops: an `INSERT … SELECT` into the
  table that replaces it. `balise check` runs what you write
  against a database of the migrations, and points at the line that fails.
- SQL that no such line asks for, such as a backfill that gives each existing row the row of
  a new enum variant: `balise migrate --sql`, then write it under `-- sql: written by hand`,
  at the end of the draft. It runs after the generated changes, and is kept and frozen with
  them. Written anywhere else, it is refused (`DB0058`) rather than erased.
- Once the change works: `balise migrate freeze`, which makes the draft a migration, never
  edited afterwards. It first runs the draft on rows: a data step that leaves some out is
  refused (`DB0047`). A breaking change (`DB0008`) is the user's decision: tell them.
- Until a migration is frozen, no database outside dev has the tables: the draft creates
  each one whole, a rename or a new required field has no rows to keep, and the dev rows
  are rebuilt. A change to keep the rows of a deployed database starts from a migration
  frozen with what is deployed: freeze it before the change, never with it.

{{/if}}{{#if auth}}<!-- balise:module auth -->
## Users

- `User`, in `src/users/model.rs`, is a model of the app: add its fields there.
  `#[auth::user]` checks the fields sign-in reads. The routes of `src/auth/` sign up, sign
  in, sign out and read the signed-in user, `GET /auth/me`: they belong to the app too.
- A handler for signed-in users takes `user: CurrentUser`
  (`use crate::users::model::CurrentUser;`): `user.id` is theirs, and a request without a
  session is answered `401` (`AUTH0004`) before the handler runs. Read the rest with
  `User::get(db, user.id)`.
- Never return a `User`, which holds the hash of the password: return a view, such as
  `CurrentUserView` in `src/auth/api.rs`.
- Requests that change something, sent by a page of another site, are refused (`SEC0001`):
  Balise reads what the browser says of their origin, with nothing for a route or the
  client to send. A request from another server or `curl` has neither header, nor a user's
  cookie, and goes through: it signs in like any client. Write no protection of your own.
  A front end served from another origin is named in `security.trusted_origins`.
- Passwords: `auth::hash_password(&password).await?` into `password_hash`. Sign in only
  with `User::authenticate(db, identifier, password)`, which counts the failures, then
  `sessions: Sessions` and `sessions.sign_in(&user.id)`; `sessions.sign_out()`,
  `sessions.revoke_all(&user.id)` after a password change. Identifiers are kept as
  `auth::normalize` writes them. In production, sessions use a `Secure` cookie
  (`__Host-balise_session`) and require HTTPS: an `http://` `app.url` outside bare loopback
  is refused (`AUTH0007`).
- Accounts from the machine that runs the app, with its configuration and database, even
  when sign-up is closed: `./app user create` asks for the email or username, the password and
  each required field of `User` (an option each, `--display-name`; `--help` lists them), and
  `./app user password` changes a password, ends the sessions and lifts the wait after failed
  sign-ins. On a deployed app, `docker exec -it <container> /app/<name> user password ann`; in
  a script, everything given and the password on stdin, never an argument:
  `printf '%s\n' "$PASSWORD" | ./app user create ann --password-stdin`. In dev,
  `balise run user create`. The password's length
  is declared once, on the model: `#[field(password_length(min = 8, max = 128))]` on
  `password_hash`, which inputs with `#[input(model = User)]` inherit on their `password`;
  without it both commands stop (`AUTH0013`). A required field that cannot be typed (a file, a
  relation, `Json`, a list) stops `user create` (`AUTH0008`): make it an `Option` or give it a
  default.
- Rows of each user: `#[model(owned_by = User)]` with `user: BelongsTo<User>`, as
  `src/orders/` does. Read them with `Order::owned_by(&user)`, then `.get(db, id)` or
  `.query()`: another user's row is a `404`. A new row takes `user: user.owner()`, never an
  id from an input. A helper that creates or reads a user's rows takes `owner: Owner<User>`
  (`Copy`): `user.owner()` in a route, `Owner::trusted(ann.id, "…")` once in a seed.
- A test signs in with `app.sign_in_as(&user)`, a user from `User::fake().create(db)`; the
  next requests of its `app` carry the session; it skips sign-in, so no email
  confirmation. The routes of `src/auth/` have their own tests.
{{/if}}{{#if email}}- In dev, sign in as `ann@example.com`, password `password`: the `dev` dataset creates this account.
- Sign-up answers the same whether an email has an account or not, and a mail says the
  rest: keep it so, or anyone can list the accounts. `auth.sign_up` in `balise.toml` says
  when the password is chosen: `link` (the default), from the confirmation mail's link,
  so that nobody chooses the password of someone else's address; `password`, at sign-up.
- The links of mails: `user.link(db, auth::Purpose::ResetPassword)` gives
  `{app.url}/reset-password?token=…`, or none after 3 in an hour, then send no mail;
  `User::redeem(db, purpose, &token)` gives the user once. In dev, `balise mails` shows the
  last mails with their links: follow them to test a sign-up. In tests, `app.mails().await`
  and `mail.links()`. In production, `app.url` is the address users open the app at, and
  must use `https://` outside `localhost`.
{{/if}}{{#if username}}- In dev, sign in as `ann`, password `password`: the `dev` dataset creates this account.
- Without mail, a forgotten password cannot be reset by the user: nothing proves who they are.
{{/if}}{{#if auth_front}}- On the front end, `useCurrentUser()` from `src/pages/auth/useCurrentUser.ts` gives the
  signed-in user, `null` when nobody is; pages for signed-in users go under the guarded
  layout route (`<Route element={<RequireUser><Outlet /></RequireUser>}>`) in `App.tsx`,
  above `{/* balise:generate guarded routes */}`, which sends anyone else to `/sign-in`
  and back.
{{/if}}{{#if auth}}<!-- /balise:module auth -->

{{/if}}{{#if front}}## Front end

- `frontend/` is a React app (Vite, TypeScript, react-router). `balise dev` serves it with
  the API on one origin: the pages at `/`, the API under `/api`. It installs its packages
  and runs `pnpm dev`, whose lines are in the logs, starting with `Front end:`.
- `frontend/src/balise/` is the client of the API, generated from its Rust types: there
  from the start, then written again by `balise dev` after each build and by `balise check`,
  when the API changes. Never edit it, and call the API
  through it only, never with `fetch` (`balise check` refuses it, `WEB0001`). Only what the
  client cannot do is written by hand, with the reason on the line above:
  `// balise:allow WEB0001 <what the client cannot do>`. A type of the client that lacks a
  field follows its Rust type: change the Rust type.
- You do not see the browser: what a page throws is in `balise logs` (`WEB0002`), at its
  line in `frontend/src/`, and each call to the API says the page that made it (`page`).
  To see a page as a user sees it, `balise page /orders --as <user>` renders it in a
  headless browser, signed in as a user of the dev database (`--as` left out: a visitor):
  its text, its links with where they lead, the values of its fields, its console errors
  at their line, its calls with their status, and the channels it listens to; a map,
  canvas or video that has no size is listed under `No size`: read it before saying a
  screen works. Run it after a change of a page, before saying it works; a detail page is
  opened by a link of the list.
  To type and press as a person does, add `--fill "Quantity=2"`, `--click "Create"`,
  `--drag "Radius handle -> +100,0"` and `--wait 1s`, as many as needed, run in order once
  the page has settled: the report is of the page they lead to, with the calls they made
  and the errors the page shows under its fields (a label or a text must match whole, a
  list's lines by `name`: `lines.1.product`; of several with one name, `"Delete#2"` is the
  second, and DEV0032 lists them). Use `--wait <duration>` after `--fill` (or at the end
  before the report) when a search or save waits on a timer before calling the API. For a
  canvas or map, click a point with `--click "canvas@50%,50%"` or `--click "@400,300"`
  (CSS px or `%`, `#N` before `@`; points and drags fall back to CSS selectors when no
  accessible name matches) and drag with `--drag "<from> -> <to>"` (target, `@x,y`, or a
  relative `+100,0` end). A
  `confirm`, `prompt` or `beforeunload` the page opens is dismissed unless `--dialog
  accept`, `--dialog dismiss` or `--dialog "accept=<text>"` answers it, one each, in
  order; every dialog is listed under `Dialogs` with what it got. One
  budget, `page.timeout`, covers the whole run. The window is 1280×800, light, in the
  machine's time zone; the first line says what the page measured. Check the layouts people
  use: `--phone` (390×844, safe area 47 top and 34 bottom), `--theme dark`, `--width`,
  `--height`, `--timezone Europe/Paris`, `--safe-area top=47,bottom=34`. `--inspect
  ".shell"` gives the box and computed style of what the selector matches (`--style
  height,top` adds properties), `--screenshot` writes a PNG under `.balise/dev/screenshots/`
  and says its path: read it with your file tool.
- `frontend/pnpm-workspace.yaml` protects the project from compromised packages: no version
  under 7 days old, no trust downgrade, no install script. When pnpm refuses a package
  (`DEP0001` to `DEP0003`, or `DEP0013` for a package that came with the one you added), follow the fix; never lower these settings yourself: it is the
  user's decision.
- In a component, read and change through the hooks of `@/balise/react`, which keep what
  they read and read it again after a change of its resource:
  - `const { data, error, isPending } = useQuery(orders.get, { params: { id } });`: check
    `isPending`, then `error`, then use `data`, typed as the route's `Output`;
  - `useInfiniteQuery(orders.list, { query })` for a `Page<T>`: `data.items`,
    `fetchNextPage()`, `hasNextPage`;
  - `const update = useMutation(orders.update, { onSuccess })`, then
    `update.mutate({ params: { id }, body: { quantity: 2 } })`; `update.isPending`,
    `update.error`;
  - a form: `const form = useForm(orders.update, { params: { id }, values, onSuccess })`,
    `<form noValidate onSubmit={form.submit}>`, `<input {...form.field("quantity")} />`, its error
    `form.errors.quantity?.message` under it, `form.error` for one of no field,
    `form.isPending`. When an input shows another form than the one sent (euros for cents, a
    date for an ISO `DateTime`), pass `{ format, parse }` as `form.field("unitPriceCents",
    { format, parse })` (`parse` returns `undefined` when text does not parse, which shows
    `VAL0005` under the field and blocks `validate` and `submit`; use Rust `Date` for a
    zoneless calendar day, and pick UTC or local midnight explicitly for a `DateTime`).
    `noValidate` is needed: without it the browser checks `type="url"`,
    `type="email"`, `required`, `min`… first and refuses to submit, so `submit` never runs
    and no message shows. It checks the API's rules before sending, and puts the API's
    refusals under their fields: write no validation of your own. In a form in steps, "Next"
    goes on only if `form.validate(["name", "address"])`, the fields of the step, is `true`:
    it shows their errors and sends nothing. A save refused as a
    concurrent edit (`DB0049`) keeps what was typed; with `read: orders.get` in its options
    `form.conflict` is `{ current, mine }`, then `form.keepMine()` or `form.takeCurrent()`:
    write no recovery of your own;
  - a channel: `const live = useChannel(orders.shopOrders, { params: { shopId } }, {
    onEvent })` while the component is shown; each event reads its resource again, so the
    reads above stay as they are on the server; `live.last`, `live.status`.
- Outside a component, `import { orders } from "@/balise";` then
  `const res = await orders.update({ params: { id }, body: { quantity: 2 } });`: `res.ok`
  then `res.data`, or `res.error`. A call never throws;
  `orders.list({ query }, { signal })` aborts with its signal and gives `HTTP0017` in
  `res.error`: ignore that result, never show it.
- An error has its `code`, its `message` and `fields`, by field: show
  `error.fields.quantity?.message` under its input.
- Names are camelCase in TypeScript (`unitPriceCents` for `unit_price_cents`).
- A list returns a `Page<T>` (`items`, `nextCursor`, `hasMore`) for infinite scroll, or a
  `NumberedPage<T>` (`page`, `totalPages`) for page controls, with `query: { page: 2 }`.
- `validate("CreateOrder", value)` checks a value with the API's rules before sending it,
  and gives the same codes, rules, params and messages as the API.
- To show messages in another language, call `configure({ messages })` once, in
  `frontend/src/main.tsx`: it gets each error as `{ code, rule, params, message }` and returns
  the text to show, or `undefined` to keep the English. Key a field error by its `rule`
  (`length`, `required`), any other error by its `code`; never match on the English message.
  `balise explain VAL0006` lists the rules and their params. Balise ships no translations.

{{/if}}## Tests

- A test is `#[balise::test] async fn name() -> Result<()>`, in the resource's `tests.rs`,
  with `use balise::test::*;`.
- With `app: TestApp`, a test calls the routes, in the process: `app.post("/orders")`, the
  path as in the route's attribute, then `.body(input)`, `.query("status=paid")`,
  `.send().await`. Check the response by its type: `res.assert_status(201)`, then
  `let order: OrderView = res.json();`; an error with `res.error().code()` and
  `res.error().fields()`. A body the app must refuse is written with `json!({ … })`.
  A helper returns it as a `JsonValue`; a test then changes it with `body["key"] = json!(…)`,
  or drops a required field with `body.remove("key")`.
- A route whose input holds files is sent a form: `.field("caption", "New")`, and
  `.file("logo", TestFile::sample("logo.png"))` for each file, whose content is of the type
  its extension names; `.size(3 * 1024 * 1024)` for a route's limits.
- `app.file_exists(&photo)` says whether a stored file is still on the disk (a regular file; a
  directory in its place is `false`). After `send()`, the files of deleted or replaced rows are
  already gone: assert `!app.file_exists(&photo)`, never a path built from the storage.
{{#if orm}}- With `db: Db`, a test has a database of its own, with the schema of the migrations and
  no rows, dropped when it ends; `app: TestApp` and `db: Db` together share it.
- Factories build valid rows of fake values, realistic for each field's name: a test only
  sets what it checks. `Order::fake().create(db).await?` creates the rows an order refers
  to; `.set(|o| o.quantity = 3)` sets fields, `.set(|o| o.shop = shop.id.into())` gives a
  parent, `.owned_by(&user)` an owner; `.create_many(db, 20)` creates several. An optional
  file is left empty: `.set(|s| s.logo = Some(StoredFile::sample("logo.png")))`. A `check`
  that ties several fields is met once, on the model: `#[field(check = "…", fake = 0)]` says
  what the factory gives that field; one test that needs another value uses `.set`. A test needs no lock: it makes its rows as
  they must be, or changes them through their route.
- Fake emails and URLs use the reserved domains `example.com`, `example.org` or `example.net`,
  so a fake value never lands on a real domain. A rule that accepts only other domains, such
  as a company address, is set with `#[field(fake = …)]`.
- An input has one too: `CreateOrder::fake().set(|i| i.quantity = 3)`; `#[input(fake = …)]`
  sets a field's fake value once on the struct (for an optional field left empty, or an
  app-side check).
- Fake values come from a seed: a failing test prints it, and `BALISE_SEED=… cargo test name`
  draws the same values again.
  `balise audit` runs the tests with `BALISE_SEED=1`, so that two audits of the same code report
  the same; a test whose result depends on a value sets it.
- `balise seed dev` empties the dev database and loads the `dev` dataset again:
  `#[balise::seed] async fn dev(db: Db) -> Result<()>` in `src/seeds/dev.rs`, written with
  the factories. Keep it up to date when you add a model, so that each screen shows data.
{{/if}}{{#if front}}- The front end's logic (`frontend/src/lib/price.ts`) is tested beside it, in
  `price.test.ts`, with `import { expect, test } from "vitest"`; `@/` imports work.
  `balise test` runs both sides, `balise test price` filters both (a front-end test by its
  file's path), and `--only front` or `--only back` runs one. No DOM library is installed:
  `balise page` checks what a page does.
{{/if}}
## Rules

- No mutable state outside Balise: no `static mut`, `std::sync::Mutex` or `RefCell`.
- No `println!`, `print!`, `eprintln!`, `eprint!` or `dbg!`: use `balise::log`, and in a
  command, `console.line(…)` for its output.
- No `std::thread::spawn`, `tokio::spawn` or `spawn_blocking`: use `balise::spawn` and
  `balise::blocking`.
- Never edit `.balise/policy.toml`: it says what the user decides, and only they change it.
  Never edit `.balise/approvals.toml` either: `balise approve` writes it{{#if orm}}, nor
  `perf-baseline.toml`, the findings the user recorded as known, nor
  `.balise/prod-findings.toml`, which `balise audit --fixed` and `--accept` write{{/if}}.
- Every route has a budget of queries and of response size, deduced from its shape; a test
  whose request goes past it fails (`PERF0010`). Read fewer rows first: `.with(…)`,
  `get_many`, a page. A route that needs more raises it in `budgets.toml`
  (`balise explain budgets`): raising a budget is a sensitive decision, as is
  `balise migrate freeze --breaking`{{#if orm}}, and accepting a finding on a query that is right
  as it is, `.accept(PERF0007, "why it is right")` (`PERF0001`, `PERF0003`, `PERF0005`,
  `PERF0007` to `PERF0009`), which comes back when its table's declared size grows tenfold, an
  escape hatch, `all_owners("reason")`, `raw_unscoped("reason")` or `.unbounded("reason")`,
  decided for its function and its reason{{/if}}, and a new dependency. `balise check` lists each one pending; `balise approve`
  lists them with who decides. When `.balise/policy.toml` gives it to you, decide it with
  `balise approve <id> --reason "…"`, why it is right, or change the code instead; when it
  gives it to the user, tell them what you changed and why, and ask them to run
  `balise approve`. A decision of the user is no reason to stop or to work around it: make
  the change it needs, finish the task, and leave the decision pending. An `.unbounded`
  on a filter of `is_in(page.ids())`, a page's or a bounded list's, is none: `balise check` does not list it. `balise approvals`
  lists the decisions taken.
- Add a dependency only with `balise add crate <name>`{{#if front}} or `balise add npm <package>`{{/if}}, never with
  `cargo add`{{#if front}}, `pnpm add`, `npm install`{{/if}} or by editing the manifest: it checks the name is
  not made to look like a popular one, takes the newest version 7 days old, and refuses
  install scripts and known advisories. A name it does not find (`DEP0005`) or finds close
  to another (`DEP0007`) is checked on its page, never retried with a guess. Each new
  dependency is a sensitive decision, `dependency.crate.<name>` or `dependency.npm.<name>`.
{{#if plain_postgres}}- A model with a `Point` or a `Polygon` needs PostGIS, which the `postgres` image of this project's
  `compose.yaml` does not have (`DB0051`): run `balise add postgis` once, before the first
  migration with such a field. It switches the dev database to the PostGIS image of the same
  major version on the same volume, checks it, and puts everything back if a step fails
  (`DEV0039`). It does not touch production, which needs PostGIS too: say so to the user.
{{/if}}
## Debugging

Investigate through Balise, never inside its dependencies:

- `balise routes`: every route, its handler and limits;
- `balise why GET /api/orders/order_…`: which route answers a request, or why none does;
- `balise trace <request_id>`: what happened to a request (the `request_id` of a response);
- `balise logs`: recent events, `--code <CODE>`, `--level warn`, `--since 10m`;
{{#if orm}}<!-- balise:module jobs -->
- `balise jobs`: the job queue of the dev database, `--failed` for the jobs given up with their
  error, `--job <name>` for one function; `balise jobs retry <id>` (or `--all-failed`) puts a job
  given up back in the queue, after you fixed what it failed on; `balise jobs cancel <id>` removes
  a job that waits or was given up. To follow a chain of jobs, do not poll it: `balise dev` says
  each step, and `balise logs --job <name|id>` gives those of one job;
<!-- /balise:module jobs -->
{{/if}}{{#if mail}}<!-- balise:module mail -->
- `balise mails`: the last mails the app sent in dev, captured and never sent, with their
  links to follow (it waits for one just queued, up to `call.settle`){{/if}}{{#if mail_front}}; a link of the app
  comes with `balise page '<path>'` to open it and press its button{{/if}}{{#if mail}};
<!-- /balise:module mail -->
{{/if}}{{#if front}}- `balise page <path> [--as <user>] [--fill "label=value"] [--click "text"] [--dialog accept] [--session <name>] [--phone] [--theme dark] [--inspect <selector>] [--screenshot]`:
  a page of the front end rendered in a headless browser, signed in as a user of the dev
  database or as a visitor: its text, links, fields, console errors, calls to the API, each
  failed one with its `request_id`, and channels. `--fill` and `--click` act on it in order
  (the `actions` array of its tool: `["fill Quantity=2", "click Create"]`; `Delete#2` is the
  second control or field of that name); `--dialog accept|dismiss|accept=<text>`
  (`"dialog accept"` in `actions`) answers the dialogs the page opens; `--phone`,
  `--width`, `--height`, `--theme`, `--timezone` and `--safe-area` set the window, the
  colour scheme, the time zone and the safe area, `--inspect` and `--style` read the box
  and computed style of elements, `--screenshot` writes a PNG{{/if}}{{#if mail_front}}, and a mail's
  link, `balise page '<path>'` as `balise mails` says, is opened and pressed the same way{{/if}}{{#if front}}.
  A session lasts across commands only when asked: `--session <name>` on `balise page` and
  `balise call` keeps the sign-in of `--as` and the cookies the app sets (a confirmation
  page opens one), and says so in a `session:` line;
{{/if}}- `balise call <METHOD> <path> [--as <user>] [--body '<json>'] [--header 'Name: value']
  [--bearer <token>]`: a route of the app
  `balise dev` runs, called as a user of the dev database without signing in (`--as` left
  out: a visitor; a `note:` says when a real sign-in would refuse that account): the
  status, the body and the `request_id`, even for a 4xx or a 5xx. The path is the full one
  (`/api/orders`), `--body` is JSON for POST, PUT, PATCH and DELETE. `--header`, once for
  each, sends a request header, and `--bearer` the token of a route whose guard reads
  `Headers`. Use it, not `curl`
  with a cookie file and a sign-in first, to check a route after a change.{{#if mail}} The mails the
  request sent are shown under the body, with their links: no `balise mails` after it.{{/if}}
  `--session <name>` sends the session kept under that name and keeps what the app sets;
- `balise config check --env prod`: the configuration, without starting the app. A setting a module needs in production and has no default (`mail.from`, `app.url`) is an error; secrets given by the deploy (`SMTP_URL`, `DATABASE_URL`) are listed as not set here.
