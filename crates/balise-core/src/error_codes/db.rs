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
    // The number after DB0002 is kept for "Cannot reach the database", which the outputs of
    // the mock-up show, raised once the drivers come.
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
}
