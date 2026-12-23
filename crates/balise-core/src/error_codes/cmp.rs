//! `CMP`: compile-time errors raised by Balise's macros and `balise check`.

codes! {
    CMP0001 {
        title: "Handler is not async",
        message: "`{function}` must be an `async fn` to be a handler",
        fix: "Write `async fn {function}(…)`.",
        explanation: r#"
A route attribute (`#[get]`, `#[post]`…) goes on an `async fn`: handlers wait for the
database and other services without blocking the server.
"#,
    }
    CMP0002 {
        title: "Two request bodies",
        message: "`{function}` has {count} `Body` parameters; a request has one body",
        fix: "Keep one `Body<T>` parameter, with every field in one `Input` struct.",
        explanation: r#"
A request has a single body, so a handler takes at most one `Body<T>`. To receive several
values, put them all in the same `Input` struct.
"#,
    }
    CMP0003 {
        title: "Path parameters do not match the route",
        message: "`{function}` does not read the path parameters of its route: `{path}` has {expected}, the handler reads {found}",
        fix: "Add one `Path<T>` per `{name}` in the route, in order, or one tuple: `Path<(A, B)>`.",
        explanation: r#"
Each `{name}` in a route's path is read by a `Path` parameter, in the order they appear:
one `Path<T>` per parameter, or one `Path<(A, B)>` for all of them.

```rust
#[get("/shops/{shop_id}/orders/{id}")]
async fn get(shop_id: Path<ShopId>, id: Path<OrderId>, …)
```
"#,
    }
    CMP0004 {
        title: "Invalid route path",
        message: "Invalid route path `{path}`: {reason}",
        fix: "Write a path that starts with `/`, with segments separated by `/` and parameters written `{name}`, outside `/_channels`, which is Balise's.",
        explanation: r#"
A route path starts with `/`, never includes the API prefix (`/api` is added by Balise), and
writes each parameter as a whole segment: `/orders/{id}`, not `/orders/id-{id}`. Parameter
names are snake_case and unique in the path. `/_channels` and what is under it are Balise's:
a page subscribes to its channels there.
"#,
    }
    CMP0005 {
        title: "Invalid route attribute",
        message: "Invalid route attribute: {reason}",
        fix: "Write the attribute with the path as a string: `#[get(\"/orders/{id}\")]`.",
        explanation: r#"
A route attribute takes the path as a string literal, and goes on a function:
`#[get("/orders")]` above `async fn list(…)`.
"#,
    }
    CMP0006 {
        title: "Not a handler parameter",
        message: "`{type}` cannot be a handler parameter",
        fix: "Use `Path<T>`, `Query<T>`, `Body<T>`, `RequestId`, `Headers`, or a service such as `Db` or `CurrentUser`.",
        explanation: r#"
Every handler parameter is provided by Balise, which must know how to build it from the
request. The parameters it knows are listed in the parameters table of the documentation:
`Path<T>` for path parameters, `Query<T>` and `Body<T>` for an `Input`, and services.

A plain type such as `u32` or `CreateOrder` is wrapped: `Path<u32>`, `Body<CreateOrder>`.
"#,
    }
    CMP0007 {
        title: "Not a handler result",
        message: "`{type}` cannot be returned from a handler",
        fix: "Return a struct that derives `Output`, a `Vec` of them, `Created<T>`, `NoContent`, `Redirect` or a `StoredFile`, or a `Result` of one of these.",
        explanation: r#"
A handler's return type decides the response: an `Output` or a `Vec` of them is a `200`
with JSON, `Created<T>` or `Created<Vec<T>>` a `201`, `NoContent` a `204`, `Redirect` a `303`, a `StoredFile` a
`200` with the file and the type it was stored as. A handler that can
fail returns `Result<T>`, and its errors become the single error body. A model is never
returned: convert it to its view with `.into()`.
"#,
    }
    CMP0008 {
        title: "Invalid Input or Output declaration",
        message: "Invalid `{derive}` declaration: {reason}",
        fix: "Derive on a struct with named fields and no generics, and use only the attributes listed by `balise explain CMP0008`.",
        explanation: r#"
`Input` and `Output` derive on structs with named fields and no generics. Their attributes
are the ones listed in the documentation, and nothing else:

- on an `Input`: `#[input(model = Order)]` and `#[input(allow_unknown_fields)]`;
- on an `Input` field: `min`, `max`, `length(min = …, max = …)`, `email`, `url`,
  `refuse(ends_with("…"), message = "…")`, `one_of("a", "b")`, `default = …`, `fake = …`,
  `secret` and `rename = "…"`;
- on an `Output`: `#[output(from = Order)]`;
- on a field of an `Output` with `from`: `#[output(from = |order| order.photo.is_some())]`, a
  value computed from the row, or `#[output(given)]`, a value the route gives: the view then has
  no `From<Order>` and is built by `View::from(order, value)`, the values in declaration order.
  A closure that only stands in for one, such as `|_| None` or `|_| 0`, is refused;
- on a `Settings` struct: `#[settings(section = "cron")]`, and on a field `#[setting(default = …)]`,
  a literal of the field's type (`"30s"` for a `Duration`); a `Secret` and an `Option` have none.

The message names what is wrong and the fix gives the right form.
"#,
    }
    CMP0009 {
        title: "Validation rule on the wrong type",
        message: "`{rule}` does not apply to `{type}`",
        fix: "Use `min` and `max` on numbers, `length` on text and lists, and `email`, `url`, `one_of` and `refuse` on text.",
        explanation: r#"
Each validation rule of an `Input` applies to some types only: `min` and `max` to numbers,
`length` to `String` and `Vec` (characters or items), `email`, `url`, `one_of` and `refuse` to
`String`. On an `Option<T>` or `Patch<T>` field, the rule applies to `T` when there is a
value. For a fixed set of values, an enum is usually clearer than `one_of`.
"#,
    }
    CMP0010 {
        title: "Field type not supported",
        message: "`{type}` cannot be a field of an `{derive}`",
        fix: "Use text, numbers, booleans and lists of them; `JsonValue` for JSON of any shape; `Option<T>` and `Patch<T>` in an `Input`; another `Output` in an `Output`. A `StoredFile` stays on the server: a route of its own returns it.",
        explanation: r#"
Every field of an `Input` is read from JSON or a query string, and every field of an
`Output` is written as JSON, so Balise must know how. It knows `String`, `bool`, integers,
`f64` and `Vec` of them; `Map<T>` for an object whose keys are not known, `{"USD": 1.08}`;
`JsonValue` for JSON whose shape is not known at all, such as a GeoJSON geometry of any
depth; in an `Input`, `Option<T>` for an optional field and `Patch<T>` for a partial update; in an
`Output`, `Option<T>` (written `null`) and other structs that derive `Output`; `DateTime`,
`Date` and enums that derive `Enum` in both. A model's fields are
columns: text, numbers, booleans, dates, enums, ids, `BelongsTo<T>`, `Json<T>`,
`JsonValue`, `StoredFile` and `Option` of them.

A `StoredFile` is never a field of an `Input` or an `Output`: its path stays on the server.
A route that returns it, `async fn logo(…) -> Result<StoredFile>`, sends the file, and the
generated client gives that route's URL for an `<img src>`.
"#,
    }
    CMP0011 {
        title: "Invalid AppError declaration",
        message: "Invalid `AppError` declaration: {reason}",
        fix: "Write each variant as `#[error(status = 409, code = \"ORD0001\", message = \"…\", fix = \"…\")]`, with a 4xx status (or 502, 503 or 504 for a failing service), a code made of your own prefix and four digits, and in `message` and `fix` only `{field}`s of the variant, other braces doubled: `/orders/{{id}}`.",
        explanation: r#"
`#[derive(AppError)]` goes on an enum without generics, whose variants have no fields or
named fields. Each variant has one `#[error(…)]` attribute with:

- `status`: a `4xx`, or `502`, `503` or `504` for a service the route calls that failed
  (`http`: `502` it answered wrong, `503` it is down, `504` it did not answer). Any other
  `5xx` comes from a real failure (a database down, a bug), never from a choice of the
  application. In production a `5xx` answers its status with the generic `HTTP0500` body;
  its own code is in the logs;
- `code`: a prefix of 2 to 4 uppercase letters and four digits (`ORD0001`). The prefix is
  the application's own: Balise's areas (`HTTP`, `VAL`, `DB`…) are reserved. A code is
  used once;
- `message`: what happened, for the client. Fields of the variant can be used in it:
  `"At most {max} lines"`. Other braces are doubled, a route's path:
  `"Send one with PUT /orders/{{id}}/photo"`;
- `fix`: what to do about it, in the same form.

The doc comment of a variant becomes its explanation in `balise explain`.
"#,
    }
    CMP0012 {
        title: "Log field value not supported",
        message: "`{type}` cannot be the value of a log field",
        fix: "Log text, numbers or booleans: `order_id = id`, or `status = status.to_string()`.",
        explanation: r#"
A field of `balise::log::info!(name = value, "…")` becomes a JSON field in production logs,
so its value is text, a number, a boolean, or an `Option` of one of them. Other types are
converted first, usually with `.to_string()`.
"#,
    }
    CMP0013 {
        title: "Project file not found",
        message: "`balise::run!()` cannot find {file}: {reason}",
        fix: "Put `{file}` next to `Cargo.toml`; `balise new` creates both files, and they may hold only comments.",
        explanation: r#"
`balise::run!()`, in `main.rs`, embeds the project's files in the binary, so that a
deployment needs nothing but the binary: the production image never misses its
configuration. Both are read next to `Cargo.toml`, nowhere else:

- `balise.toml`, the configuration;
- `budgets.toml`, the per-handler budgets.

Both are required, even with only comments: cargo rebuilds only for files that already
exist, so a file created later would be ignored silently.

When a file with a close name, or one in another folder, exists, the message names it.
Values that differ between deployments (ports, secrets) come from environment variables,
which override the embedded configuration.
"#,
    }
    CMP0014 {
        title: "Project file is not valid TOML",
        message: "{file} is not valid TOML: {reason}",
        fix: "Fix the line the message names: a `key = value` per line, text in double quotes, sections written `[name]`.",
        explanation: r#"
`balise::run!()` reads `balise.toml` and `budgets.toml` when the app is compiled, so a
syntax error is reported by `cargo check` and `balise check`, before the app runs. Whether
each key and value makes sense is checked when the app starts, by the rules of its
environment (`CFG` codes), and by `config check`.
"#,
    }
    CMP0015 {
        title: "Invalid state declaration",
        message: "Invalid `#[balise::state]` function: {reason}",
        fix: "Write `#[balise::state] fn name() -> Type`: no parameters, a return type, `async` and `Result<Type>` allowed.",
        explanation: r#"
A `#[balise::state]` function creates one value of shared state when the app starts. It
takes no parameters and returns the value, or `Result<Type>` when creating it can fail; it
may be `async`. Handlers and tasks read the value with `State<Type>`.

For state that changes, return a `Shared<Type>` and read it with `State<Shared<Type>>`.
"#,
    }
    CMP0016 {
        title: "Not a task",
        message: "This cannot be run as a task or as the source of a channel",
        fix: "Pass an `async move` closure whose parameters are services (`State<T>`, and `Db` or `Mailer` with their modules, never `CurrentUser`) and whose body returns `Result<()>`; capture other values with `move`.",
        explanation: r#"
`balise::spawn` takes an `async move` closure, with at most four parameters, that returns
`Result<()>`, so that `?` works inside and errors are logged. Its parameters are services
Balise provides, like a handler's: `async move |cache: State<PriceCache>| …`. What comes from
the request (its body, its path, the current user) is not a service: copy it into the
task with `move`.

The source of a channel, `Channel::fed_by`, is written the same way. It serves every
subscriber of its instance: capture the path's values, nothing about who subscribes.
"#,
    }
    CMP0017 {
        title: "Invalid file field",
        message: "Invalid file field `{field}`: {reason}",
        fix: "Declare a file as `#[input(max_size = \"5MB\", types(\"image/png\", \"image/jpeg\"))] photo: File`, with `max_count = …` for a `Vec<File>`.",
        explanation: r#"
A field of type `File`, `Option<File>` or `Vec<File>` declares how large its files can be
and which types they may have; a `Vec<File>` also declares how many files it takes:

    #[derive(Input)]
    struct UploadPhotos {
        #[input(max_size = "5MB", types("image/png", "image/jpeg"), max_count = 4)]
        photos: Vec<File>,
    }

These declarations set the route's body limit and timeout, and the generated client checks
them before sending. Types are checked against the file's content, so only types Balise can
recognize are accepted; the message lists them. A `File` is read from a multipart body
only: it cannot be part of a `Query<T>`.
"#,
    }
    CMP0018 {
        title: "Invalid page declaration",
        message: "Invalid `page(…)` on `{function}`: {reason}",
        fix: "Write `page(default = 50, max = 500)` with whole numbers from 1, `default` at most `max`, on a handler that reads `page: PageParams`.",
        explanation: r#"
Paginated routes read `page: PageParams`. Pages hold `pagination.per_page` items by default
and `pagination.max_per_page` at most, from `balise.toml`. A route that needs other limits
declares them on its attribute, without changing the others:

    #[get("/exports/orders", page(default = 500, max = 5000))]
    async fn export(page: PageParams) -> Result<Page<OrderRow>> { … }

`page(…)` on a handler that does not read `PageParams` would have no effect, so it is an
error.
"#,
    }
    CMP0019 {
        title: "Panics abort the process",
        message: "This build aborts on panic (`panic = \"abort\"`): one panic would stop the whole server",
        fix: "Remove `panic = \"abort\"` from the profiles in `Cargo.toml`.",
        explanation: r#"
Balise catches a panic in the request or the task that raised it, so that one bug fails one
request instead of every request in progress. With `panic = "abort"`, nothing can be caught:
the process stops at the first panic. `balise::run!()` refuses to compile such a build.
"#,
    }
    CMP0020 {
        title: "Resource folder not declared",
        message: "`src/{module}/` is not declared in `src/main.rs`: {what} never compiled",
        fix: "Add `{declaration}` to `src/main.rs`, or remove the folder.",
        explanation: r#"
Rust compiles only the modules a crate declares. A folder under `src/` without its `mod`
line is ignored: its routes do not exist, and nothing else reports it, because nothing
refers to them. `main.rs` declares one module per resource:

    mod orders;

    fn main() {
        balise::run!();
    }
"#,
    }
    CMP0021 {
        title: "Name from another framework",
        message: "Balise has no `{name}`: it comes from {origin}",
        fix: "{instead}",
        explanation: r#"
The name is common in another framework or library, and does not exist in Balise. The fix
gives the Balise way to do the same thing. `balise::prelude::*` brings what handlers use:

    use balise::prelude::*;

    #[get("/orders/{id}")]
    async fn get(id: Path<u32>, orders: State<Shared<Orders>>) -> Result<OrderView> { … }
"#,
    }
    CMP0022 {
        title: "Value kept across an await cannot move between threads",
        message: "`{variable}` is kept across an `.await`, and its type `{type}` cannot move between threads",
        fix: "End the use of `{variable}` before the `.await` (line {await_line}): put that code in a block `{ … }` that ends before it. Or use a type that can move: `Arc` instead of `Rc`, `Shared<T>` instead of `RefCell`.",
        explanation: r#"
The server runs handlers on several threads, and a handler can move to another thread at
each `.await`. Every value still in use after an `.await` moves with it, so its type must
allow it (`Send`). `Rc`, `RefCell` and the guard of a `std::sync::Mutex` do not.

    let total = {
        let cache = Rc::new(load());
        cache.total()
    }; // `cache` ends here
    save(total).await;
"#,
    }
    CMP0023 {
        title: "Private item",
        message: "`{name}` is private to its module",
        fix: "Add `pub` to `{name}` where it is declared{at}, so that other modules can use it.",
        explanation: r#"
Items are private to their module by default. A handler that uses a struct, a field or a
function of another module needs it declared `pub`:

    pub struct OrderView {
        pub id: u32,
    }
"#,
    }
    CMP0024 {
        title: "Mutable state outside Balise",
        message: "{what} is mutable state that Balise does not manage",
        fix: "Keep shared state in a `#[balise::state]` function returning `Shared<T>`, and take it in handlers as `State<Shared<T>>`. Within one function, `let mut` is enough.",
        explanation: r#"
Global and shared mutable state (`static mut`, `std::sync::Mutex`, `RefCell`) breaks under
concurrent requests, blocks the server's threads, or does not compile across an `.await`.
Balise's state is created once at startup and shared safely:

    #[balise::state]
    fn orders() -> Shared<Orders> {
        Shared::new(Orders::default())
    }

    #[get("/orders")]
    async fn list(orders: State<Shared<Orders>>) -> Result<Vec<OrderView>> { … }
"#,
    }
    CMP0025 {
        title: "Printing outside the logs",
        message: "`{name}!` writes outside Balise's logs",
        fix: "Use `balise::log::info!(\"…\", field = value)`, or `debug!`, `warn!`, `error!`: the line gets the request's id and reaches `balise dev` and production logs.",
        explanation: r#"
Balise's logs are one stream, in text in dev and in JSON in production, where each line
carries the request it belongs to. `println!`, `eprintln!` and `dbg!` write around it: their
lines have no level, no request, and break the JSON.

    balise::log::info!("Order paid", order_id = order.id);

In a command of the app, `#[balise::command]`, its output is not a log: write it with
`console.line(…)`, from a `console: Console` parameter.
"#,
    }
    CMP0026 {
        title: "Work started outside Balise",
        message: "`{name}` starts work that Balise does not follow",
        fix: "Use `balise::spawn(async move |…| { … })` for background work, and `balise::blocking(|| …)` for blocking code.",
        explanation: r#"
Balise waits for its tasks at shutdown, reports their panics and gives them their
services. A thread or a Tokio task started directly escapes all of it: it is cut at
shutdown, and its panics are lost.

    balise::spawn(async move |orders: State<Shared<Orders>>| {
        orders.write().await.archive_old();
        Ok(())
    });
"#,
    }
    CMP0027 {
        title: "Cargo stopped before compiling",
        message: "`cargo` stopped before compiling the code: {cause}",
        fix: "Read cargo's message: it usually points to `Cargo.toml`, or to a dependency that cannot be downloaded.",
        explanation: r#"
`balise check` runs `cargo clippy`. Cargo failed before reading the code: an invalid
`Cargo.toml`, a dependency that does not exist or cannot be downloaded, or a missing
component of the toolchain (`clippy`, installed by `rust-toolchain.toml` with rustup).
"#,
    }
    CMP0028 {
        title: "Invalid Enum declaration",
        message: "Invalid `Enum` declaration: {reason}",
        fix: "Derive `Enum` on an enum whose variants have no data: `enum OrderStatus { Pending, Paid }`.",
        explanation: r#"
`#[derive(Enum)]` goes on an enum without generics whose variants have no data and no
value of their own. Each variant is written as its name in snake_case, in JSON, in a query
string, in a path and in logs:

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
    pub enum OrderStatus {
        Pending,
        InProgress,     // "in_progress"
    }

A value with data is a struct that derives `Input` or `Output`, in a field of its own.
"#,
    }
    CMP0029 {
        title: "Invalid Model declaration",
        message: "Invalid `Model` declaration: {reason}",
        fix: "Follow the form of `balise explain CMP0029`: a struct with named fields, `id` first, and only the attributes it lists.",
        explanation: r#"
`#[derive(Model)]` goes on a struct with named fields and no generics. Its first field is its
id, typed with the alias the derive writes:

    #[derive(Model)]
    pub struct Order {
        pub id: OrderId,
        pub shop: BelongsTo<Shop>,
        pub quantity: u32,
        pub note: Option<String>,
        pub created_at: DateTime,
        pub updated_at: DateTime,
    }

- `created_at` and `updated_at` are `DateTime`: Balise fills them in.
- On the struct: `#[model(table = "…")]`, `#[model(prefix = "…")]`, and who owns its rows:
  `owned_by = User` (with a `BelongsTo<User>` field), `owned_through = order` (a field to an
  owned model), or `public`. A model with a `BelongsTo<User>` field says which it is.
- On a field: `#[field(column = "…")]`.
- Integers fit in a database integer: `u64` and `usize` do not, `i64` does.

A model is never returned by a handler, and never derives `Output`: its view does, with
`#[output(from = Order)]`, so that a field such as `password_hash` is never sent by mistake.

A model without owners, a public one, has nothing for `owned_through` to go through, and its
factory takes no `.owned_by(…)`. A field that refers to a user without making them the owner,
the owner of a shop everyone reads, is set like any other reference:

    Shop::fake().set(|s| s.owner = ann.id.into()).create(db).await?;
"#,
    }
    CMP0030 {
        title: "Migrations without a build script",
        message: "The project has `migrations/` and no `build.rs`, so a new migration would not be built in",
        fix: "Create `build.rs` next to `Cargo.toml`: `fn main() { println!(\"cargo::rerun-if-changed=migrations\"); }`",
        explanation: r#"
`balise::run!()` embeds the migrations of `migrations/` in the binary, as it embeds
`balise.toml`. Cargo rebuilds the app when a file it embeds changes, but not when a new
migration appears beside them. A build script that names the folder makes it notice:

    // build.rs, next to Cargo.toml
    fn main() {
        println!("cargo::rerun-if-changed=migrations");
    }

`balise new` writes it in projects with a database, with one more case: a dev build, which
reads `migrations/` when the app starts, does not watch the folder.
"#,
    }
    CMP0031 {
        title: "A release build with a draft migration",
        message: "A release build cannot embed the draft migration `migrations/draft/`",
        fix: "Freeze it, `balise migrate freeze`, then build again.",
        explanation: r#"
The draft migration is rewritten from the models while a change is being made, and only
reaches the dev database. Staging and production apply frozen migrations only, which never
change once applied, so a release build refuses the draft:

    balise migrate freeze    # migrations/draft/ becomes migrations/0002_…/
"#,
    }
    CMP0032 {
        title: "A query without a bound",
        message: "`.all(db)` reads every row the query matches, and this query says neither how many nor why all",
        fix: "Page it with `.page(db, page)`, bound it with `.limit(n).all(db)`, or say why every row is needed: `.unbounded(\"nightly export\").all(db)`.",
        explanation: r#"
A list that grows with the data is read a page at a time. A query that reads every row
says how many it expects, or why it needs them all:

    Shop::query().page(db, page).await?                           // a page, with a cursor
    Shop::query().limit(10).all(db).await?                        // at most 10
    Shop::query().unbounded("nightly export").all(db).await?      // all, on purpose

The reason of `.unbounded()` is required: every unbounded query is listed in the audit.
"#,
    }
    CMP0033 {
        title: "Whose rows?",
        message: "The rows of `{model}` belong to their owners: say whose before reading them",
        fix: "Start with `{model}::owned_by(owner)` to read one owner's rows, or with `{model}::all_owners(\"reason\")` for an admin screen or a job.",
        explanation: r#"
A model declared `owned_by` or `owned_through` keeps each owner's rows to them. Every read
says whose rows it reads first, or it does not compile:

    Order::owned_by(owner).get(db, id).await?            // another owner's row: 404
    Order::owned_by(owner).query().page(db, page).await?
    Order::all_owners("monthly report").query().limit(100).all(db).await?

Until the `auth` module gives `CurrentUser`, an owner comes from
`Owner::trusted(user_id, "reason")`, never from an id a client sent.
"#,
    }
    CMP0034 {
        title: "A public model has no owner",
        message: "The rows of `{model}` are everyone's: there is no owner to choose",
        fix: "Read them directly: `{model}::get(db, id)`, `{model}::query()`.",
        explanation: r#"
`owned_by` and `all_owners` choose whose rows a read sees, on a model declared
`#[model(owned_by = User)]` or `#[model(owned_through = …)]`. A public model's rows are
everyone's, and are read directly:

    Shop::get(db, id).await?
    Shop::query().page(db, page).await?

If the rows of this model do belong to users, declare it: `#[model(owned_by = User)]`, with
a field `user: BelongsTo<User>`.
"#,
    }
    CMP0035 {
        title: "A write on a row that is not locked",
        message: "`{model}` is read-only here: lock the row before writing it",
        fix: "Read it with `.for_update()`, then write: `let row = ….get(db, id).for_update().await?;` and `row.update(db, |r| …)` or `row.delete(db)`.",
        explanation: r#"
Reading a row, checking it, then writing it is safe only if no other request changes it in
between. So `update` and `delete` exist on a locked row only, a `Locked<Order>`, which
`.for_update()` gives:

    let order = Order::owned_by(&user).get(db, id).for_update().await?;
    if order.status != OrderStatus::Pending {
        return Err(OrderError::NotPending.into());
    }
    let order = order.update(db, |o| o.status = OrderStatus::Cancelled).await?;

The row stays locked until the request's transaction ends. Writes that compute their value
in SQL need no lock: `Product::query().filter(…).update(db, |p| p.stock.decrement(1))`.

In a test, a row is rarely changed after it is made: give it its values when it is made,
`Order::fake().set(|o| o.quantity = 3).create(db)`, or change it through its
route. A lock in a test needs `db.transaction` (`DB0023`).
"#,
    }
    CMP0036 {
        title: "An input linked to a struct that is not a model",
        message: "`{name}` is not a model, and an input links to a model",
        fix: "Name a struct that derives `Model` in `#[input(model = …)]`, or remove the attribute: an input without a model declares its own rules.",
        explanation: r#"
`#[input(model = Order)]` links an input to the model it fills: each field of the input
inherits the rules the model declares on its field of the same name, and an input of a
partial update gets `apply_to`. The model is a struct that derives `Model`:

    #[derive(Model)]
    struct Order {
        id: OrderId,
        #[field(min = 1, max = 100)]
        quantity: u32,
    }

    #[derive(Input)]
    #[input(model = Order)]
    struct CreateOrder {
        quantity: u32,          // checked: from 1 to 100
    }
"#,
    }
    CMP0037 {
        title: "A field a new row does not take",
        message: "`{new}` has no field `{field}`: {why}",
        fix: "{fix}",
        explanation: r#"
`NewOrder`, which `#[derive(Model)]` writes with `Order`, has the fields the application
gives to a new row. It leaves out two kinds of fields:

- `id`, `created_at` and `updated_at`, which Balise fills in;
- the fields with a default (`#[field(default = OrderStatus::Pending)]`), set when needed
  with `.with_<field>(…)` after the struct:

    Order::create(db, NewOrder { quantity: 2, note: None }.with_status(OrderStatus::Paid)).await?;
"#,
    }
    CMP0038 {
        title: "A relation without a bound",
        message: "Loading a relation reads every `{model}` row it holds, and it says neither how many nor why all",
        fix: "Bound it, `.with(|s| s.orders.limit(20))`, with `.order_by(…)` to say which; or say why every row is needed: `.with(|s| s.orders.unbounded(\"an invoice lists every line\"))`. A page of them is a query: `Order::query().filter(|o| o.shop.eq(id)).page(db, page)`.",
        explanation: r#"
A relation to many rows, `HasMany<Order>`, grows with the data, like a query. Loading it
says how many rows of each it expects, or why it needs them all:

    Shop::get(db, id).with(|s| s.orders.order_by(|o| o.created_at.desc()).limit(20))
    Order::owned_by(owner).get(db, id).with(|o| o.lines.unbounded("an invoice lists every line"))

The limit applies to each row: the 20 latest orders of each shop. A list a client pages
through is a query with a filter, not a relation:

    Order::query().filter(|o| o.shop.eq(shop_id)).page(db, page).await?

The reason of `.unbounded()` is required: every unbounded relation is listed in the audit.
"#,
    }
    CMP0039 {
        title: "A relation to rows of their owners",
        message: "The rows of `{model}` belong to their owners: say whose before reading them through a relation",
        fix: "Choose the scope on the relation. To many rows: `.with(|s| s.orders.owned_by(owner).limit(20))`. To one row: `.with(|r| r.order.owned_by(owner))`. To sort by them: `.order_by(|s| s.orders.owned_by(owner).min(|o| o.created_at).asc())`. Or `.all_owners(\"reason\")` for an admin screen or a job.",
        explanation: r#"
A relation leads to the rows of another model. When they belong to their owners
(`owned_by`, `owned_through`), reading them says whose, as a query does: to load them with
the rows, or to sort the rows by one of their values:

    Shop::get(db, id).with(|s| s.orders.owned_by(owner).limit(20))
    Review::query().with(|r| r.order.owned_by(owner)).limit(20).all(db)
    Review::query().with(|r| r.order.all_owners("moderation screen"))
    Shop::query().order_by(|s| s.orders.owned_by(owner).min(|o| o.created_at).asc())

A relation that follows the ownership needs nothing: the lines of an order owned through it
(`#[model(owned_through = order)]`), and the order of a line, have the owner of the row
already read.

    Order::owned_by(owner).get(db, id).with(|o| o.lines.unbounded("every line"))

To one row (`BelongsTo`), a row of another owner answers `404`, as reading it by its id
would.
"#,
    }
    CMP0040 {
        title: "A HasMany without its BelongsTo",
        message: "`HasMany<{child}>` on `{model}` needs one field `BelongsTo<{model}>` on `{child}`",
        fix: "Add a field of type `BelongsTo<{model}>` to `{child}`; with several, say which one with `#[relation(by = field)]` on the `HasMany`.",
        explanation: r#"
`HasMany<Order>` has no column: it is the other side of a `BelongsTo<Shop>` field on
`Order`, whose column holds the shop's id.

    #[derive(Model)]
    pub struct Shop {
        pub id: ShopId,
        pub orders: HasMany<Order>,     // the orders whose `shop` is this shop
    }

    #[derive(Model)]
    pub struct Order {
        pub id: OrderId,
        pub shop: BelongsTo<Shop>,
    }

With two fields to the same model, the `HasMany` says which:

    #[relation(by = author)]
    pub posts: HasMany<Post>,

A relation between many rows on both sides goes through a model of its own, with a
`BelongsTo` to each (`ProductTag`), which can hold columns of its own.
"#,
    }
    CMP0041 {
        title: "A field renamed",
        message: "`{model}` has no field `{field}`: it was renamed to `{new}` in {migration}",
        fix: "Use `{new}`, its name now.",
        explanation: r#"
`balise rename orders.size height` renames a field in its model and records the rename in
the draft migration, which renames the column and keeps its data. The code that uses the
old name is left as it is: `balise check` reports each use with the new name, read from
the migrations.

A rename is always recorded: a field that disappears while another appears is never taken
for a rename, so that no data is renamed by guess.
"#,
    }
    CMP0042 {
        title: "An amount stored as a floating-point number",
        message: "`{model}.{field}` holds an amount as a floating-point number, which rounds it",
        fix: "Store it as an integer in minor units: `{field}_cents: i64`, and convert it where it is shown.",
        explanation: r#"
A floating-point number holds most decimal amounts approximately: `0.1 + 0.2` is
`0.30000000000000004`. Added up, compared or rounded, the cents drift. An amount is an
integer of minor units, exact on both engines and in JavaScript:

    #[derive(Model)]
    pub struct Product {
        pub id: ProductId,
        pub price_cents: i64,      // 1999 for 19.99
    }

`balise check` flags a field of type `f64` named `price`, `amount`, `cost`, `fee`, `balance`,
`subtotal` or `salary`, or ending with `_price`, `_amount`, `_cost` or `_fee`. A field
that holds no money under such a name says what it holds instead: `weight_fee_ratio`.
"#,
    }
    CMP0043 {
        title: "Tests without Balise's test tooling",
        message: "`#[balise::test]` needs Balise's test tooling, which this build does not have",
        fix: "Add `balise` to the `[dev-dependencies]` of Cargo.toml with `features = [\"test\"]`, as `balise new` writes it.",
        explanation: r#"
The tooling of tests, `#[balise::test]`, the database of each test and the factories, is
never in a production binary. A project enables it for its tests only, through its
dev-dependencies, which cargo uses for `cargo test` and never for `cargo build`:

    [dependencies]
    balise = "…"

    [dev-dependencies]
    balise = { version = "…", features = ["test"] }
"#,
    }
    CMP0044 {
        title: "A test or a dataset Balise cannot run",
        message: "This {what} cannot run: {reason}",
        fix: "Write it as `#[balise::test] async fn name(app: TestApp, db: Db) -> Result<()>`, with the parameters it needs, or `#[balise::seed] async fn name(db: Db) -> Result<()>` in `src/seeds/`.",
        explanation: r#"
`#[balise::test]` goes on an `async fn` that returns nothing or `Result<()>`, and takes
nothing, `db: Db` for a database of its own, `app: TestApp` to call the routes on it, or
both:

    #[balise::test]
    async fn cancels_an_order(db: Db) -> Result<()> {
        let order = Order::fake().create(db).await?;
        …
        Ok(())
    }

`#[balise::seed]` goes on an `async fn` whose name is the dataset's, in `src/seeds/`; its
parameters are those of a task, `db: Db` first. `balise seed <name>` loads it.
"#,
    }
    CMP0045 {
        title: "Datasets in the production build",
        message: "`mod seeds` is declared for every build, and the datasets exist in dev and test builds only",
        fix: "Declare it for those builds: `#[cfg(any(test, feature = \"dev\"))]` on the line above `mod seeds;`.",
        explanation: r#"
The datasets of `src/seeds/` are written with the factories, `Order::fake()`, which dev
and test builds have and a production build never has: nothing that fills a database with
fake rows belongs in production. `main.rs` declares the module for those builds only:

    #[cfg(any(test, feature = "dev"))]
    mod seeds;

Declared without it, the project compiles in dev, and the release build fails.
"#,
    }
    CMP0046 {
        title: "Rules no value meets",
        message: "`{field}` can hold no value: {reason}",
        fix: "Change the rule, the default or the `fake`, so that a value meets all of them.",
        explanation: r#"
The rules of a field are checked on each value it receives; a declaration they contradict
is refused when it compiles, before a request finds it out:

    #[field(min = 10, max = 5)]          // no number is both
    pub quantity: u32,

    #[input(default = 0, min = 1)]       // the default itself is refused
    pub page: u32,

A rule and a default are compared when they are written as literals. So are a `refuse` rule
and a text that is the field's default, a value of its `one_of`, or its `fake`:

    #[field(refuse(ends_with("@gmail.com"), message = "must be a work address"), fake = "a@gmail.com")]
"#,
    }
    CMP0047 {
        title: "Two names that are one in the generated client",
        message: "`{name}` names two {what} of the API, at {first} and at {second}",
        fix: "Rename one of them: the generated client has one name for each type, and one for each route of a resource.",
        explanation: r#"
The generated client of the front end exports every type of the API by its name, and the
routes of each resource as functions named after their handlers: `orders.create`. Two
structs of the same name in two resources, or two handlers of the same name in one
resource, would be one name in TypeScript:

    // src/orders/api.rs                // src/shops/api.rs
    pub struct Address { … }            pub struct Address { … }

Rename one, `ShopAddress`; the client is generated again by `balise check` and
`balise dev`. A struct that derives `Input` and `Output` and whose input may leave fields
out is two types in the client, `Address` and `AddressInput`: that name is taken too.
"#,
    }
    CMP0048 {
        title: "A channel declared as it cannot be",
        message: "The channel `{function}` cannot be declared so: {reason}",
        fix: "{fix}",
        explanation: r#"
A channel is an `async fn` with `#[channel("/path")]`, which returns `Result<Channel<E>>`,
`E` the `Output` its events are. Its parameters are those of a `GET` route without a body
or a page: `Path<T>` for each parameter of its path, and services such as `Db`. It runs
when a client subscribes, and its error refuses the subscription:

    #[channel("/shops/{shop_id}/orders")]
    async fn shop_orders(shop_id: Path<ShopId>, db: Db) -> Result<Channel<OrderEvent>> {
        Shop::get(db, shop_id).await?;
        Ok(Channel::open())
    }

Its name is then the function that names one of its channels, to publish on it:
`channels.publish(shop_orders(shop_id), OrderEvent { … })`.
"#,
    }
    CMP0049 {
        title: "A user model without what sign-in needs",
        message: "`#[auth::user]` cannot apply to `{model}`: {reason}",
        fix: "{fix}",
        explanation: r#"
`#[auth::user]` goes on the app's user model, above `#[derive(Model)]`, and checks the
fields sign-in reads. Users sign in with their email or with a username, chosen by the
field the model has:

    #[auth::user]
    #[derive(Model)]
    #[model(public)]
    pub struct User {
        pub id: UserId,
        #[field(unique, email, length(max = 254))]
        pub email: String,
        pub password_hash: String,
        pub confirmed_at: Option<DateTime>,
        pub created_at: DateTime,
        pub updated_at: DateTime,
    }

- `email: String` or `username: String`, not both, declared `unique`: sign-in finds the
  account by it;
- `password_hash: String`: the hash of `balise::auth::hash_password`, never the password;
- by email, `confirmed_at: Option<DateTime>`: an account signs in once its email is
  confirmed.

The model is the app's: it adds its own fields. It gets `User::authenticate(db, identifier,
password)`, and `CurrentUser`, the parameter of a handler for the signed-in user.
"#,
    }
    CMP0050 {
        title: "A guard declared as it cannot be",
        message: "The guard `{function}` cannot be declared so: {reason}",
        fix: "{fix}",
        explanation: r#"
A guard is an `async fn` with `#[balise::guard]`, in a module of routes: it runs before
every route and channel of this module and of the modules under it, as if each handler
took its parameters, and its error refuses the request before the handler runs. It returns
`Result<()>`, and takes services only, such as `CurrentUser`, `Db` and `Headers`: the path, the query
and the body belong to each route.

    // src/admin/mod.rs
    #[balise::guard]
    async fn admins_only(user: CurrentUser, db: Db) -> Result<()> {
        match User::get(db, user.id).await?.admin {
            true => Ok(()),
            false => Err(AdminError::NotAdmin.into()),
        }
    }

No route of the module can forget it, and the description of each route lists it with its
errors: `balise routes`, `balise introspect` and the client know every answer a route can
give. A handler that needs the user too takes `user: CurrentUser` again; the session is
read once.
"#,
    }
    CMP0051 {
        title: "A task that captures the request's `db`",
        message: "The task started here uses `{name}`, the `db` of the request",
        fix: "Give the task its own, as a parameter: `balise::spawn(async move |db: Db| { … })`, and capture values with `move`.",
        explanation: r#"
Each request and each task has its own `db`: its writes form one transaction, committed when
the handler or the task returns `Ok`. A task runs beside the request that started it, and
after it: the request's `db` fails there at its first query (`DB0022`).

A task declares its own `db` as a parameter, like a handler:

    let order_id = order.id;
    balise::spawn(async move |db: Db| {
        Order::all_owners("receipt job").query().filter(|o| o.id.eq(order_id)).one(db).await?;
        Ok(())
    });
"#,
    }
    CMP0052 {
        title: "A sum of values that do not add up",
        message: "The values of a column of `{type}` do not add up",
        fix: "Sum or average a column of integers or `f64`: `.sum(db, |o| o.quantity)`; count the rows with `.count(db)`.",
        explanation: r#"
`.sum(db, |o| o.column)` and `.avg(db, |o| o.column)` add up the values of a column over the
rows a query matches. They take a column of integers, whose sum is an `i64`, of `f64`, or an
`Option` of them, whose empty values are left out. Text, booleans, dates and enums do not
add up: count the rows that have a value with a filter and `.count(db)`.

    let items: i64 = Order::owned_by(&user).query().sum(db, |o| o.quantity).await?;
"#,
    }
    CMP0053 {
        title: "A smallest or largest value of values without an order",
        message: "The values of a column of `{type}` have no order to take the smallest or the largest of",
        fix: "Take the `min` or `max` of a column of numbers, text, `DateTime`, `Date` or `Time`: `.max(db, |o| o.created_at)`, or to sort by it: `.order_by(|s| s.orders.max(|o| o.created_at).desc())`.",
        explanation: r#"
`.min(db, |o| o.column)` and `.max(db, |o| o.column)` give the smallest and the largest value of
a column over the rows a query matches, `None` when none matches. In `.order_by`, the same on
the rows of a relation, `s.orders.min(|o| o.column)`, sorts the rows by it. They take a column
of numbers, text, `DateTime`, `Date` or `Time`, or an `Option` of them. Booleans, enums, ids
and JSON have no order that means anything.

    let last_order: Option<DateTime> = Order::owned_by(&user).query().max(db, |o| o.created_at).await?;
    let shops = Shop::query().order_by(|s| s.orders.max(|o| o.created_at).desc()).page(db, page).await?;
"#,
    }
    CMP0054 {
        title: "Cargo cannot write in `target/`",
        message: "`cargo` cannot write in `{path}`, which belongs to {owner}: {cause}",
        fix: "Give `target/` back to your user: `sudo chown -R \"$(id -u):$(id -g)\" target`, then check again.",
        explanation: r#"
`balise check` compiles in `target/` of the project. When another user owns it, cargo
cannot write there and stops before compiling. It is usually root: the dev container's
`target` volume is mounted at `target/`, and Docker creates a missing mount point as root.
`balise dev` creates `target/` first, as the user who runs it; a folder created before
that keeps its owner until it is given back:

    sudo chown -R "$(id -u):$(id -g)" target
"#,
    }
    CMP0055 {
        title: "A model without `updated_at`",
        message: "`{model}` has no `updated_at`, which tells whether a row changed since it was read",
        fix: "Add `pub updated_at: DateTime` to `{model}`: Balise sets it at each write, and `balise dev` adds its column.",
        explanation: r#"
`row.unchanged_since(read)` compares the `updated_at` a page read with the row's, which
Balise sets at every write. A model without it has nothing to compare:

    #[derive(Model)]
    #[model(public)]
    pub struct Order {
        pub id: OrderId,
        pub note: Option<String>,
        pub created_at: DateTime,
        pub updated_at: DateTime,
    }
"#,
    }
    CMP0056 {
        title: "An integer and an `f64` in one calculation",
        message: "An integer and an `f64` cannot be in one calculation",
        fix: "Calculate over integers only or over `f64` only: write `2` for an integer and `2.0` for an `f64`; the types of the columns do not mix.",
        explanation: r#"
`.times(…)`, `.plus(…)` and `.minus(…)` calculate over columns and numbers, to sum or
average a result the rows do not store. Integers of any size mix and give an `i64`, `f64`
mixes with `f64`. An integer and an `f64` do not: the database would round one of them
without saying so, and the two engines do not round alike.

    let revenue: i64 = Order::owned_by(&user)
        .query()
        .sum(db, |o| o.quantity.times(o.unit_price_cents))
        .await?;
"#,
    }
    CMP0057 {
        title: "A field that is not a place",
        message: "A field of type `{type}` is not a place",
        fix: "Give `.with_distance(|s| s.location, here)` a field of type `Point` or `Option<Point>`.",
        explanation: r#"
`.with_distance(column, point)` reads the distance in metres from each row's place to a
point: its column is a field of type `Point`, or `Option<Point>`, where a row without a place
is left out:

    let near = Sale::query()
        .filter(|s| s.location.within(here, 1_000.0))
        .with_distance(|s| s.location, here)
        .limit(50)
        .all(db)
        .await?;

A field of another type has no place to measure from: keep the latitude and longitude of an
older app as a `Point` (`Point::lat_lon(lat, lon)?`), which needs PostgreSQL with PostGIS.
"#,
    }
    CMP0058 {
        title: "A field that is not an area",
        message: "A field of type `{type}` is not an area",
        fix: "Give `.with_area(|p| p.outline)` a field of type `Polygon` or `Option<Polygon>`.",
        explanation: r#"
`.with_area(column)` reads the surface in m² of each row's polygon: its column is a field of
type `Polygon`, or `Option<Polygon>`, where a row without an area is left out:

    let parcels = Parcel::query().with_area(|p| p.outline).limit(50).all(db).await?;
    // parcels[0].value is in m²

A field of another type has no area to measure.
"#,
    }
    CMP0059 {
        title: "A startup function Balise cannot run",
        message: "This startup function cannot run: {reason}",
        fix: "Write it as `#[balise::startup] async fn resume(db: Db) -> Result<()>`, with the services it needs as parameters.",
        explanation: r#"
`#[balise::startup]` goes on an `async fn` with no generics that returns `Result<()>`; its
parameters are services, as a task's: `State<T>`, `Db` with the `orm` module, `Mailer`. The
app runs it when it starts, after the migrations and the states, and before the first
request; an error stops the app (`RUN0013`).
"#,
    }
    CMP0060 {
        title: "A job Balise cannot run",
        message: "This job cannot be declared: {reason}",
        fix: "Write it as `#[balise::job] async fn read_listing(args: ReadListing, db: Db) -> Result<()>`: the payload first, a struct that derives `JobArgs`, then the services it needs; options are `attempts = 6`, `backoff = \"30s\"`, `timeout = \"2m\"`, `concurrency = 1`, `rate = \"10/m\"` and `unique`. A job with `schedule = \"0 3 * * *\"` takes no payload: only services, `async fn refresh_all(db: Db, jobs: Jobs) -> Result<()>`.",
        explanation: r#"
`#[balise::job]` goes on an `async fn` with no generics that returns `Result<()>`. Its first
parameter is the payload, a struct that derives `JobArgs` (a unit struct when the job needs
nothing); the parameters after it, at most four, are services as a task's: `State<T>`, `Db`,
`Mailer`, `Http`, `Jobs`. Each payload type has one job: `jobs.enqueue(payload)` finds the
function from it.

Its options are all optional and replace the defaults of the `[jobs]` settings for this job:
`attempts` (a number from 1 to 100), `backoff` (the wait after the first failure, doubled each
time, `"30s"`), `timeout` (the time one attempt may take, `"2m"`), `concurrency` (at most this
many runs of this job at once across all instances, from 1 to 100), `rate` (at most this many
runs of this job per rolling period across all instances, `"<count>/<period>"` such as `"10/m"`,
`"5/s"`, `"100/h"`, `"10/30s"`, `"1/500ms"`, count from 1 to 10,000), and `unique` (skip
queueing when an equal payload of the same job is already pending, waiting or running).

A job with `schedule = "0 3 * * *"` runs by itself, so nobody passes it a payload: it takes no
payload and no `JobArgs` struct, only services (`Db`, `Jobs`…), and `jobs.enqueue` cannot
queue it. Combining `schedule` with `unique` skips a tick while a previous run is still
pending or running. Its work is a function: a test calls it, `refresh_all(db, jobs).await?`.
"#,
    }
    CMP0061 {
        title: "A job payload Balise cannot store",
        message: "This job payload cannot be stored: {reason}",
        fix: "Derive `JobArgs` on a struct with named fields of text, numbers, booleans, dates, ids, enums, `Option` and lists of them, and declare the job that takes it with `#[balise::job]`.",
        explanation: r#"
The payload of a job is written to the database when it is queued and read back when the job
runs, so each of its fields must be a value Balise can write and read as JSON: text, numbers,
booleans, dates, ids of models, enums, `Option<T>` and `Vec<T>` of them. Not a reference, a
generic, a file or a struct of the app: pass the id and read the row in the job.

`jobs.enqueue(payload)` also needs a job that takes the payload as its first parameter: a
payload no `#[balise::job]` takes has nothing to run.
"#,
    }
    CMP0062 {
        title: "A schedule Balise cannot read",
        message: "This job schedule cannot be used: {reason}",
        fix: "Write the schedule as five fields, minute hour day-of-month month day-of-week: `#[balise::job(schedule = \"0 3 * * *\")]` runs every day at 03:00 in `jobs.timezone` (`UTC` by default).",
        explanation: r#"
`schedule` is a cron expression of five fields: minute (0-59), hour (0-23), day of the month
(1-31), month (1-12 or `jan`-`dec`) and day of the week (0-7 or `sun`-`sat`, 0 and 7 are
Sunday), separated by spaces. Each field is `*`, a number, a range (`1-5`), a list
(`1,15`) or a step (`*/10`, `0-30/5`), and lists can mix them.

Nothing else is read: no seconds (the finest schedule is every minute), no `@daily`
shortcuts, no `?`, `L`, `W` or `#`, and no schedule that never happens (`0 0 30 2 *`). When
both the day of the month and the day of the week are written, a day matches either, as in
every cron. Examples: `*/15 * * * *` every 15 minutes, `0 3 * * *` every day at 03:00,
`30 8 * * mon-fri` on weekdays at 08:30, `0 0 1 * *` on the first of each month.
"#,
    }
    CMP0063 {
        title: "A bound that does not fit its field's type",
        message: "`{field}` has `{rule} = {bound}`, which {reason}",
        fix: "Write a bound inside the range of the type, or a whole number for an integer, or change the field's type to one that holds it (`u16`, `i64`, `f64`).",
        explanation: r#"
`min` and `max` are compared with the value of the field, so they must be numbers the type
can hold. A bound outside its range, or written with a decimal point on an integer, is
refused when it compiles:

    #[input(min = 300)]          // `u8` holds 0 to 255
    pub level: u8,

    #[field(min = 1.5)]          // `i64` holds whole numbers only; `5.0` is refused too
    pub stock: i64,

Ranges: `u8` 0 to 255, `u16` 0 to 65535, `u32` 0 to 4294967295, `u64` and `usize` 0 to
18446744073709551615, `i8` -128 to 127, `i16` -32768 to 32767, `i32` -2147483648 to
2147483647, `i64` and `isize` -9223372036854775808 to 9223372036854775807. `usize` and
`isize` are read as 64 bits. A float field (`f64`) takes any number.

`Option<…>` is looked through. A type alias or a path is not read here: the Rust compiler
reports a bound that does not fit it.
"#,
    }
    CMP0064 {
        title: "Answer type not readable",
        message: "`{type}` cannot be read from the answer of a service",
        fix: "Read the answer as a struct that derives `Input`, as a `Vec` of them when the answer is a list, or as a `JsonValue` when its shape is not known, in an `Option` when the body may be empty or `null`: `let rows: Vec<Building> = http.get(url).json().await?`.",
        explanation: r#"
`.json::<T>()` reads the JSON a service answered, so Balise must know how to build `T` from
it. It reads a struct that derives `Input` (an object: its types are checked, not its rules,
and fields it does not declare are ignored), a `Vec` of such structs (an answer whose root is
a list), a `JsonValue` (any JSON, of any root), and an `Option` of one of these (`None` for
an empty body or a `null`). A `String`, a number, a `Map` or a `Vec` of anything else is not
one of them: wrap what you want in a struct with a field, or read a `JsonValue` and take the
value out of it, `answer["total"].as_f64()`.

A failure at run time, an answer that does not fit the type, is `UPS0004`.
"#,
    }
    CMP0065 {
        title: "An upsert key no unique key of the model has",
        message: "`{model}::upsert` is on {columns}, which no unique key of `{model}` has",
        fix: "Declare the key on the model, `#[unique({fields})]`, or upsert on a key it has.",
        explanation: r#"
`upsert` inserts a row, or updates the row with the same values in a unique key: the
database finds that row through a full unique key the model declares.

    #[derive(Model)]
    #[model(owned_by = User)]
    #[unique(user, reference)]
    struct Order { … }

    Order::upsert(db, new_order, |o| o.reference).await?;

On a model owned by its users (`owned_by` or `owned_through`), the key includes the field
that leads to the owner, so that an upsert never touches another owner's row: a key such as
`#[unique(property)]` without the owner is not one to upsert on.

A key that holds only for some rows, `#[unique(property, when(is_cover = true))]`, is not a
key to upsert on either: no argument says which rows it holds for. Insert, or read the row
by its condition and update it.
"#,
    }
    CMP0066 {
        title: "A type that does not derive `Input`",
        message: "`{type}` does not derive `Input`",
        fix: "Add `#[derive(Input)]` to the struct; a value that is not a struct of yours, such as a `String` or a list, goes in a field of one.",
        explanation: r#"
Balise builds a value from JSON or a query string only for a struct that derives `Input`:
what `Body<T>` and `Query<T>` read, and what a helper of yours bounded by `T: Input` takes.

    #[derive(Input)]
    struct Rates { base: String }

    async fn read<T: Input>(http: Http, url: &str) -> Result<T> {
        http.get(url).json::<T>().await
    }

A `String`, a number, a `Vec` or a `JsonValue` is not an `Input`: put it in a field of a
struct that is one. A helper that must also read lists or any JSON calls
`.json::<T>()` with the type itself, at each call.
"#,
    }
    CMP0067 {
        title: "A reference to an `Owner`",
        message: "`owned_by` takes an `Owner` by value, not a reference to it",
        fix: "Pass the owner without the `&`, `owned_by(owner)`: `Owner` is `Copy`, so the same one serves as many times as needed. From a `&Owner`, write `*owner`.",
        explanation: r#"
`Owner`, the owner of rows, is `Copy`: passing it to `owned_by` does not give it away, so no
reference is needed.

    let owner = Owner::trusted(ann.id, "the user of the dev dataset");
    let orders = Order::owned_by(owner).query().page(db, page).await?;
    let order = Order::owned_by(owner).get(db, id).await?;

A handler's `CurrentUser` is another type, passed as `Order::owned_by(&user)`.
"#,
    }
    CMP0068 {
        title: "A command Balise cannot run",
        message: "This command cannot be declared: {reason}",
        fix: "Write it as `#[balise::command] async fn import_prices(args: ImportPrices, db: Db, console: Console) -> Result<()>`, with a doc comment: its arguments first, a struct that derives `CommandArgs`, then the services it needs.",
        explanation: r#"
`#[balise::command]` goes on an `async fn` with no generics that returns `Result<()>`, with a
doc comment, which is the description `./app --help` shows. Its first parameter is its
arguments, a struct that derives `CommandArgs` (a unit struct when it takes none). The
parameters after it are services, as a task's: `State<T>`, `Db`, `Mailer`, `Http`, `Jobs`,
settings, and `Console` for its output. There is no `CurrentUser`: no one signs in to run a
command.

    /// Imports the prices of a CSV file.
    #[balise::command]
    async fn import_prices(args: ImportPrices, db: Db, console: Console) -> Result<()> { … }

    #[derive(CommandArgs)]
    struct Recompute;

    /// Recomputes the totals of the orders.
    #[balise::command]
    async fn recompute_totals(_: Recompute, db: Db) -> Result<()> { … }
"#,
    }
    CMP0069 {
        title: "Arguments a command cannot read",
        message: "These arguments cannot be read from the command line: {reason}",
        fix: "Derive `CommandArgs` on a struct with named fields, or on a unit struct: `T`, `Option<T>` and `Vec<T>` of text, integers, floats, dates, times, enums and ids, and `bool` for a flag.",
        explanation: r#"
The arguments of a command are words typed after its name, so each field of its struct must
be a value Balise can read from one: text, an integer, a float, a date, a time or a date and
time, an enum that derives `Enum`, or an `Id<Model>`. A field is written one way, which its
type says:

    #[derive(CommandArgs)]
    struct ImportPrices {
        file: String,           // <file>, required, by itself
        limit: Option<u32>,     // --limit 10
        tag: Vec<String>,       // --tag a --tag b
        dry_run: bool,          // --dry-run
    }

A `bool` is given or not, so `Option<bool>` is refused. A field named `help` would hide
`--help`. A value that is not one of these, such as a file or a struct, is read by the
command: take the path of the file, or the id of the row.
"#,
    }
    CMP0070 {
        title: "A command named as one of Balise's",
        message: "`{name}` is a command of Balise",
        fix: "Rename the function: the app cannot declare `./app {name}`.",
        explanation: r#"
The app's binary already has commands of its own, which a command of the app cannot take the
name of: `config`, `report`, `migrate`, `jobs`, `user`, `routes`, `describe`, `why`,
`seed`, `schema`, `check-draft` and `rehearse-draft`. They are reserved in every build, whatever the
modules and the profile, so that an app that compiles in dev compiles in production.

    /// Seeds the catalog.
    #[balise::command]
    async fn seed(…)            // `./app seed` is Balise's: `seed_catalog`
"#,
    }
}
