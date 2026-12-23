//! `DB`: the database of the `orm` module, its models and their schema.

codes! {
    DB0001 {
        title: "No database engine",
        message: "The project does not say which database it uses",
        fix: "Set the engine in the `[database]` table of `balise.toml`: `engine = \"postgres\"` or `engine = \"sqlite\"`.",
        explanation: r#"
A project uses one database engine, the same in dev, test and production: the SQL type of
each field, and later the SQL of its migrations and queries, are written for it.

    # balise.toml
    [database]
    engine = "postgres"

PostgreSQL is the default choice. SQLite suits an app with one server and a modest
write load: it is a file next to the app, with nothing to run.
"#,
    }
    DB0002 {
        title: "The ORM is not enabled",
        message: "`balise {command}` reads the models, and the project does not enable the `orm` module",
        fix: "Enable it in `Cargo.toml`: `balise = { version = \"…\", features = [\"orm\"] }`, then set `engine` in the `[database]` table of `balise.toml`.",
        explanation: r#"
Models, their schema and the database come with the `orm` module, a feature of the `balise`
dependency, so that a project without a database compiles none of it:

    # Cargo.toml
    [dependencies]
    balise = { version = "…", features = ["orm"] }

    # balise.toml
    [database]
    engine = "postgres"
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
        fix: "Run `balise migrate`, which writes the draft migration for these changes (`balise dev` does it after each build). When the draft is a leftover, it replaces it; deleting `migrations/draft/` first does the same.",
        explanation: r#"
The models are the source of the schema; the migrations in `migrations/` bring a database to
it. Each migration keeps the schema after it, in its `schema.json`, and the models are
compared with the last one. When they differ, a change of a model has no migration yet:
its queries would read columns that the database does not have.

    balise migrate          # writes migrations/draft/ from the models

`balise dev` rewrites the draft after each build, so this happens outside it: in
`balise check`, in CI, or when the app starts.

The draft may also be a leftover: written from the models of an older build, before a
migration came in (a `git pull`, a merge). It then undoes that migration, and the message
says the draft looks left over. `balise migrate` writes the draft again from the models, and
keeps the decisions and the SQL written by hand that still apply; deleting `migrations/draft/`
and running `balise migrate` starts it afresh. `balise dev` does not write a draft or the
client from a build that the sources have left behind: it builds again.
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
that may be empty, or dropping one of Balise's own tables (`balise_*`) when its module or
feature is removed. A breaking change does not: dropping an application table or column, a
rename, a new required column, a narrower type or `CHECK`. The previous version would fail on
what it no longer finds.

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
        fix: "Set `engine = \"{old}\"` in the `[database]` table of `balise.toml`, or start the migrations again for {new}: move `migrations/` away and run `balise migrate`.",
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
again. A frozen migration is the exception: when the dev rows, written under the draft, break
one of its constraints (`NOT NULL`, `UNIQUE`, `FOREIGN KEY`, `CHECK`), `balise dev` rebuilds
the dev database, says which migration and constraint, and loads the `dev` seed again. A frozen
migration that still fails with `DB0014` fails for its own SQL, not for dev rows: while it is
unreleased, fix it; once released, repair it with a new draft. If the dev database is beyond
repair, delete it: the file `storage/database.sqlite3` on SQLite, or `balise dev stop
--volumes` on PostgreSQL, then start again.

A column that changes type is converted in the same migration: `column::type` for types that
have a cast, and for `jsonb` to or from `geography` (a `Json<T>` field that becomes a `Point`
or a `Polygon`, or back), a conversion that reads and writes the column as GeoJSON, with a
comment line above it. A row whose JSON is not GeoJSON fails here, with the row's value in
the cause. Fix it through a new column, as `DB0057` shows: the new field gets its own
column, the rows are converted under `-- before drop:`, and the old column is dropped.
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
    [database]
    engine = "postgres"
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
        fix: "Give a URL of the project's database (`postgres://…` or `sqlite://…`), or set `engine` in the `[database]` table of `balise.toml` to the engine of the URL.",
        explanation: r#"
`engine` in the `[database]` table of `balise.toml` says which engine the project uses, and
its migrations are written for it. The URL says where that database is, so its scheme is the
same engine:

    engine = "postgres"   →   DATABASE_URL=postgres://… (or postgresql://…)
    engine = "sqlite"     →   DATABASE_URL=sqlite://path/to/file.db, or nothing
"#,
    }
    DB0018 {
        title: "A query failed",
        message: "A query on the database failed: {cause}",
        fix: "{fix}",
        explanation: r#"
The database refused a statement, or the connection broke while it ran. The cause is the
database's message, without the values of rows, which it can quote.

A query built with `Shop::query()` is written by Balise from the models, so a failure
there usually means the database is not the one the migrations describe. Raw SQL
(`db.sql`, `db.execute`) is the application's: the cause names what the database could not
run, and the location points to the call.
"#,
    }
    DB0019 {
        title: "No connection free",
        message: "Every connection to the database was in use for {wait}",
        fix: "Raise `pool_size` in the `[database]` table of `balise.toml`, or find what holds the connections: `balise logs --level warn` shows the slow requests.",
        explanation: r#"
The app keeps a pool of connections to PostgreSQL, `pool_size` of them at most. A request
that needs one waits for `pool_wait`, then fails with this error, answered `503`: the
database is not down, it is busy. On SQLite, one connection writes: a request that writes
waits for the transaction of another one the same way.

    [database]
    pool_size = 20
    pool_wait = "5s"

Before raising the size, which the database must accept too, look for requests that hold a
connection long: a slow query, many queries in a loop, or a transaction kept open by a slow
call after its first write.
"#,
    }
    DB0020 {
        title: "A row that does not fit its struct",
        message: "The rows of this SQL do not fit `{row}`: {reason}",
        fix: "Name each column of the `SELECT` as the field it fills (`SUM(total)::bigint AS revenue`), with a type the field reads.",
        explanation: r#"
`db.sql::<T>(…)` reads each row into `T`, a struct that derives `Row`, field by field and by
name. A field without a column of its name, or a column of a type the field cannot hold,
is reported here, with the line of the call:

    #[derive(Row)]
    struct ShopStats {
        shop_id: ShopId,
        revenue: i64,
    }

    let stats: Vec<ShopStats> = db
        .sql("SELECT shop_id, SUM(total)::bigint AS revenue FROM orders GROUP BY shop_id", ())
        .await?;

On PostgreSQL, a `SUM` or a `numeric` is cast to the type of the field (`::bigint`,
`::double precision`).
"#,
    }
    DB0021 {
        title: "The app has no database",
        message: "A handler reads `db: Db`, and the app has no database",
        fix: "Enable the driver of the database in `Cargo.toml`, `features = [\"postgres\"]` or `[\"sqlite\"]`, and set `engine` in the `[database]` table of `balise.toml`.",
        explanation: r#"
`db: Db` is the app's database, which it connects to when it starts, once the migrations
are applied. A build without the driver of its engine has none:

    # Cargo.toml
    balise = { version = "…", features = ["postgres"] }

    # balise.toml
    [database]
    engine = "postgres"
"#,
    }
    DB0022 {
        title: "A database handle used outside its request",
        message: "This `db` belongs to another request or task, running or ended",
        fix: "Give a task its own `db` as a parameter, `balise::spawn(async move |db: Db| { … })`, and capture values with `move`, never the request's `db`.",
        explanation: r#"
Each request and each task has its own `db`: its writes form one transaction, committed when
the handler or the task returns `Ok`. A task that captured the `db` of the request that
started it fails with this error at its first query, whether the request is still running
or has answered: its writes would join a transaction that is not its own. `balise check`
reports the capture before it runs.

A task declares its own `db` as a parameter, like a handler:

    let order_id = order.id;
    balise::spawn(async move |db: Db| {
        Order::all_owners("receipt job").query().filter(|o| o.id.eq(order_id)).one(db).await?;
        Ok(())
    });
"#,
    }
    DB0023 {
        title: "A row locked outside a transaction",
        message: "`.for_update()` locks a row until its transaction ends, and this `db` has no transaction",
        fix: "In a test, give the row its values when it is made, `Order::fake().set(|o| …)`, or change it through its route: a test needs no lock. Elsewhere, lock inside `db.transaction(async move |db| { … })`.",
        explanation: r#"
A locked row is kept from other writers until the transaction that locked it ends. Handlers
and tasks run in a transaction of their own, opened at their first write or lock.

A test rarely needs a lock: it makes its rows as they must be, or changes them the way the
app does, through a route:

    let order = Order::fake().set(|o| o.quantity = 3).create(db).await?;
    app.patch(&format!("/orders/{}", order.id)).body(input).send().await.assert_status(200);

Elsewhere, in a startup function or a test that checks a lock itself, `db.transaction` opens
one:

    db.transaction(async move |db| {
        let order = Order::all_owners("test").get(db, id).for_update().await?;
        order.update(db, |o| o.quantity = 2).await?;
        Ok(())
    })
    .await?;
"#,
    }
    DB0024 {
        title: "The transaction could not commit",
        message: "The writes of {what} could not be committed: none of them is kept",
        fix: "Read the cause: the database says what refused the commit.",
        explanation: r#"
A request's writes form one transaction, committed when the handler returns `Ok`, before
the response is sent. When the commit fails, nothing the handler wrote is kept, and the
client gets this error instead of the handler's answer: it never sees a success that was not
saved.

The database names the cause: a connection lost during the request, a constraint checked at
commit.
"#,
    }
    DB0025 {
        title: "Two transactions waited for each other",
        message: "This transaction waited for rows locked by {other}, which waited for rows this one had locked",
        fix: "Lock rows in the same order everywhere, by id for instance, or lock fewer rows at once.",
        explanation: r#"
`.for_update()` locks a row until the end of the transaction. When two requests lock two
rows in opposite orders, each waits for the other: PostgreSQL detects it and stops one of
them, with this error, and its writes are rolled back.

    // one handler                         // another handler
    let a = …get(db, a_id).for_update()    let b = …get(db, b_id).for_update()
    let b = …get(db, b_id).for_update()    let a = …get(db, a_id).for_update()

Lock in a fixed order, by id for instance, or lock only the row the decision is about.
"#,
    }
    DB0026 {
        title: "A bulk write on every row",
        message: "`.{verb}(db)` writes every row of `{model}`: the query has no filter, and does not say why all",
        fix: "Filter the rows with `.filter(|o| …)`, or say why every row is concerned: `.unbounded(\"reason\")` before `.{verb}(db)`.",
        explanation: r#"
`.update(db, …)` and `.delete(db)` on a query write every row it matches. Without a
filter, that is every row of the table, or every row of an owner: rarely what was meant.
When it is, the reason says so, and the audit lists it:

    Session::query().filter(|s| s.expires_at.lt(now)).delete(db).await?;
    Draft::owned_by(&user).query().unbounded("the user empties their drafts").delete(db).await?;
"#,
    }
    DB0027 {
        title: "A unique key already taken",
        message: "A `{model}` with this {fields} already exists{when}",
        fix: "Choose another {fields}, or change the existing row: `{model}::upsert(db, new, |row| …)` inserts or updates on the key.",
        explanation: r#"
A unique key, `#[field(unique)]` or `#[unique(…)]` on the model, keeps two rows from having
the same values: the database refused this write, answered `409`. The value is not repeated
in the message, which a log keeps. On an owned model, the owner is part of the key but is not
named, since the application sets it and no form carries it: the error names the fields the
client sends (only the owner, when the key is nothing else).

Each of those fields is a field error with the rule `unique` and the params `model`,
`fields` (the names of the key's fields) and `when` (empty, or ` while `is_cover` is true`),
for an app that shows its own text.

A key that holds only for some rows, `#[unique(property, when(is_cover = true))]`, refuses a
second row only when both meet the condition: a second photo of the property that is not
the cover is accepted. The message says when the key holds, and the fields of the condition
that a form shows (`is_cover`, a boolean or an enum) carry the error as the key's fields do.

In a request whose input holds another input, the field is named from the field that holds
it, as a validation error is (`listing.url`), when that input is linked to the model with
`#[input(model = …)]` and declares the field. The name stays the model's (`url`) for the
items of a list, for an input without `#[input(model = …)]`, and when two inputs of the same
model sit at the same depth, since the response cannot tell which one the write came from.

    #[derive(Model)]
    #[unique(user, reference)]
    struct Order { … }

To insert a row or update the one with the same key, in one statement:

    Order::upsert(db, new_order, |o| o.reference).await?;
"#,
    }
    DB0028 {
        title: "A reference to a row that does not exist",
        message: "`{field}` of `{model}` refers to a `{parent}` that does not exist",
        fix: "Check the id given for `{field}`: read the `{parent}` first, or let the client choose among existing ones.",
        explanation: r#"
A `BelongsTo<T>` field holds the id of a row of `T`, and the database checks that the row
exists: a write with an id of no row is refused, answered `422` with the field named.

In a request whose input holds another input, the field is named from the field that holds
it, as a validation error is (`listing.url`), when that input is linked to the model with
`#[input(model = …)]` and declares the field. The name stays the model's (`url`) for the
items of a list, for an input without `#[input(model = …)]`, and when two inputs of the same
model sit at the same depth, since the response cannot tell which one the write came from.

An id read from a request may be of a row deleted since, or of another kind of row: reading
it first gives a `404` that names it.
"#,
    }
    DB0029 {
        title: "A row still referenced",
        message: "The `{model}` is still referenced by rows of `{table}`, through `{child}.{field}`",
        fix: "Delete or move those rows first, or declare `#[field(on_delete = cascade)]` on `{child}.{field}` if they go with it.",
        explanation: r#"
A row that others refer to is not deleted: by default, a foreign key restricts, so that
deleting a shop never erases its orders silently. The delete is refused, answered `409`.

What happens to the rows that refer to a deleted one is declared on their field:

    #[field(on_delete = cascade)]    // deleted with it
    order: BelongsTo<Order>,

    #[field(on_delete = set_null)]   // emptied, on an `Option<BelongsTo<…>>`
    coupon: Option<BelongsTo<Coupon>>,
"#,
    }
    DB0030 {
        title: "A value the column refuses",
        message: "`{field}` of `{model}` breaks its rule: `{check}`",
        fix: "Give `{field}` a value that meets the rule: from a factory, declare what it gives, `#[field(fake = …)]` on `{field}` of `{model}`, or set it in one test, `{model}::fake().set(|r| …)`; from a client, an input linked to `{model}` with `#[input(model = …)]` checks it before the database.",
        explanation: r#"
The rules declared on a model's field are constraints of its column too: `min`, `max`,
`length`, `refuse` and `check = "…"` become a `CHECK` of the database, which refused this
write, answered `422` with the field named.

In a request whose input holds another input, the field is named from the field that holds
it, as a validation error is (`listing.url`), when that input is linked to the model with
`#[input(model = …)]` and declares the field. The name stays the model's (`url`) for the
items of a list, for an input without `#[input(model = …)]`, and when two inputs of the same
model sit at the same depth, since the response cannot tell which one the write came from.

What reaches a client, and what does not:

- `min`, `max`, `length`, `email`, `url` and `refuse` are evaluated on an input linked to the
  model (`#[input(model = …)]`) and by the generated client (`rules.ts`), as `VAL0006` on the
  field, with a message. `length` counts the characters of a text and the items of a `Vec`;
  on an input, `#[input(length(min = 1, max = 50))] lines: Vec<Line>` is "from 1 to 50
  lines", and a `Vec` column of PostgreSQL takes the same rule.
- `check = "…"` is SQL for the column and nothing else: no input and no client evaluates it,
  the factory does not read it, and a write that breaks it is this error, with the SQL in its
  message. For a rule a customer reads, give the field `refuse(…, message = "…")`, which is
  evaluated before the database and by the client:

      #[field(refuse(ends_with("@gmail.com", "@yahoo.com"), message = "must be a work address"))]
      contact: String,

A write that breaks a `refuse` directly, without an input, is this error too: its message
quotes the rule as declared (`refuse(ends_with("@gmail.com"), message = "…")`), and the error
of the field is the one an input gives, `VAL0006`, rule `refuse`, with the same params and the
declared message. When several rules refuse the value, the first one declared answers. Balise
reads the value from the statement it wrote; a write it cannot read (hand-written SQL), or a
value no `refuse` matches (a `min`, a `length`, a `check = "…"`), shows the SQL of the column.

A factory makes values that meet the rules of each field, not a `check` that ties several
fields together. Declare on the model what the factory gives a field of such a check, once
for every test and seed, a value that meets the check whatever the other fields hold:

    #[field(check = "discount_cents <= unit_price_cents", fake = 0)]
    discount_cents: i64,

A test that needs another value sets it, so that the fields agree:

    let order = Order::fake().set(|o| { o.unit_price_cents = 500; o.discount_cents = 50; }).create(db).await?;

An input linked to the model inherits its rules and refuses the value with a clear message
before it reaches the database:

    #[derive(Input)]
    #[input(model = Order)]
    struct CreateOrder { quantity: u32 }
"#,
    }
    DB0031 {
        title: "An upsert on columns that are not a key",
        message: "`{model}::upsert` is on {columns}, which no unique key of `{model}` has",
        fix: "Declare the key on the model, `#[unique({fields})]`, or upsert on a key it has.",
        explanation: r#"
`upsert` inserts a row, or updates the row with the same values in a unique key: the
database finds that row through the key, which the model declares.

    #[derive(Model)]
    #[model(owned_by = User)]
    #[unique(user, reference)]
    struct Order { … }

    Order::upsert(db, new_order, |o| o.reference).await?;

On a model owned by its users, the key includes the field that leads to the owner, so that
an upsert never touches another owner's row.

A key that holds only for some rows, `#[unique(property, when(is_cover = true))]`, is not a
key to upsert on: no argument says which of the rows it holds for, so the database could not
tell whether the row exists. Insert, or read the row by its condition and update it.

Invalid upsert keys are now caught at compile time (`CMP0065`).
"#,
    }
    DB0032 {
        title: "A relation read before it was loaded",
        message: "A relation was read without being loaded: {relation}",
        fix: "Load it with the read of the row: `.with(|row| row.<field>)` on its query or its `get`, then read it with `.loaded()`. The location shown is the read of the relation.",
        explanation: r#"
A relation is loaded with the row that holds it, never when it is read:

    let order = Order::owned_by(owner).get(db, id).with(|o| o.shop).await?;
    let shop = order.shop.loaded();              // &Shop
    let shop_id = order.shop.id();               // always there, no query

    let shop = Shop::get(db, id).with(|s| s.orders.limit(20)).await?;
    let orders = shop.orders.loaded();           // &[Order]

Reading one that was not loaded is a bug of the code, like an index out of bounds: it
panics with this code, so that the request answers `500` and the test that reaches it fails.
Converting a row to its view (`order.into()`) reads the relations the view has, so they are
loaded first too.

Each relation loaded is one query, whatever the number of rows: `.with()` on a query of
100 orders loads their shops with a second query, never 100.
"#,
    }
    DB0033 {
        title: "Nothing to rename",
        message: "`{target}` cannot be renamed: {reason}",
        fix: "{fix}",
        explanation: r#"
`balise rename orders.size height` renames the field `size` of the model of the table
`orders`, in its declaration, and records the rename of its column in the draft migration,
so that the data is kept. It names a field as `table.field`, with the table `balise schema`
shows, and its new name in snake case.

The code that uses the old name is left as it is: `balise check` reports each use with the
new name (`CMP0041`).
"#,
    }
    DB0034 {
        title: "No database for the tests",
        message: "The tests use PostgreSQL and `DATABASE_URL` is not set",
        fix: "Run `balise test`, which starts the database and runs `cargo test` with it; or set `DATABASE_URL` to a PostgreSQL server where the tests may create databases.",
        explanation: r#"
Each test gets a database of its own: a copy of a template that the project's migrations
build once per run. On PostgreSQL, the template and the copies are databases named
`balise_test_…`, created on the server of `DATABASE_URL`: the database the URL names is
never touched, and each copy is dropped when its test ends.

`balise test` starts the database of `balise dev` and runs `cargo test` with its URL. On
SQLite, nothing is needed: the databases are files of the temporary folder.
"#,
    }
    DB0035 {
        title: "Raw SQL that does not match the schema",
        message: "{what}",
        fix: "{fix}",
        explanation: r#"
`balise check` reads the raw SQL of `db.sql` and `db.execute` against the schema of the
models, without a database: each table it names is a model's, each column a field's. A
name that matches none would fail at its first run, with the database's message.

`balise schema` lists the tables and the columns. What the query defines itself, a `WITH`,
an alias, a subquery, is its own and not checked against the schema; SQL the parser
cannot read is left to the database.
"#,
    }
    DB0036 {
        title: "Raw SQL whose parameters do not match",
        message: "The SQL uses {expected}, and the call gives {given}",
        fix: "Give one value per parameter, in their order, as a tuple: `(since, status)`, `(since,)` for one, `()` for none.",
        explanation: r#"
Raw SQL names its parameters `$1`, `$2`… on both engines, and the call gives their values
as a tuple, in the same order. A parameter without a value, or a value without its
parameter, would fail at the first run.
"#,
    }
    DB0037 {
        title: "Raw SQL on a table with owners",
        message: "Raw SQL on `{table}`, whose rows have an owner, through `db.{method}`",
        fix: "Read them with the query builder, `{model}::owned_by(&user).query()`, which says whose rows; or say why the SQL reads them without that scope: `db.raw_unscoped(\"reason\").{method}(…)`.",
        explanation: r#"
The rows of a model `owned_by` its users are read through `owned_by(&user)`, which adds the
owner to every query: one user never reads another's rows. Raw SQL has no such scope, so on
such a table it goes through `db.raw_unscoped("reason")`, where the reason says why, as
`all_owners("reason")` does for the query builder. The audit lists each of them.

    let stats: Vec<UserStats> = db
        .raw_unscoped("admin dashboard: orders per user")
        .sql("SELECT user_id, count(*) AS orders FROM orders GROUP BY user_id", ())
        .await?;
"#,
    }
    DB0042 {
        title: "Row not found",
        message: "No {model} {which}",
        fix: "Check the id the client sent. When a missing row is a normal case, read it with `.first(db)` on a query, which returns an `Option`: by id, `Shop::query().filter(|s| s.id.eq(id)).first(db)`.",
        explanation: r#"
`Shop::get(db, id)`, and `.one(db)` on a query, read a row that must exist: none is a
`404`, answered with this code. When a missing row is expected, `.first(db)` returns an
`Option` instead, by id too, and every other error stays an error. `let Ok(..)` or `.ok()`
on `get` would drop them all:

    let shop = Shop::get(db, id).await?;                                 // 404 if missing
    let kept = Shop::query().filter(|s| s.id.eq(id)).first(db).await?;   // Option
    let last = Shop::query().order_by(|s| s.created_at.desc()).first(db).await?;  // Option

On a model owned by its users, a row of another user is missing too: its existence is not
revealed.
"#,
    }
    DB0043 {
        title: "A migration is pending",
        message: "The database has not applied {pending}, which this version needs",
        fix: "Apply the migrations first, with this version's binary: `./app migrate` (`docker run --rm -e DATABASE_URL <image> migrate`), then start it again.",
        explanation: r#"
With `database.migrations = "separate"`, the app applies no migration when it starts: a
step of the deploy does it, before the new version starts, with the binary of that version:

    ./app migrate
    docker run --rm -e DATABASE_URL shop:latest migrate

The app then checks that its database applied every migration it embeds, and stops
otherwise: its queries would use tables or columns that do not exist yet. A database ahead
of the version, during a rolling deploy, is accepted. Without the setting, the default
(`at_startup`), the app applies them itself, under a lock that keeps instances apart.
"#,
    }
    DB0044 {
        title: "The database's certificate is not trusted",
        message: "The certificate of the database at {address} is not trusted: {cause}",
        fix: "Give the authority that signed it with `sslrootcert=/path/ca.pem` in DATABASE_URL, and check that the URL's host is a name of the certificate; `sslmode=verify-ca` checks the authority only.",
        explanation: r#"
With `sslmode=verify-ca` or `verify-full` in DATABASE_URL, the app connects only to a
database whose certificate is signed by an authority it trusts: Mozilla's, built in, or those
of the file `sslrootcert` names. `verify-full` also checks that the certificate is the
host's, as the URL names it.

Managed databases often sign with an authority of their own (AWS RDS, Azure, Google Cloud
SQL): download its bundle, put it beside the app (a mounted file in a container), and name it:

    DATABASE_URL=postgres://user:password@db.example.com/shop?sslmode=verify-full&sslrootcert=/run/secrets/rds-ca.pem

`sslmode=require` encrypts without checking who answers, as libpq does: only on a network
where no one can stand between the app and its database.
"#,
    }
    DB0045 {
        title: "The database does not speak TLS",
        message: "The database at {address} does not accept TLS, which DATABASE_URL requires",
        fix: "Enable TLS on the database server (`ssl = on`), or, on a private network only, connect with `sslmode=prefer` or `sslmode=disable`.",
        explanation: r#"
`sslmode=require`, `verify-ca` and `verify-full` refuse a connection in clear: the server
answered that it does not speak TLS. Either turn it on on the server, with a certificate
(`ssl = on`, `ssl_cert_file`, `ssl_key_file` in postgresql.conf), or, when the app and its
database share a private network, leave `sslmode` out: `prefer`, the default, uses TLS when
the server offers it.
"#,
    }
    DB0046 {
        title: "The database's authority cannot be read",
        message: "The authority of `sslrootcert` cannot be read: {cause}",
        fix: "Check the path in `sslrootcert`: a PEM file of certificates, readable by the app, inside its container when it runs in one.",
        explanation: r#"
`sslrootcert` in DATABASE_URL names a PEM file, the certificates of the authorities that sign
the database's certificate, which the app trusts instead of Mozilla's:

    DATABASE_URL=postgres://user:password@db.example.com/shop?sslmode=verify-full&sslrootcert=/run/secrets/ca.pem

The path is read on the machine, or in the container, where the app runs: in an image, mount
the file there (a secret, or a volume).
"#,
    }
    DB0047 {
        title: "The draft migration fails on existing rows",
        message: "The draft migration fails on rows, at `{location}`: a {constraint} constraint refuses them ({cause})",
        fix: "{fix} Then `balise migrate freeze` again: nothing was frozen.",
        explanation: r#"
An empty database accepts what one with rows refuses. Before it freezes the draft, `balise
migrate freeze` rehearses it: a database of its own at the last frozen migration, two rows in
each table made from its `schema.json`, then the draft, in a transaction rolled back. The
first row has `NULL` in every column that allows it; the values differ from one row to the
other, and hold the rules of their columns.

What a deployed database would refuse is refused here: a data step that leaves a row out
before `SET NOT NULL`, a unique key on values that repeat, a reference to a row that does not
exist, a rule a row breaks:

    -- data: orders.note
    UPDATE orders SET note = 'none' WHERE status = 'paid';   -- the other rows stay NULL

    -- data: orders.note
    UPDATE orders SET note = 'none' WHERE note IS NULL;      -- every row

Anything else that fails on these rows, a cast of a made-up value, is said and does not stop
the freeze: the rows of a real database may not look like them. The first migration is not
rehearsed: nothing is deployed with rows to keep.
"#,
    }
    DB0048 {
        title: "A test's code ran outside its database",
        message: "This code reads the database outside the test's requests and tasks, and the test's database is theirs alone",
        fix: "Call it through a route of the app, `app.get(…)`, or give it the `db: Db` of the test as a parameter.",
        explanation: r#"
A test has a database of its own: its requests and its tasks use it, and so does the `db: Db`
the test takes as a parameter. Code that runs outside them, in a thread or a task started
without `balise::spawn`, has no database to read: the app's, which a test never opens, is
not there either.

    #[balise::test]
    async fn a_report_counts_the_orders(app: TestApp, db: Db) -> Result<()> {
        Order::fake().create_many(db, 3).await?;
        app.get("/reports").send().await.assert_status(200);   // the route's db
        assert_eq!(report::count(db).await?, 3);                 // the test's db
        Ok(())
    }
"#,
    }
    DB0049 {
        title: "The row changed since it was read",
        message: "This {model} changed since it was read: read as of {read}, written again at {written}",
        fix: "Show the {model} as it is now, then let the person save again: a new read gives its `updated_at`.",
        explanation: r#"
Two people open the same row in a form. The first saves; the second, whose page still holds
the row as it was, saves next and would erase the first one's change without knowing. A lock
does not see it: it orders the two writes, and the second is a correct write of an old copy.

The page sends back the `updated_at` it was given with the row, and the handler compares it,
under the lock, before writing. Balise sets `updated_at` at every write, bulk updates too:

    #[derive(Input)]
    #[input(model = Order)]
    pub struct UpdateOrder {
        pub note: Patch<String>,
        /// The `updated_at` of the order as the page read it.
        pub updated_at: DateTime,
    }

    let order = Order::get(db, id).for_update().await?;
    order.unchanged_since(input.updated_at)?;   // DB0049, a 409, if someone saved in between
    let order = order.update(db, |o| input.apply_to(o)).await?;

`apply_to` sets only the `Patch` fields: the input's `updated_at` is compared, never written.
The output gives `updated_at` with the row. After a save, `useForm` holds the row the route
returned, its new `updated_at` with it: the same person saves twice without a refusal. On a
409, `useForm(orders.update, { …, read: orders.get })` keeps what was typed and gives the row as
it is now in `form.conflict`: the page shows both, and the person decides with `keepMine()` or
`takeCurrent()`.

Only rows that several people edit from a form need it: a row of one owner, or one written by
code under its lock, which reads it as it is, does not.
"#,
    }
    DB0050 {
        title: "A fake value a rule refuses",
        message: "`{field}` of `{model}` has a `fake` that its own rule refuses: {rule} (`{field}` {message})",
        fix: "Change `fake = …` on `{field}` of `{model}` to a value the `refuse` rule lets through, or drop the `fake`: the factory then draws a value that meets the rule.",
        explanation: r#"
A model or an input gives `fake()` the value of a field with `#[field(fake = …)]` or
`#[input(fake = …)]`. A `refuse` rule on the same field (or inherited from a linked model)
says which texts the field never holds, so a `fake` that matches it would make every fake
value break the rule:

    #[field(refuse(ends_with("@gmail.com"), message = "must be a work address"), fake = "ana@gmail.com")]
    contact: String,

A `fake` written as a text is checked when the struct compiles; another expression is checked
the first time `fake()` runs, which stops with this error. Without `fake`, `fake()` draws a
value that meets the rule.
"#,
    }
    DB0051 {
        title: "PostGIS is not available",
        message: "The database cannot create the `postgis` extension that `Point` and `Polygon` fields need: {cause}",
        fix: "In dev, run `balise add postgis`: it switches the `db` service of `compose.yaml` to `image: postgis/postgis:19-3.7` (the same major version, so the `db` volume stays), checks it, and puts everything back if a step fails; a new project gets that image with `balise new --db postgis`. On a managed server, enable PostGIS in its console, or have an administrator run `CREATE EXTENSION postgis;` in the database.",
        explanation: r#"
A model with a `Point` or a `Polygon` field is stored in a PostGIS `geography` column, so its
first migration creates the extension: `CREATE EXTENSION IF NOT EXISTS postgis;`. The server
refused, for one of two reasons:

- it does not have PostGIS installed (`extension "postgis" is not available`): the plain
  `postgres` image does not, and `balise new` uses it unless it is given `--db postgis`: a
  project that adds its first geographic field runs `balise add postgis`, which changes the
  `db` service of `compose.yaml` to the PostGIS image, checks that it works (`pg_isready`,
  the extension listed and allowed, the data still read), and puts the previous file and image
  back if a step fails (`DEV0039`). The image has the same major version and keeps the data
  of the `db` volume; the command refuses a `db` image that is not the template's (`DEV0038`,
  with the edit to make by hand), and SQLite (`DEV0037`). A project that knows from the start
  that it stores places is created with `--db postgis`, which writes this image:

      db:
        image: postgis/postgis:19-3.7

- the user of the app is not allowed to create it (`permission denied to create extension`).
  PostGIS is not one of the extensions a database owner may create. Managed servers (RDS,
  Cloud SQL, Neon, Supabase, Scaleway…) offer it from their console or to their administrator
  role: run `CREATE EXTENSION postgis;` once as that role, in the app's database. With
  `database.migrations = "separate"`, the step that runs `./app migrate` can use that role.

Tests copy a database built from the migrations, so the extension is part of every test
database once the server has it. SQLite has no equivalent: a model with a `Point` or a
`Polygon` stops the startup there (`RUN0010`).
"#,
    }
    DB0052 {
        title: "A cursor cannot follow a distance",
        message: "`{model}` is ordered by distance, which a cursor cannot follow",
        fix: "Read the list by page number: `.page_numbered(db, page)`, and send `?page=2` instead of a cursor.",
        explanation: r#"
`.page(db, page)` reads the page after a cursor: the values of the last row's sort keys, which
the next page starts after. A distance (`.order_by(|s| s.location.distance_to(here).asc())`)
is not a column of the row: it is computed for a point, and rows at the same distance have no
key to be told apart by. A query ordered by distance is read with `.page_numbered(db, page)`,
`.limit(n).all(db)` or `.first(db)`; the list route's client sends `page` instead of `cursor`.
"#,
    }
    DB0053 {
        title: "A reference point the factory cannot draw around",
        message: "`.around(center, {metres})` needs a radius in metres that is positive and finite",
        fix: "Give a positive radius: `Sale::fake().around(house.location, 500.0)`.",
        explanation: r#"
`Model::fake().around(center, metres)` says where a factory draws the places and areas of its
rows: within `metres` of `center`, a `Point`. A radius that is zero, negative, infinite or not
a number leaves nothing to draw in. Without `.around`, the factories draw within 10 km of 0°N
0°E (Null Island), for rows to be near one another in a test or a seed; a test that needs
rows far apart gives each factory its own center.
"#,
    }
    DB0054 {
        title: "Clearing a field that is not optional",
        message: "`.clear()` empties `{field}` of `{model}`, which is not an `Option`: no row was written",
        fix: "Declare the field `Option<T>` and migrate (`balise migrate`) to allow an empty value, or set a value: `.set(value)`.",
        explanation: r#"
In a bulk update, `.clear()` sets a column to NULL for every row the query matches:

    Message::query().filter(|m| m.read_at.is_not_null()).update(db, |m| m.read_at.clear()).await?;

Only the column of an `Option` field can be empty. `.clear()` on another field is refused
before any SQL is sent, so nothing is written; a database would refuse it too, with no way
to tell which field was meant. Make the field optional, `pub read_at: Option<DateTime>`, then
migrate, or give the field a value with `.set(value)` instead.
"#,
    }
    DB0055 {
        title: "A request cannot commit part of its writes",
        message: "`db.commit()` was called in {what}, whose writes are one transaction: nothing was committed",
        fix: "Move the long work to `balise::spawn` or a job, which may call `db.commit()` between batches.",
        explanation: r#"
A request's writes are one transaction, committed when the handler returns `Ok`: a request
that fails leaves nothing behind. `db.commit()` would break that, so it is refused here.

A long import, a bulk recomputation, belongs to a task (`balise::spawn`), a job, or a
`#[balise::startup]` function. There, `db.commit().await?` commits what was written so far and
the next write starts a new transaction:

    for batch in rows.chunks(500) {
        Product::create_many(db, batch).await?;
        progress.update(db, |p| p.done.add(500)).await?;
        db.commit().await?;
    }
"#,
    }
    DB0056 {
        title: "A transaction cannot commit in the middle",
        message: "`db.commit()` was called inside `db.transaction`: nothing was committed",
        fix: "Call `db.commit()` outside `db.transaction`, between two transactions, or drop it.",
        explanation: r#"
`db.transaction(|db| …)` makes its writes all-or-nothing. Committing in the middle of it
would keep some and lose the others, which is what the transaction is there to prevent.
Commit before or after the call:

    db.transaction(|db| async move { /* one batch, atomic */ Ok(()) }).await?;
    db.commit().await?;
"#,
    }
    DB0057 {
        title: "A column cannot change to that type in place",
        message: "The model changes `{table}.{column}` from `{from}` to `{to}`, and PostgreSQL has no cast between them: nothing was generated and nothing ran",
        fix: "Give the field another column and drop the old one: `#[field(column = \"{new_column}\")]` on the field, then `balise migrate --drop {table}.{column}`, and convert the rows under `-- before drop: {table}.{column}` with `UPDATE {table} SET {new_column} = <an expression of {column}>;`.",
        explanation: r#"
`ALTER COLUMN … TYPE` needs a way to turn each existing value into the new type, and
PostgreSQL has none between some types: a `uuid` and an integer, a `jsonb` and a date, a
`timestamptz` and a number, a `geography` and anything but text. Writing `column::type` for
them fails when the migration runs (`DB0014`, `cannot cast type … to …`), so `balise check`,
`balise dev` and `balise migrate` refuse the change first, before any SQL runs.

The way through is a new column, a conversion of the rows, and a drop. For a field `outline`
that was `Option<Json<Outline>>` and is now `Option<Polygon>`:

    // 1. the field gets another column
    #[field(column = "outline_geo")]
    pub outline: Option<Polygon>,

    # 2. the old column is dropped, once its rows are converted
    balise migrate --drop properties.outline

    -- 3. in the migration, the rows are converted before the drop
    -- before drop: properties.outline
    UPDATE properties SET outline_geo = ST_Multi(ST_SetSRID(ST_GeomFromGeoJSON(outline::text), 4326))::geography;

A change from `jsonb` to a `Point` or a `Polygon` (and back) does not need this: Balise
converts it as GeoJSON itself. The step above is for the pairs it cannot convert, with an
expression that fits your data.
"#,
    }
    DB0058 {
        title: "The draft holds SQL that rewriting it would erase",
        message: "`{file}` holds SQL written by hand, at {lines}, that rewriting the draft would erase: nothing was changed",
        fix: "In `{file}`, move that SQL to the end of the file, under a line that is exactly `-- sql: written by hand`, or delete it; then run the command again. It is kept there, and runs after the generated changes.",
        explanation: r#"
`balise migrate`, `balise dev` and the other commands that write the draft migration write
`migrations/draft/up.sql` again from the models. They keep what is written in a data step
(`-- data:`), in a step before a drop (`-- before drop:`) and in the part for SQL written by
hand. SQL anywhere else would be lost, so they stop before writing anything:

- SQL added to a part marked `-- generated`, or above the first marker. A generated
  statement that was edited counts too: delete it, and it is written again.
- A step that no change of the models asks for, such as `-- data: documents.kind` when
  `documents.kind` is not a column to fill.

A backfill that no change of a column asks for, such as a row for each new variant of an
enum, goes at the end of the file, in the part for SQL written by hand:

    -- sql: written by hand
    INSERT INTO document_checks (document_id, document)
    SELECT id, 'energy_audit' FROM properties;

`balise migrate --sql` adds this part to a draft that has no SQL to move. A step whose
column or table is gone from the models is left out, and the commands say so.
"#,
    }
}
