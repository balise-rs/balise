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
}
