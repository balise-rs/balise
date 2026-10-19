//! `DB`: the database of the `orm` module, its models and their schema.

codes! {
    DB0001 {
        title: "No database engine",
        message: "The project does not say which database it uses",
        fix: "Set `database = \"postgres\"` or `database = \"sqlite\"` at the top of `balise.toml`.",
        explanation: r#"
A project uses one database engine, the same in dev, test and production: the SQL type of
each field, and later the SQL of its migrations and queries, are written for it.

    # balise.toml
    database = "postgres"

PostgreSQL is the default choice. SQLite suits an app with one server and a modest
write load: it is a file next to the app, with nothing to run.
"#,
    }
    DB0002 {
        title: "The ORM is not enabled",
        message: "`balise {command}` reads the models, and the project does not enable the `orm` module",
        fix: "Enable it in `Cargo.toml`: `balise = { version = \"…\", features = [\"orm\"] }`, then set `database` in `balise.toml`.",
        explanation: r#"
Models, their schema and the database come with the `orm` module, a feature of the `balise`
dependency, so that a project without a database compiles none of it:

    # Cargo.toml
    [dependencies]
    balise = { version = "…", features = ["orm"] }

    # balise.toml
    database = "postgres"
"#,
    }
    DB0003 {
        title: "Cannot reach the database",
        message: "Cannot reach the database at {address}",
        fix: "Check that the database is running (`balise dev` starts it) and that DATABASE_URL points to it.",
        explanation: r#"
The app connects to its database when it starts, and tries again for a few seconds: a
database started at the same time may not accept connections yet. The cause says what the
last attempt met: a refused connection (nothing listens there), an unknown host, a rejected
password.

In dev, `balise dev` starts PostgreSQL in its container and gives the app its URL. Elsewhere,
`DATABASE_URL` holds it, or a file named by `DATABASE_URL_FILE`:

    DATABASE_URL=postgres://user:password@host:5432/name
"#,
    }
    DB0004 {
        title: "Models ahead of their migrations",
        message: "The models differ from the last migration: {changes}",
        fix: "Run `balise migrate`, which writes the draft migration for these changes (`balise dev` does it after each build).",
        explanation: r#"
The models are the source of the schema; the migrations in `migrations/` bring a database to
it. Each migration keeps the schema after it, in its `schema.json`, and the models are
compared with the last one. When they differ, a change of a model has no migration yet:
its queries would read columns that the database does not have.

    balise migrate          # writes migrations/draft/ from the models

`balise dev` rewrites the draft after each build, so this happens outside it: in
`balise check`, in CI, or when the app starts.
"#,
    }
    DB0005 {
        title: "Renamed or dropped?",
        message: "{old} disappears and {new} appears: renamed, or dropped?",
        fix: "Say which, and the draft is written: `balise migrate --rename {rename}` if it was renamed, `balise migrate --drop {drop}` if its data goes.",
        explanation: r#"
A diff cannot tell a rename from a drop followed by an addition: both remove a name and add
another. Guessing would lose a column's data, or keep it under a new meaning, so `balise
migrate` asks for the decision as an option, never as a question:

    balise migrate --rename orders.contact=email   # the column keeps its data
    balise migrate --drop orders.contact           # the column and its data go

A table is named alone: `--rename contacts=customers`, `--drop contacts`. The decision is
recorded in the draft, so the next rewrites keep it.
"#,
    }
    DB0006 {
        title: "A decision about no change",
        message: "`{decision}` matches no change between the last migration and the models",
        fix: "{fix}",
        explanation: r#"
`--rename` and `--drop` decide what happens to a table or a column that the last migration
has and the models no longer have:

    --rename orders.contact=email   # `contact` is in the last migration, `email` in the models
    --drop orders.contact           # `contact` is in the last migration, not in the models
    --rename contacts=customers     # a table: its name alone

A decision about a name the models still have, or the last migration never had, changes
nothing: it is refused so that a typing mistake does not go unnoticed. `balise schema` shows
the models' tables and columns.
"#,
    }
    DB0007 {
        title: "A step of the migration is not written",
        message: "{migration} has {count} to write: {steps}",
        fix: "Write the SQL under each `-- write:` line of `{file}`, then delete that line.",
        explanation: r#"
Some changes need data that only a person or an agent can give. A new required column of an
existing table is added in three steps: the column without its constraint, the data step,
then the constraint:

    -- generated
    ALTER TABLE products ADD COLUMN category text;

    -- data: products.category
    UPDATE products SET category = CASE WHEN kind = 'X' THEN 'tools' ELSE 'garden' END;

    -- generated
    ALTER TABLE products ALTER COLUMN category SET NOT NULL;

The step comes with a `-- write:` line saying what to write; once the SQL is written, delete
the line. A migration with a step left to write is not frozen, and not applied. Rewriting
the draft keeps what was written.
"#,
    }
    DB0008 {
        title: "A breaking change",
        message: "The draft migration has changes that break the running version: {changes}",
        fix: "Split it: freeze what adds now, and drop or rename in the next version. Or freeze it with `balise migrate freeze --breaking`, a deploy with downtime.",
        explanation: r#"
Migrations are applied when the new version starts, while the previous one may still answer
requests. A compatible change keeps the previous version working: a new table, a new column
that may be empty. A breaking change does not: a drop, a rename, a new required column, a
narrower type or `CHECK`. The previous version would fail on what it no longer finds.

Two ways out:

- split it over two versions: add the new column and write both, then drop the old one in
  the next version, once nothing reads it;
- `balise migrate freeze --breaking`, when stopping the app during the deploy is acceptable.

A draft only reaches the dev database, so this is decided when freezing.
"#,
    }
    DB0009 {
        title: "An unreadable migration",
        message: "`{path}`: {reason}",
        fix: "{fix}",
        explanation: r#"
`migrations/` holds one directory per migration, numbered from `0001`, and the draft:

    migrations/
      0001_create_orders/
        up.sql          the SQL, applied once
        schema.json     the schema after it, which the next migration starts from
      draft/            the next migration, rewritten from the models until it is frozen

Balise writes these files: only the data steps and the SQL written by hand in a draft are
edited by hand. A frozen migration is never edited, since databases have already applied it.
"#,
    }
    DB0010 {
        title: "The migrations are for another engine",
        message: "The migrations are written for {old}, and the project uses {new}",
        fix: "Set `database = \"{old}\"` in `balise.toml`, or start the migrations again for {new}: move `migrations/` away and run `balise migrate`.",
        explanation: r#"
Migrations are SQL for one engine: the types, constraints and statements of PostgreSQL and
SQLite differ. Changing the engine of a project that has migrations means starting them
again, and moving the data with the tools of the engines.
"#,
    }
    DB0011 {
        title: "A draft migration remains",
        message: "The draft migration is not frozen: {changes}",
        fix: "Freeze it when the change is done: `balise migrate freeze`.",
        explanation: r#"
The draft migration is rewritten freely while the change is being made, and only reaches the
dev database. Staging and production only apply frozen migrations: a release build refuses a
draft, and `balise check --ci` fails on one.

    balise migrate freeze    # migrations/draft/ becomes migrations/0002_add_orders_note/
"#,
    }
    DB0012 {
        title: "A migration changed after it was applied",
        message: "`{name}` is not the migration the database applied under this name",
        fix: "Restore `migrations/{name}/` from version control: a frozen migration is never edited, a change goes in the next one (`balise migrate`).",
        explanation: r#"
Each database records the migrations it applied, with a checksum of their SQL. A frozen
migration that changes afterwards would leave the databases that applied the old version
different from those that apply the new one, so the app does not start.

A change of the schema goes in the next migration: change the models, then run
`balise migrate`. In dev, `balise dev` rebuilds the database instead.
"#,
    }
    DB0013 {
        title: "The database has other migrations",
        message: "The database applied `{applied}` where this version has `{expected}`",
        fix: "Deploy a version built on the same history of migrations: frozen migrations are never renamed, removed or reordered.",
        explanation: r#"
Every version of the app adds migrations after those of the previous one. A database whose
applied migrations are not the start of this version's was migrated by another history,
from another branch, or after a frozen migration was renamed or removed.

In dev, `balise dev` rebuilds the database instead. Elsewhere, compare the
`balise_migrations` table with `migrations/`.
"#,
    }
    DB0014 {
        title: "A migration failed",
        message: "Applying `{name}` failed: {cause}",
        fix: "Fix the SQL of `migrations/{name}/up.sql`, a data step or the SQL written by hand, then start again: nothing of it was applied.",
        explanation: r#"
A migration is applied in one transaction, recorded with it: when a statement fails, none of
it stays. The SQL that Balise generates comes from the models; what fails is usually a data
step or the SQL written by hand, or rows that the new constraint refuses:

    -- data: shops.city
    UPDATE shops SET city = 'Paris';    -- a NULL left here fails `SET NOT NULL`

In dev the database keeps its rows: fix the step and save, and `balise dev` applies it
again.
"#,
    }
    DB0015 {
        title: "No driver for the database",
        message: "The database is {engine}, and the app is built without its driver",
        fix: "Enable it in `Cargo.toml`: `balise = { version = \"…\", features = [\"{engine}\"] }`.",
        explanation: r#"
Each engine's driver is a feature of the `balise` dependency, so that an app compiles only
the one it uses:

    # Cargo.toml
    balise = { version = "…", features = ["postgres"] }    # or "sqlite"

    # balise.toml
    database = "postgres"
"#,
    }
    DB0016 {
        title: "No database URL",
        message: "The app uses PostgreSQL and `DATABASE_URL` is not set",
        fix: "Set `DATABASE_URL=postgres://user:password@host:5432/name`, or `DATABASE_URL_FILE` to a file that holds it; `balise dev` sets it for its database.",
        explanation: r#"
The URL of the database holds its password: it is a secret, never written in `balise.toml`.
It comes from an environment variable, or from a file, which matches Docker and Kubernetes
secrets:

    DATABASE_URL=postgres://user:password@host:5432/name
    DATABASE_URL_FILE=/run/secrets/database_url

A SQLite database needs none: it is the file `database.sqlite3` in the storage folder,
unless `DATABASE_URL=sqlite://path/to/file.db` says otherwise.
"#,
    }
    DB0017 {
        title: "A database URL for another engine",
        message: "`DATABASE_URL` is a {scheme} URL, and the project's database is {engine}",
        fix: "Give a URL of the project's database (`postgres://…` or `sqlite://…`), or set `database` in `balise.toml` to the engine of the URL.",
        explanation: r#"
`database` in `balise.toml` says which engine the project uses, and its migrations are
written for it. The URL says where that database is, so its scheme is the same engine:

    database = "postgres"   →   DATABASE_URL=postgres://… (or postgresql://…)
    database = "sqlite"     →   DATABASE_URL=sqlite://path/to/file.db, or nothing
"#,
    }
}
