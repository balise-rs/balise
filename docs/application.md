# Writing a Balise application
 
Status: implemented.
 
This document describes the code you write in a Balise project. It is meant to be read by coding agents and can be given to one as is. It does not cover framework internals ([engine.md](engine.md)), the ORM ([data.md](data.md)) or realtime features ([web.md](web.md)).
 
## Project layout
 
One folder per resource. Everything a feature needs lives in that folder.
 
```
src/
  main.rs           declares the resources and starts the app
  orders/
    mod.rs          handlers for /orders routes
    api.rs          inputs and outputs: the contract with the front end
    model.rs        the Order model
    tests.rs        tests for this resource
  users/            with the `auth` module: who signs in
    mod.rs
    model.rs        the User model, which `#[auth::user]` checks; the app adds its fields
    tests.rs
  auth/             with the `auth` module: sign-up, sign-in, sign-out, the signed-in user,
    mod.rs          and by email, confirmation and password reset: the app's to adapt
    api.rs
    mails.rs        by email: the words of its mails
    tests.rs
  seeds/            datasets of the dev database, never in production
    mod.rs
    dev.rs          the `dev` dataset, loaded in a new dev database
```
 
- Add a new resource with `balise generate resource <name>`, its name in the plural: it creates the folder, with its routes, inputs and outputs, model and tests, declares its module in `main.rs`, and adds its rows to the dev dataset and its pages to the front end. It compiles and passes its tests as it is: fill it in.
- Do not create `controllers/`, `services/` or `utils/` folders in `src/`. A helper about one model is a method on it, in `model.rs`; a helper for the handlers stays in `mod.rs`, below them.
- Routes are collected automatically. There is no router file to update: `main.rs` declares modules, not routes. A resource folder missing from `main.rs` is reported by `balise check`, since its routes would silently not exist.

### In a Cargo workspace

A project may be a member of a workspace, to share a crate of types with other programs: add its folder to `members`, move `Cargo.lock` and the `[profile]` sections to the workspace's root, and declare `balise` in the member's own `Cargo.toml`, with its features. The commands that run with this machine's cargo (`check`, `dev --native`, `migrate`, `routes`, `why`, `generate`, `add`…) work as in a project alone: they build where cargo says, and give files relative to the project (`src/orders/mod.rs`). What the app prints itself (the production logs, the terminal of `balise dev`, the body of an error answered in dev) keeps the path cargo gives, from the workspace's root.

The crates the project depends on by a path are followed, directly or not: `balise dev` rebuilds after a change in one, and `balise audit` counts them among the sources it ran. That is their `Cargo.toml`, `build.rs` and sources, and the workspace's `Cargo.toml`; not the paths of `[patch]`, nor the files outside `src/` that `include_str!` reads. They hold no routes and no models.

On PostgreSQL, a member the dev container cannot build (below) runs `test`, `audit`, `seed`, `jobs` and `run` with this machine's cargo when `DATABASE_URL` is set. It must name a server of yours (`compose.yaml` publishes none): the tests create and drop databases of their own there, so its user must be allowed to, and `seed` empties the database it names, which must be on this machine (`DEV0047`). Without `DATABASE_URL`, they ask for it (`DEV0046`).

What does not work:

- `balise dev` and `balise build` with Docker, which see the project's folder only, when the project inherits from the workspace (`workspace = true`) or depends on a crate outside its folder (`DEV0046`). Use `balise dev --native`.
- `balise new` inside a workspace.

## Starting the app
 
```rust
mod auth;
mod orders;
mod users;
// The datasets of the dev database: in dev and test builds only.
#[cfg(any(test, feature = "dev"))]
mod seeds;

fn main() {
    balise::run!();
}
```

`balise::run!()` embeds `balise.toml` and `budgets.toml`, which sit next to `Cargo.toml`, in the binary: a deployment needs nothing else, and environment variables override the configuration. Both files are required, and may hold only comments: `balise new` creates them. A missing, misplaced or malformed one is a compile error (`CMP0013`, `CMP0014`).
 
`main.rs` contains nothing else than module declarations and this call. Configuration comes from environment variables and `balise.toml`, not from code ([environments.md](environments.md#configuration)).
 
## Routes and handlers
 
A handler is an `async fn` with a route attribute.
 
```rust
use balise::prelude::*;
 
// src/orders/mod.rs
#[get("/orders/{id}")]
async fn get(id: Path<OrderId>, user: CurrentUser, db: Db) -> Result<OrderView> {
    let order = Order::owned_by(&user).get(db, id).await?;     // missing row, or someone else's: 404
    Ok(OrderView::from(order))
}
```

When a missing row is a normal case, read it with `.query().filter(|o| o.id.eq(id)).first(db)`, which gives `None` for it and keeps every other error; `let Ok(..)` or `.ok()` on `get` drops them all ([data.md](data.md#model-pattern-explicit-active-record)).
 
- Route attributes: `#[get]`, `#[post]`, `#[put]`, `#[patch]`, `#[delete]`. Every `#[get]` route answers `HEAD` too, with the same status and headers (including `Content-Length`) and no body; a `StoredFile` route reads only its metadata on `HEAD`.
- Path parameters are written `{name}` and read with `Path<T>`, in the order they appear.
- Paths never include the API prefix: `#[get("/orders")]` is served at `/api/orders` by default. The prefix and an optional version are set once in `balise.toml` (`[api] prefix = "/api"`, `version = 1` for `/api/v1`).
- A route lives in the resource of what it returns: `GET /shops/{shop_id}/orders` returns orders, so it goes in `orders/`. Its handler is named `<verb>_in_<parent>`: `list_in_shop`.
- A handler returns a response type, or `Result<T>` when it can fail, which is almost always.
- Handler names are short verbs; the folder gives the resource: `list`, `get`, `create`, `update`, `delete`, or a specific verb such as `cancel`. Logs, errors and MCP tools refer to a handler as `orders::create`.
### Parameters
 
Declare what the handler needs as parameters. Balise provides them.
 
| Parameter | Gives you |
| --- | --- |
| `Path<T>` | Path parameters. One `Path` per `{param}`, or a tuple: `Path<(ShopId, OrderId)>` |
| `Query<T>` | Query string, parsed into an `Input` struct |
| `Body<T>` | JSON body, parsed into an `Input` struct; `multipart/form-data` when it has [files](#files) |
| `PageParams` | The page a client asks for (`per_page`, `cursor`, `page`), within the route's limits; `offset()` gives the items before a numbered page, for a list in memory: `.skip(page.offset()).take(page.per_page())` |
| `Db` | The app's database, passed to every query and write: `Order::owned_by(&user).get(db, id)`. The request's writes form one transaction, committed when the handler returns `Ok` (with the `orm` module) |
| `State<T>` | Shared state, created at startup by a `#[balise::state]` function |
| `CurrentUser` | The signed-in user's id, `user.id`, or a `401` (`AUTH0004`), the session of a sign-in, which by email only a confirmed account gets (`403` `AUTH0002`; `app.sign_in_as` skips it); `Order::owned_by(&user)` reads their rows, `user.owner()` owns a new one, and is what a helper shared with a seed takes, `owner: Owner<User>`; written next to the user model by `#[auth::user]`: `use crate::users::model::CurrentUser;` (requires the `auth` feature) |
| `Mailer` | Sends mails: `mailer.send(Mail { to, subject, text, html: None }).await?`, once the request succeeds; captured in dev and tests, never sent (requires the `mail` feature) |
| `Http` | Calls another service: `http.get(url).query("base", "EUR").bearer(&key).json::<Rates>().await?`, see [Calling another service](#calling-another-service); faked in tests, never reaching the network (requires the `http` feature, which `balise new` adds) |
| `Sessions` | Starts and ends sessions: `sessions.sign_in(&user.id)`, `sessions.sign_out()`, `sessions.revoke_all(&user.id)`; the cookie goes with the response once the request succeeds; in production the cookie is `Secure` (`__Host-balise_session`), so the app must be served over HTTPS (requires the `auth` feature) |
| `Headers` | The request's headers: `headers.bearer()` is the token of `Authorization: Bearer …`, `headers.get("x-api-key")` a header by its name, whatever its case, and `headers.bearer_is(&secret)` compares the token with a secret in constant time (`false` when the header is missing); see [Guards](#guards) |
| `RequestId` | The request identifier, as it appears in logs and in the `X-Request-Id` header of every response |
 
At most one `Body` per handler. The order of parameters does not matter: the services (`CurrentUser`, `Db`…) answer first, then `Path`, `Query` and `PageParams`, then the body, so a visitor without a session gets `401` whatever id or query it sends, and a request that another parameter rejects is answered without reading its body.

`Path`, `Query` and `Body` give you the value itself: in the handler, `id: Path<OrderId>` is an `OrderId` and `input: Body<CreateOrder>` is a `CreateOrder`. Use them directly, and move their fields out: no `*id`, no `.into_inner()`, no `.clone()`. Several path parameters can be read in one tuple and destructured: `(shop_id, id): Path<(ShopId, OrderId)>`. `Db`, `State<T>`, `CurrentUser`, `Sessions`, `Mailer`, `Http`, `Headers` and `RequestId` are services, used as they are.

A type Balise cannot provide as a parameter is a compile error (`CMP0006`), and so is a return type that is not a response (`CMP0007`).
 
### Input
 
Inputs and outputs live in the resource's `api.rs`. It is the contract with the front end: TypeScript types are generated from it.

Inputs are structs that derive `Input`. One rule for every field:
 
- `T`: required; absent or `null` is an error.
- `Option<T>`: optional; absent or `null` gives `None`.
- `#[input(default = ...)]`: optional, with a default value.
- `Patch<T>`: in an update input, absent leaves the field unchanged, a value sets it, `null` clears it. Apply it with `order.update(db, |o| input.apply_to(o))`.
- The options of the derives' attributes (`#[input(length(…))]`, `#[field(check = "…")]`, `#[field(fake = …)]`…) are found by name or by what they do, with their error code: `balise search check`, `balise search length`.
- The methods a derive writes on your type (`Input::apply_to`, `Input::fake`, `Input::from_json_text`, `Model::fake`, and `User::authenticate`, `link` and `redeem` of `#[auth::user]`) are found by name with their doc: `balise search apply_to`.

An `Input` never goes to the database as a whole: the handler copies the fields it accepts into the model's `NewOrder` ([data.md](data.md#naming)).
```rust
// src/orders/api.rs
#[derive(Input)]
#[input(model = Order)]     // the model's rules apply to fields of the same name
struct CreateOrder {
    product_id: ProductId,               // required
    #[input(default = 1, max = 10)]
    quantity: u32,                       // defaults to 1; 1..=100 from `Order`, at most 10 here
    note: Option<String>,                // optional
    #[input(email)]
    contact: String,                     // required, must be an email
}
```

With `#[input(model = Order)]`, each field also gets the rules `Order` declares on its field of the same name (`#[field(min = 1, max = 100)]`): the same vocabulary, declared once. The input can add rules, never loosen them: a looser one stops the startup (`RUN0011`). A field the model does not have keeps its own rules only ([data.md](data.md#constraints-declared-once)).
 
Validation attributes:
 
| Attribute | Applies to |
| --- | --- |
| `min = n`, `max = n` | numbers: any integer or float literal that fits the field (`max = 100_000_000_000` on an `i64`, `min = -5` as well). The server compares exactly; the generated client compares JS numbers, exact up to 2^53 |
| `length(min = n, max = n)` | strings (characters), lists (items); either bound alone |
| `email`, `url` | strings |
| `refuse(ends_with("@gmail.com"), message = "must be a work address")` | strings; texts refused with their own message |
| `one_of("a", "b")` | strings |
| `at_least_one(url, content)`, on the struct | `Option<…>` fields with no default, not `Patch` nor files: at least one of them is required |
| `default = value` | any field |
| `fake = value` | any field of an `Input` without files: the value `Input::fake()` gives the field instead of drawing one |
| `secret` | any field: its value is never repeated in messages or logs |
| `rename = "banId"` | any field of an `Input`: reads the field from that JSON key, query parameter or form part instead of its Rust name |
 
`refuse` is the rule that carries its own message. Its matchers are `equals`, `starts_with`, `ends_with` and `contains`, each with one or more texts, compared ignoring ASCII case (`Gmail.COM` matches `gmail.com`) and written in ASCII: a text with an accented letter is refused when it compiles, because PostgreSQL's `lower()` would fold it where Rust and the browser do not. `message` is required and continues the field's name, as the messages of the other rules do: `contact must be a work address`. A field takes several `refuse` rules. A match is `422`, `VAL0006` on the field with that message, in the generated `rules.ts` too, so a form shows it next to the field. On a model's field, `#[field(refuse(…))]` is the same rule: inherited by a linked input, honoured by `Order::fake()` and the seed (a text it refuses is drawn again), and written as a `CHECK` of the column on PostgreSQL and SQLite, so a write that skips the input is `422`, `DB0030`, whose field error is the same `VAL0006` with the same message (the first matching `refuse`, in declaration order; a `min`, a `length` or a `check = "…"` that breaks shows its SQL). A `fake = …` (on a model or an input) that the rule refuses is `CMP0046` when it is a text, `DB0050` when `fake()` runs. A SQL `check = "…"` is the database's only: no input, no client and no factory reads it, so a rule a customer reads is a `refuse` or one of the bounds above. `length` counts the items of a `Vec`: `#[input(length(min = 1, max = 50))] lines: Vec<OrderLine>` is "from 1 to 50 lines".

A `min` or `max` that the field's type cannot hold is a compile error, `CMP0063`: `min = 300` on a `u8`, `min = 1.5` or `min = 5.0` on an integer. `Option<…>` is looked through; an alias or a path is not read, and rustc reports it.

If validation fails, Balise answers `422` (`VAL0001`) with a code and a message per field: missing (`VAL0004`), wrong type (`VAL0005`), rule not met (`VAL0006`) or unknown (`VAL0007`). The handler is not called. Each field also names the rule that failed and its bounds, as data, for an app that shows its own text in another language: `"password": {"code": "VAL0006", "rule": "length", "params": {"min": 8, "max": 128, "unit": "characters"}, "message": "must have from 8 to 128 characters"}`. `rule` and `params` are stable like the codes, the same in the generated client's checks, and listed by `balise explain VAL0006`; the English `message` stays as the fallback, and a value of the request is never in `params`. A `refuse` rule is `rule: "refuse"` with `by` and `values`, and its `message`, your own text, is what a translation keys it by: no other attribute. The client shows another language with `configure({ messages })` ([web.md](web.md#messages-in-another-language)); Balise ships no translations.

A field the `Input` does not declare is rejected, with the closest declared name when there is one (`quantiy`: did you mean `quantity`?): a typo never passes silently. An `Input` that describes a payload sent by a third party, such as a webhook, accepts unknown fields with `#[input(allow_unknown_fields)]`. To read an outside API's camelCase or non-identifier key (`#[input(rename = "banId")] ban_id: String`, `"ban-id"`, `"@type"`), declare `rename` on that field: the wire name is used for reading (body, query, multipart, `http.get(…).json()`), validation errors, `VAL0007` suggestions, database errors on a linked model, `TestApp`, and the generated TypeScript client (which quotes non-identifier keys); model links (`#[input(model = …)]`, inherited rules, `RUN0011`, `apply_to`, `fake()`) still match by the Rust field name. `rename` is per-field and on `Input` only: there is no `rename_all`, no `alias`, and no `rename` on `Output`, `Model`, or `Enum`. An empty name, a second `rename` on one field, two fields sharing a wire name, or two fields equal once camel-cased is a compile error (`CMP0008`).

Fields hold text (`String`), numbers, `bool`, dates, times, enums and lists of them (`Vec<T>`), another `Input` for an object (`address: Address`, `lines: Vec<OrderLine>`), `Map<T>` for an object whose keys are not known (`rates: Map<f64>` reads `{"USD": 1.08}`; its keys are text, in alphabetical order, read with `rates.get("USD")`, `.iter()`, `.keys()`; an `Output` writes it the same, and the generated client types it `Record<string, number>`), `JsonValue` for JSON of a shape the struct does not declare ([Any JSON](#any-json)), and with the `orm` module a model's id (`OrderId`). The errors of an object's fields are named from the field that holds it: `address.city`, `lines.0.sku`. A database error on the row an object makes (`409` `DB0027`, `422` `DB0028` and `DB0030`) is named the same way, `listing.url`, and uses the wire name when a field is renamed (`listing.listingUrl`, or `listingUrl` at the root), when the input is linked to the model with `#[input(model = Listing)]` and declares the field: the handler writes nothing, `Listing::create(db, …).await?` is enough. It keeps the model's name (`url`) for the items of a list (the item is not known), for an object whose input has no `#[input(model = …)]`, and when two inputs of the same model sit at the same depth. An input of the model at the top level of the request is not prefixed. On an `Option<T>` or `Patch<T>` field, rules apply to the value when there is one. A rule on a type it does not apply to is a compile error (`CMP0009`), and so is a field type Balise cannot read (`CMP0010`) or an unknown attribute (`CMP0008`).

JSON kept as text, a webhook's payload or a value stored as text, is read with the same rules as a body by `CreateOrder::from_json_text(&text)?`, a function every `Input` has: text that is not a JSON object is `422` `VAL0008`, and a field that does not pass `422` `VAL0001`, so `?` answers both. The JSON another service answers is read by [`Http`](#calling-another-service), without the rules; to keep that answer as text and also read it typed, `send()` the call and read both from the response.

`Input` is also the trait the derive implements, in the prelude: a helper of your own can take any input, `async fn get<T: Input>(http: Http, url: &str) -> Result<T> { http.get(url).json::<T>().await }`, then `let rates: Rates = get(http, url).await?`. A type without the derive is `CMP0066`. No API of Balise asks you to declare a generic.

`at_least_one` is the rule of a group: `#[input(at_least_one(url, content))] struct ImportListing { url: Option<String>, content: Option<String> }` requires one of the two, with no handler code. A field is given when it is present and neither `null`, `""` nor an empty list; whitespace is a value, in the API and in the client alike. When none is, each field of the group without another error is `422`, `VAL0006`, rule `at_least_one`, `params` `{"fields": ["url", "content"]}` (the wire names of the group), and a message that names the others: `url` is required unless `content` is given, and with three fields `url` is required unless `content` or `notes` is given. A field that cannot be read, or breaks one of its own rules, keeps that error. The attribute can be repeated for other groups, and a field can be in two (clippy then reports `duplicated_attributes` for its repeated name: put `#[allow(clippy::duplicated_attributes)]` on the struct); the first group that fails gives its message. The names are Rust field names; one that is not a field (with the closest suggested), is not an `Option<…>`, has a default, is a `Patch` or a file, a group of fewer than two fields, a name twice, the same group twice, or a group whose fields all have `fake = None` is `CMP0008`. `Input::fake()` draws a value for an optional field, so it meets the group. The generated client checks it too (`rules.ts`). A model has no equivalent: the group is a rule of the input, and a linked input can declare it.

Each field gets at most one error: its type first, then its rules in the order written. All fields are read before answering, so one `422` lists everything to fix.

The same `Input` struct works for `Body` and `Query`. In a query string every value is text: numbers and booleans are read from it, and a list is written `?tags=a,b`. Name inputs after the action: `CreateOrder`, `UpdateOrder`, `OrderFilters`.
 
### Dates and enums

`DateTime` is an instant in UTC, `Date` a day of the calendar, `Time` a time of day: all are written in ISO 8601 in JSON, query strings, paths and logs (`2026-10-19T12:34:56Z`, `2026-10-19`, `14:30:00`). A received instant with an offset (`+02:00`, `-05:00`) is converted to UTC. Parse them from ISO 8601 with `.parse::<Date>()`, `.parse::<DateTime>()` or `.parse::<Time>()`, and write them as text with `.to_string()` (`date.to_string()` gives `YYYY-MM-DD`; today's date as text is `Date::today().to_string()` or `DateTime::now().date().to_string()`). `DateTime::now()` and `Date::today()` give the current ones; `DateTime::days_ago(7)` and `DateTime::days_from_now(7)` shift by whole days of 24 hours, and any `Duration` is added to or subtracted from a `DateTime`. Instants keep the microsecond, as databases store them.

An enum without data derives `Enum`: each variant is written as its name in snake_case (`InProgress` is `"in_progress"`), and `to_string()` gives the same text. In an `Input`, any other value is a `VAL0005` that lists the accepted ones; in a path, a `404` (`HTTP0010`).

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
pub enum OrderStatus {
    Pending,
    InProgress,
    Cancelled,
}
```

Both are fields of inputs, outputs and models, and path parameters.

### Responses
 
Return a struct that derives `Output`, or one of the wrappers below.
 
```rust
// src/orders/api.rs
#[derive(Output)]
#[output(from = Order)]     // `order.into()` copies the fields of the same name
struct OrderView {
    id: OrderId,
    total_cents: i64,
    note: Option<String>,
    shop: ShopView,         // the view of `order.shop`, loaded with `.with(|o| o.shop)`
}
```

A field the model does not have is computed from the row, with a closure on the field: `#[output(from = |order| order.photo.is_some())] has_photo: bool`. The closure reads the row before the other fields are copied; it reads a relation only when it is loaded. A new field of the view is then declared once, in the view. A field with `from = …` needs `#[output(from = Model)]` on the struct.

A count or a sum over a `HasMany` is a computed field too. The closure reads the lines the query loaded, so it is a display value: a relation loaded with `.limit(n)` stops at `n` lines, and one not loaded panics (`DB0032`). An exact count comes from the grouped query for the page's ids, which a closure cannot see: the handler gives it, from `lines.take(order.id)`. The field says so, `#[output(given)]`, and the view then has no `From<Order>`: it is built by `OrderRow::from(order, …)`, with the `given` values in the order the fields are declared, so no route can leave one out (`order.into()` does not compile, nor does another view that holds this one through a relation). A closure that only stands in for a value (`|_| 0`, `|_| None`…) is refused (`CMP0008`). A field that only one route has, such as the next visit of a property in the list, belongs to that route's own view, not to the view the other routes share. That `.unbounded` is no decision for the user, the page bounds it; do not swap it for a `.with(…limit(n))` that truncates what you count.

```rust
// A display value: it counts the lines the query loaded, here the first 2 of each order.
#[derive(Output)]
#[output(from = Order)]
struct OrderSummary {
    id: OrderId,
    note: Option<String>,
    #[output(from = |order| order.lines.loaded().len() as u64)]
    line_count: u64,
    #[output(from = |order| order.lines.loaded().iter().map(|l| u64::from(l.quantity)).sum())]
    total_quantity: u64,
}

async fn display_counts(db: Db, page: PageParams) -> Result<Page<OrderSummary>> {
    let orders = Order::query().with(|o| o.lines.limit(2));
    Ok(orders.page(db, page).await?.map(OrderSummary::from))
}

// Exact: the handler gives the `given` fields, from the grouped query.
#[derive(Output)]
#[output(from = Order)]
struct OrderRow {
    id: OrderId,
    note: Option<String>,
    #[output(given)]
    line_count: u64,
    #[output(given)]
    total_quantity: u64,
}

async fn exact_counts(db: Db, page: PageParams) -> Result<Page<OrderRow>> {
    let page = Order::query().page(db, page).await?;
    let mut lines = OrderLine::query()
        .filter(|l| l.order.is_in(page.ids()))
        .unbounded("the lines of one page of orders")
        .all(db)
        .await?
        .group_by(|l| l.order.id());
    Ok(page.map(|order| {
        let lines = lines.take(order.id);
        let quantity = lines.iter().map(|l| u64::from(l.quantity)).sum();
        OrderRow::from(order, lines.len() as u64, quantity)
    }))
}
```

`take` removes the value from the grouped one, so it is bound with `let mut`. `page.ids()` is also on a `Vec` read with `.limit(n)`, which bounds what goes with it as a page does. A list ordered by a value of another table is still a page: `Property::owned_by(&user).query().order_by(|p| p.visits.filter(|v| v.starts_at.gte(now)).min(|v| v.starts_at).asc()).page(db, page)` sorts the properties by their next visit in SQL, the ones without come last, and its cursor holds that value ([data.md](data.md#queries)). Never read the rows to sort them in Rust.

A field of the model that is a relation becomes the view of what it loaded: `ShopView` for a `BelongsTo<Shop>`, `Vec<LineView>` for a `HasMany<Line>`, `Option<ShopView>` for an `Option<BelongsTo<Shop>>`. Load it with the row (`Order::owned_by(&user).get(db, id).with(|o| o.shop)`): a relation not loaded panics with `DB0032` ([data.md](data.md#loaded-data)).
 
| Return type | Status |
| --- | --- |
| `T` (an `Output`) | `200` with JSON |
| `Vec<T>` | `200` with a JSON array |
| `Page<T>` | `200` with a page of a list, by cursor |
| `NumberedPage<T>` | `200` with a numbered page of a list, and its total |
| `Created<T>` | `201` with JSON |
| `Created<Vec<T>>` | `201` with a JSON array |
| `NoContent` | `204` |
| `Result<T>` | the status of `T`, or the error's |
| `Redirect` | `303` |
| `StoredFile` | `200` with the file, sent from the disk ([files](#files)) |
 
Name outputs after the resource: `OrderView`, `OrderSummary`. TypeScript types are generated from every `Input` and `Output` ([web.md](web.md)).
 
The response body is the `Output` as plain JSON: fields in declaration order, under their Rust names, `None` written `null`. An integer beyond 2⁵³, which JavaScript would round, is never written: the response is a `500` with `RUN0012`, and such a value is sent as text. Fields hold text, numbers, `bool`, `Option<T>`, `Vec<T>` and other `Output` structs. You never set a status code by number: the return type decides it. Errors always use the same JSON body, described in [engine.md](engine.md#response-format).
 
Success or failure is never written by hand in the body. The HTTP status carries it, and the generated TypeScript client turns every call into `{ ok: true, data }` or `{ ok: false, error }` for the front end.
 
Lists must be paginated: read `page: PageParams` and return `Page<T>` rather than an unbounded `Vec<T>`; `NumberedPage<T>`, from `.page_numbered(db, page)`, for screens that show page numbers. A page of rows becomes a page of views with `.map(OrderView::from)`. Pages hold `pagination.per_page` items by default (20) and `pagination.max_per_page` at most (100); a larger `per_page` sent by a client is lowered to the maximum. A route that needs other limits declares them on its attribute, which is an error on a handler without `PageParams` (`CMP0018`): `#[get("/exports/orders", page(default = 500, max = 5000))]`. Details in [data.md](data.md#pagination).
 
### Files
 
A route that accepts files declares them as fields of its `Input`, with their size and type. That declaration is the only place the limit is set.
 
```rust
// src/videos/api.rs
#[derive(Input)]
pub struct UploadVideo {
    pub title: String,
    #[input(max_size = "5GB", types("video/mp4", "video/webm"))]
    pub video: File,
    #[input(max_size = "5MB", types("image/png", "image/jpeg"), max_count = 4)]
    pub thumbnails: Vec<File>,
}
 
// src/videos/mod.rs
#[post("/videos")]
async fn upload(user: CurrentUser, input: Body<UploadVideo>) -> Result<Created<VideoView>> {
    let stored = input.video.store("videos").await?;   // `videos/3f9c….mp4`, under `storage.dir`
    ...
}
```
 
- A field of type `File`, `Option<File>` or `Vec<File>` declares `max_size` and `types`; a `Vec<File>` also declares `max_count`. A missing or invalid declaration is a compile error (`CMP0017`), and so is an `Input` with files read by `Query<T>`.
- A `Body` that contains a `File` is read as `multipart/form-data`; other fields of the form are read like a query string, with the same rules.
- Types are checked against the file's content (its first bytes), never its name or the `Content-Type` the client sent. A type Balise cannot recognize is a compile error that lists the supported ones; text types (`text/csv`, `text/plain`, `application/json`) are checked as UTF-8.
- Each file is written to disk as it arrives, never fully held in memory, and checked as it is written. Too large: `413` (`FILE0001`); wrong type: `415` (`FILE0002`); too many: `413` (`FILE0003`).
- `File` is already on disk when the handler runs. `name()` is the name the client gave, `content_type()` the declared type that matched, `size()` its size in bytes.
- `file.store("videos").await?` moves it into `storage.dir/videos`, under a name Balise generates, and returns a `StoredFile`, which a model keeps in a column: `pub logo: Option<StoredFile>`. `file.read().await?` loads it in memory instead, for a file read once, such as an import. A file not stored is deleted at the end of the request.
- Bytes the app holds, such as a file downloaded with `Http`, are kept the same way: `StoredFile::from_bytes("photos", &bytes, &["image/jpeg", "image/png", "image/webp"]).await?` gives the same `StoredFile` as `file.store`, served by a route that returns it and removed with `delete()`. The accepted types are checked against the content, as the `types(…)` of a `File` field, never against the `Content-Type` the bytes came with; other content is `FILE0009` (`500`) and nothing is written, a type Balise does not recognize `FILE0010`. It works in a request and in a `balise::spawn` task.
- The route's body limit is the sum of its declared files, plus the default body size for the other fields; its timeout grows with that size. Other routes keep the defaults, unless `budgets.toml` changes their `body_size` or `timeout` ([budgets](agent-experience.md#budgets)).
- The generated TypeScript client knows each route's limits and accepted types, and rejects a file that is too large before sending it. Front end and back end cannot disagree.

A stored file is sent by a route that returns it, behind the route's guards like any other:

```rust
#[get("/shops/{id}/logo")]
async fn logo(user: CurrentUser, id: Path<ShopId>, db: Db) -> Result<StoredFile> {
    let shop = Shop::owned_by(&user).get(db, id).await?;
    shop.logo.ok_or_else(|| ShopError::NoLogo.into())
}
```

- The file is streamed from the disk with the type it was stored as, `X-Content-Type-Options: nosniff`, an `ETag` (its name, which no other file is given) and `Cache-Control: private, no-cache`: a browser that has it asks again and is answered `304`. There is no `Range` and no download name.
- A `StoredFile` is never a field of an `Input` or an `Output` (`CMP0010`): its path stays on the server. The generated client gives the URL of the route instead, for the browser to load with the session's cookie: `<img src={shops.logo.url({ params: { id } })} />`.
- `stored.read().await?` loads it in memory; `stored.delete().await?` removes it from the disk, one already gone being no error, before the row is updated: `shop.update(db, |s| s.logo = Some(new)).await?` after deleting the old one. A row whose file is missing from the disk is a `500` (`FILE0007`): the volume of `storage.dir` is not mounted, or the file was deleted by hand.
- `delete()` and the rows: `shop.logo.delete().await?` and a deleted row's files are removed after the request commits, only if it succeeds. `Shop::delete`, a bulk `.delete(db)` and the `on_delete = cascade` children they take with them (at any depth) lose their `StoredFile`s with them; `set_null` children keep theirs. A file an update replaces or clears goes the same way, with no call to `old.delete()`: `shop.update(db, |s| s.logo = Some(new))`, `s.logo = None`, a bulk `.update(db, |s| s.logo.clear())` or `.set(file)` and an `upsert` write the old path to the trash in the request's transaction. A path another row still holds is kept, and the same file written back changes nothing. `old.delete()` stays valid and unconditional (a second write of a path is a no-op); only raw SQL and files orphaned before this version are not covered. With the `orm` module the paths go to `balise_file_trash` in the request's transaction and a worker removes the files (at least once: a crash between the commit and the removal loses nothing; a removal that fails is retried, `FILE0011`); without it, the file is removed from memory after the request. `delete()` therefore returns `Ok` once the removal is scheduled, never an error of the disk; outside a request or a task it deletes at once. A `DELETE` in raw SQL (`db.execute`) is not covered.
- A path read back from the database is checked to be one Balise stored, `<folder>/<name>.<extension>` within `storage.dir`; any other value is a `DB0018`. A factory leaves an `Option<StoredFile>` empty; `StoredFile::sample("logo.png")` writes a PNG of one pixel to `storage.dir/fakes`, that a page shows, for factories and seeds.
### Places and areas

A field of type `Point` (a place) or `Polygon` (an area) is a column of PostGIS on PostgreSQL ([data.md](data.md#places-and-areas)), and a field of an `Input` or an `Output` that a map library reads as GeoJSON: `Point::lat_lon(48.85, 2.35)?`, `Polygon::from_geojson(&text)?`, `Polygon::circle(centre, 800.0)?`, `polygon.parts()`. They are in the prelude and in `balise::{Point, Polygon}`. An invalid geometry is `VAL0009`. Queries filter with `s.location.within(here, 1_000.0)`, `s.location.inside(&zone)`, `p.outline.intersects(&zone)`, `p.outline.contains(point)`, order with `.order_by(|s| s.location.distance_to(here).asc())`, and read a distance or an area with `.with_distance(|s| s.location, here)` and `.with_area(|p| p.outline)` (each row a `Measured` with its `value`, in metres or m²). Factories draw them around a reference with `Order::fake().around(centre, metres)`, within 10 km of 0°N 0°E without one.

### Any JSON

`JsonValue` is a JSON value of any shape: an object, a list, a string, a number, a boolean or `null`, kept as it came. Use it for what the struct cannot declare: a GeoJSON geometry of any depth, the raw answer of a service, a document whose keys vary. It is a field of an `Input` and of an `Output` (`Option<JsonValue>` accepts a missing field or `null`; a required one refuses them, `VAL0004`), the item of a `Vec` or a `Map`, a column of a model (the column of a `Json<T>`, `jsonb` on PostgreSQL, text checked by `json_valid` on SQLite, never filtered on), and what `.json::<JsonValue>()` reads from a service, whose root may be a list or a scalar: only an empty body or text that is not JSON fails (`UPS0004`; an empty body or `null` is `None` as an `Option<JsonValue>`). The generated client types it `JsonValue`, `null | boolean | number | string | JsonValue[] | { [key: string]: JsonValue }`, and keeps its keys as they are. A typed `Json<T>` is better when the shape is known; `Json<JsonValue>` is `JsonValue`.

```rust
#[derive(Input)]
pub struct Parcel {
    pub id: String,
    pub geometry: JsonValue,             // any GeoJSON geometry, at any depth
}

let parcel: Parcel = http.get(url).bearer(&key).json().await?;
let rings = match parcel.geometry["type"].as_str() {
    Some("Polygon") => parcel.geometry["coordinates"].as_array(),                               // 3 levels
    Some("MultiPolygon") => parcel.geometry["coordinates"].at(0).and_then(JsonValue::as_array), // 4 levels
    _ => None,
};

// Keep the raw answer next to what is read from it.
#[derive(Model)]
pub struct SourceAnswer { pub id: SourceAnswerId, pub raw: JsonValue, pub fetched_at: DateTime }

let raw: JsonValue = http.get(url).json().await?;   // any root, a list included
SourceAnswer::create(db, NewSourceAnswer { raw, fetched_at: DateTime::now() }).await?;
```

`Point` and `Polygon` already read the standard GeoJSON geometries (a `Polygon` reads a `Polygon` and a `MultiPolygon`) and check them (`VAL0009`): use them for a place or an area the app stores or queries. `JsonValue` is for any other shape, or for a geometry the app only passes along.

Reading never panics: `value["a"]["b"][0]` is `null` where a key, an index or a level is missing, and `get(key)`, `at(index)`, `as_str()`, `as_bool()`, `as_i64()`, `as_u64()`, `as_f64()` (whole numbers convert), `as_array()` and `is_null()` give an `Option` or a `bool`. Building one: `JsonValue::object([("a".to_string(), 1.into())])` (keys in alphabetical order, as when read), `JsonValue::array([…])`, and `From` for `bool`, `&str`, `String`, `i32`, `i64`, `u32`, `u64`, `f64`, `Vec<JsonValue>` and `Option<JsonValue>`. `JsonValue::parse(&text)?` reads JSON text of any root (`VAL0010` when it is not JSON; `from_json_text` is for an `Input`, `VAL0008`), and `to_string()` writes it compactly. The variants are public (`JsonValue::Object(…)`), so `match` works; a number is `JsonValue::Number`, read with the `as_` functions. A value is changed by key and index: `value["a"]["b"] = 1.into()` replaces or inserts a key (in its alphabetical place; `null` given a key becomes an object), `value["lines"][0] = …` replaces an item. As with `serde_json`, such a write panics on a key of anything but an object or `null`, on an index past the end (nothing is appended) and on an index of anything but a list. `value.remove("key")` takes a key out and gives its value, `None` where there is none or the value is not an object; it never panics. In a test, `json!({ … })` builds the same type, its keys in alphabetical order and a key given twice keeping the last value, and `fake_http(url).json(raw)` and `res.json::<JsonValue>()` take and give it.

### Errors
 
Use `?`. Errors from Balise (database, validation, not found…) become the right HTTP response with their code. Any other error becomes a `500` (`EXT0001`) that keeps it as its cause.

To return an error yourself, declare it once in the resource's `api.rs`: its code is part of the contract with the front end. Every error has a code, a message and a fix, so there is no error without them.

```rust
// src/orders/api.rs
#[derive(AppError)]
pub enum OrderError {
    /// Shown by `balise explain ORD0001`: why the rule exists.
    #[error(status = 409, code = "ORD0001",
            message = "Only pending orders can be cancelled",
            fix = "Check the order's status before cancelling it.")]
    NotPending,
    #[error(status = 422, code = "ORD0002",
            message = "An order has at most {max} lines",
            fix = "Split the order: at most {max} lines each.")]
    TooManyLines { max: u32 },
}

// src/orders/mod.rs
if order.status != OrderStatus::Pending {
    return Err(OrderError::NotPending.into());
}
```

- `status` is a `4xx`, or `502`, `503` or `504` for a service the route depends on that failed (`502` it answered wrong, `503` it is down, `504` it did not answer); any other `5xx` comes from a real failure, never from a choice of the application. Any other status is refused when it compiles (`CMP0011`). In production the body of a `5xx` is the generic `HTTP0500` and keeps the status: the code and message are in the logs, and in dev and tests the response.
- `code` is your own prefix (2 to 4 letters, not one of Balise's: `HTTP`, `VAL`, `DB`…) and four digits. A code is used once in the application.
- `message` and `fix` can use the variant's fields: `{max}`. Other braces are doubled, a route's path: `PUT /orders/{{id}}/photo`; a `{name}` that is no field of the variant is refused when it compiles (`CMP0011`). The fields the `message` uses travel in the response as `params`, texts written as the message writes them: `TooManyLines { max: 50 }` answers `"params": {"max": "50"}`, so the client shows its own text for `ORD0002` from `max`. A field only the `fix` uses stays out.
- The response and the logs give the place where the error was returned, in your code.

They appear in logs and responses in the same format as Balise's own errors.
 
## Calling another service

`http: Http`, a handler or task parameter, calls an API and reads its JSON as an `Input`. Balise's own client does it: no `reqwest` or `hyper` in the code, and the `http` feature, which `balise new` enables, builds it.

```rust
// src/rates/mod.rs
#[derive(Input)]
pub struct Rates {
    pub base: String,
    pub rates: Map<f64>,                 // {"USD": 1.08, "GBP": 0.85}
}

#[get("/rates")]
async fn rates(http: Http) -> Result<RatesView> {
    let rates: Rates = http
        .get("https://api.frankfurter.dev/v1/latest")
        .query("base", "EUR")
        .json()                          // the type comes from `rates`
        .await?;
    Ok(RatesView { base: rates.base, rates: rates.rates })
}
```

- `http.get`, `post`, `put`, `patch` and `delete` give a request. `.query(name, value)` is encoded for you; `.header("X-Api-Key", key)` and `.bearer(token)` send a key, which is never written in the code (it comes from the environment, read once in a `#[balise::state]`) and never logged; `.body(&value)` sends an `Output` as JSON; `.timeout(Duration::from_secs(30))` replaces the setting for this call; `.pinned("sha256:<64 hex>")` trusts an `https://` service by the SHA-256 fingerprint of its leaf public key (SPKI, `openssl x509 -in cert.pem -pubkey -noout | openssl pkey -pubin -outform der | openssl dgst -sha256`) instead of public CAs (certificate name, dates and issuer are ignored, so IP addresses and renewed certs with the same key work; a redirect to another host or port never inherits the pin). To tell a key change (`UPS0011`) from an unreachable service (`UPS0001`), branch on `err.code()` and map each to an `AppError` of your own: `.await.map_err(|err| match err.code() { "UPS0011" => AgentError::KeyChanged.into(), "UPS0001" => AgentError::Unreachable.into(), _ => err })?`.
- `.json::<T>()` reads the answer as the `Input` `T`: its types are checked, but not its rules, and a field `T` does not declare is ignored, since the service's contract is not yours to enforce. A field that is sometimes absent is an `Option<T>`. An answer whose root is a list (PostgREST, for one: `[{ … }, { … }]`) is read as `Vec<T>`, `let rows: Vec<Building> = http.get(url).json().await?`, each item as an `Input` with the same tolerance; the cause names the item that does not fit, `item 3: `price` must be a number`, and an object where a list is expected is `UPS0004` too. An answer of a shape the app does not know, or that varies, is a `JsonValue` ([Any JSON](#any-json)), whatever its root. A service that answers an empty body or `null` when it has nothing (outside the area it covers, say) is read as an `Option`, `let risks: Option<Risks> = http.get(url).json().await?`: `None` for an empty body (no byte, or only whitespace, a `204` included) or a JSON `null`, `Some` otherwise. It is the only way: a `T`, a `Vec<T>` and a `JsonValue` fail on an empty body with `UPS0004`. The same holds for `response.json()` and `event.json()`, and a status that is not a success stays an error. `.text()` gives the answer as a `String`.
- `.bytes()` gives the answer as it is, a `Vec<u8>`, for what is not text: an image, a PDF; `response.bytes()` and `response.content_type()` (the type the service claims, in lower case) do the same on the `HttpResponse`. `.max_size(bytes)` replaces `http.max_response` for that call, larger or smaller, as `.timeout()` replaces `http.timeout`: a photo of a few MB, `http.get(url).max_size(8 * 1024 * 1024).bytes().await?`, while the other calls keep the setting; a larger answer is `UPS0006`. To keep it, `StoredFile::from_bytes(folder, &bytes, types)` ([files](#files)): a listing's photos are downloaded in a `balise::spawn` task, each `http.get(url).max_size(…).bytes()` then `from_bytes`, so that they stay after the listing goes offline.
- `.json()` and `.text()` turn any status that is not a success into an error; `.send()` gives the `HttpResponse` whatever its status, to answer a `404` yourself: `let response = http.get(url).send().await?; if response.status() == 404 { … } else { response.json::<Rates>()? }`. `response.header("retry-after")` reads a header. To have both the raw answer and its typed fields, `send()` once, then read both from the response: `let response = http.get(url).send().await?; let raw = response.text()?; let rates = response.json::<Rates>()?;`. A field `Rates` does not declare is still ignored, and a status that is not a success is an error for both. `.json()` asks for JSON with `Accept: application/json` and `send()` does not: add `.header("Accept", "application/json")` for a service that chooses its format by it. Do not use `.text()` then `Rates::from_json_text`, which applies the rules and refuses the fields `Rates` does not declare (`VAL0001`).
- A service that fails is an error with its code, which `?` answers: `UPS0001` unreachable (`502`), `UPS0002` an error status (`502`), `UPS0009` a `3xx` that is not followed (`502`, see `http.max_redirects`), `UPS0005` credentials refused, `401` or `403` (`502`, never the `401` that would sign the user out), `UPS0004` an answer `T` cannot read (`502`), `UPS0006` an answer over `http.max_response` (`502`), `UPS0011` service showed another key than `.pinned(…)` (`502`, connection closed during TLS before any request byte is sent), `UPS0003` too slow (`504`), `UPS0007` a URL that cannot be called (`500`), `UPS0012` an invalid `.pinned(…)` fingerprint or `http://` URL (`500`); an event stream adds `UPS0013`, `UPS0014` and `UPS0015` (below). In production the body of a `5xx` is the generic `HTTP0500` with that status, and the logs hold the code, the service's host and the cause; messages hold the host only, never the URL, whose query may hold a key. To answer with a code and a message of the app's own, map the error: `.await.map_err(|_| RatesError::Unavailable)?`, `RatesError` an `AppError` with `status = 503`.
- Settings, the `[http]` table of `balise.toml` or `BALISE_HTTP_…`: `http.timeout` (`10s`, a whole call), `http.connect_timeout` (`5s`), `http.max_response` (`5MB`, an answer is read into memory), `http.idle_timeout` (`60s`, the longest silence of an event stream), `http.max_event` (`1MB`, the data of one of its events), `http.max_redirects` (`0`, the default: no redirect is followed, and the `3xx` is `UPS0009`; a redirect with a `Location` is followed up to it, a `300` or `304` or a `3xx` without `Location` never, and once a redirect leaves for another host, or falls from `https` to `http`, every header but `Accept` and `Content-Type` is dropped, so no key follows). A route is also bound by `limits.timeout`. A call opens a connection, with TLS by rustls and the roots of Mozilla, and no retry is made: a call that may be repeated is repeated by the route.
- A stream of server-sent events is read with `.events()`, on any request (a `POST` with a `.body(…)` too), one event at a time as the service sends them:

  ```rust
  let mut events = http.get(url).bearer(&key).events().await?;
  while let Some(event) = events.next().await? {
      if event.name() == "metric" {
          let metric: Metric = event.json()?; // an `Input`, a `Vec` of them or a `JsonValue`
      }
  }
  ```

  `.events()` returns an `HttpEvents` once the service has answered `200` with `text/event-stream`, within `http.timeout` (or `.timeout()`). The stream then has no total time nor size: `http.max_response` and `.max_size()` do not apply. An `HttpEvent` has `name()` (`"message"` when the service gives none), `id()` and `data()` (the text), `json::<T>()`. Dropping the `HttpEvents` closes the connection. A route is bound by `limits.timeout`, so a stream that lasts is read in a `balise::spawn` task.
- What stops a stream is told apart. Refused to open: `UPS0005` (`401`, `403`), `UPS0002` (any other status but `200`, `429` too), `UPS0009` (a `3xx` that is not followed), `UPS0004` (not `text/event-stream`), and the errors of any call (`UPS0001`, `UPS0003`, `UPS0011`). Open: `next()` gives `Ok(None)` when the service ends it, `UPS0013` when it is cut (`502`), `UPS0014` when nothing arrives for `http.idle_timeout` or `.idle_timeout(…)` (`504`; a comment line kept as a heartbeat counts), `UPS0015` for an event whose data is over `http.max_event` or `.max_event(bytes)` (`502`), `UPS0004` for text that is not UTF-8. Both settings apply to streams only.
- Balise never reconnects: the app decides, and can show that the service is lost. `events.last_event_id()` gives the id to resume after, and `.last_event_id(id)` on the new request sends it as `Last-Event-ID`; `events.retry()` is the pause the service asks for, if any. An event counts once received whole, so one cut halfway is asked for again.
- A rate that does not change every second is kept: in `State<Shared<T>>` with the time it was read, and read again when it is older than the hour. Do not call the service for each request.
- In a test, nothing reaches the network. `app.fake_http(url)` says what a service answers, for the URL without its query (a `?` in it panics), ending with `.json(json!({ … }))`, `.text("…")`, `.bytes("image/jpeg", &bytes)` (an answer with its content type; a body over the call's limit is `UPS0006`), `.empty()`, `.timeout()` or `.unreachable()`; `.status(503)` before them sets the status, `.method("POST")` the method, `.header(name, value)` an answer's header, `.key("sha256:…")` the public key fingerprint a self-signed service shows (matching `.pinned(…)` gives the answer, another key fails with `UPS0011`, no pin fails with `UPS0001`, a fake without `.key(…)` answers pinned calls alike; a malformed fingerprint panics). `.query("codePostal", "75001")` (once per parameter, any `ToString` value) makes a fake answer only the calls whose decoded query has that pair; a call may send more, and a fake without `.query(…)` answers every call of the URL. `.once()` makes a fake answer one call: the `.once()` fakes of a URL answer in the order declared, then a fake without it answers the calls left. Among the fakes that match a call, the `.once()` ones answer first, then the one that asks for the most parameters, the newest among equals, so a fallback declared later does not shadow a specific fake. A fake replaces the older ones of the same URL and query set: one without `.method(…)` those of any method, one with a method those of that method only; it keeps the `.once()` fakes still waiting. The scheme and host case and a default port (`:443`, `:80`) do not tell two URLs apart. `app.http_calls()` gives each call the app made, with `method()`, `url()`, `query(name)` (decoded, the first value of that name), `header(name)` and `body()`. A call no fake answers fails with `UPS0008`, which names the parameters the call sent (never their values) and those the fakes ask for; a call after the `.once()` fakes are used up and no other fake is left fails with `UPS0010`. A fake answers every method (`get`, `post`, `put`, `patch`, `delete`) unless `.method("POST")` limits it, to answer one method differently from the others; the body a call sent is `app.http_calls()[0].body()`, an `Option<&str>`.
- A stream is faked with `.events()`, then its events in order and how it stops: `.end()`, `.cut()` (`UPS0013`) or `.silent()` (`UPS0014`, at once, without waiting). `FakeEvent::json(json!({ … }))` or `FakeEvent::text("…")` is an event, with `.name("metric")` and `.id("1")`; `.retry(delay)` sends the pause the service asks for. A refusal is a fake of a whole answer, `.status(401).empty()`, and `.timeout()`, `.unreachable()`, `.key(…)` and `.once()` work as above:

  ```rust
  app.fake_http(url).once().events()
      .event(FakeEvent::json(json!({ "cpu": 12 })).name("metric").id("1"))
      .cut();
  app.fake_http(url).events()
      .event(FakeEvent::json(json!({ "cpu": 15 })).name("metric").id("2"))
      .end();
  ```

- A task spawned by a request answers from the same fakes, and its calls are in `app.http_calls()`.
- A function that calls a service, such as the body of a task, is tested without a route: `app.http()` is the app's `Http`, `import(db, &app.http(), listing).await?` for a function that takes `&Http`, `app.http()` without `&` for one that takes it by value. The code of a test that takes `app: TestApp`, and the tasks it spawns, answer from the same fakes. `#[balise::test]` has no `http: Http` parameter (`CMP0044`).
- To test a write that lands while a request waits for a service, `.during_call(url, async || { … })` on a test request holds its first call to `url` (any method and query), runs the closure, then lets the fake answer:

  ```rust
  app.fake_http(GEOCODER).json(json!({ "lat": 48.8 }));
  app.post("/properties/{id}/sources")
      .during_call(GEOCODER, async || {
          app.patch("/properties/{id}").body(moved).send().await.assert_status(200);
      })
      .send()
      .await;
  ```

  The call may come from the handler, a task it spawned or a job due at once; an event stream is held as it opens. The calls of the requests the closure sends are not held, and `.once()` fakes go to calls in the order they arrive. A request that never calls `url` fails the test (`UPS0016`), and so does a failed assertion in the closure. The closure must not wait for what the held request holds, such as a row its transaction locked: it fails after 30 s. One `during_call` per request.

```rust
#[balise::test]
async fn converts_with_the_rates(app: TestApp) {
    app.fake_http("https://api.frankfurter.dev/v1/latest")
        .json(json!({ "base": "EUR", "date": "2026-12-03", "rates": { "USD": 1.08 } }));
    let res = app.get("/rates").send().await;
    res.assert_status(200);
    assert_eq!(app.http_calls()[0].url(), "https://api.frankfurter.dev/v1/latest?base=EUR");
    assert_eq!(app.http_calls()[0].query("base"), Some("EUR"));
}

#[balise::test]
async fn one_endpoint_by_town_code_then_by_point(app: TestApp) {
    let communes = "https://api.geo.example/communes";
    app.fake_http(communes).query("codePostal", "75001").json(json!({ "towns": [{ "name": "Paris" }] }));
    app.fake_http(communes).query("lat", "48.8").query("lon", "2.3").json(json!({ "towns": [{ "name": "Paris" }] }));
    app.get("/towns").send().await.assert_status(200);
}

#[balise::test]
async fn retries_after_a_503(app: TestApp) {
    let rates = "https://api.frankfurter.dev/v1/latest";
    app.fake_http(rates).once().status(503).empty();                // the 1st call
    app.fake_http(rates).json(json!({ "base": "EUR", "date": "2026-12-03", "rates": { "USD": 1.08 } })); // the 2nd and later
    app.get("/rates-with-retry").send().await.assert_status(200);
}

#[balise::test]
async fn says_so_when_the_service_is_down(app: TestApp) {
    app.fake_http("https://api.frankfurter.dev/v1/latest").status(503).empty();
    let res = app.get("/rates").send().await;
    res.assert_status(502);
    assert_eq!(res.error().code(), "UPS0002");
}

#[balise::test]
async fn sends_the_quote_as_a_post(app: TestApp) {
    app.fake_http("https://api.frankfurter.dev/v1/quote").json(json!({ "total": 42 }));
    let res = app.post("/quotes").body(json!({ "items": 3 })).send().await;
    res.assert_status(200);
    assert_eq!(app.http_calls()[0].method(), "POST");
    assert!(app.http_calls()[0].body().unwrap().contains("\"items\""));
}
```

## Ownership

A model that belongs to a user declares it, and every query on it says whose rows it reads. Forgetting is a compile error, not a data leak.

```rust
// src/orders/model.rs
#[derive(Model)]
#[model(owned_by = User)]
pub struct Order { pub id: OrderId, pub user: BelongsTo<User>, … }

// src/orders/mod.rs
let orders = Order::owned_by(&user).query().page(db, page).await?;   // only this user's orders
let order = Order::create(db, NewOrder { user: user.owner(), … }).await?;   // the owner comes from `user`, never from an input
```

- `user` is the handler's `CurrentUser` parameter.
- Someone else's row answers `404`, as if it did not exist.
- Screens that need every row (admin, jobs) use `.all_owners("reason")`, a [sensitive decision](agent-experience.md#sensitive-decisions). It protects in the app, not in the database: a [guard](#guards) of the route decides who reads the rows, and `balise check` warns of one in a route without a guard (`DEV0022`).
- A relation to an owned model says whose too: `Shop::get(db, id).with(|s| s.orders.owned_by(&user).limit(20))`, and to one row (`BelongsTo`) `Review::query().with(|r| r.order.owned_by(&user))`. The lines of an order owned through it need nothing: they have the order's owner.
- A key can hold for some rows only, `#[unique(user, name, when(archived = false))]` (the owner is part of the key as ever), `#[unique(property, when(is_cover = true))]`: one cover photo per property, any number of others. A second row that meets the condition is `409` `DB0027`, which says when the key holds; the key is not one to `upsert` on (`CMP0065`). Conditions: `field = value` or `field != value`, with `true`, `false`, `None` or `Status::Archived` ([data.md](data.md#constraints-declared-once)).
- Details, and models owned through another model: [data.md](data.md#ownership).

## Guards

A check that every route of a module needs goes once, in its `mod.rs`: a guard. It runs before every route and channel of the module and of the modules under it; its error refuses the request before the handler runs.

```rust
// src/admin/mod.rs
#[balise::guard]
async fn admins_only(user: CurrentUser, db: Db) -> Result<()> {
    match User::get(db, user.id).await?.admin {
        true => Ok(()),
        false => Err(AdminError::NotAdmin.into()),
    }
}
```

- A guard is an `async fn` returning `Result<()>`, and takes services only: `CurrentUser`, `Db`, `Sessions`, `Headers`, `RequestId`. The path, the query, the body, the page and `State<T>` are each route's: a guard that takes one does not compile (`CMP0050`).
- The guards of a route run before its parameters are read, the outermost module's first. No route of the module can forget it, and none of another module has it.
- Its parameters and errors are in the description of each route it guards, as if its handler had them: `balise routes` shows `after admin::admins_only`, `balise introspect` and the client's codes list its errors.
- A handler that needs the user too takes `user: CurrentUser` again: the session is read once a request.
- A route that only a server may call, a cron holding a token, checks the token in a guard, once for the module, from `Headers`. The token goes in `Authorization: Bearer …`, never in the URL, which is logged, nor in the body; its value is a setting (`#[derive(Settings)]` with a `Secret`, see [Settings](#settings)), never written in the code. The values of headers are never logged, and the generated client does not send them: the caller is not the client.

```rust
// src/cron/mod.rs
#[balise::guard]
async fn cron_only(headers: Headers, cron: Cron) -> Result<()> {
    match headers.bearer_is(cron.token.expose()) {
        true => Ok(()),
        false => Err(CronError::Unauthorized.into()),
    }
}
```

- `Cron` is a struct of settings, a service like `CurrentUser`: see [Settings](#settings). A test gives it the token with `app.setting("cron.token", "token")`.
- A test sends it with `app.post("/cron/run").bearer("token")`, or any other header with `.header("x-api-key", "k")`.
- In dev, `balise call POST /api/cron/run --bearer <token>` calls the route of the running app, and `--header 'X-Api-Key: k'` sends any other header.

## Commands

Work that a person or a script starts on the machine (import a file once, repair rows after a bug, recompute totals, export data) is a command of the app: a function in the folder of the resource it works on, run by the app's binary with the app's configuration and database, while it serves.

```rust
use balise::{Console, prelude::*};

#[derive(CommandArgs)]
pub struct ImportPrices {
    /// The CSV file to read.
    file: String,
    /// Stop after this many rows.
    limit: Option<u32>,
    /// Check the file, write nothing.
    dry_run: bool,
}

/// Imports the prices of a CSV file.
#[balise::command]
async fn import_prices(args: ImportPrices, db: Db, console: Console) -> Result<()> {
    // …
    console.line(format!("{count} prices imported"));
    Ok(())
}
```

- **Declaring.** The first parameter is the arguments, a struct that derives `CommandArgs` (a unit struct when there is none); the others are services, as a task's (`Db`, `State<T>`, `Mailer`, `Jobs`, `Http`, settings), and `Console`. There is no `CurrentUser`. The name is the function's in kebab-case, and the doc comment, required, is its description. A name Balise takes (`migrate`, `user`, `seed`…) is `CMP0070`, and two commands of one name stop the app (`RUN0014`).
- **Arguments.** Each field is written one way, which its type says; its doc comment is its help.

| Field | Written |
|---|---|
| `file: T` | `<file>`, by itself, in the order declared |
| `limit: Option<T>` | `--limit 10` or `--limit=10` |
| `dry_run: bool` | `--dry-run` |
| `tag: Vec<T>` | `--tag a --tag b`, possibly none |

  `T` is text, an integer, a float, a date, a time, an enum or `Id<Model>`. After `--` every word is a value, and a negative number is one anyway. A wrong or missing argument is `CFG0019`, with the usage, and nothing runs. Arguments show in the machine's process list and in its shell history: never take a password, a token or a key as one.
- **Running.** In production, `./app import-prices prices.csv`, in a container `docker exec <container> /app/<name> import-prices /data/prices.csv`. In dev, `balise run import-prices prices.csv`: the app is built and run from the project's root, in the dev container on PostgreSQL, and everything after the name is the command's. It works on the dev database as `balise dev` or `balise seed` left it: a command applies no migration. `./app --help`, or `balise run` alone, lists the commands; `./app import-prices --help` shows one; `balise introspect` shows each with its usage and its location.
- **Output.** `console.line(…)` writes the result on stdout. Logs, questions and errors go to stderr, so `./app export-prices > prices.csv` holds the result only. The exit code is `0` for `Ok`, `1` for an error or a panic, `2` for arguments refused or an unknown command.
- **Writes** commit together when the command returns `Ok`, and are rolled back when it fails. A long one commits a batch at a time with `db.commit()`, which also lets others write on SQLite, whose writers wait 5 s. A command has no time limit.
- **Questions.** `console.ask(question)` gives the line typed, and `console.confirm(question)` asks `[y/N]`. Both refuse when there is no terminal (`CFG0020`), when the input ends (`CFG0022`), and once the command holds a write (`CFG0021`), since the others who write would wait for someone typing: ask first, or `db.commit()`. For a script, give the command a flag such as `--yes`. What is typed shows: a password is never asked.
- **Beside the app.** A command is another process than the server, and runs no startup function. The jobs it queues and the mails of its outbox are sent by the app running, at its next look (`jobs.poll`, `mail.poll`). What it publishes on a channel reaches no subscriber, as between instances. The tasks it spawns run before it exits.
- **Testing.** `app.command(&["import-prices", "tests/prices.csv"]).run().await` runs it on the test's database, states, mails and fake services, and returns once its spawned tasks and due jobs are done: `run.assert_code(0)`, `run.stdout()`, `run.stderr()`. `.answer("y")` before `.run()` answers a question; without any answer the command has no terminal.

## Accounts from the command line

With the `auth` module, the app's binary creates an account and changes a password, in every build, with the app's own configuration and database, while it runs: the way in when sign-up is closed, or when a password is lost and no mail can reset it. Whoever can run the binary is trusted.

```
./app user create [<email|username>] [--<field> <value>]… [--password-stdin]
./app user password [<email|username>] [--password-stdin]
docker exec -it <container> /app/<name> user password ann
```

- **`user create`** asks for the email or username, the password twice without showing it, then each field of the user model that is required and has no default. Each answer is checked against the field's rules (`min`, `max`, `length`, `email`, `url`, `refuse`), and a refused one is asked again; a `check = "…"` or another unique key is the database's error. A field with a default, or an `Option`, is not asked. A required field added to the model is asked for with no other change. Text, numbers, booleans, `Date`, `Time`, `DateTime` and enums can be typed; a `StoredFile`, a reference, `Json`, a place, an area, a list or an id cannot, and the command refuses the model before asking anything (`AUTH0008`). By email, the account is confirmed: it signs in at once.
- **`user password`** changes the password of the account of this email or username, confirms its email, drops the links of mails already sent, lifts the wait of `auth.lockout`, and ends every session. The app running sees the sessions gone within `session.cache` (10 s), and closes their subscriptions within `realtime.recheck` (60 s) more: the command says so, with the settings' values.
- **The password's length is declared on the model**, on `password_hash`, and inherited by the inputs that take a password, `#[input(model = User)]` on each, so that it is written once. Both commands require it (`AUTH0013`); the app serves without it.

```rust
#[auth::user]
#[derive(Model)]
#[model(public)]
pub struct User {
    pub id: UserId,
    #[field(unique, length(min = 3, max = 32))]
    pub username: String,
    #[field(password_length(min = 8, max = 128))]
    pub password_hash: String,
    pub created_at: DateTime,
    pub updated_at: DateTime,
}

#[derive(Input)]
#[input(model = User)]
pub struct SignUp {
    pub username: String,
    #[input(secret)]
    pub password: String,
}
```

- **Without a terminal**, in a script or `docker exec` without `-it`, nothing is asked: the email or username is the argument, each asked field an option, and the password the first line of stdin, with `--password-stdin`. A value missing is an error (`AUTH0009`), never a wait. A password is never an argument.

```
printf '%s\n' "$PASSWORD" | ./app user create ann --display-name Ann --password-stdin
```

- Questions, errors and logs go to stderr; stdout holds the line that says what was done, or the help asked with `--help`. The exit code is `0`, `1` for an error, `2` for arguments the command does not take (`CFG0019`).
- A command applies no migration: with one pending, it stops (`DB0043`). In dev, run it with `balise run user create`.

## Settings

A value that changes between deployments or environments (the address of a service, a token, a switch such as "sign-up is open") is a setting of the app, never a constant in the code and never `std::env::var`. A struct that derives `Settings` declares a section of `balise.toml`:

```rust
// src/cron/mod.rs
#[derive(Settings)]
#[settings(section = "cron")]
pub struct Cron {
    /// The bearer token the scheduler sends.
    pub token: Secret,
    /// Where the rendering service is.
    pub render_url: String,
    #[setting(default = "30s")]
    pub render_timeout: Duration,
    pub notify: Option<String>,
}
```

```toml
# balise.toml
[cron]
render_url = "http://renderer:8080"

[env.test.cron]
render_url = "http://renderer.test"
```

- A field is a `String`, a `Secret`, a `bool`, a whole number, an `f64` or a `Duration` (`"30s"`, `"500ms"`), or an `Option` of one of them. A default is a literal of the field's type: `#[setting(default = true)]`, `#[setting(default = 20)]`, `#[setting(default = "30s")]`.
- The key of a field is `<section>.<field>`: the value is in `balise.toml` (`[cron] render_url = "…"`, or `[env.prod.cron]` for one environment, `[env.test.cron]` for tests), or in the variable `BALISE_CRON_RENDER_URL`, which wins. Balise reports a typo (`CFG0001`) and a value of the wrong form (`CFG0002`) like its own settings.
- A field with no default that is not an `Option` is required: the app does not start without a value, in any environment (`CFG0014`), and a test environment value goes in `[env.test]`.
- A `Secret` is never written in `balise.toml` (`CFG0005`): it comes from `BALISE_CRON_TOKEN`, or from the file `BALISE_CRON_TOKEN_FILE` names. It is required in production only (`CFG0015`); in dev and test the app starts, and a route that reads the struct answers `CFG0016` until it is set (in dev, set it in the shell or `.env`, then `balise dev start`, which passes the variables the app declares to its container; `app.setting` in a test). Its `Debug` is `***`, it is not an `Output`, and `secret.expose()` is its text.
- The struct is a parameter, like `CurrentUser`: of a handler (`cron: Cron`), a guard, a task or a startup function. It is not read by a `#[balise::state]` function, which takes no parameter: read it where the value is used. The derive writes `Clone` and `Debug`: do not derive them.
- `balise config check --env prod` lists every setting, Balise's and the app's, with its value (`***` for a secret), where it comes from and where the struct is declared; a missing secret is listed as not set here, not an error.
- A test changes a setting for itself, never with `std::env::set_var`: `app.setting("cron.token", "s3cret")`, `app.setting("signup.open", false)`. The value is checked as a file would be (`CFG0002`), a key that is not the app's fails (`CFG0017`), and another test does not see it. A settings struct read where there is no app, outside `TestApp`, answers `CFG0018`.

## Shared state
 
The application runs as one long-lived process. Values live for one of two durations:
 
| Lifetime | Examples | How |
| --- | --- | --- |
| Request | parameters, current user, a transaction | handler parameters |
| Process | config, caches, clients for other services | created by a `#[balise::state]` function, read with `State<T>` |
 
```rust
// src/prices/mod.rs
#[balise::state]
fn price_cache() -> PriceCache {
    PriceCache::new()
}

#[get("/prices")]
async fn list(cache: State<PriceCache>) -> Result<Vec<PriceView>> { ... }
```

- Declare state next to the resource that uses it, never in `main.rs`. The function takes no parameters; it may be `async` and return `Result<T>`, and an error stops the startup (`RUN0005`).
- Every `State<T>` a handler reads must have its function, and each type has one: both are checked at startup (`RUN0003`, `RUN0004`), never at the first request. Two values of the same type each get their own type: `struct BillingClient(Client)`.
- State is read-only. For state that changes, create a `Shared<T>` and read it with `State<Shared<T>>`:

```rust
#[balise::state]
fn visits() -> Shared<Visits> {
    Shared::new(Visits::default())
}

#[post("/visits")]
async fn visit(visits: State<Shared<Visits>>) -> Result<NoContent> {
    visits.write().await.count += 1;   // .read().await to read
    Ok(NoContent)
}
```

- `Shared<T>` waits without blocking the server, and a panic while it is held does not break the requests that follow. Keep a `.write()` only for the change itself.
- Never use `static mut`, global variables, `std::sync::Mutex` or `RefCell` in application code. `balise check` rejects them.

## Heavy work and background tasks
 
- CPU-heavy or blocking work (image processing, large computations, a synchronous library) goes in `balise::blocking(|| ...).await`, which keeps the server responsive and returns the closure's value. In dev, a handler or task that holds the event loop for more than 10 ms is reported (`PERF0002`; `PERF0012` when the time was Balise's own work, which names the call and never blocks `balise audit --hook`); the time counted is the step's own, never the wait for a busy machine. `create_many` of any size is fine: it inserts 500 rows per statement and yields in between, and an insert of 10 rows or more is never a write in a loop (`PERF0004`).
- To wait (pace calls to an outside site, back off before a retry), `balise::sleep(duration).await` with a `std::time::Duration`, in a `balise::spawn` task: it holds no thread, unlike `balise::blocking(|| std::thread::sleep(…))`, which ties up one of the blocking pool for the whole wait. In a handler the wait keeps the request and its transaction open and counts against the timeout below, so keep it in a task.
- A request has a timeout, 30 s by default (`limits.timeout`): past it, the handler is cancelled and the client gets a `503` (`HTTP0013`). Work that may take longer goes in a task. A route that must take longer raises its `timeout` in `budgets.toml`.
- Work that continues after the response goes in `balise::spawn`. A task is an `async move` closure whose parameters are services, like a handler's, and which returns `Result<()>`:

```rust
let order_id = order.id;   // values are captured with `move`
balise::spawn(async move |cache: State<PriceCache>| {
    cache.refresh(order_id).await?;
    Ok(())
});
```

- A task commits its progress with `db.commit().await?` between batches (`DB0055` in a request, `DB0056` inside `db.transaction`); its spawned tasks still start at its final `Ok`. To resume a task lost on a restart, read the progress row in a `#[balise::startup]` function. See [Committing progress](data.md#committing-progress).
- A task spawned by a request starts once the request has committed and answered without an error, so it reads the rows the request wrote, with no wait; a request that fails starts nothing, as for `db.after_commit`. A task spawned by a task starts once its parent returns `Ok`. A route never waits for its tasks: they start after it answers, so awaiting what a task produces ends in the request's timeout.
- A task's logs carry the request that started it; an error or a panic is logged with the line of `spawn`. Its services are its own: with the `orm` module, `db: Db` is the task's own, with the rules of a request: its writes commit when it returns `Ok`. The request's `db`, captured, is closed once the request has answered (`DB0022`).
- What comes from the request (the current user, the input) is not a service: capture it with `move`.
- Work that must happen only if the request's writes are saved goes in `db.after_commit(async move { ... })`.
- To change a row you read, lock it: `Order::owned_by(&user).get(db, id).for_update()`. Without the lock, `update` and `delete` do not compile ([data.md](data.md#locking-rows)).
- To refuse a save from an older copy, when two people edit one row: `row.unchanged_since(input.updated_at)?` under the lock, `DB0049` otherwise; `useForm(…, { read: orders.get })` keeps what was typed and gives `form.conflict` on it ([data.md](data.md#two-people-editing-one-row)).
- Do not call `tokio::spawn` or `std::thread::spawn` directly.
- Work that lasts as long as a page looks at it (follow a stream, read a value every second) is not a task, which publishes only once it ends: feed the channel with it, `Ok(Channel::fed_by(async move |channels: Channels| { … }))`. Balise starts it with the first subscriber and stops it after the last one, and what it publishes is sent at once. It is built by the first subscriber's request and serves them all: it depends on the path only and must capture nothing about who subscribes ([web.md](web.md#channels-fed-by-a-source)).
- **Spawn or job**: if losing the work on a restart matters (it must happen, be retried when a service is down, or wait), use a job ([Background jobs](#background-jobs)); use `balise::spawn` for best-effort work that is fine to lose. A task is in memory: a restart, a deploy, or a shutdown past `shutdown.timeout` loses it, and an error is only logged.

### Background jobs

A job is work that must survive a restart, be tried again when an outside service is down, or wait. It is an `async fn` with `#[balise::job]`, queued in the app's database (the `jobs` module, which needs `orm`; `balise new` enables it in every project with a database). Its first parameter is the payload, a struct with `#[derive(JobArgs)]`; the parameters after it are services, as a task's.

```rust
#[derive(JobArgs)]
struct ReadListing { listing: Id<Listing> }

#[balise::job(attempts = 6, backoff = "30s", timeout = "2m")] // all optional
async fn read_listing(args: ReadListing, db: Db, http: Http, jobs: Jobs) -> Result<()> {
    let listing = Listing::get(db, args.listing).await?;
    let prices = http.get(&listing.source_url).json::<Prices>().await?; // an Err runs it again
    listing.set_prices(db, prices).await?;
    jobs.enqueue(EnrichListing { listing: args.listing }).await?;      // the next step, durable
    Ok(())
}
```

Queue it from a handler or another job, with `jobs: Jobs` as a parameter, as `mailer: Mailer`:

```rust
jobs.enqueue(ReadListing { listing: listing.id }).await?;                  // due now
jobs.enqueue_in(ReadListing { listing: id }, Duration::from_secs(300)).await?; // later
jobs.enqueue_at(ReadListing { listing: id }, when).await?;                 // at a time
```

- **The row is written in the request's transaction**: a request that fails queues nothing, and a worker runs the job once the request has committed. The payload type selects the job, so there is one job per payload type, and no generic or name to write (`CMP0061` when a payload has no job). A job is stored under the module path of its function: renaming it while jobs are queued gives them up (`JOB0004`), so stop enqueueing it and let the queue drain first.
- **The payload** is written as JSON when queued and read when the job runs, possibly after a deploy. Its fields are text, numbers, booleans, dates, ids, enums, `Option` and `Vec` of them (`CMP0061` otherwise): pass the id of a row, never the row. Add a field as an `Option` to keep queued payloads readable (`JOB0005` otherwise). A job with nothing to pass takes a unit struct.
- **A worker runs it** in every instance, `jobs.concurrency` (4) at a time, looking every `jobs.poll` (5 s) and at once when woken by a commit. A job is claimed by one instance only. Like a task, an attempt has its own transaction: **the job's writes, its removal from the queue and the jobs it enqueues commit together**, so a chain of jobs never loses a step or runs one twice on the app's own data. A shutdown stops taking jobs and waits for those running, `shutdown.timeout` at most; a job cut off is taken again after its lease.
- **A failure runs it again.** An `Err`, a panic, or an attempt past its time limit (`jobs.timeout`, 10 min) rolls back the attempt's writes and waits: `jobs.backoff` (30 s) after the first failure, twice as long after each, an hour at most, give or take 10 %, so that jobs that failed together do not return together (`JOB0001`, `JOB0002`). After `jobs.attempts` attempts (5) the job is given up (`JOB0003`): it stays in `balise_jobs` with `failed_at` and its error. A job that should stop without failing returns `Ok(())` after recording why; there is no error that skips the retries. The attributes `attempts`, `backoff` and `timeout` replace the settings for one job.
- **At least once for the rest of the world**: what a job does to the app's database is done once, but a call to an outside service (a mail, a payment) may have happened before the attempt failed, or before a worker died. Make it safe to repeat: an idempotency key, or a check of what the service already holds.
- **Commit as it goes.** A job (or task, or startup function) that loops over many rows calls `db.commit().await?` after each batch and records its progress in a row written in the same batch: what it did stays when it fails, and a retry resumes where the progress row says. See [Committing progress](data.md#committing-progress).
- **Split long work.** An attempt is one transaction, and a job that takes minutes holds it open. Make each step its own job, enqueued by the one before: a step that failed restarts alone, not the whole pipeline.
- **`enqueue`, `enqueue_in` and `enqueue_at` return the job's id** (`String`, `job_…`). Store it where the job's subject lives, and `jobs.cancel(&id)` removes the job while it waits: queued, waiting for its time, waiting for a retry, or given up. It deletes in the request's transaction, so a request that fails cancels nothing. An id that is unknown, malformed or already done is `JOB0010` (`404`; a job that ran leaves nothing in the table); a job a worker is running now is `JOB0011` (`409`): a cancel does not stop an attempt, so a job whose subject may be deleted checks that it still exists and returns `Ok(())` early. In dev, `balise jobs cancel <id>` does the same.

```rust
// a reminder dropped when its subject is deleted: `reminder_job` is a column of the model
let id = jobs.enqueue_in(Remind { booking: booking.id }, Duration::from_secs(86_400)).await?;
// …later, in the handler that deletes the booking
jobs.cancel(&booking.reminder_job).await?;
```

- **Unique per payload**: add `unique` (`#[balise::job(unique)]`) when at most one pending run per payload should exist at a time (double clicks, a scheduled sweep overlapping a manual retry). While an equal payload of the same job is pending — queued, waiting for its time, waiting for a retry, or running — `enqueue`, `enqueue_in` and `enqueue_at` skip adding a row, leave the existing row's `run_at` untouched, and return its id. Because uniqueness holds while the job runs, a request made while it runs is dropped, so the running attempt may have read older data. Once the run finishes, is cancelled, or is given up, the same payload can be queued again. Retrying a given-up unique job while an equal payload is already pending is refused (`JOB0012`, `409`); `balise jobs retry --all-failed` skips keys that already have a pending row and retries at most the latest failed row per key.
- **Concurrency and rate limits**: add `concurrency = N` (1 to 100) and/or `rate = "<count>/<period>"` (`"10/m"`, `"5/s"`, `"100/h"`, `"10/30s"`, `"1/500ms"`, count 1 to 10,000, rolling window) to `#[balise::job(…)]` to limit how many runs of that job execute at once and how often they start across all instances. Blocked runs stay queued without burning attempts and without blocking other jobs; a dead worker's concurrency slot frees automatically when its lease expires.
- **The jobs given up** are read by `jobs.failed()` (`Vec<FailedJob>`, `Output`, with `id`, `job`, `error`, `attempts`) and put back with `jobs.retry(&id)`, which refuses an id that is not a job given up (`JOB0007`, `404`) or a unique job whose payload is already pending (`JOB0012`, `409`). Both are the same in every build: a "Retry" button in production is a route the app writes. In dev, `balise jobs` lists the queue, `--failed` the jobs given up, and `balise jobs retry <id>` (or `--all-failed`) puts them back.
- **Tests**: `send()` has run the jobs its request queued, and the jobs they queue, when it returns, as it settles the tasks it spawned: read their effects right after. Rate-limited excess runs stay pending after `send()`, like `enqueue_in`; `app.jobs().run().await` runs what waits (`enqueue_in`, rate-limited runs, a job that failed and waits for its retry) without waiting while still respecting `concurrency`, a failing job until it is given up; `app.jobs().pending().await` and `.failed().await` read what is left (`job`, `payload`, `attempts`, `error`). The worker itself does not run in tests. Test the body of a job by calling its function: `read_listing(args, db, http, jobs).await?`.

#### Following jobs in dev

The worker of `balise dev` says one line, level `info`, for each step of each job, with the job's name and id, and one for the next run of each schedule, at start and when a run is queued:

```
Job `app::read_listing` (`job_01…`) queued
Job `app::read_listing` (`job_01…`) started, attempt 1 of 5
Job `app::read_listing` (`job_01…`) done in 1.2 s
Job `app::read_listing` (`job_01…`) held by `concurrency = 1`
Job `app::read_listing` (`job_01…`) held by `rate = "10/m"`, next run at 2026-12-22T10:06:00Z
Job `app::remind` (`job_01…`) cancelled
Schedule `app::refresh_all` (0 3 * * * UTC): next run 2026-12-23T03:00:00Z
```

"Queued" and "cancelled" are said once committed, so what a rollback undoes is never said, and "done" once the job's transaction commits; a delayed job is `queued, to run at …`. A failed attempt is its `JOB0001`, `JOB0002` or `JOB0003` line, with no second one. A job held by its limit is said once for each wait, not at each look of the worker. A job put back by `balise jobs retry`, another process, is first seen when it starts. Follow one with `balise logs --job <name|id>`, the end of the function's module path or the job's id; `balise jobs` shows a job that failed and waits for its next attempt as `retrying`. Production builds and tests say none of these lines.

#### Jobs on a schedule

A job that runs by itself, every night or every few minutes, has a `schedule`: a cron expression of five fields. It takes no payload, only services; nobody queues it. Combining `schedule` with `unique` (`#[balise::job(schedule = "*/5 * * * *", unique)]`) skips a tick while a previous run is still pending or running.

```rust
#[balise::job(schedule = "0 3 * * *")]                      // every day at 03:00
async fn refresh_all(db: Db, jobs: Jobs) -> Result<()> {
    for id in Listing::stale_ids(db).limit(500).all().await? {
        jobs.enqueue(ReadListing { listing: id }).await?;     // one job per item: each retries alone
    }
    Ok(())
}
```

- **The expression** is `minute hour day-of-month month day-of-week`: `*`, numbers, ranges (`1-5`), lists (`1,15`), steps (`*/10`, `0-30/5`), and the names `jan`-`dec`, `sun`-`sat` (0 and 7 are Sunday). `*/15 * * * *` is every 15 minutes, `30 8 * * mon-fri` weekdays at 08:30, `0 0 1 * *` the first of the month. No seconds (the finest schedule is one minute), no `@daily`, no `?`, `L`, `W`, `#`, and no schedule that never happens (`0 0 30 2 *`). When both the day of the month and the day of the week are written, either one matches, as in every cron. It is read when the app compiles: `CMP0062` names the problem, and `CMP0060` refuses a payload parameter.
- **The time zone** is `jobs.timezone` in `balise.toml`, `UTC` by default, a name of the IANA database (`Europe/Paris`): Balise carries the database, the machine needs no `tzdata`. A zone that does not exist stops the startup and fails `balise config check` (`JOB0009`).
- **One run per period, across instances.** Each instance looks at the schedules on each tick of its worker, and the run is queued by the one whose update of the schedule's next time succeeds, in the transaction that writes the job: whatever the number of instances, a period has one run. The run is a job like any other: it has attempts, backoff and a time limit (`#[balise::job(schedule = "…", attempts = 3, timeout = "30m")]`), is run by any instance, and, given up, is retried with `balise jobs retry`.
- **Missed runs are made up for once.** While no instance is up (a deploy, an outage), the runs due are not stored: when one comes back, the job runs once, whatever the number of periods missed, then follows its schedule. A schedule never runs the past: a new schedule starts at its next time, and one whose expression or zone changed is worked out again from now, with no run. A schedule removed from the code is ignored.
- **Summer time**, in a zone that has it: a time the clock skips (`30 2` the night it goes from 02:00 to 03:00) runs once, at the time the gap moves it to, 03:30; a time the clock repeats (`30 2` the night it goes back) runs once, the first time it happens, so a daily job never runs twice in a day. An hourly job runs each hour of the clock and has no run in the second pass of the repeated hour. Use `UTC` for a job that must run at fixed intervals.
- **Because a run only queues the job**, it starts within a few seconds of its time (`jobs.poll`), not at the second, and a long job does not delay the next period's run: the next run is queued, and runs next to it when `jobs.concurrency` allows. Make a job safe to overlap, or let it check that there is something to do.
- **Tests do not tick.** A scheduled job is a function: call it, `refresh_all(db, jobs).await?`, then read its effects, and the jobs it queued with `app.jobs().pending()`. `balise jobs` lists the schedules with their next and last run.

### Work at startup

Work to do when the app starts goes in a startup function: an `async fn` with `#[balise::startup]`, whose parameters are services, like a task's, and which returns `Result<()>`. Declare it next to the resource it resumes.

```rust
#[balise::startup]
async fn resume(db: Db) -> Result<()> {
    let running = Job::query().filter(|j| j.status.eq(Status::Running)).limit(500).all(db).await?;
    for job in running {
        let id = job.id;
        balise::spawn(async move |db: Db| run_job(db, id).await);
    }
    Ok(())
}
```

- It runs after the migrations, the states (`State<T>` works) and, in dev, the `dev` dataset, and before the server accepts its first request: no route sees the app before its startup functions have returned.
- It has a transaction, as a task does: its writes commit when it returns `Ok`. A task it spawns starts once it has returned `Ok`, like one spawned by a request, so it reads what the function wrote. It then runs after the server has started, and a shutdown waits for it ([Heavy work and background tasks](#heavy-work-and-background-tasks)). Spawn the slow part: the app does not serve until the function has returned.
- It runs on every start, so after each deploy and each `balise dev` rebuild, and in every instance: write it to be safe to repeat, and claim a row (its status, changed in the same transaction) before working on it, so that two instances do not take the same one. Work cut off by a shutdown past its timeout is found again by the next start.
- An error or a panic stops the app, with `RUN0013` and the function's line; what it wrote is rolled back and the tasks it spawned do not start. Work whose failure should not stop the app goes in the spawned task, whose errors are only logged.
- Resuming the work a restart interrupted is a job's task ([Background jobs](#background-jobs)): a queued job is taken again by itself, with no function to write.
- Several functions run one after the other, ordered by file and line: do not rely on the order, and make each one independent of the others.
- `TestApp` and `#[balise::test]` do not run them: a test calls the function with the services it has, `resume(db).await?`. `balise seed`, `migrate`, `config check` and `report` do not run them either: they do not serve.

## Logging

```rust
balise::log::info!(order_id = id, "Order {id} cancelled");
balise::log::warn!("Stock is low for {sku}");
```

- `info!`, `warn!`, `error!` and `debug!` write in Balise's format, with the request's ID and handler and the line that logged. Never use `println!`.
- Fields come first, as `name = value`, then the message, written like `format!`. A field holds text, a number, a boolean or an `Option` of one; convert anything else with `.to_string()` (`CMP0012` otherwise).
- A field whose name contains `password`, `token` or `secret` is written `***`.
- Every request is already logged once when it ends, with its status, duration and error: do not log requests yourself.
## Tests
 
```rust
use balise::prelude::*;

use super::model::{Order, OrderStatus};

#[balise::test]
async fn a_new_order_is_pending(db: Db) -> Result<()> {
    let order = Order::fake().set(|o| o.quantity = 3).create(db).await?;
    assert_eq!(order.status, OrderStatus::Pending);
    Ok(())
}
```
 
- A test is an `async fn` with `#[balise::test]`, in the resource's `tests.rs`, declared with `#[cfg(test)] mod tests;`. It returns nothing or `Result<()>`.
- With `db: Db`, a test has a database of its own: the schema of the project's migrations, no rows, emptied or dropped when the test ends. Tests run in parallel without seeing each other's rows.
- Factories build valid rows of fake values, realistic for each field's name (`email`, `name`, `city`, `unit_price_cents`), within the field's rules: a test only sets what it checks. `Order::fake().create(db)` creates the rows the order refers to; `.set(|o| o.quantity = 3)` sets fields, `.set(|o| o.shop = shop.id.into())` gives a parent, `.owned_by(&user)` an owner, `.create_many(db, 20)` several rows. An optional field is filled; an optional reference or file is left empty, `StoredFile::sample("logo.png")` gives a file. Emails and URLs use the reserved domains `example.com`, `example.org` or `example.net`, so a fake value never lands on a real domain. A rule that accepts only other domains, such as a company address, is set with `#[field(fake = …)]`.
- An input has one too: `CreateOrder::fake()` is a valid value, `.set(|i| …)` changes it, and `#[input(fake = …)]` sets a field's fake value once on the struct (for an optional field that must stay `None`, or a field with an app-side check).
- Fake values come from a seed. A failing test prints it: `BALISE_SEED=… cargo test orders::tests::name` draws the same values again.
- `balise test` starts the test database, then runs `cargo test` with its arguments; `cargo test` works as is on SQLite. With a front end, it then runs the front-end tests ([web.md](web.md#front-end-tests)).
- Factories exist in dev and test builds only, never in production.
 
### Calling routes
 
```rust
use balise::prelude::*;
use balise::test::*;

#[balise::test]
async fn an_order_is_created(app: TestApp, db: Db) -> Result<()> {
    let res = app.post("/orders").body(CreateOrder::fake()).send().await;
    res.assert_status(201);
    let order: OrderView = res.json();
    assert_eq!(Order::get(db, order.id).await?.status, OrderStatus::Pending);
    Ok(())
}

#[balise::test]
async fn a_quantity_of_zero_is_refused(app: TestApp) {
    let res = app.post("/orders").body(json!({ "quantity": 0 })).send().await;
    res.assert_status(422);
    assert_eq!(res.error().fields(), [("contact", "VAL0004"), ("quantity", "VAL0006"), ("unit_price_cents", "VAL0004")]);
}
```
 
- With `app: TestApp`, a test calls the app's routes in the process, as the server runs them: limits, transactions and errors included. Its requests use the test's database, which `db: Db` reads too, and states of its own. It keeps the cookies its responses set and sends them with the next requests, as a browser does: a test signed in stays signed in until it signs out.
- Paths are written without the API prefix, as in route attributes: the test client adds it (`app.get`, `app.head`, `app.post`, `app.put`, `app.patch`, `app.delete`). `.query("status=paid")` adds to the query string, `.header(name, value)` a header.
- Request bodies are typed: an `Input` value or `CreateOrder::fake()`. `json!` (from `balise::test`) is only for invalid bodies, to test validation. A helper builds a base body (`fn base() -> JsonValue { json!({ "quantity": 1, "contact": "ann@example.com" }) }`), and each test changes what it needs: `let mut body = base(); body["quantity"] = json!(0);` for a wrong value, `body.remove("contact");` for a body without a required field (`json!(null)` sends the field, as `null`).
- A route whose input holds files is sent a form: `.field("caption", "New")` for each other field, `.file("logo", TestFile::sample("logo.png"))` for each file, given again for a `Vec<File>`. `TestFile::sample` writes the least content of the type its extension names, since the route checks a file's content; `.size(3 * 1024 * 1024)` makes it that long, for a route's limits; `TestFile::new("a.txt", "some text")` sends a given content.
- Check a response with its type first: `let order: OrderView = res.json(); assert_eq!(order.quantity, 2);`. A renamed field then breaks at compile time. For a partial check, `res.assert_json_includes(json!({ "quantity": 2 }))` ignores absent keys and compares the others. An error is read with `res.error()`: its `code()`, `message()`, `param("max")` for an argument of the message, and `fields()`; `res.error().field("quantity")` gives one field with its `code()`, `rule()`, `param("min")` and `message()`.
- A channel is subscribed to as a page does: `let mut live = app.subscribe("/shops/shop_1/orders").await;`, then `live.next().await` gives the next event published on it, read with `.json::<OrderEvent>()`, or `None` when none comes within a second; `live.assert_status(403)` checks a refusal ([web.md](web.md#realtime)). For a channel with a source, `app.sources()` lists those running, `live.close().await` unsubscribes and stops a source nobody is left to watch, and `live.error().await` gives why it was closed: `.code()`, `.status()`.
- What the app logs goes with the test's output, shown when it fails.
- With the `auth` module, `app.sign_in_as(&user)` signs in as a user of the test, `User::fake().create(db)`, without a password: the next requests carry the session. It skips sign-in: the password, the lockout and the email confirmation, so an unconfirmed user (`confirmed_at: None`) is signed in, where the sign-in route answers `403` `AUTH0002`; `CurrentUser` only checks that a session exists. `User::fake()` fills `confirmed_at`; to test the unconfirmed flow, set it to `None` and call the sign-in route.
- `app.file_exists(&photo)` says whether a stored file (`StoredFile`, read from a row) is still on the disk: a regular file at its path in the storage, so a directory in its place is `false`. After `send()`, the files of the rows the request deleted or replaced are already gone: assert `!app.file_exists(&photo)`, with no `BALISE_STORAGE_DIR` or path to rebuild.
- Mails are captured, never sent: `app.mails().await` gives those the test's requests sent, in order, each with `to`, `subject`, `text`, `html` and `links()`, as `balise mails` does in dev.
- A service the app calls is faked: `app.fake_http(url).json(json!({ … }))` before the request, `app.http_calls()` after ([Calling another service](#calling-another-service)). `.during_call(url, …)` on the request writes with other requests while it waits for the service.
- What a request starts with `balise::spawn` is done when `send()` returns, the tasks those tasks spawn included, as a mail is sent at once: the test reads what the task did right after, a `Photo` row, a stored file, with no wait to write. A task that fails is logged as ever, and what it did not do is missing. The wait is bounded, 30 s as a request is: a task still running then fails the test, with the file and line of its `spawn`. `res.raw_body()` gives a response's body as it is, for a stored file the route sent.
- A test has nothing to wait for: `send()` returns when the tasks are done. `balise::sleep` is a real wait in tests too, so a task that sleeps makes `send()` last as long (bounded at 30 s): give the pause as a setting of the app, and a short one in the test's config.
- Every request checks its route's query budget ([budgets](agent-experience.md#budgets)): no assertion to write.
 
### Datasets
 
```rust
#[balise::seed]
async fn dev(db: Db) -> Result<()> {
    let shop = Shop::fake().create(db).await?;
    Order::fake().set(|o| o.shop = shop.id.into()).create_many(db, 20).await?;
    Ok(())
}
```
 
- A dataset is an `async fn` with `#[balise::seed]` in `src/seeds/`, named after it, written with the factories; it gives the same rows each time.
- `balise dev` loads `dev` in a new database, and after it rebuilds one, so that each screen shows credible data from the first run. `balise seed <name>` empties the dev database and loads a dataset.
- A dataset runs in one transaction: when it fails (`DEV0014`), nothing it wrote is kept.
 
## Working loop
 
1. Before writing code, look up the project and the API with the MCP tools `introspect` and `search`, or the commands of the same name.
2. After each change, run `balise check`.
3. After each feature, run `balise audit` and fix every warning: `balise fix` applies the safe fixes (an index, an estimated total). A finding that is right as it is gets `.accept(PERF0007, "why")` on its query, a sensitive decision ([data.md](data.md#keeping-the-signal-clean)).
4. If an error code is unclear, run `balise explain <CODE>`.
## Debugging
 
Investigate through Balise, never in the framework's dependencies. Everything below the facade is internal: reading or patching it will not fix your application.
 
| Problem | Tool |
| --- | --- |
| A route returns `404` or `405` | `balise why GET /orders/5`: lists the routes that almost match and why they don't |
| Unsure which routes exist | `balise routes`, or the `introspect` MCP tool |
| A request misbehaves | `balise trace <request_id>`: routing decision, extracted parameters, limits, its events |
| What happened earlier | `balise logs`, filtered with `--code`, `--level`, `--request` or `--since` |
| A network or connection error | its `HTTP` or `EXT` code, then `balise explain <CODE>` |
| A panic | its `RUN0006` event: the line that panicked and your frames, framework frames folded |
