//! `CLI`: the `balise` command itself: its arguments, its versions, and what it creates.

codes! {
    CLI0001 {
        title: "Unknown command",
        message: "Unknown command `{command}`{suggestion}",
        fix: "Run `balise help` to list the commands.",
        explanation: r#"
The first word after `balise` names a command: `new`, `dev`, `check`, `explain`… The
message suggests the closest command when there is one. `balise help` lists them all, and
`balise help <command>` describes one.
"#,
    }
    CLI0002 {
        title: "Unknown option",
        message: "`{option}` is not an option of `balise {command}`{suggestion}",
        fix: "Run `balise help {command}` to list its options.",
        explanation: r#"
Each command has its own options, written `--name` or `--name value`. The message suggests
the closest option of the command when there is one.
"#,
    }
    CLI0003 {
        title: "Missing argument",
        message: "`balise {command}` needs {missing}",
        fix: "Run it again with what is missing: `{example}`.",
        explanation: r#"
Some arguments have no default: the project's name for `balise new`, or a choice that must
be made explicitly, such as `--front react` or `--no-front`. In a terminal, `balise new`
asks for what is missing; without one, as when an agent runs it, every required argument
must be given, and the message shows the complete command.
"#,
    }
    CLI0004 {
        title: "Invalid value",
        message: "`{value}` is not a valid value for `{option}`; expected {expected}",
        fix: "Use one of the values the message lists.",
        explanation: r#"
An option that takes a value accepts only some values: `--db` takes `postgres` or `sqlite`,
for instance. `balise help <command>` lists them.
"#,
    }
    CLI0005 {
        title: "Conflicting options",
        message: "`{first}` and `{second}` cannot be used together",
        fix: "Keep one of the two.",
        explanation: r#"
Some options say opposite things, such as `--front react` and `--no-front`, or need
something another option removes, such as `--db sqlite` with `--no-orm`.
"#,
    }
    CLI0006 {
        title: "Not available yet",
        message: "{what} is not available in Balise {version} yet",
        fix: "Leave it out for now: {instead}.",
        explanation: r#"
Balise is built step by step, and `balise new` only generates what works in its version.
An option for something that comes later (a front-end framework, a module) is refused
rather than accepted without effect. The option will work, unchanged, once the version
that brings it is out.
"#,
    }
    CLI0007 {
        title: "Invalid project name",
        message: "`{name}` cannot be a project name: {reason}",
        fix: "Use lowercase letters, digits, `-` and `_`, starting with a letter, such as `shop` or `my-shop`.",
        explanation: r#"
The project's name is also the name of its Rust crate and of its folder, so it follows the
rules of crate names, and cannot be the name of a crate every project already has (`std`,
`core`, `balise`…).
"#,
    }
    CLI0008 {
        title: "Folder not empty",
        message: "`{path}` already exists and is not empty",
        fix: "Choose another name, or remove the folder if it holds nothing worth keeping.",
        explanation: r#"
`balise new` creates the project in a new folder, or an empty one, so that it never
overwrites files.
"#,
    }
    CLI0009 {
        title: "Needs a terminal",
        message: "`balise {command}` must be run by the user, in a terminal",
        fix: "Ask the user to run `{example}` in their terminal.",
        explanation: r#"
Some commands decide what an agent is allowed to do on its own, such as the policy for
sensitive decisions. An agent must not run them for itself, so they need a terminal, and
refuse when they run in an agent's shell or in CI. An agent that needs them asks the user.
"#,
    }
    CLI0010 {
        title: "Not in a Balise project",
        message: "`balise {command}` runs inside a Balise project, and none was found from {path}",
        fix: "Run it from the project's folder, the one with `Cargo.toml` and `balise.toml`, or one of its subfolders.",
        explanation: r#"
Most commands work on a project: Balise looks for it from the current folder upwards,
through `Cargo.toml` and `balise.toml`. Only `balise new`, `balise explain` and
`balise help` work anywhere.
"#,
    }
    CLI0011 {
        title: "Cannot get the CLI of this version",
        message: "Cannot get the Balise CLI {version}: {cause}",
        fix: "Check that Rust is installed (`cargo --version`), that the network is reachable, and that Balise {version} is published on crates.io, then run the command again.",
        explanation: r#"
`balise` runs the CLI of the project's Balise version, read in `Cargo.lock`. The first time
a version is needed, it installs it with `cargo install balise-cli`, into
`~/.balise/versions/<version>/`; every later command reuses it. Installing needs Rust and
the network once per version.
"#,
    }
    CLI0012 {
        title: "Cannot create the project",
        message: "Cannot write {path}: {cause}",
        fix: "Check that the folder can be written, and that the disk is not full.",
        explanation: r#"
`balise new` writes the project's files in its folder. Writing failed: no permission, a
read-only disk, or a full one. Nothing is left half written: remove the folder before
trying again.
"#,
    }
    CLI0013 {
        title: "Nothing to compile with",
        message: "`balise {command}` needs Rust or Docker, and neither is installed",
        fix: "Install Rust (https://rustup.rs) to compile on this machine, or Docker (https://docs.docker.com/get-docker/) to compile in the dev container.",
        explanation: r#"
Commands that compile the project run cargo on this machine when Rust is installed, and in
the project's dev container otherwise, where the toolchain of `rust-toolchain.toml` is
installed. Without either, nothing can compile it.
"#,
    }
    CLI0014 {
        title: "No resource of this name",
        message: "The project has no resource `{name}`: {known}",
        fix: "Name one of its resources: a folder of `src/` with a `mod.rs`.",
        explanation: r#"
A resource is a folder of `src/` with its `mod.rs`, declared in `main.rs`: `src/orders/`
is the resource `orders`. `balise introspect --resource orders` shows it in detail, and
`balise remove resource orders` removes it, with its `mod` line, its blocks in the datasets
and its tables.
"#,
    }
    CLI0015 {
        title: "A resource used elsewhere",
        message: "`{name}` is used outside its folder, at {uses}",
        fix: "Remove these uses first, then run `balise remove resource {name}` again: removed now, the code would no longer compile.",
        explanation: r#"
`balise remove resource` removes a resource's folder, its `mod` line, and what generators
added for it elsewhere, between `// balise:<name>` and `// /balise:<name>` lines. Code
outside these that uses the resource, `use crate::orders::model::Order;` in another
resource, would no longer compile: the removal is refused, with each use.

A use written in a dataset by hand can be marked, so that the resource takes it away:

    // balise:orders
    Order::fake().create_many(db, 20).await?;
    // /balise:orders
"#,
    }
    CLI0016 {
        title: "Invalid resource name",
        message: "`{name}` cannot be a resource name: {reason}",
        fix: "Name the resource in the plural, in lowercase letters and `_`, such as `shops` or `order_lines`.",
        explanation: r#"
A resource's name is its folder in `src/`, its module, the path of its routes (`/shops`)
and the group of its functions in the generated client (`shops.list`). It is written in
the plural, in lowercase letters and `_`, from a letter: the id of its model takes it as
its prefix, and ids hold no digit. It cannot be a word Rust keeps (`type`, `match`), nor a
name the project already uses for something else (`seeds`).
"#,
    }
    CLI0017 {
        title: "A resource name already taken",
        message: "`{name}` is taken: {taken}",
        fix: "Choose another name, or remove what takes it first.",
        explanation: r#"
`balise generate resource` writes a folder and types of their own: `src/shops/`, the model
`Shop`, `CreateShop`, `UpdateShop` and `ShopView`. One of them is already there: a
resource of that name, or a type of that name elsewhere in `src/`, which the generated
client would mistake for it (`CMP0047`).
"#,
    }
    CLI0018 {
        title: "No model name for this resource",
        message: "The model of `{name}` cannot be named from it: {reason}",
        fix: "{fix}",
        explanation: r#"
A resource is named in the plural, `products`. Its model is that name in the singular, in
`UpperCamelCase`: `shops` gives `Shop`, `categories` gives `Category`, `order_lines` gives
`OrderLine`. A plural English does not form with `s`, `es` or `ies` (`people`) is given
with `--model Person`; its table keeps the resource's name, `#[model(table = "people")]`.
"#,
    }
    CLI0019 {
        title: "Where to write is gone",
        message: "`{file}` has no line `{anchor}`, where `balise generate` writes",
        fix: "Put the line `{anchor}` {where}, then run the command again; nothing was written.",
        explanation: r#"
Outside the resource's folder, `balise generate resource` writes its lines above a line
the template put there for it: `// balise:generate rows` in the dev dataset,
`{/* balise:generate routes */}` for open routes, and `{/* balise:generate guarded routes */}`
inside a layout route that guards its children (in the template,
`<Route element={<RequireUser><Outlet /></RequireUser>}>`) for routes that need a signed-in
user. It never guesses where code goes: when one of these lines is gone, it writes nothing
and names the file.

What it writes there is wrapped in `balise:<name>` marks, which `balise remove resource`
takes away.

The link to the resource in the home page (`// balise:generate links` in
`frontend/src/pages/Home.tsx`) is the exception: it is optional, and a project without the
file or the line gets no link, with no error.
"#,
    }
    CLI0020 {
        title: "A mark without its other half",
        message: "`{file}:{line}` {what} `balise:{name}` without {missing}",
        fix: "Put back the mark that is missing around the lines of `{name}`, or remove the one left, then run the command again; nothing was removed.",
        explanation: r#"
What generators write outside a resource's folder is wrapped in marks, which `balise
remove resource` takes away with what they hold:

    // balise:orders
    Order::fake().create_many(db, 20).await?;
    // /balise:orders

In JSX, `{/* balise:orders */}` and `{/* /balise:orders */}`. A mark without the other
would leave the removal to guess where the lines end: it removes nothing, and says where
the mark is.
"#,
    }
    CLI0021 {
        title: "A decision for the user",
        message: "The policy gives `{kind}` decisions to the user: `{id}` is theirs to approve",
        fix: "Tell the user what you changed and why, and ask them to run `balise approve` in their terminal; or change the code so that there is nothing to decide.",
        explanation: r#"
`.balise/policy.toml` says who takes each type of sensitive decision. A type set to
`human` is approved by the user in a terminal, with `balise approve`, which an agent
cannot run for them. Only the user changes the policy, with `balise policy`.
"#,
    }
    CLI0022 {
        title: "No such pending decision",
        message: "No pending decision `{id}`",
        fix: "Run `balise approve` without arguments: it lists the pending decisions with their ids.",
        explanation: r#"
`balise approve` names each pending decision by an id: `orders::list.queries` for a
budget, `migration.0004_drop_note` for a migration frozen with `--breaking`. A decision
already approved, or no longer needed because the code changed, is not pending.
"#,
    }
    CLI0023 {
        title: "Docker is needed to build",
        message: "`balise build` builds the production image with Docker, which {cause}",
        fix: "Install Docker (https://docs.docker.com/get-docker/), or start it, then run `balise build` again.",
        explanation: r#"
`balise build` builds the project in the stages of its `Dockerfile`: the front end with
Node, then the binary with the Rust of `rust-toolchain.toml`, static, with the front end
inside. Nothing but Docker is needed on this machine, and every machine builds the same
binary. The image holds the binary alone; the binary is also copied to `target/balise/`.
"#,
    }
    CLI0024 {
        title: "The production build failed",
        message: "The production image could not be built: {errors}",
        fix: "Fix what the build says: `balise check --ci` checks the release build on this machine, then run `balise build` again.",
        explanation: r#"
`balise build` checks the project first, as `balise check` does, so a build that fails
after it usually fails for a reason of the release build or of the image: a `#[cfg]` that
leaves out code a release build needs, a file the build reads that `.dockerignore` leaves
out, a front end whose `pnpm build` fails, or the network, to download packages.
"#,
    }
    CLI0025 {
        title: "Not a production report",
        message: "`{path}` cannot be read as a production report: {cause}",
        fix: "Ask the user for the file that `report` writes where the app runs, `./app report > report.json`, then give its path to `balise audit --from-prod`.",
        explanation: r#"
`balise audit --from-prod` imports what the production binary's `report` command writes:
one JSON object, with the app's name and version, its settings, the findings of every
instance and the database's sizes and statistics. It runs where the app runs, with its
environment, and only there:

    docker exec <container> /app/<name> report > report.json

The file must be the command's standard output alone: its own events go to standard
error, and must not be redirected into the same file.
"#,
    }
    CLI0026 {
        title: "A report of another app",
        message: "`{path}` is a report of `{other}`, not of `{name}`",
        fix: "Ask the user for the report of `{name}`, written where it runs: `./{name} report > report.json`.",
        explanation: r#"
A report holds the findings of one app, at the places of its own code. Imported in another
project, its findings would point at files that do not exist there, so it is refused: the
app's name in the report must be the project's.
"#,
    }
    CLI0027 {
        title: "No such production finding",
        message: "No production finding `{id}`{what}",
        fix: "Run `balise audit --from-prod report.json` with the latest report: it lists each finding with its id.",
        explanation: r#"
`balise audit --fixed <id>` and `--accept <id>` record what was done of a finding of the
last report imported, by the id the import shows: its code, its handler and its file,
`RUN0006.orders::get@src/orders/mod.rs`. The id has no line, so that code that moves keeps
its findings.
"#,
    }
    CLI0028 {
        title: "A module the project does not use",
        message: "The project does not use the `{module}` module: it has {enabled}",
        fix: "Nothing to remove. The modules a project has are the `features` of `balise` in its `Cargo.toml`.",
        explanation: r#"
`balise remove module <name>` turns off an optional module: `mail`, `http`, `jobs` or
`auth`. A module is on when its name is in the `features` of the `balise` dependency. One
that is not has nothing to remove, and the command writes nothing.
"#,
    }
    CLI0029 {
        title: "A module used by the code",
        message: "The `{module}` module is used by the code, at {uses}",
        fix: "Remove these uses first, then run `balise remove module {module}` again: removed now, the code would no longer compile.",
        explanation: r#"
`balise remove module` takes the module out of the manifest, its settings out of
`balise.toml`, and its tables out of the draft migration. It does not rewrite the code of
the app: a handler that takes `mailer: Mailer`, or a job, would no longer compile. The
command lists each line that uses the module's API, and removes nothing until there is
none.
"#,
    }
    CLI0030 {
        title: "A module that cannot be removed",
        message: "`{module}` cannot be removed: {why}",
        fix: "Create a new project without it with `balise new`, and move the code there: the models, the migrations and the routes all depend on it.",
        explanation: r#"
`orm` and its drivers, `postgres` and `sqlite`, are the base of every model, migration and
query of a project: removing them would remove the database layer of the app, not one
module of it. The realtime channels are part of Balise itself and have no feature to turn
off. Neither is removed by `balise remove module`; to start without a database, create the
project again with `balise new --no-orm`.
"#,
    }
    CLI0031 {
        title: "A manifest that cannot be edited",
        message: "`Cargo.toml` cannot be edited to turn off `{module}`: {cause}",
        fix: "Write the `features` of `balise` on one line, `features = [\"orm\", \"{module}\"]`, in `[dependencies]`, then run `balise remove module {module}` again; nothing was written.",
        explanation: r#"
`balise remove module` takes the module's name out of the `features` of the `balise`
dependency, and leaves the rest of the manifest as it is. It reads the array on one line, in
`balise = { version = "…", features = [...] }` or after `[dependencies.balise]`. Any other
layout, an array over several lines for instance, is refused, rather than edited by guess.
"#,
    }
    CLI0032 {
        title: "An extra service image could not be built",
        message: "The image for service `{service}` could not be built: {errors}",
        fix: "Read the `docker build` output of `{service}`, fix its Dockerfile or build context, then run `balise build` again.",
        explanation: r#"
When `build.output` is `image`, `balise build` builds the app's image first, then one image
for every other service of `compose.yaml` (except `browser`) that has a `build:` section.
It runs `docker build` with the context, Dockerfile, target and build arguments that
`docker compose config` resolves for that service.

This failure came from the service's own build, not from the Balise application: inspect
its `docker build` output, fix its Dockerfile, build context, or `build:` block in
`compose.yaml`, and run `balise build` again.
"#,
    }
    CLI0033 {
        title: "A module the project already uses",
        message: "The project already uses the `{module}` module",
        fix: "Nothing to add. The features of `balise` in `Cargo.toml` (with `postgres` or `sqlite` enabling `orm`) already include it.",
        explanation: r#"
`balise add module <name>` turns on an optional module: `mail`, `http`, `jobs` or `auth`.
A module is already on when its name is in the `features` of the `balise` dependency (or,
for `orm`, when `postgres` or `sqlite` is enabled). One that is already on has nothing to
add, and the command writes nothing.
"#,
    }
    CLI0034 {
        title: "A module that cannot be added",
        message: "`{module}` cannot be added: {why}",
        fix: "{fix}",
        explanation: r#"
`orm` and its drivers, `postgres` and `sqlite`, are the database layer of the project,
chosen at creation; `jobs` and `auth` depend on `orm` and cannot be added to a project
created with `--no-orm`. The realtime channels are part of Balise itself and have no
feature to turn on.
"#,
    }
    CLI0035 {
        title: "A manifest that cannot be edited to add a module",
        message: "`Cargo.toml` cannot be edited to turn on `{module}`: {cause}",
        fix: "Write the `features` of `balise` on one line, `features = [\"orm\"]`, in `[dependencies]`, then run `balise add module {module}` again; nothing was written.",
        explanation: r#"
`balise add module` adds the module's name to the `features` of the `balise` dependency,
and leaves the rest of the manifest as it is. It reads the array on one line, in
`balise = { version = "…", features = [...] }` or after `[dependencies.balise]`. Any other
layout, an array over several lines for instance, is refused, rather than edited by guess.
"#,
    }
    CLI0036 {
        title: "Settings already in balise.toml",
        message: "`balise.toml:{line}` already has `{what}`, so `--from` was not written",
        fix: "Edit `balise.toml:{line}` to set `mail.from`, or run `balise add module {module}` without `--from` to keep the existing settings; nothing was written.",
        explanation: r#"
`balise add module mail --from "<sender>"` writes a `[mail]` table with `from` set in
`balise.toml`. When `balise.toml` already has a `[mail]` table or a `mail.*` setting,
writing a second table would make the file invalid, and ignoring `--from` would drop the
value you passed: the command refuses and names the line to edit.
"#,
    }
}
