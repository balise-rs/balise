//! `CFG`: configuration, from `balise.toml` and environment variables.

codes! {
    CFG0001 {
        title: "Unknown setting",
        message: "Unknown setting `{key}` ({source}){suggestion}",
        fix: "Fix the name, using the suggestion if there is one, or remove the setting. `balise explain config` lists every setting.",
        explanation: r#"
A key of `balise.toml`, or an environment variable starting with `BALISE_`, names no
setting. It is most likely a typo, and the setting it was meant for keeps its default. The
message suggests the closest setting.

In dev and test, the app does not start. In production, the key is ignored with a warning,
so that a leftover key does not take a service down; `config check` treats it as an error.
Settings of a module (`database` for `orm`…) exist only when the module is enabled.
"#,
    }
    CFG0002 {
        title: "Invalid setting value",
        message: "`{key}` is {value} ({source}); expected {expected}",
        fix: "Write a value of the expected form, or remove it to use the default.",
        explanation: r#"
A setting has a value it cannot use. The message says where the value comes from: a line
of `balise.toml` (and its `[env.…]` section), or an environment variable, which takes
precedence.

In dev and test, the app does not start. In production, a setting with a safe default (log
level, limits…) keeps its default with a warning; a setting that affects security or data
stops the startup. `config check` treats both as errors. A secret's value is never shown.
"#,
    }
    CFG0003 {
        title: "Unknown environment",
        message: "Unknown environment `{name}` ({source}){suggestion}",
        fix: "Use `dev`, `test` or `prod`, in `BALISE_ENV` and in `[env.<name>]` sections.",
        explanation: r#"
Balise has three environments: `dev`, `test` and `prod`. `BALISE_ENV` selects one; without
it, the environment is the one the binary was built for. A section `[env.<name>]` of
`balise.toml` applies only in its environment, so a section with another name would be
ignored silently: it is reported instead.
"#,
    }
    CFG0004 {
        title: "Dev build in production",
        message: "This binary is built with dev tooling and cannot run with BALISE_ENV=prod",
        fix: "Build for production without the `dev` feature: `balise build`.",
        explanation: r#"
A binary built with the `dev` feature contains the MCP server and the dev instrumentation,
which must never be reachable in production. It refuses to start in the `prod` environment,
so a dev build cannot be deployed by mistake.
"#,
    }
    CFG0005 {
        title: "Secret in balise.toml",
        message: "`{key}` is a secret and cannot be written in balise.toml ({source})",
        fix: "Remove it from balise.toml, then set `{variable}`, or `{variable}_FILE` with the path of a file that holds it.",
        explanation: r#"
`balise.toml` is committed and embedded in the binary: a secret written there would leak
with the code and the image. Secrets come from environment variables, or from a file named
by the `_FILE` variable, which matches Docker and Kubernetes secrets.
"#,
    }
    CFG0006 {
        title: "Secret file unreadable",
        message: "Cannot read the file of `{variable}` at {path}: {cause}",
        fix: "Check that the file exists and that the app can read it, or set `{secret}` directly.",
        explanation: r#"
A `_FILE` variable names the file that holds a secret, such as a Docker or Kubernetes
secret mounted in the container. The file must exist and be readable by the app's user.
A trailing newline is ignored.
"#,
    }
    CFG0007 {
        title: "Secret set twice",
        message: "`{variable}` and `{variable}_FILE` are both set",
        fix: "Set only one of them.",
        explanation: r#"
A secret comes from its variable or from the file its `_FILE` variable names, never both:
Balise cannot know which one is meant to win.
"#,
    }
    CFG0008 {
        title: "Unknown command of the app's binary",
        message: "Unknown command `{command}`",
        fix: "`./app --help` lists the commands: those the app declares with `#[balise::command]`, and Balise's, `config check`, `report`, `migrate` (`orm` module), `user create` and `user password` (`auth` module). Without arguments, the app serves.",
        explanation: r#"
The app's binary serves without arguments. `--help` lists its commands: those the app
declares with `#[balise::command]`, and Balise's. Among these, `config check` reads the
configuration of an environment with the strictest rules and exits: `0` when it is valid,
`1` otherwise. Run it in CI with `--env prod` before deploying. `report` writes, as JSON on
stdout, what an agent needs of production: the versions, the configuration without its
secrets, and with the `orm` module the findings of every instance and the database's real
sizes. With the `orm` module,
`migrate` applies the migrations the binary embeds and exits, for a step of the deploy that
migrates apart (`database.migrations = "separate"`). With the `auth` module, `user create`
creates an account and `user password` changes the password of one, from the machine that runs
the app; `--help` says what each takes. The message names the command only: what followed it
may be a password.

A dev build also answers `routes` and `why <METHOD> <path>`, for `balise routes` and
`balise why`.
"#,
    }
    CFG0009 {
        title: "Budget for an unknown handler",
        message: "`[\"{handler}\"]` names no handler ({source}){suggestion}",
        fix: "Use the handler's name as `balise routes` shows it (`orders::list`), or remove the entry.",
        explanation: r#"
Each section of `budgets.toml` is named after a handler: its module and function,
`["orders::list"]`. A section that names no handler would be ignored silently, typically
after a rename, so the app does not start. The message suggests the closest handler.
"#,
    }
    CFG0010 {
        title: "Invalid budget",
        message: "{problem} ({source})",
        fix: "Write `body_size = \"20MB\"` or `timeout = \"2m\"` under the handler's section; `balise explain CFG0010` lists the budgets.",
        explanation: r#"
`budgets.toml` holds a section per handler whose budgets differ from the defaults:

    ["imports::create"]
    body_size = "20MB"
    timeout = "2m"

- `body_size`: the largest request body, as `512KB`, `20MB` or `1GB`.
- `timeout`: how long the request may take, as `500ms`, `30s`, `2m` or `1h`.

Other budgets (queries, response size) come with the test tooling. An unknown key or an
invalid value stops the startup, so that a budget is never ignored silently.
"#,
    }
    CFG0011 {
        title: "Body budget below the declared files",
        message: "`body_size` of `{handler}` is {budget}, less than the {files} its `File` fields declare ({source})",
        fix: "Remove `body_size` from the entry, so that the limit follows the declared files, or lower `max_size` on the fields.",
        explanation: r#"
A route with `File` fields gets a body limit computed from their `max_size` and
`max_count`. A `body_size` in `budgets.toml` replaces it, and this one is smaller than the
files the route declares: the declared limits could never be reached. Change one or the
other, so that a single place says how large an upload can be.
"#,
    }
    CFG0012 {
        title: "Default page size above the maximum",
        message: "`pagination.per_page` is {per_page}, above `pagination.max_per_page` ({max})",
        fix: "Lower `pagination.per_page`, or raise `pagination.max_per_page`.",
        explanation: r#"
`pagination.per_page` is the page size when a client does not ask for one, and
`pagination.max_per_page` the largest a client can ask for. A default above the maximum
cannot be served. A route that needs other limits declares them on its attribute:
`#[get("/exports", page(default = 500, max = 5000))]`.
"#,
    }
    CFG0013 {
        title: "Settings of the app declared wrongly",
        message: "The settings `{name}` cannot be declared: {reason}",
        fix: "Change its `#[settings(section = \"…\")]` or its fields, so that every key `<section>.<field>` is the app's own and written in lowercase.",
        explanation: r#"
A struct with `#[derive(Settings)]` declares the keys `<section>.<field>` of `balise.toml`.
Each key must exist once: a key of Balise (`log.level`), of a module (`database.url`, `mail.from`),
or of another struct of the app cannot be declared again. The section is written in lowercase
letters, digits and `_`.

    #[derive(Settings)]
    #[settings(section = "cron")]
    pub struct Cron {
        pub token: Secret,
    }

`balise explain config` lists Balise's settings, and `balise config check` the app's.
"#,
    }
    CFG0014 {
        title: "Required setting missing",
        message: "The setting `{key}` has no value",
        fix: "Write it in `balise.toml` (in its section, or in `[env.<name>]` for one environment), or set `{variable}`; or give the field a default with `#[setting(default = …)]`, or make it an `Option`.",
        explanation: r#"
A field of a struct with `#[derive(Settings)]` has no default and is not an `Option`, so the
app does not run without a value. It stops at startup, in every environment, and in tests: a
test environment value goes in `[env.test]` of `balise.toml`.

    [cron]
    render_url = "http://renderer:8080"

    [env.test.cron]
    render_url = "http://renderer.test"

`balise config check` reports it without starting the app.
"#,
    }
    CFG0015 {
        title: "Required secret missing",
        message: "The secret `{key}` is not set",
        fix: "Set the variable `{variable}`, or `{variable}_FILE` with the path of a file that holds it, when the app runs.",
        explanation: r#"
A `Secret` field of a struct with `#[derive(Settings)]` has no default, so the app does not
run in production without it. A secret is never written in `balise.toml`: the deploy gives it
as a variable, or as a file (`_FILE`) such as a Docker or Kubernetes secret.

In dev and test, the app starts without it; a route that reads the struct answers `CFG0016`.
`balise config check` lists the secrets it does not see, and does not fail for them.
"#,
    }
    CFG0016 {
        title: "Secret not set",
        message: "The secret `{key}` is not set, and the code reads it",
        fix: "In dev, set `{variable}` in the shell or in `.env`, then run `balise dev start`: it passes it to the app's container. In a test, give it with `app.setting(\"{key}\", \"…\")`.",
        explanation: r#"
A struct of settings with a `Secret` that has no value was read, in dev or in a test. In
production the app does not start without its secrets (`CFG0015`), so this never happens there.

`balise dev` passes the variables of the settings the app declares to its container, with the
values of the shell or of `.env`. A variable the app has declared since the container started
reaches it with `balise dev start`.

    #[balise::test]
    async fn cron_runs(app: TestApp) -> Result<()> {
        app.setting("cron.token", "s3cret");
        app.post("/cron/run").bearer("s3cret").send().await.assert_status(200);
        Ok(())
    }
"#,
    }
    CFG0017 {
        title: "Not a setting of the app",
        message: "`{key}` is not a setting declared with `#[derive(Settings)]`{suggestion}",
        fix: "Write the key of a field of a settings struct, `<section>.<field>`. Balise's own settings are not changed by a test: give them in `[env.test]` of `balise.toml`.",
        explanation: r#"
`app.setting("cron.token", "…")` changes a setting of a struct with `#[derive(Settings)]`,
for the test only. The key is `<section>.<field>`. The settings of Balise and its modules are
read once when the app is built, so a test cannot change them: write them in `[env.test]` of
`balise.toml`.
"#,
    }
    CFG0018 {
        title: "Settings read outside the app",
        message: "A struct of settings is read where the app has not loaded its configuration",
        fix: "In a test, take `app: TestApp`: `#[balise::test] async fn it_works(app: TestApp) -> Result<()>`, and call the route or the code through it.",
        explanation: r#"
A struct with `#[derive(Settings)]` is a parameter of a handler, a guard, a task or a startup
function. Its values come from the configuration the app loaded; in a test, `TestApp` loads
the test's. Code run without the app has none.
"#,
    }
    CFG0019 {
        title: "Wrong arguments for a command of the app's binary",
        message: "`{command}`: {problem}",
        fix: "`./app {command} --help` lists what it takes. A password is never an argument.",
        explanation: r#"
A command of the app's binary was given an argument it does not take: an unknown option, an
option without its value, a word too many, or `user` without `create` or `password`; or one
it needs is missing, or cannot be read as what it is (`--limit ten`). The message names the command or the option, never a value: what was typed where it does not
belong may be a password, and these messages end up in the output of a deploy.

The command exits with `2`, and nothing was done. `--help` shows what it takes.
"#,
    }
    CFG0020 {
        title: "A command asks a question with no terminal",
        message: "`{call}` has no terminal to ask at",
        fix: "Run the command at a terminal, `balise run …` from a shell or `docker exec -it`, or give the command a flag that answers for a script, such as `--yes`, and ask only without it.",
        explanation: r#"
`console.ask` and `console.confirm` ask whoever runs the command, on stderr, and read the
answer from stdin. When stdin or stderr is not a terminal, in a script, a deploy, a cron job
or a call of an agent, no one would see the question, so it is not asked: the command fails
and what it had not committed is rolled back.

    #[derive(CommandArgs)]
    struct Purge { yes: bool }

    /// Deletes the orders older than a year.
    #[balise::command]
    async fn purge(args: Purge, db: Db, console: Console) -> Result<()> {
        if !args.yes && !console.confirm("Delete the old orders?").await? {
            return Ok(());
        }
        …
    }

`docker exec` gives a terminal with `-it` only.
"#,
    }
    CFG0021 {
        title: "A command asks a question while it holds a write",
        message: "`{call}` is called while the command's transaction holds a write",
        fix: "Ask before the command's first write or lock, or commit first with `db.commit().await?`.",
        explanation: r#"
A command's writes are in one transaction, which its first write or lock opens. While it is
open, others that write the same rows wait, and on SQLite every write of the running app
waits. A question lasts as long as someone takes to answer it, so it is refused then, rather
than left to stall the app. Balise never commits without being asked to.

    let count = Order::all_owners("purge").count(db).await?;    // a read: nothing is held
    if !console.confirm(format!("Delete {count} orders?")).await? {
        return Ok(());
    }
    …                                                           // then write

To ask between two batches, `db.commit().await?` first: what was written stays written,
whatever is answered.
"#,
    }
    CFG0022 {
        title: "A question of a command got no answer",
        message: "`{call}` got no answer: the input ended",
        fix: "Answer the question, or give the command a flag that answers for a script, such as `--yes`.",
        explanation: r#"
The input of the command ended, with Ctrl-D or a closed stdin, before the question of
`console.ask` or `console.confirm` was answered. The command fails, and what it had not
committed is rolled back.
"#,
    }
    CFG0023 {
        title: "A command cannot write its output",
        message: "The output of the command cannot be written: {cause}",
        fix: "Check what reads it: a pipe closed early, such as `| head`, or a full disk. The writes the command had not committed are rolled back.",
        explanation: r#"
A line given to `console.line` could not be written on stdout: whatever read it stopped, or
the disk it goes to is full. A result cut short is not the result, so the command fails, and
what it had not committed is rolled back.

    ./app export-prices | head -3      # `head` leaves after three lines

To read the first lines of a long result, write it to a file first:
`./app export-prices > prices.csv`.
"#,
    }
}
