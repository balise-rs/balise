//! `DEV`: the dev environment: `balise dev`, its builds, and the app it runs.

codes! {
    DEV0001 {
        title: "The app stopped",
        message: "The app stopped on its own ({status})",
        fix: "Read what it wrote just above. Save a file to rebuild and start it again.",
        explanation: r#"
`balise dev` runs the app and watches it. The app stopped without being asked to: a panic
outside a request or a task, a stack overflow, or an error at startup (an invalid setting,
a port already in use). Its last lines say why.

When the app stops long after starting, `balise dev` starts it again. When it stops right
after starting, starting it again would fail the same way: `balise dev` waits for a change
of file instead, then rebuilds and starts it.
"#,
    }
    DEV0002 {
        title: "The build failed",
        message: "The build failed with {errors}",
        fix: "Fix the errors its cause lists, `balise check` explains each one, and save: `balise dev` rebuilds on its own. Until then, the last version that built keeps running.",
        explanation: r#"
`balise dev` rebuilds the app at each change of file. While the code does not compile, the
last version that built keeps answering, so that the front end and the agent's requests
still work. The errors are shown in short form, in the terminal of `balise dev`, in
`balise logs` and in `balise dev status`; `balise check` explains them in full.
"#,
    }
    DEV0003 {
        title: "Cannot build the app",
        message: "Cannot run `cargo`: {cause}",
        fix: "Install Rust (https://rustup.rs), or run `balise dev` without `--native` to build in Docker.",
        explanation: r#"
`balise dev --native` builds and runs the app on this machine, with its Rust toolchain.
Without `--native`, `balise dev` builds in Docker, and Rust is not needed on the machine.
"#,
    }
    DEV0004 {
        title: "Docker is not installed",
        message: "`balise dev` runs the app in Docker, and Docker is not installed",
        fix: "Install Docker (https://docs.docker.com/get-docker/), or run `balise dev --native` to build with the Rust of this machine.",
        explanation: r#"
`balise dev` builds and runs the app in a container, with the Rust toolchain pinned by
`rust-toolchain.toml` and the Balise CLI of the project's version: nothing else to install,
and the same environment on every machine.

`balise dev --native` runs the same supervisor on this machine instead, with its own Rust.
"#,
    }
    DEV0005 {
        title: "Docker is not running",
        message: "Docker is installed but does not answer",
        fix: "Start Docker (Docker Desktop, or `sudo systemctl start docker` on Linux), then run `balise dev` again.",
        explanation: r#"
`balise dev` asked the Docker daemon for its state and got no answer within a few seconds.
The daemon is stopped, still starting, or this user cannot reach it (on Linux, the user
must be in the `docker` group).
"#,
    }
    DEV0006 {
        title: "The port is taken",
        message: "Port {port} is already used by {holder}",
        fix: "{stop}, or give this app another port in dev: `BALISE_PORT={other} balise dev`, or `port = {other}` under `[env.dev]` in `balise.toml`.",
        explanation: r#"
The app listens on its port: `BALISE_PORT` or `PORT` when set, otherwise `port` in
`balise.toml`. Docker publishes it on the machine. Another program already listens on it:
often the app of another project in dev, or a `balise dev --native` still running.

For one run, a variable is enough:

    BALISE_PORT=3001 balise dev --detach

For good, in `balise.toml`, under `[env.dev]` so that production keeps its own:

    [env.dev]
    port = 3001
"#,
    }
    DEV0007 {
        title: "Docker failed",
        message: "`docker compose {command}` failed: {cause}",
        fix: "The cause is the end of Docker's own message: fix what it says. If it names the image build or the network, check that `compose.yaml` and `Dockerfile` are those of `balise new`, and compare them with a new project's if they were changed.",
        explanation: r#"
`balise dev` runs `docker compose` with the project's `compose.yaml`, which builds the
`Dockerfile`'s image (Rust, and the Balise CLI of the project's version) and starts the
container. Building the image the first time downloads Rust and compiles the CLI: it needs
the network.

Docker's own output is shown as it comes, and its last lines (20 lines or 4 KB at most) end
the message, on one line separated by ` | `: where nobody reads the terminal, an agent
through the MCP server for instance, the message is all there is.
"#,
    }
    DEV0008 {
        title: "Request not in the journal",
        message: "No request `{request_id}` in the dev journal",
        fix: "Copy the id from a response's `request_id` or from `balise logs`; only the requests of `balise dev` are kept, the last few megabytes of them.",
        explanation: r#"
`balise trace` reads the dev journal, `.balise/dev/journal.jsonl`, where an app built by
`balise dev` writes every event and what routing decided for each request. The journal
keeps the last few megabytes: older requests are gone. Requests to an app started another
way, or in production, are never in it.
"#,
    }
    DEV0009 {
        title: "The app does not build",
        message: "`balise {command}` asks the app's dev build, and the app does not build",
        fix: "Run `balise check` to see why, fix it, then run `balise {command}` again.",
        explanation: r#"
Commands that read the project (`routes`, `why`, `config check`) are answered by the app
itself, built with the `dev` feature, so that their answer is always the one of the code
as it is. When the code does not compile, there is nothing to ask.
"#,
    }
    DEV0010 {
        title: "The app did not answer",
        message: "The app's dev build did not answer `{command}`: {cause}",
        fix: "Run `balise check`. If the project builds, Balise has a bug: the app and the CLI of the same version always agree.",
        explanation: r#"
`balise routes`, `balise why` and `balise config check` build the app with the `dev`
feature, run it with a command, and read its answer. The app ran, but its answer could not
be read.
"#,
    }
    DEV0011 {
        title: "The app does not build in the dev container",
        message: "The app does not build: {errors}",
        fix: "Run `balise check`: it shows each error, where and how to fix it. The app rebuilds at each change; `balise dev status` waits for it.",
        explanation: r#"
`balise dev --detach` and `balise dev status` wait for the app to answer. The container
runs, but its last build failed, so there is no app to answer. Fix the errors: the
supervisor in the container rebuilds at each change, and starts the app once it builds.
"#,
    }
    DEV0012 {
        title: "The app stopped before it answered",
        message: "The app built, then stopped: {cause}",
        fix: "Run `balise logs --level error` to see why. Fix it and save: the app rebuilds and starts again.",
        explanation: r#"
The app built, then stopped before it answered, or while it ran: a setting it rejects, a
port it cannot open, a panic at startup. Its last error says why. `balise dev` restarts an
app that ran for a while; one that stops at once waits for the next change.
"#,
    }
    DEV0013 {
        title: "No dataset of this name",
        message: "The app has no dataset `{name}`: {known}",
        fix: "Load one of them, or write `#[balise::seed] async fn {name}(db: Db) -> Result<()>` in `src/seeds/`.",
        explanation: r#"
A dataset is a function of `src/seeds/` marked `#[balise::seed]`, named after it, which
creates rows with the factories:

    #[balise::seed]
    async fn dev(db: Db) -> Result<()> {
        Order::fake().create_many(db, 20).await?;
        Ok(())
    }

`balise seed <name>` empties the dev database, then loads it. `balise dev` loads `dev` in a
new database, and after it rebuilds one. Datasets are in dev and test builds only.
"#,
    }
    DEV0014 {
        title: "A dataset failed",
        message: "The dataset `{name}` failed: {cause}",
        fix: "Fix it at {location}, then load it again with `balise seed {name}`; nothing it wrote was kept.",
        explanation: r#"
A dataset runs in one transaction, after the rows of the database are deleted: when it
fails, what it wrote is rolled back. A factory refused by a constraint names the field:
set it with `.set(|r| …)`.
"#,
    }
    DEV0015 {
        title: "The generated client is out of date",
        message: "The generated client in `frontend/src/balise/` does not follow the API: {files}",
        fix: "Run `balise check` without `--ci`, or `balise dev`: each writes the client again; then commit `frontend/src/balise/`.",
        explanation: r#"
The client of the front end, its types, route functions and rules, is generated from the
Rust types of the API: `balise dev` writes it again after each build, and `balise check`
when it differs. `balise check --ci` writes nothing: a client that differs, edited by hand
or not committed after a change of the API, fails the check.
"#,
    }
    DEV0016 {
        title: "pnpm is not installed",
        message: "The front end is not served: pnpm is not installed ({cause})",
        fix: "Run `balise dev` without `--native`: the dev container has Node and pnpm. On this machine, install Node, then pnpm (https://pnpm.io/installation).",
        explanation: r#"
When `frontend/package.json` has a `dev` script, `balise dev` installs the front end's
packages with pnpm and runs `pnpm dev`, whose server the app passes the page's requests
to. The dev container has Node and pnpm at the versions of the project; `balise dev
--native` uses those of this machine. Without them, the API runs, and the page answers
`HTTP0016`.

pnpm found but not run is `DEV0021`.
"#,
    }
    DEV0017 {
        title: "The front end's packages were not installed",
        message: "`pnpm install` failed in `frontend/` ({status})",
        fix: "Read what pnpm says, in the logs of `balise dev` or with `pnpm install` in `frontend/`: a version that does not exist, a lockfile that does not follow `package.json`, no network. Fix `frontend/package.json`; it is installed again when it changes.",
        explanation: r#"
`balise dev` installs the front end's packages when `frontend/package.json` or
`pnpm-lock.yaml` changed since the last install, then starts its dev server. Until they
install, the dev server is not started, and the page answers `HTTP0016`. pnpm's lines are
said as they come, starting with `Front end:`, and `balise dev start` waits for the install.

`balise check` installs them too before it runs TypeScript, which reads their types.
"#,
    }
    DEV0018 {
        title: "The front end's dev server stopped",
        message: "The front end's dev server stopped on its own ({status})",
        fix: "Read its lines just above. `balise dev` starts it again when a file of `frontend/` changes, `vite.config.ts` or `package.json`.",
        explanation: r#"
`balise dev` runs `pnpm dev` in `frontend/` and watches it. It stopped without being asked
to: an error in its configuration, a port already taken, a missing package. Until it runs
again, the page answers `HTTP0016`; the API still runs.
"#,
    }
    DEV0019 {
        title: "A sensitive decision pending",
        message: "{what}: a sensitive decision, pending",
        fix: "{fix}",
        explanation: r#"
Some changes are decisions, not fixes: raising a budget of `budgets.toml`, freezing a
migration with `--breaking`. Each one waits, in `balise check`, until it is approved by
whom `.balise/policy.toml` says:

- `human`: the user runs `balise approve` in a terminal, which shows each decision with its
  context;
- `agent`: the agent approves it with a reason, `balise approve <id> --agent --reason "…"`
  or the `approve` tool, or changes the code instead.

Every decision is recorded in `.balise/approvals.toml`, which `balise approvals` lists.
`balise check --ci` fails while one is pending. A budget lowered, or a migration frozen
without `--breaking`, is nothing to decide.
"#,
    }
    DEV0020 {
        title: "The tests do not build",
        message: "`balise audit` cannot run the tests: they do not build. {errors}",
        fix: "Run `balise check`, which gives each error with its fix, then `balise audit` again.",
        explanation: r#"
`balise audit` runs the project's tests with the instrumentation of dev, the `dev` feature,
and reports what their requests did. The tests must build first: `balise check` compiles
them too, and says where each error is and how to fix it.
"#,
    }
    DEV0021 {
        title: "pnpm cannot be run",
        message: "The front end is not served: pnpm is there but cannot be run ({cause})",
        fix: "`Exec format error` is the launcher an install without pnpm's scripts leaves, which only a shell runs: install pnpm again with its scripts (`npm install --global pnpm`, without `--ignore-scripts`). In the dev container, the `dev` stage of `Dockerfile` installs it: build the image again with `balise dev`.",
        explanation: r#"
pnpm replaces its launchers with its native binary when its install scripts run. Installed
without them, `pnpm` is a script without a first line naming its interpreter: a shell runs
it, but a program that starts it directly, as `balise dev` does, gets `Exec format error`.
Another cause, a permission or a broken link, is in the message.

Until pnpm runs, the API runs, and the page answers `HTTP0016`. pnpm missing is `DEV0016`.
"#,
    }
    DEV0022 {
        title: "`all_owners` in a route without a guard",
        message: "{what}",
        fix: "{fix}",
        explanation: r#"
`all_owners(reason)` reads the rows of every owner: the database does not stop it, its user
reads every row. What protects them is in the app: the guards of the route that runs it,
which refuse the request before the handler. In a route without a guard, whoever calls
the route reads them.

Put a guard in the `mod.rs` of the route's module, `#[balise::guard]`, that checks who
calls it: it runs before every route of the module. When everyone may read these rows (a
public ranking), the decision says so: it is approved, as `.balise/policy.toml` says, with
that reason. It is decided again if the route later loses its last guard; a guard
replaced by another is not.

A guard reads no path: when who may read depends on it, the owner of the shop it names,
read the rows through their parent, which is not `all_owners` and needs no decision:

    Order::through(|o| o.shop).owned_by(&user).query()

Only when the parent cannot say it does the handler check it, and the decision says so. A guard that cannot tell which rows the
request reads, one checking that the user owns some shop, is not the fix: it protects
nothing the handler does not.

An `all_owners` outside a route handler, a helper or a job, is protected by its callers'
guards: nothing is said. Every other pending decision is `DEV0019`.
"#,
    }
    DEV0023 {
        title: "`balise dev` is not running",
        message: "`balise page` and `balise call` use the app `balise dev` runs: it is not running",
        fix: "Start it in the background, `balise dev start`, then run the command again.",
        explanation: r#"
`balise page` opens the page in a headless browser, the `browser` service of `compose.yaml`,
and `balise call` sends a request, both to the app `balise dev` runs: in its container, or on
this machine with `--native`. Neither answers on the port of `balise.toml`.

`balise dev start` runs it in the background and waits until it answers.
"#,
    }
    DEV0024 {
        title: "The project has no front end",
        message: "`balise page` renders the pages of `frontend/`: the project has none, no `dev` script in `frontend/package.json`",
        fix: "Without pages, call the API: its routes are in `balise routes`, and a test calls them with `app.get(\"/orders\")`.",
        explanation: r#"
`balise page` renders a page of the front end, served by `balise dev` from `frontend/`,
with the script Balise adds to pages in dev. The project has no front end: no
`frontend/package.json` with a `dev` script, which `balise new --front react` creates.

What the API answers does not need a browser: a test calls the routes and reads their
responses, and `balise trace` shows what happened to a request.
"#,
    }
    DEV0025 {
        title: "No user to sign in as",
        message: "`--as {value}`: no user has this {identifier}",
        fix: "Use the {identifier} of a user of the dev database: those of the dataset `dev`, in `src/seeds/`, loaded again by `balise seed dev`, or one that signed up on the page.",
        explanation: r#"
`balise page --as` and `balise call --as` sign in as a user of the dev database, found by
what users sign in with, their email or username, without its password. No user has the
one given: it was never created, or the database was emptied since.

The dataset `dev` creates users, and `balise seed dev` loads it again.
"#,
    }
    DEV0026 {
        title: "`--as` without a user model",
        message: "`--as {value}`: the app has no user model to sign in with",
        fix: "Run the command without `--as`, as a visitor. Users come with the `auth` module, and a model marked `#[auth::user]`.",
        explanation: r#"
`balise page --as` and `balise call --as` sign in as a user of the app: they open a session
for the model marked `#[auth::user]`, as its sign-in route would. The app has none: it
was built without the `auth` module, or no model is marked.

Without `--as`, the page is rendered, or the route called, without a session, as a visitor
sees it.
"#,
    }
    DEV0027 {
        title: "The page did not settle",
        message: "`{page}` did not settle in {timeout}: {cause}",
        fix: "{fix}",
        explanation: r#"
`balise page` waits until the page is loaded and its calls are answered, with no call for
half a second: the page has settled, and its text is read. It does not wait for the page's
own timers (such as a search or a save that waits after typing): put `--wait 1s` after
`--fill` or at the end, before the report, when an action triggers a delayed call. The whole
rendering, actions and `--wait` included, has `page.timeout` (15 s by default, in
`balise.toml`).

A call still waiting is named, with what the page showed meanwhile: a route that never
answers, or a page that calls again and again (a hook whose key changes at each render).
A page that never reported did not load: the front end's dev server does not answer
(`balise logs` says why), or its script failed before Balise's.

The page is not opened at all, with no wait, while the front end's dev server is starting
(it installs its packages, or does not listen yet) or does not run (`DEV0016`, `DEV0017`,
`DEV0018`, `DEV0021`): the cause says which. `balise dev status` waits until it listens, or
says why it does not; `balise page` can be run again after it.

A page that is slow on this machine, and not wrong, gets a longer `page.timeout`.
"#,
    }
    DEV0028 {
        title: "`--body` is not valid JSON",
        message: "`balise call --body` is not valid JSON: {cause}",
        fix: "Give the body as one JSON value, in single quotes: `--body '{\"quantity\": 2}'`.",
        explanation: r#"
`balise call --body` sends its value as the request's JSON body, after reading it: it is
not valid JSON, so nothing was sent. The cause says where the reading stopped.

Keys and strings take double quotes, and the whole value goes in single quotes for the
shell. A route's body is the `Input` of its `Body<T>`: `balise introspect` lists its fields.
"#,
    }
    DEV0029 {
        title: "`--body` on a method without a body",
        message: "`balise call {method}` cannot send a body: only POST, PUT, PATCH and DELETE do",
        fix: "Remove `--body`, or call the route with POST, PUT or PATCH. A GET passes its values in the query: `/api/orders?status=open`.",
        explanation: r#"
`balise call` sends `--body` with POST, PUT, PATCH and DELETE. A GET or a HEAD request has
none, and the app's routes read their values from the path and the query.

Nothing was sent.
"#,
    }
    DEV0030 {
        title: "The route did not answer in time",
        message: "`balise call {method} {path}` got no answer in {timeout}: {cause}",
        fix: "{fix}",
        explanation: r#"
`balise call` waits for the answer of the app `balise dev` runs, `call.timeout` (15 s by
default, in `balise.toml`). It came neither complete nor in time: the handler waits for
something that never comes, the app closed the connection, or the route never ends, as a
stream of events or a channel does.

`balise logs` shows the request if the app received it, and `balise trace` what happened
to it. A route that streams is read in a browser or by its client, not by `balise call`. A
route that is slow on this machine, and not wrong, gets a longer `call.timeout`.
"#,
    }
    DEV0031 {
        title: "No field or control matches an action",
        message: "`balise page {page}`: `--{action} {text}` matches nothing on the page. {have}",
        fix: "{fix}",
        explanation: r#"
`--fill "label=value"` and `--click "text"` find what they act on by what the page shows,
compared without case and without extra spaces, and the whole of it: a field by its accessible
name (`aria-labelledby`, `aria-label`, or `<label>` without hidden content), else its `name`,
else its placeholder; a button, a link or another control by its accessible name; the name of a
checkbox or a radio is its label's. A point click (`--click "canvas@50%,50%"`) and a drag
(`--drag "Radius handle -> +100,0"`) try the accessible name first, then a CSS selector.
`name#2` is the second of several with that name, counted from 1 in document order (written
before `@` on a point): past the last one, nothing matches, and the matches there are listed.

Nothing matched. The page may not show it yet (an earlier action leads to it: put that one
first, or `--wait` if it waits on a timer), a text may be written differently (`Add line` is
not `Add`), or the page is another than the one meant: the action stopped the run, with the
page as it was and what it has. `balise page` reports what a page has in `Fields` and `Links`.
"#,
    }
    DEV0032 {
        title: "Several fields or controls match an action",
        message: "`balise page {page}`: `--{action} {text}` matches {count} on the page: {have}",
        fix: "{fix}",
        explanation: r#"
An action must find one field, control or element. Several match: two lines of a list share a
label (`Product`), a button and a link share a text, or two canvases match `canvas`.

Each match is listed as it is written to pick it, `name#2`, with its tag, a field's `name`
and the heading it is under: `--click "Delete#2"`, `--fill "Quantity#2=3"`,
`--click "canvas#2@50%,50%"`, `--drag ".handle#2 -> +100,0"`. The number counts from 1 in
document order, so an item added before moves it. A field can also be named by a `name` that
only it has, which a form's hooks give each field, a list's by its index:
`--fill "lines.1.product=pear"`. A text that holds `#2` itself is found whole first. The
action stopped the run, with the page as it was.
"#,
    }
    DEV0033 {
        title: "An action cannot be done on what it found",
        message: "`balise page {page}`: `--{action} {text}`: {cause}",
        fix: "{fix}",
        explanation: r#"
The action found its field, control or element, and cannot do it: the field is disabled or
read-only, is a file field (`--fill` does not fill files), is a checkbox or a radio (its value
is `checked` or `not checked`), a select without that option, the control is disabled (as a
Create button is while a form is being sent), or a point click or drag targets an element with
no size or a point outside the element or the window.

The action stopped the run, with the page as it was.
"#,
    }
    DEV0034 {
        title: "TypeScript was not run: the front end's packages are not installed or not linked",
        message: "TypeScript was not run on the front end: {cause}",
        fix: "Run `balise dev start`, which installs the packages (`pnpm install` in the dev container, or with the pnpm of this machine); `balise check` type-checks the front end from then on. If a package stays missing, check what is in the way, then run `pnpm install` in `frontend/` and read what it says: a `node_modules` that is a symbolic link should be a real folder (pnpm may fail with `ERR_PNPM_STORE_DIR_RESOLVE_OPERATION_LOCK`). `balise add npm <package>` links them again too. Until then, treat the front end as not checked.",
        explanation: r#"
`balise check` runs `tsc --noEmit` in `frontend/`, which reads the types of the packages
`frontend/package.json` names. When one is missing from `frontend/node_modules`, or the
packages were installed before `package.json` or `pnpm-lock.yaml` last changed, TypeScript
is not run: it would report the missing package instead of the real errors. The summary says
`front end not checked`, and `--ci` fails on this warning.

It happens in a fresh worktree, when `node_modules` is a symbolic link (pnpm can refuse
to install through it), and after a `git pull` or `git stash` that brings back a dependency.
`balise check` never installs packages on the machine: `balise dev` does, and relinks the
ones that are missing when it starts.
"#,
    }
    DEV0035 {
        title: "TypeScript was not run: nothing to run it with",
        message: "TypeScript was not run on the front end: {cause}",
        fix: "Install Docker and run `balise dev start`, which builds the image of the dev container (`balise check` then runs TypeScript in a temporary container), or install pnpm on this machine. Until then, treat the front end as not checked.",
        explanation: r#"
`balise check` runs TypeScript with the dev container when it runs, else in a temporary
container of its image once built, else with the pnpm of this machine. None of them can run
here: pnpm is not installed and the image is not built, or pnpm did not start. The front end
is not checked, the summary says so, and `--ci` fails on this warning.
"#,
    }
    DEV0036 {
        title: "TypeScript was not run: its packages did not install or `tsc` failed",
        message: "TypeScript was not run on the front end: {cause}",
        fix: "Run `pnpm install` in `frontend/` and read what it says: a version that does not exist, a lockfile that does not follow `package.json`, no network. Fix `frontend/package.json` or the lockfile, then run `balise check` again. Until then, treat the front end as not checked.",
        explanation: r#"
`balise check` installs the front end's packages in a temporary container with `pnpm install
--frozen-lockfile`, then runs `tsc --noEmit`. Either the install failed (the lines pnpm
wrote are in the message), or `tsc` failed without reporting an error it could read. The
front end is not checked, the summary says so, and `--ci` fails on this warning.
"#,
    }
    DEV0037 {
        title: "PostGIS needs a PostgreSQL project",
        message: "`balise add postgis` switches the dev database of a project on PostgreSQL, and {cause}",
        fix: "PostGIS belongs to PostgreSQL: start a new project with `balise new --db postgis`, or move this one to PostgreSQL (the `postgres` feature of `balise` in `Cargo.toml`, a `db` service in `compose.yaml`), then run `balise add postgis`. On SQLite, keep a place as two `f64` fields.",
        explanation: r#"
`balise add postgis` replaces the image of the `db` service of `compose.yaml`, the dev
database that only a project on PostgreSQL has. A project on SQLite has no such service, and
SQLite has no equivalent of PostGIS (a model with a `Point` or a `Polygon` stops its startup,
`RUN0010`). A project without the `orm` module has no database at all.
"#,
    }
    DEV0038 {
        title: "The db image is not the one of the template",
        message: "`balise add postgis` changes the `db` service of `compose.yaml` only when it has the image of a new project, `postgres:{major}`: {found}",
        fix: "Make the edit by hand in `compose.yaml`: {edit}. Then recreate the database with `docker compose up --detach --force-recreate db`: its data stays in the `db` volume.",
        explanation: r#"
`balise add postgis` is the one command that edits `compose.yaml` for the user, and it does so
only on the image it wrote itself: `image: postgres:<major>` in the `db` service. Another
image (a variant such as `-alpine`, another registry, a major version that is not the
template's) may carry choices Balise cannot see, and the PostGIS image of the template was
checked against the PostgreSQL image of the same major version only: the same Debian release,
so the collations of the data stay the same. The message shows the edit to make by hand.

A PostGIS image needs the same major version as the data in the `db` volume, which one major
version of PostgreSQL cannot read from another. A project already on `postgis/postgis` is not
refused: the command says there is nothing to change.
"#,
    }
    DEV0039 {
        title: "The database could not be switched to PostGIS",
        message: "`balise add postgis` stopped at the step `{step}`: {cause}. {restored}",
        fix: "Fix what the cause says (Docker, the disk, a user that cannot create extensions), then run `balise add postgis` again. If the message says the previous state was not restored, put the `image:` of the `db` service in `compose.yaml` back to what it was and run `docker compose up --detach --force-recreate db`.",
        explanation: r#"
The command changes `compose.yaml`, recreates `db` on the same volume, then checks the
result in this order: `recreate` (the new container starts and is healthy), `pg_isready`,
`available` (`postgis` is listed in `pg_available_extensions`), `create` (`CREATE EXTENSION
IF NOT EXISTS postgis` works for the dev user, in a transaction that is rolled back) and
`data` (`balise_migrations` still reads, when it exists). When a step fails, it puts the
previous `compose.yaml` back and recreates `db` on the previous image, so the project is as it
was, and says so. If that restore fails too, the message says which file or container is not
as before. The data of the `db` volume is never removed.
"#,
    }
    DEV0040 {
        title: "A container is still being stopped",
        message: "The `{service}` container is still being removed, after 30 s",
        fix: "A `balise dev stop` or a `docker compose down` of this folder has not returned: wait for it, or run `balise dev stop` again, then run the command again.",
        explanation: r#"
`balise test`, `balise audit` and the commands that ask the app start the dev database, and
`balise page` the headless browser, with `docker compose up`. When a stop of the same
folder is still removing the container, `up` fails with an error of Docker's that says
nothing about waiting. Balise looks at the container for 30 s instead, and starts it once
it is gone.

This error means that the removal lasts longer than that: the stop is stuck, or Docker is
busy. `docker compose ps --all` shows the container in the state `removing`; `docker compose
down` in the folder ends it, and `docker rm --force` on the container when Docker does not
answer.
"#,
    }
    DEV0041 {
        title: "`--inspect` matched nothing",
        message: "`--inspect \"{selector}\"` {cause}",
        fix: "Use a selector of an element the page shows, such as one of the ids and classes listed here; if the element appears after an action (a click, a form sent), run that action first with `--click` or `--fill`.",
        explanation: r#"
`balise page --inspect <selector>` reads the box and the computed style of the elements the
selector matches, once the page has settled and its actions have run. The selector is a CSS
selector, as `document.querySelectorAll` takes it. This error means that it is not one (the
cause says so), or that nothing of the page matches it. The report lists the ids and classes
the page has, to pick from.

An element that a script adds later, after a request or a timer, may not be there yet when
the page is said to have settled; an element a click reveals needs the click first.
"#,
    }
    DEV0042 {
        title: "The headless browser refused a command",
        message: "Driving the headless browser failed: {cause}",
        fix: "Run `balise dev stop`, then the command again: the browser starts again. If it keeps failing, the image of the `browser` service in `compose.yaml` is too old or too new for this version of Balise: use the one `balise new` writes.",
        explanation: r#"
`balise page` drives the headless browser through its DevTools protocol, over a WebSocket,
to give the page a size, a colour scheme, a time zone and safe-area insets, to dispatch real
mouse input for point clicks and drags, to answer its dialogs, and to take a screenshot. This
error means that the connection could not be opened, that the browser closed it, or that the
browser answered a command with an error, which the cause quotes.

The browser of the `browser` service may have crashed, or be of a version that does not know
a command. `balise dev stop` removes it, and the next `balise page` starts it again.
"#,
    }
    DEV0043 {
        title: "The headless browser cannot emulate a safe area",
        message: "The headless browser cannot emulate the safe area (`--safe-area` or `--phone`): {cause}",
        fix: "Use the image of the `browser` service that `balise new` writes in `compose.yaml` (a recent Chromium), run `balise dev stop`, then the command again. Without `--safe-area` and `--phone`, the page is rendered with no safe area.",
        explanation: r#"
`env(safe-area-inset-top)` and the other three are set by the device, and a page's script
cannot set them: only the browser can, through `Emulation.setSafeAreaInsetsOverride` of its
DevTools protocol, which is recent. This error means that the browser of the `browser` service
refused it, so that the page would have been rendered with no safe area while the report
said otherwise. Balise stops instead of ignoring the option.
"#,
    }
    DEV0044 {
        title: "The dev database is still recovering",
        message: "The `db` container is still not healthy after 120 s",
        fix: "PostgreSQL is replaying its write-ahead log after an unclean stop: run the command again, or watch it with `docker compose logs db`. If it does not end, `balise dev stop --volumes` recreates the database (its data is lost).",
        explanation: r#"
After a stop that did not let PostgreSQL finish, the database replays its write-ahead log
before it accepts connections ("database system was not properly shut down; automatic
recovery in progress"). It takes 10 to 60 s, longer on a loaded machine. Balise waits for it
up to 120 s, then stops with this error.

The usual cause is a stop that Docker killed once `stop_grace_period` (10 s by default)
passed, while PostgreSQL was ending with a checkpoint. A project created before this version
should give the `db` service of its `compose.yaml` `stop_grace_period: 60s`, and
`start_period: 120s` in its `healthcheck`, as `balise new` now writes them.

`docker inspect <project>-db-1 --format '{{.State.Health.Status}}'` shows the state of the
container, and `docker compose logs db` the progress of the recovery.
"#,
    }
    DEV0045 {
        title: "The front-end tests could not run",
        message: "The front-end tests could not run: {cause}",
        fix: "Fix what the cause says, then run the command again. With Docker, `balise dev start` installs the packages in the dev container; without it, run `pnpm install` in `frontend/`.",
        explanation: r#"
`balise test` and `balise audit` run the `test` script of `frontend/package.json` with pnpm:
in the dev container when it runs, with the pnpm of this machine when the packages are
installed there, or in a temporary container of the dev image, which installs them first.
Balise never installs packages on this machine. This error means that no test ran: there is
no `test` script, nothing can run pnpm, the packages did not install (their lockfile does not
match `package.json`, for instance), or the script's command was not found. A `vitest` script
with no test file in `frontend/` is not run, and raises it with `--only front` only.

A project created before the template had front-end tests gives its `package.json` the script
`"test": "vitest run --passWithNoTests"`, and vitest with `balise add npm vitest --dev`.
"#,
    }
    DEV0046 {
        title: "The dev container cannot build a project that needs its workspace",
        message: "The container sees only the project's folder: {cause}",
        fix: "Install Rust (https://rustup.rs) and use `balise dev --native` (on PostgreSQL, set `DATABASE_URL` too, which `test`, `audit`, `seed`, `jobs` and `run` then use), or take the project out of its workspace and keep what it depends on inside its folder.",
        explanation: r#"
`balise dev` and `balise build` with Docker mount or copy the project's folder only. A member of
a Cargo workspace that inherits from it (`workspace = true`) or depends on a crate by a path
outside its folder cannot be built there. `balise dev --native`, `check`, `migrate` and the other
commands that run with this machine's cargo work in a workspace. On PostgreSQL, `test`, `audit`,
`seed`, `jobs` and `run` run in the dev container and raise this error too, unless
`DATABASE_URL` is set and this machine has Rust: they then run with its cargo, on that database.
The tests create databases of their own on its server, so its user must be allowed to.
"#,
    }
    DEV0047 {
        title: "`seed` only empties a database of this machine",
        message: "`balise seed` empties the database it loads, and {cause}",
        fix: "Name a PostgreSQL of this machine in `DATABASE_URL` (`BALISE_DATABASE_URL` wins over it when set), or load the data another way.",
        explanation: r#"
`seed` deletes every row of the app before it loads a dataset. In the dev container it only
reaches the dev database. A member of a workspace that the container cannot build runs `seed`
with this machine's cargo instead, on whatever database the configuration names: a
`DATABASE_URL` left in a shell may be a shared or a production one. It is therefore refused
unless every host of the address is `localhost`, `127.0.0.0/8`, `::1` or a socket, and when
the address cannot be read.

This is stricter than the other commands: `test` only creates and drops databases of its own,
and `jobs` and `run` act on what you name.
"#,
    }
}
