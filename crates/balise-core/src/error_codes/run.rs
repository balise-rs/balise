//! `RUN`: the life of the process: startup checks, shared state, panics, crashes, shutdown.

codes! {
    RUN0001 {
        title: "Cannot start the server",
        message: "Cannot start the server: {cause}",
        fix: "The system refused to create the server's threads: check the memory and the process limits of this machine or container.",
        explanation: r#"
Before listening, Balise starts the threads that run requests. The system refused to create
them, which happens when the machine or the container is out of memory, or when its limit of
processes or threads is reached (`ulimit -u`, a container's `pids` limit).
"#,
    }
    RUN0002 {
        title: "Application error code declared twice",
        message: "`{code}` is declared by two `AppError` variants: {first} and {second}",
        fix: "Give one of the two variants another code: each code means one thing for the front end.",
        explanation: r#"
Application error codes are part of the contract with the front end, which may react to a
code. Two variants with the same code would make it ambiguous, so the app does not start.
Within one `AppError` enum, the derive already rejects it at compile time; this check
covers codes declared in different enums.
"#,
    }
    RUN0003 {
        title: "State not declared",
        message: "No `#[balise::state]` creates `{type}`, which {reader} reads with `State<{type}>`",
        fix: "Declare a function that creates it, next to the resource that uses it: `#[balise::state] fn …() -> {type} { … }`.",
        explanation: r#"
`State<T>` reads a value created once at startup by a function marked `#[balise::state]`.
Balise checks at startup that every `State<T>` a handler reads has its function, so the app
does not start with a handler that would always fail. A task that reads a state nobody
declared gets this error when it runs.
"#,
    }
    RUN0004 {
        title: "State declared twice",
        message: "`{type}` is created by two `#[balise::state]` functions: {first} and {second}",
        fix: "Keep one of the two functions: each type of state exists once. Wrap one of them in its own type if both are needed.",
        explanation: r#"
`State<T>` finds its value by type, so each type has one `#[balise::state]` function. Two
values of the same type, such as two HTTP clients with different settings, each get their
own type: `struct BillingClient(Client)`.
"#,
    }
    RUN0005 {
        title: "State cannot be created",
        message: "Cannot create the state `{type}`: {message}",
        fix: "Fix what its `#[balise::state]` function reports: the cause and location say where it failed.",
        explanation: r#"
A `#[balise::state]` function returned an error at startup: a service it connects to is
unreachable, a file it loads is missing… The app does not start without its state, rather
than failing on every request that reads it.
"#,
    }
    RUN0006 {
        title: "Panic",
        message: "{what} panicked: {message}",
        fix: "Fix the code at the location shown: a panic is a bug, such as an `unwrap()` on a value that can be missing. Return an error with `?` for what can fail.",
        explanation: r#"
A panic stops the code that raised it: `unwrap()` on `None` or `Err`, an index out of
bounds, an explicit `panic!`. Balise catches it where it happens, so only that request or
task fails: the request answers `500`, and the event shows where the panic was raised and
the frames of the application that led there, with the framework's frames folded.

A panic is a bug, not a way to answer: what can fail returns an error, with `?` or an
`AppError`.
"#,
    }
    RUN0007 {
        title: "The previous run crashed",
        message: "The previous run crashed at {time}: {message}",
        fix: "Fix the code at the location shown. A panic outside a request or a task, or a second panic while the first one unwinds, stops the whole process.",
        explanation: r#"
Balise catches panics in requests and tasks. A panic it cannot catch stops the process: one
raised outside them (a thread started by hand), or one raised while another unwinds, such
as in a `Drop`. Before the process stops, Balise writes a crash report to
`<storage.dir>/.balise/crashes/`; the next start publishes it with this code and deletes it.

Crashes that leave no time to write anything, such as a stack overflow or the machine
running out of memory, have no report: the orchestrator's logs keep what the process wrote
on stderr.
"#,
    }
    RUN0008 {
        title: "Shutdown timeout reached",
        message: "Stopped after {timeout} with {requests} request(s) and {tasks} task(s) unfinished",
        fix: "Find what kept them running: a slow handler or a long task. Raise `shutdown.timeout` only if they must finish, and the orchestrator's grace period with it.",
        explanation: r#"
On `SIGTERM` (or Ctrl-C), Balise stops accepting connections and waits for the requests and
background tasks in progress, for `shutdown.timeout` at most (10 s by default). What is still
running then is cut: a request's transaction rolls back, a task stops where it is.

The orchestrator must wait longer than `shutdown.timeout` before it kills the process: the
generated `compose.yaml` derives its `stop_grace_period` from it.
"#,
    }
    RUN0009 {
        title: "Two models share a name in the database",
        message: "`{first}` and `{second}` have the same {what}: `{name}`",
        fix: "Give one of them its own with `#[model(prefix = \"…\")]` or `#[model(table = \"…\")]`.",
        explanation: r#"
Each model has its table, and a prefix for its ids (`order_01jb…`): both come from its name,
`orders` and `order` for `Order`. Two models of the same name in different modules, or a
prefix or table set by hand, can collide, and an id would no longer say which model it
refers to. The app does not start until each model has its own:

    #[derive(Model)]
    #[model(prefix = "billing_order", table = "billing_orders")]
    struct Order { … }
"#,
    }
    RUN0010 {
        title: "A model field cannot be stored",
        message: "`{field}` cannot be stored: {reason}",
        fix: "Change the type of the field as the message says.",
        explanation: r#"
Each field of a model is a column, of one SQL type for the project's engine (`balise schema`
shows them). Some Rust types have none: `u64` and `usize` go beyond the largest database
integer, `i64`. Others have one on PostgreSQL only: a list (`Vec<String>`) is an array there;
on SQLite, it is a document, `Json<Vec<T>>`, or a table of its own whose rows refer to the
model. `sql_type` names a type of PostgreSQL, and SQLite has none of its own. `Point` and
`Polygon` are PostGIS's on PostgreSQL, and SQLite has no equivalent: a project that keeps
places uses PostgreSQL, or two `f64` fields.

Most of these are reported when the code compiles; this one comes from a type the derive
could not recognize, such as an alias, so the app does not start.
"#,
    }
    RUN0011 {
        title: "An input loosens a rule of its model",
        message: "`{input}.{field}` declares `{rule}`, looser than `{model_rule}` on `{model}`",
        fix: "Remove `{rule}` from the input: it inherits `{model_rule}` from `{model}`. An input adds rules to its model's, never loosens them.",
        explanation: r#"
An input linked to its model with `#[input(model = Order)]` inherits the rules the model
declares on each field of the same name: `#[field(min = 1, max = 100)] quantity: u32` on
`Order` checks `quantity` in `CreateOrder` too. The input can add rules, which apply on top:

    #[derive(Input)]
    #[input(model = Order)]
    struct CreateOrder {
        #[input(max = 10)]      // fewer at once through this route: allowed
        quantity: u32,
    }

A looser rule, `min = 0` on the input against `min = 1` on the model, would never apply:
the model's rule still refuses `0`. The app does not start, so that the code says what is
checked.
"#,
    }
    RUN0012 {
        title: "A number too large for JavaScript",
        message: "`{value}` cannot be written in JSON: beyond 2^53, JavaScript rounds it",
        fix: "Send it as text in the view, a `String` field filled with `n.to_string()`, or count in a unit that keeps it below 2^53.",
        explanation: r#"
JavaScript holds every integer exactly up to 2^53 (9,007,199,254,740,992). Beyond, a number
read from JSON is rounded without a word: an id, a counter or an amount would change on its
way to the client. An `i64`, `u64` or `usize` beyond that limit is never written: the
response is a `500` with this code, and the event names the handler and the value.

Amounts in minor units stay far below the limit (90 trillion dollars in cents). A value that
needs the whole range of an `i64`, such as a hash, is sent as text:

    #[derive(Output)]
    struct ChecksumView { checksum: String }      // checksum.to_string()
"#,
    }
    RUN0013 {
        title: "A startup function failed",
        message: "The startup function `{name}` failed: {cause}",
        fix: "Fix it at {location}. If its failure should not stop the app, do that work in a `balise::spawn` task, whose errors are logged and never stop the app.",
        explanation: r#"
A function with `#[balise::startup]` runs when the app starts, after the migrations and the
states, and before the server accepts its first request. It runs in a transaction, as a task
does: when it returns an error or panics, what it wrote is rolled back, the tasks it spawned
do not start, and the app does not start: an app that failed to resume its work would serve
as if it had not.

    #[balise::startup]
    async fn resume(db: Db) -> Result<()> {
        …
    }

It runs again on every start, in every instance: write it to be safe to repeat, and claim
the rows before working on them (a status change in the same transaction) so that two
instances do not take the same one. A task started with `balise::spawn` from it starts once
the function has returned `Ok`, and its errors are logged only.
"#,
    }
    RUN0014 {
        title: "Two commands of one name",
        message: "The command `{name}` is declared twice, first at {first}",
        fix: "Rename one of the two functions: a command is run by its function's name, `./app import-prices` for `import_prices`, whatever its module.",
        explanation: r#"
A command of the app, `#[balise::command]`, is run by the name of its function, in
kebab-case. Two functions of one name, in two modules, would be two commands of one name, so
the app does not start, and runs neither.

    // src/prices/mod.rs
    #[balise::command]
    async fn import(args: ImportPrices, db: Db) -> Result<()> { … }

    // src/shops/mod.rs: `import` again. Name them `import_prices` and `import_shops`.
    #[balise::command]
    async fn import(args: ImportShops, db: Db) -> Result<()> { … }
"#,
    }
}
