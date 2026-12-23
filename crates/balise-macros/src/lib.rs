//! Procedural macros: route attributes and derives.
//!
//! The generated code only names items of `::balise::__private`, so that the facade stays the
//! single dependency of a project. Every error is a registered `CMP` code, with its fix.

use balise_core::error_codes::ErrorCode;
use proc_macro::TokenStream;
use proc_macro2::Span;

mod app_error;
mod auth;
mod command;
mod command_args;
mod enums;
mod guard;
mod input;
mod job;
mod job_args;
mod model;
mod output;
mod route;
mod row;
mod run;
mod settings;
mod startup;
mod state;
mod test;

use route::route;

/// `#[channel("/shops/{shop_id}/orders")]`: a channel clients subscribe to, its handler
/// deciding who may. Its name becomes the function that names one of its instances:
/// `channels.publish(shop_orders(shop_id), event)`.
#[doc(alias("realtime", "sse", "websocket", "subscribe", "publish"))]
#[proc_macro_attribute]
pub fn channel(attr: TokenStream, item: TokenStream) -> TokenStream {
    route::channel(attr, item)
}

/// `#[get("/orders/{id}")]`: a handler for `GET` requests on this path; answers `HEAD` as
/// well, with the same status and headers and no body.
#[doc(alias("route", "endpoint", "handler", "head"))]
#[proc_macro_attribute]
pub fn get(attr: TokenStream, item: TokenStream) -> TokenStream {
    route("Get", attr, item)
}

/// `#[post("/orders")]`: a handler for `POST` requests on this path.
#[doc(alias("route", "endpoint", "handler"))]
#[proc_macro_attribute]
pub fn post(attr: TokenStream, item: TokenStream) -> TokenStream {
    route("Post", attr, item)
}

/// `#[put("/orders/{id}")]`: a handler for `PUT` requests on this path.
#[doc(alias("route", "endpoint", "handler"))]
#[proc_macro_attribute]
pub fn put(attr: TokenStream, item: TokenStream) -> TokenStream {
    route("Put", attr, item)
}

/// `#[patch("/orders/{id}")]`: a handler for `PATCH` requests on this path.
#[doc(alias("route", "endpoint", "handler"))]
#[proc_macro_attribute]
pub fn patch(attr: TokenStream, item: TokenStream) -> TokenStream {
    route("Patch", attr, item)
}

/// `#[delete("/orders/{id}")]`: a handler for `DELETE` requests on this path.
#[doc(alias("route", "endpoint", "handler"))]
#[proc_macro_attribute]
pub fn delete(attr: TokenStream, item: TokenStream) -> TokenStream {
    route("Delete", attr, item)
}

/// `#[derive(Input)]`: the struct is read from a JSON body (`Body<T>`) or a query string
/// (`Query<T>`), with the rules declared on its fields. A request that breaks one is answered
/// `422`, with every field in error, before the handler runs.
///
/// ```ignore
/// #[derive(Input)]
/// pub struct CreateProduct {
///     #[input(length(min = 1, max = 100))]
///     pub name: String,
///     #[input(min = 1, max = 100, default = 1)]
///     pub quantity: u32,
///     pub note: Option<String>,
/// }
/// ```
///
/// The rules of a field, in `#[input(…)]`:
///
/// - `min = …`, `max = …`: the bounds of a number;
/// - `length(min = …, max = …)`: the characters of a text, the items of a list;
/// - `email`, `url`: the form of a text;
/// - `refuse(ends_with("@gmail.com"), message = "must be a work address")`: texts refused
///   with their own message (`equals`, `starts_with`, `ends_with`, `contains`, ignoring ASCII
///   case);
/// - `one_of("a", "b")`: the values a text may take;
/// - on the struct, `at_least_one(url, content)`: one of several `Option<…>` fields is
///   required;
/// - `default = …`: the value when the field is absent;
/// - `fake = …`: the value `Input::fake()` gives the field, instead of drawing one;
/// - `secret`: the value is never repeated in messages or logs;
/// - `rename = "banId"`: reads the field under that JSON key, query parameter or form part
///   instead of its Rust name;
/// - on a `File` field, all required: `max_size = "2MB"`, `types("image/png", "image/jpeg")`,
///   and `max_count = …` on a `Vec<File>`; a missing one is `CMP0017`. The route's body limit
///   and timeout grow by the files' sizes on their own: `budgets.toml` needs nothing for them.
///
/// Its fields are `String`, `bool`, integers (`u32`, `i64`, `usize`…), `f64`, and `Vec` of
/// them; in a body, `File` and `Vec<File>` too. `Option<T>` makes a field optional;
/// `Patch<T>` tells an absent field from `null`; `Map<T>` is an object of any keys,
/// `{"USD": 1.08}`; `JsonValue` is any JSON, of a shape the struct does not declare:
/// `parcel.geometry["type"].as_str()`. A field the struct does not declare is an error, unless
/// the struct has `#[input(allow_unknown_fields)]`.
///
/// JSON kept as text is read with the same rules by `from_json_text`, which the derive gives
/// the struct: `CreateOrder::from_json_text(&payload)?` (`422`, `VAL0008` when it is not a
/// JSON object). The JSON another service answers is read by `http.get(url).json::<T>()`,
/// without the rules; a root list is `json::<Vec<T>>()`, and JSON of any shape is
/// `json::<JsonValue>()`.
///
/// The trait of the same name, `Input`, bounds a helper of your own, such as one for many
/// calls of the same shape, `async fn get<T: Input>(http: Http, url: &str) -> Result<T>`,
/// which returns `http.get(url).json::<T>().await`. A type without the derive is
/// `CMP0066`.
///
/// Options it reads:
///
/// - `#[input(min = …)]`: the lower bound of a number. Below it is `422`, `VAL0006` in
///   `VAL0001`, `must be at least 1`. The generated client checks it too (`rules.ts`); an
///   input linked with `#[input(model = Order)]` adds it to the model's.
///   Search words: minimum, lower bound, range.
/// - `#[input(max = …)]`: the upper bound of a number. Above it is `422`, `VAL0006` in
///   `VAL0001`, `must be at most 100`. The generated client checks it too (`rules.ts`).
///   Search words: maximum, upper bound, range.
/// - `#[input(length(min = …, max = …))]`: the characters of a text, the items of a list
///   (`Vec<…>`); either bound alone. Out of bounds is `422`, `VAL0006` in `VAL0001`, `must
///   have from 1 to 50 items`. The generated client checks it too. "At least one line" is
///   `#[input(length(min = 1))] lines: Vec<LineInput>`, with no handler code.
///   Search words: min length, max length, min length of a list, vec of inputs, items of a list.
/// - `#[input(email)]`: the field is a text in the form of an email address. Anything else is
///   `422`, `VAL0006`. The generated client checks it too.
///   Search words: mail address, email address.
/// - `#[input(url)]`: the field is a text in the form of a URL. Anything else is `422`,
///   `VAL0006`. The generated client checks it too.
///   Search words: link, web address.
/// - `#[input(refuse(ends_with("@gmail.com", "@yahoo.com"), message = "must be a work
///   address"))]`: refuses the texts that match, with its own message, which continues the
///   field's name (`contact must be a work address`). The matchers are `equals`,
///   `starts_with`, `ends_with` and `contains`, each with one or more texts, compared ignoring
///   ASCII case, so the texts are ASCII; `message` is required, and the rule can be declared again for another matcher
///   or message. A text field only. A match is `422`, `VAL0006` on the field, in `VAL0001`,
///   with that message; the client checks it too (`rules.ts`), and `Input::fake()` draws a
///   text it lets through. On a model field, `#[field(refuse(…))]` is the same rule, inherited
///   by a linked input and written as a `CHECK` of the column.
///   Search words: message, own message, field error, custom message, refuse, forbidden
///   values, blacklist, domain, webmail, reserved, banned words.
/// - `#[input(one_of("a", "b"))]`: the values a text may take. Any other is `422`, `VAL0006`.
///   For a fixed set the app also uses in code, derive `Enum` instead.
///   Search words: allowed values, choices.
/// - `#[input(at_least_one(url, content))]`, on the struct: one of these `Option<…>` fields
///   must be given. Given is not absent, not `null`, not `""` and not an empty list;
///   whitespace is a value. When none is, each of the fields without another error is `422`,
///   `VAL0006` in `VAL0001`, rule `at_least_one` with the params `{fields}`, the wire names
///   of the group, and says `is required unless `content` is given`, naming the others. It
///   can be repeated for several groups. The fields have no default and are not `Patch` nor
///   files. The generated client checks it too (`rules.ts`), and `Input::fake()` meets it.
///   Search words: one of, either, at least one of, or, url or content, any of, at least
///   one field.
/// - `#[input(default = …)]`: the value when the field is absent, which makes it optional. It
///   is not an error, so there is no code.
///   Search words: default value.
/// - `#[input(fake = …)]`: the value `Input::fake()` gives the field, instead of drawing one:
///   for an optional field that must stay `None`, or a field whose app-side check accepts only
///   certain values (such as a closed polygon or a formatted parcel id). A Rust expression of
///   the field's type, evaluated each time `fake()` runs; unlike `Model`, it may be combined
///   with `default = …`. Not allowed on an `Input` with files. A `fake = …` that a `refuse`
///   rule refuses is a compile error (`CMP0046`) when written as a text, or `DB0050` when
///   `fake()` runs.
///   Search words: fake value, factory value, faker, seed value, optional none.
/// - `#[input(secret)]`: the value is never repeated in messages or logs, written `***`. A
///   field named `password`, `token` or `secret` is already one.
///   Search words: password, hide.
/// - `#[input(rename = "banId")]`: reads the field under that name in JSON, a query string or
///   a multipart body, instead of its Rust name. Validation errors, `VAL0007` suggestions,
///   `TestApp`, database errors on a linked model and the generated client use the renamed
///   name; links to a model (`#[input(model = …)]`, `apply_to`, inherited rules, `fake()`)
///   still match by the Rust field name. Names that are not Rust identifiers (`"ban-id"`,
///   `"@type"`) are accepted. On `Input` only: `Output`, `Model` and `Enum` have no `rename`.
///   Search words: camelCase, JSON key, wire name, external API, webhook, field name.
/// - `#[input(max_size = "2MB")]`: on a `File` field, the largest file, required
///   (without it, `CMP0017`); a larger one is `413`, `FILE0001`. The route's body limit and
///   timeout grow by it. The generated client rejects a file that is too large before sending
///   it.
///   Search words: file size, upload limit.
/// - `#[input(types("image/png", "image/jpeg"))]`: on a `File` field, the accepted types,
///   required (without them, `CMP0017`), checked against the file's content; another is
///   `415`, `FILE0002`. The generated client knows them.
///   Search words: file type, mime type, content type.
/// - `#[input(max_count = …)]`: on a `Vec<File>`, how many files at most; required
///   (without it, `CMP0017`); more is `413`, `FILE0003`.
///   Search words: number of files, vec of files, `Vec<File>`, vec file.
/// - `#[input(model = Order)]`: on the struct, links it to a model: the model's rules apply to
///   the fields of the same name, and the input can add rules, never loosen them (`RUN0011`).
///   Naming a struct that is not a model is `CMP0036`.
///   Search words: linked input, inherit rules, same rules as the model.
/// - `#[input(allow_unknown_fields)]`: on the struct, a field it does not declare is accepted
///   instead of `422` `VAL0007`: for the payload of a third party, such as a webhook.
///   Search words: extra fields, unknown field, webhook.
///
/// Methods it writes:
///
/// - `Input::from_json_text(text: &str) -> Result<Input, Error>`: reads JSON text as the
///   struct, with its rules, as a request's body is: `CreateOrder::from_json_text(&payload)?`.
///   Text that is not a JSON object is a `422` `VAL0008`, a field that does not pass a `422`
///   `VAL0001` listing each one; `?` answers it.
/// - `Input::fake() -> Input`: a valid value of fake values, realistic for each field's name,
///   for tests and seeds: `CreateOrder::fake().set(|i| …)`. A field with `#[input(fake = …)]`
///   gets that value instead of a drawn one. An input with files has none. Dev and test builds
///   only.
///   Emails and URLs use the reserved domains `example.com`, `example.org` or
///   `example.net`, so a fake value never lands on a real domain. A field that needs another
///   domain, such as a company address, can be set once with `#[input(fake = …)]` or per test
///   with `.set(|i| …)`.
/// - `Input::set(self, set: impl FnOnce(&mut Input)) -> Input`: sets fields over the values of
///   `fake()`: `.set(|i| i.quantity = 3)`. Dev and test builds only.
/// - `Input::apply_to(&self, row: &mut Model)`: with `#[input(model = Order)]` and `Patch`
///   fields, sets each `Patch` field the client sent on the field of the same name of `row`,
///   inside a locked row's update: `order.update(db, |o| input.apply_to(o))`.
#[doc(alias(
    "validation",
    "validate",
    "deserialize",
    "form",
    "request",
    "float",
    "decimal",
    "parse_json",
    "from_json",
    "from_json_text",
    "json_text",
    "partial_update",
    "apply_patch"
))]
#[proc_macro_derive(Input, attributes(input))]
pub fn derive_input(item: TokenStream) -> TokenStream {
    derive(item, input::expand)
}

/// `#[derive(Output)]`: the struct is sent as JSON when a handler returns it, each field under
/// its Rust name.
///
/// Its fields are `String`, `bool`, integers (`u32`, `i64`, `usize`…), `f64`, `Option<T>`
/// (written `null`), `Vec` of them, and other structs that derive `Output`.
///
/// `#[output(from = Product)]` on the struct writes `From<Product>`: `product.into()` copies
/// the fields of the same name. A field that is not one of the model's is computed from the
/// row: `#[output(from = |product| product.photo.is_some())] has_photo: bool`. A count over a
/// `HasMany` is one too, `#[output(from = |order| order.lines.loaded().len() as u64)]`: a
/// display value, cut by the `.limit(n)` that loaded the relation.
///
/// A value the row does not hold, such as the exact count from a grouped query, is
/// `#[output(given)]`: no `From`, the view is built by `View::from(row, value)`, the values in
/// declaration order. A field only one route has goes in a view of its own.
///
/// A relation the query loaded becomes its view: `shop: ShopView` from `BelongsTo<Shop>`,
/// `lines: Vec<LineView>` from `HasMany<Line>`, `Option<ShopView>` from `Option<BelongsTo<Shop>>`,
/// with no conversion by hand. Load it with the row, `.with(|o| o.lines.limit(20))`: a relation
/// not loaded panics (`DB0032`). The lines of an order owned through it (`owned_through = order`)
/// need no scope of their own:
///
/// ```ignore
/// #[derive(Model)] #[model(owned_by = User)]
/// pub struct Order { pub id: OrderId, pub user: BelongsTo<User>, pub lines: HasMany<Line>, … }
///
/// #[derive(Model)] #[model(owned_through = order)]
/// pub struct Line { pub id: LineId, pub order: BelongsTo<Order>, pub quantity: u32 }
///
/// #[derive(Output)] #[output(from = Line)]
/// pub struct LineView { pub id: LineId, pub quantity: u32 }
///
/// #[derive(Output)] #[output(from = Order)]
/// pub struct OrderView { pub id: OrderId, pub lines: Vec<LineView> }
///
/// Order::owned_by(&user).get(db, id)
///     .with(|o| o.lines.order_by(|l| l.quantity.desc()).limit(50)).await?.into()
/// ```
#[doc(alias(
    "response",
    "serialize",
    "dto",
    "json",
    "float",
    "decimal",
    "count_lines",
    "count_children",
    "hasmany_count",
    "has_many_count",
    "line_count",
    "total_quantity",
    "given",
    "placeholder",
    "hasmany_view",
    "list_of_views",
    "nested_output"
))]
#[proc_macro_derive(Output, attributes(output))]
pub fn derive_output(item: TokenStream) -> TokenStream {
    derive(item, output::expand)
}

/// `#[derive(Settings)]`: a struct whose fields are settings of the app, in a section of
/// `balise.toml`. The struct is read as a parameter of a handler, a guard, a task or a startup
/// function: `cron: Cron`.
///
/// ```ignore
/// #[derive(Settings)]
/// #[settings(section = "cron")]
/// pub struct Cron {
///     /// The bearer token the scheduler sends.
///     pub token: Secret,
///     /// Where the rendering service is.
///     pub render_url: String,
///     #[setting(default = "30s")]
///     pub render_timeout: Duration,
///     pub notify: Option<String>,
/// }
/// ```
///
/// A field is a `String`, a `Secret`, a `bool`, a whole number, an `f64` or a `Duration`. A field
/// with no default that is not an `Option` is required: the app does not start without a value
/// (`CFG0014`), and a `Secret` is only required in production (`CFG0015`). The value is in
/// `balise.toml` (`[cron] render_url = "…"`, or `[env.prod.cron]`), or in the variable
/// `BALISE_CRON_RENDER_URL`; a `Secret` only in its variable, or the file of `BALISE_CRON_TOKEN_FILE`.
/// The derive writes `Clone` and `Debug`: do not derive them. `balise config check` lists every
/// setting. A test changes one for itself: `app.setting("cron.token", "s3cret")`.
#[doc(alias(
    "config",
    "configuration",
    "env",
    "environment_variable",
    "secret",
    "setting",
    "var"
))]
#[proc_macro_derive(Settings, attributes(settings, setting))]
pub fn derive_settings(item: TokenStream) -> TokenStream {
    derive(item, settings::expand)
}

/// `#[balise::command]`: a command of the app's binary, run by hand or by a script:
/// `./app import-prices prices.csv` in production, `balise run import-prices prices.csv` in
/// dev. Its name is the function's, in kebab-case, and its doc comment is its description,
/// required. Its first parameter is its arguments, a struct that derives `CommandArgs` (a unit
/// struct when it takes none); then services, as a task's, and `Console` for its output and
/// its questions.
///
/// ```ignore
/// #[derive(CommandArgs)]
/// struct ImportPrices {
///     /// The CSV file to read.
///     file: String,
///     /// Check the file, write nothing.
///     dry_run: bool,
/// }
///
/// /// Imports the prices of a CSV file.
/// #[balise::command]
/// async fn import_prices(args: ImportPrices, db: Db, console: Console) -> Result<()> { … }
/// ```
///
/// Its writes commit together when it returns `Ok`, and `db.commit()` commits between
/// batches; an error or a panic rolls them back, and the command exits with `1`. A name Balise
/// takes is `CMP0070`.
#[doc(alias("management_command", "artisan", "rake", "cli", "script"))]
#[proc_macro_attribute]
pub fn command(attr: TokenStream, item: TokenStream) -> TokenStream {
    command::expand(attr.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// `#[derive(CommandArgs)]`: the arguments of a command, `#[balise::command]`. The doc comment
/// of a field is its help.
///
/// | field | written |
/// |---|---|
/// | `file: T` | `<file>`, by itself, in the order declared |
/// | `limit: Option<T>` | `--limit 10` or `--limit=10` |
/// | `dry_run: bool` | `--dry-run` |
/// | `tag: Vec<T>` | `--tag a --tag b`, possibly none |
///
/// `T` is text, an integer, a float, a date, a time, an enum that derives `Enum` or an
/// `Id<Model>`. After `--`, every word is a value.
#[doc(alias("argument", "option", "flag", "clap"))]
#[proc_macro_derive(CommandArgs)]
pub fn command_args(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as syn::DeriveInput);
    command_args::expand(input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// `#[derive(Enum)]`: an enum without data, read and written as text: each variant is its
/// name in snake_case, so `OrderStatus::InProgress` is `"in_progress"` in JSON, a query
/// string, a path and logs.
///
/// ```ignore
/// #[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
/// pub enum OrderStatus {
///     Pending,
///     InProgress,
///     Cancelled,
/// }
/// ```
///
/// A field of an `Input` or an `Output`, and a `Path` parameter. A value that is not one of
/// its variants is answered `422` in an `Input`, listing the accepted ones, and `404` in a
/// path. `Display` writes it as text: `status.to_string()` is `"in_progress"`.
#[doc(alias("enumeration", "choice", "status", "variant"))]
#[proc_macro_derive(Enum)]
pub fn derive_enum(item: TokenStream) -> TokenStream {
    derive(item, enums::expand)
}

/// `#[derive(Model)]`: a struct stored in a table of the database, `orders` for `Order`. It
/// writes `OrderId`, the type of its id, which is its first field. With the `orm` module:
/// `features = ["postgres"]` (or `"sqlite"`) on `balise` in `Cargo.toml`, and `engine` in the
/// `[database]` table of `balise.toml`.
///
/// ```ignore
/// #[derive(Model)]
/// #[model(owned_by = User)]
/// pub struct Order {
///     pub id: OrderId,
///     pub user: BelongsTo<User>,
///     pub status: OrderStatus,
///     pub quantity: u32,
///     pub note: Option<String>,
///     pub created_at: DateTime,
///     pub updated_at: DateTime,
/// }
/// ```
///
/// Each field is a column of one SQL type for the project's engine: `balise schema` shows
/// them. `Option<T>` is a nullable column; `BelongsTo<Shop>` a column `shop_id` with a
/// foreign key; `created_at` and `updated_at` are filled in by Balise. Its ids read
/// `order_01jb8xk3m2f7q9t0v5n6c4d2ha`.
///
/// A public model reads its rows with `Shop::get(db, id)` (missing: `404`),
/// `Shop::get_many(db, ids)` and `Shop::query()`. A model owned by its users says whose rows
/// first, `Order::owned_by(owner)` or `Order::all_owners(reason)`, then reads them the same
/// way. A query is filtered and ordered with closures over the model's columns:
///
/// ```ignore
/// let orders = Order::owned_by(owner)
///     .query()
///     .filter(|o| o.status.eq(OrderStatus::Paid).and(o.quantity.gt(3)))
///     .order_by(|o| o.created_at.desc())
///     .page(db, page)
///     .await?;
/// ```
///
/// A query ends with `.page(db, page)`, `.one(db)` (missing: `404`), `.first(db)` (an
/// `Option`), `.count(db)`, `.exists(db)`, or `.all(db)` after `.limit(n)` or
/// `.unbounded(reason)`.
///
/// Relations: `shop: BelongsTo<Shop>` holds the id (`order.shop.id()`), and `orders:
/// HasMany<Order>` on `Shop`, without a column, is its other side. They load with the rows,
/// one query each: `.with(|o| o.shop)` on a query or a `get`, then `order.shop.loaded()`;
/// `.with(|s| s.orders.limit(20))` for a `HasMany`, bounded like a query.
///
/// On the struct: `#[model(table = "…")]` and `#[model(prefix = "…")]` when its name does not
/// give them, and who owns its rows: `owned_by = User`, `owned_through = <field>` or `public`.
/// `public` is about the ORM only: rows are read directly (`Shop::get(db, id)`,
/// `Shop::query()`) without `.owned_by(…)`; it exposes nothing over HTTP, where the route and
/// its guards still decide who calls it. A model may declare none of the three, which is the
/// same as `public`, except when it has a `BelongsTo<User>` field (`CMP0029`).
/// `owned_through = order` is for a row whose parent is owned (`order: BelongsTo<Order>`): it
/// has its parent's owner, and `OrderLine::owned_by(&user)` reads it. Loading a relation to
/// an owned model says whose rows: `.with(|s| s.orders.owned_by(&user).limit(20))`, to one
/// row `.with(|r| r.order.owned_by(&user))` (`CMP0039`).
/// On a field: `#[field(column = "…")]`; on a `BelongsTo`, `#[field(on_delete = restrict |
/// cascade | set_null)]` says what happens to this row when its parent is deleted:
/// `restrict`, the default, refuses to delete a parent that still has such rows, answered
/// `409` (`DB0029`, naming the child's table and field) on PostgreSQL and SQLite alike;
/// `cascade` deletes them with the parent; `set_null` empties the field, on an
/// `Option<BelongsTo<…>>`. On a `HasMany` whose model has several fields to this one,
/// `#[relation(by = field)]`. A model is never returned by a handler: its view derives
/// `Output`, with `#[output(from = Order)]`.
///
/// Options it reads:
///
/// - `#[field(column = "…")]`: the column's name, when it is not the field's.
///   Search words: column name, rename column.
/// - `#[field(min = …)]`: the lower bound of a number, a `CHECK` of the column: a write below
///   it is `422`, `DB0030`, with the field named. An input linked with
///   `#[input(model = Order)]` inherits it, refuses the value before the database and gives
///   it to the client (`rules.ts`).
///   Search words: minimum, lower bound, range.
/// - `#[field(max = …)]`: the upper bound of a number, a `CHECK` of the column: a write above
///   it is `422`, `DB0030`. A linked input and the client check it too.
///   Search words: maximum, upper bound, range.
/// - `#[field(length(min = …, max = …))]`: the characters of a text; either bound alone. A
///   `CHECK` of the column (the size of a `varchar` on PostgreSQL for `max`), `422`,
///   `DB0030`; the linked input and the client check it too.
///   Search words: text length, string length.
/// - `#[field(password_length(min = …, max = …))]`: on `password_hash` of the user model, the
///   characters of the password; either bound alone. No column holds the password, so no
///   `CHECK`: an input linked with `#[input(model = User)]` inherits it on its field
///   `password`, and the commands `./app user create` and `./app user password` require it
///   (`AUTH0013`).
///   Search words: password rule, password length, minimum password.
/// - `#[field(email)]`: the field is a text in the form of an email address. Checked by the app
///   only, never by the database: through a linked input, `422`, `VAL0006`; the client checks
///   it too.
///   Search words: mail address, email address.
/// - `#[field(url)]`: the field is a text in the form of a URL. Checked by the app only, as
///   `email` is: through a linked input, `422`, `VAL0006`.
///   Search words: link, web address.
/// - `#[field(refuse(ends_with("@gmail.com", "@yahoo.com"), message = "must be a work
///   address"))]`: refuses the texts that match, with its own message, which continues the
///   field's name (`contact must be a work address`). The matchers are `equals`,
///   `starts_with`, `ends_with` and `contains`, each with one or more texts, compared ignoring
///   ASCII case, so the texts are ASCII; `message` is required, and the rule can be declared again for another matcher
///   or message. A text field only. One rule in all its places: a linked input refuses the
///   value, `422`, `VAL0006` on the field with the message; the client checks it (`rules.ts`);
///   `Model::fake()` and the seed draw values it lets through; the column gets a `CHECK` on
///   PostgreSQL and SQLite, so a write that breaks it directly is `422`, `DB0030`, with the same
///   `VAL0006` field error and message as the input gives. A
///   `fake = …` that it refuses is a compile error (`CMP0046`), or `DB0050` when the factory
///   makes its first row.
///   Search words: message, own message, field error, custom message, refuse, forbidden
///   values, blacklist, domain, webmail, reserved, banned words.
/// - `#[field(unique)]`: no two rows hold the same value; for several fields,
///   `#[unique(shop, reference)]` on the model. A duplicate is `409`, `DB0027`, naming the
///   field (the owner of an owned model excepted).
///   Search words: unique key, duplicate.
/// - `#[field(default = …)]`: a Rust value of the field's type, written into the migration
///   (`DEFAULT`). The field is not in `NewOrder`: set it with `.with_<field>(…)`.
///   Search words: default value.
/// - `#[field(fake = …)]`: the value `Model::fake()` gives the field, when the generated one
///   does not meet its rules: a `check` that ties several fields together, or a rule that
///   accepts only certain values. Fake emails and URLs use the reserved domains
///   `example.com`, `example.org` or `example.net`, so a fake value never lands on a real
///   domain; a rule that accepts only other domains, such as a company address, is set with
///   `#[field(fake = …)]`. On an `Input`, the same option is `#[input(fake = …)]`.
///   Search words: factory value, fake value, faker, seed value.
/// - `#[field(on_delete = restrict | cascade | set_null)]`: on a `BelongsTo`, what happens to
///   this row when its parent is deleted; `restrict`, the default, refuses it with `409`,
///   `DB0029`.
///   Search words: delete cascade, foreign key, parent deleted.
/// - `#[field(check = "…")]`: a SQL condition on the table's columns, a `CHECK` of the column,
///   checked by the database only. A write that breaks it is `422`, `DB0030`, with the field
///   and the SQL, never a message a customer reads. A word of the expression that is no
///   column is a compile error listing them. It is never evaluated in Rust: a linked input
///   does not check it, `rules.ts` does not have it, and `Model::fake()` does not read it,
///   so a value that meets it comes from `fake = …`. A rule with its own message, a refused
///   text, is `refuse`; a bound is `min`, `max` or `length`, which the client knows.
///   Search words: regex, message, custom rule, sql condition, sql check, rules.ts.
/// - `#[field(constraint = "…")]`: the name of the `CHECK` of a column of an existing
///   database, declared with `check`, `min`, `max` or `length`.
///   Search words: constraint name, legacy database.
/// - `#[field(sql_type = "…")]`: on PostgreSQL, a type Balise does not map (`inet`, `citext`,
///   `interval`…): the field is a `String`, written and read as text.
///   Search words: postgres type, inet, citext, column type.
/// - `#[model(table = "…")]`: the table's name, when the model's name does not give it
///   (`Order` is `orders`), such as the table of an existing database. The migration and
///   every query use it.
///   Search words: table name, rename table, legacy table.
/// - `#[model(prefix = "…")]`: the prefix of the model's ids (`order_01jb8x…`), lowercase
///   letters and `_`, starting and ending with a letter; anything else is a compile error
///   (`CMP0029`). It is in the ids only, never in the database schema.
///   Search words: id prefix, prefix of ids.
/// - `#[model(owned_by = User)]`: the rows belong to a user, through a `BelongsTo<User>` field.
///   Every read says whose: `Order::owned_by(owner)`, or `Order::all_owners(reason)`; every
///   query filters on the owner's column; a unique key per owner names it, `#[unique(user,
///   reference)]`. A model with a
///   `BelongsTo<User>` field and no owner declared is `CMP0029`.
///   Search words: owner, tenant, ownership, multi-tenant, per user.
/// - `#[model(owned_through = order)]`: the rows have the owner of their parent, the model of
///   the `BelongsTo` field it names (`order: BelongsTo<Order>`): `OrderLine::owned_by(&user)`.
///   Loading a relation to an owned model says whose rows (`CMP0039`). No column of its own.
///   Search words: owner through parent, nested ownership, tenant.
/// - `#[model(public)]`: the rows have no owner: `Shop::get(db, id)` and `Shop::query()` read
///   them without `.owned_by(…)`. It is about the ORM only, nothing is exposed over HTTP.
///   With `owned_by`, everyone reads and the owner writes: `#[model(public, owned_by = User)]`.
///   Search words: public model, no owner, shared rows.
/// - `#[model(expected_rows = "250k")]`: the order of magnitude of the table's size, `"500"`,
///   `"250k"`, `"1.5M"`, `"2G"`; a text that is not a number of rows is a compile error. It
///   changes nothing in the schema: `balise check` and `balise audit --scale` read it to
///   judge queries on the table (`PERF0007`, `PERF0005`).
///   Search words: row count, table size, scale.
/// - `#[relation(by = field)]`: on a `HasMany`, the field of the other model that refers to
///   this one, when it has several to it. No column, nothing in the database.
///   Search words: which foreign key, ambiguous relation, has many by.
/// - `#[unique(a, b)]`: on the model, a `UNIQUE` index over the fields; no two rows hold the
///   same values. A duplicate is `409`, `DB0027`; a field the model does not have is a compile
///   error. For one field, `#[field(unique)]`. The key can hold for some rows only, with
///   `when(…)` as its last item: `#[unique(property, when(is_cover = true))]` is one cover
///   photo per property, any number of others. Conditions are separated by commas and all
///   must hold; each is `field = value` or `field != value`, with `true`, `false`, `None`
///   (empty: `when(deleted_at = None)`) or a variant of an enum, `Status::Archived`. It is a
///   partial `UNIQUE` index on both engines, and not a key to `upsert` on (`CMP0065`).
///   Search words: composite key, unique together, composite unique, unique constraint, multi column, partial unique, conditional unique, unique where, only one, one per, one cover, soft delete.
/// - `#[index(a, b)]`: on the model, a non-unique index over the fields, in that order, in
///   the migration. `balise fix` writes the one a query needs (`PERF0007`). It takes the same
///   `when(…)` as `#[unique]`, `#[index(created_at, when(deleted_at = None))]`, for a smaller
///   index over the rows a query reads.
///   Search words: composite index, multi column index, foreign key index, speed up query, partial index.
///
/// Methods it writes:
///
/// - `Model::fake() -> Fake<Model>`: a factory, a valid row of fake values, realistic for each
///   field's name, written by `.create(db)`, which creates the rows it refers to:
///   `Order::fake().set(|o| o.quantity = 3).create(db).await?`. `.set`, `.owned_by(&user)`,
///   `.create(db)` and `.create_many(db, n)` are those of `test::Fake`. Dev and test builds
///   only.
///   Emails and URLs use the reserved domains `example.com`, `example.org` or
///   `example.net`, so a fake value never lands on a real domain. A rule that accepts only
///   other domains, such as a company address, is set with `#[field(fake = …)]`.
/// - `NewModel::with_field(value) -> ModelInsert`: for each field with a default, sets it on a
///   new row, for `Order::create`: `NewOrder { … }.with_status(…)`; named after the field,
///   `with_<field>`.
#[doc(alias(
    "entity",
    "table",
    "schema",
    "orm",
    "record",
    "activerecord",
    "fromrow",
    "owned_through",
    "owned_by",
    "ownership",
    "factory",
    "faker",
    "fixture",
    "factory_bot"
))]
#[proc_macro_derive(Model, attributes(model, field, relation, unique, index))]
pub fn derive_model(item: TokenStream) -> TokenStream {
    derive(item, model::expand)
}

/// `#[derive(Row)]`: a struct that `db.sql` reads the rows of raw SQL into, each field from
/// the column of its name, with the `orm` module.
///
/// ```ignore
/// #[derive(Row)]
/// struct ShopStats {
///     shop_id: ShopId,
///     revenue: i64,
/// }
///
/// let stats: Vec<ShopStats> = db
///     .sql("SELECT shop_id, SUM(total)::bigint AS revenue FROM orders GROUP BY shop_id", ())
///     .await?;
/// ```
#[doc(alias("FromRow", "QueryableByName", "sql_row"))]
#[proc_macro_derive(Row)]
pub fn derive_row(item: TokenStream) -> TokenStream {
    derive(item, row::expand)
}

/// `#[derive(AppError)]`: an application's errors, each variant with its status, code,
/// message and fix. `?` converts them into `balise::Error`.
///
/// ```ignore
/// #[derive(AppError)]
/// pub enum ProductError {
///     /// The product was never created, or the id is wrong.
///     #[error(
///         status = 404,
///         code = "PRD0001",
///         message = "Product {id} does not exist",
///         fix = "List the products with `GET /products`."
///     )]
///     NotFound { id: u32 },
/// }
/// ```
///
/// The status is a `4xx`. The code is the application's prefix and four digits, unique in the
/// application. The message and the fix name the variant's fields as `{id}`. The doc comment
/// of a variant is its explanation, shown by `balise explain PRD0001`.
#[doc(alias("errors", "exception"))]
#[proc_macro_derive(AppError, attributes(error))]
pub fn derive_app_error(item: TokenStream) -> TokenStream {
    derive(item, app_error::expand)
}

/// `#[auth::user]`: the app's user model, above `#[derive(Model)]`. It checks the fields
/// sign-in needs (`email` or `username`, declared unique, `password_hash`, and
/// `confirmed_at` by email), gives the model `User::authenticate(db, identifier, password)`,
/// and writes `CurrentUser` next to it, the handler parameter of the signed-in user.
///
/// ```ignore
/// #[auth::user]
/// #[derive(Model)]
/// #[model(public)]
/// pub struct User {
///     pub id: UserId,
///     #[field(unique, length(min = 3, max = 32))]
///     pub username: String,
///     pub password_hash: String,
///     pub created_at: DateTime,
///     pub updated_at: DateTime,
/// }
/// ```
///
/// Methods it writes:
///
/// - `User::authenticate(db: Db, identifier: &str, password: &str) -> Result<User, Error>`:
///   the user whose email or username and password are right, for a sign-in route.
/// - `User::link(&self, db: Db, purpose: Purpose) -> Result<Option<String>, Error>`: by email,
///   a link to send in a mail, `{app.url}/confirm-email?token=…` or `/reset-password?token=…`,
///   which works once, until `auth.confirm_ttl` or `auth.reset_ttl`. The links sent before for
///   this purpose stop working. None after 3 links of this purpose in an hour.
/// - `User::redeem(db: Db, purpose: Purpose, token: &str) -> Result<Locked<User>, Error>`: by
///   email, the user a link was sent to, locked for an update, once: its token is spent.
///   `400` (`AUTH0005`) for a link expired, spent, or replaced by a newer one.
#[doc(alias("user", "account", "login", "sign_in", "authenticate"))]
#[proc_macro_attribute]
pub fn auth_user(attr: TokenStream, item: TokenStream) -> TokenStream {
    attribute(attr, item, auth::expand)
}

/// `#[balise::guard]`: an `async fn` of a module of routes, run before every route and
/// channel of the module and of the modules under it, as if each handler took its
/// parameters; its error refuses the request before the handler runs. It takes services
/// only, and returns `Result<()>`.
///
/// ```ignore
/// // src/admin/mod.rs
/// #[balise::guard]
/// async fn admins_only(user: CurrentUser, db: Db) -> Result<()> {
///     match User::get(db, user.id).await?.admin {
///         true => Ok(()),
///         false => Err(AdminError::NotAdmin.into()),
///     }
/// }
/// ```
///
/// A role, such as staff or admin, is a field of the user, set in the dev dataset for the
/// user who signs in there, and checked by the guard of the routes it opens.
#[doc(alias(
    "middleware",
    "before",
    "filter",
    "require",
    "authorize",
    "policy",
    "role",
    "admin",
    "staff",
    "permission"
))]
#[proc_macro_attribute]
pub fn guard(attr: TokenStream, item: TokenStream) -> TokenStream {
    attribute(attr, item, guard::expand)
}

/// `#[balise::startup]`: an `async fn` the app runs when it starts, after the migrations and
/// the states, before its first request. Its parameters are services, as a task's; it
/// returns `Result<()>`, and an error stops the app (`RUN0013`). It runs on every start, in
/// every instance:
///
/// ```ignore
/// #[balise::startup]
/// async fn resume(db: Db) -> Result<()> {
///     for job in Job::all_owners("system").filter(|j| j.status.is_in([Running, Pending])).list(db).await? {
///         let id = job.id;
///         balise::spawn(async move |db: Db| run(db, id).await);
///     }
///     Ok(())
/// }
/// ```
#[doc(alias(
    "boot",
    "on_start",
    "init",
    "initialize",
    "resume",
    "recover",
    "restart",
    "hook"
))]
#[proc_macro_attribute]
pub fn startup(attr: TokenStream, item: TokenStream) -> TokenStream {
    attribute(attr, item, startup::expand)
}

/// `#[balise::job]`: an `async fn` the app queues in its database and runs in the
/// background, again if it fails, even after a restart. Its first parameter is the payload,
/// a struct that derives `JobArgs`; the parameters after it are services, as a task's. It
/// returns `Result<()>`: an error, a panic or a time out rolls back its writes and runs it
/// again later (`JOB0001`), until its attempts are used (`JOB0003`).
///
/// ```ignore
/// #[derive(JobArgs)]
/// struct ReadListing { listing: Id<Listing> }
///
/// #[balise::job(attempts = 6, backoff = "30s", timeout = "2m")] // all optional
/// async fn read_listing(args: ReadListing, db: Db, http: Http, jobs: Jobs) -> Result<()> {
///     let listing = Listing::get(db, args.listing).await?;
///     let prices = http.get(&listing.source_url).json::<Prices>().await?; // an Err runs it again
///     listing.set_prices(db, prices).await?;
///     jobs.enqueue(EnrichListing { listing: args.listing }).await?; // durable, with this commit
///     Ok(())
/// }
/// ```
///
/// Queue it with `jobs.enqueue(ReadListing { … })`, `enqueue_in` or `enqueue_at`, from a
/// handler or another job: the row is written in that transaction, so a request that fails
/// queues nothing. A job is stored under the module path of its function, and one payload
/// type has one job. What it writes to the app's database is done once; what it does to an
/// outside service may be done twice, so make it safe to repeat.
///
/// Add `concurrency` and `rate` (`#[balise::job(concurrency = 1, rate = "10/m")]`) to limit
/// runs of this job across all instances: `concurrency` (1 to 100) caps how many runs execute
/// at once, and `rate` (`"<count>/<period>"`, count 1 to 10,000, period a bare unit `s`/`m`/
/// `min`/`h`/`d` or any duration such as `"10/30s"` or `"1/500ms"`) caps how many runs start
/// in any rolling period. Blocked runs wait in the queue without using attempts and without
/// blocking other jobs.
///
/// Add `unique` (`#[balise::job(unique)]`) to skip queueing when an equal payload of the same
/// job is already pending (queued, waiting for its time, waiting for a retry, or running):
/// `enqueue*` returns the pending job's id without adding a row. Because uniqueness holds
/// while the job runs, a request queued during a run is dropped, so the running attempt may
/// have read older data. Once the run finishes, is cancelled, or is given up, the same payload
/// can be queued again.
///
/// A job that runs by itself has `schedule`, a cron expression of five fields, read when the
/// app compiles, in the time zone of the `jobs.timezone` setting (`UTC` by default). It takes
/// no payload, only services; it runs once per period whatever the number of instances, and
/// the runs missed while the app was down are made up for by one. Combining `schedule` with
/// `unique` skips a tick while a previous run is still pending or running. A test calls its
/// function.
///
/// ```ignore
/// #[balise::job(schedule = "0 3 * * *")] // every day at 03:00; `*/15 * * * *`, `30 8 * * mon-fri`
/// async fn refresh_all(db: Db, jobs: Jobs) -> Result<()> {
///     for id in Listing::stale_ids(db).limit(500).all().await? {
///         jobs.enqueue(ReadListing { listing: id }).await?;
///     }
///     Ok(())
/// }
/// ```
#[doc(alias(
    "cron",
    "schedule",
    "periodic",
    "recurring",
    "beat",
    "queue",
    "retry",
    "worker",
    "delay",
    "background",
    "sidekiq",
    "celery",
    "durable",
    "enqueue",
    "dead letter",
    "unique",
    "deduplicate",
    "dedup",
    "idempotent",
    "concurrency",
    "rate",
    "rate limit",
    "throttle",
    "limit"
))]
#[proc_macro_attribute]
pub fn job(attr: TokenStream, item: TokenStream) -> TokenStream {
    attribute(attr, item, job::expand)
}

/// `#[derive(JobArgs)]`: the payload of a job, a struct with named fields (or a unit struct
/// when the job needs nothing) of text, numbers, booleans, dates, ids, enums, `Option` and
/// lists of them. Written as JSON in the queue and read when the job runs, possibly after a
/// deploy: add a field as an `Option` to keep queued payloads readable.
#[doc(alias("payload", "arguments", "serialize"))]
#[proc_macro_derive(JobArgs)]
pub fn derive_job_args(item: TokenStream) -> TokenStream {
    derive(item, job_args::expand)
}

/// `#[balise::state]`: a function that creates one value of shared state at startup, read
/// with `State<T>` by handlers and tasks.
#[doc(alias("singleton", "global", "startup"))]
#[proc_macro_attribute]
pub fn state(attr: TokenStream, item: TokenStream) -> TokenStream {
    attribute(attr, item, state::expand)
}

/// `#[balise::test]`: an `async` test. With `db: Db`, it has a database of its own, with the
/// schema of the project's migrations and no rows, dropped when it ends; with `app: TestApp`,
/// it calls the app's routes, on that database. Its fake values are drawn from a seed,
/// printed when it fails.
///
/// ```ignore
/// #[balise::test]
/// async fn cancels_an_order(db: Db) -> Result<()> {
///     let order = Order::fake().create(db).await?;
///     …
///     Ok(())
/// }
/// ```
#[doc(alias("tokio::test", "async_test", "integration_test", "fixture"))]
#[proc_macro_attribute]
pub fn test(attr: TokenStream, item: TokenStream) -> TokenStream {
    attribute(attr, item, test::expand)
}

/// `#[balise::seed]`: a dataset of the dev database, in `src/seeds/`, written with the
/// factories; `balise seed <name>` empties the database and loads it, and `balise dev` loads
/// `dev` in a new database.
///
/// ```ignore
/// #[balise::seed]
/// async fn dev(db: Db) -> Result<()> {
///     Order::fake().create_many(db, 20).await?;
///     Ok(())
/// }
/// ```
#[doc(alias("seeds", "fixtures", "dataset", "sample_data"))]
#[proc_macro_attribute]
pub fn seed(attr: TokenStream, item: TokenStream) -> TokenStream {
    attribute(attr, item, test::seed)
}

/// An attribute's expansion; on an error, the item is kept, so that the only error shown is
/// ours.
fn attribute(
    attr: TokenStream,
    item: TokenStream,
    expand: fn(
        proc_macro2::TokenStream,
        proc_macro2::TokenStream,
    ) -> syn::Result<proc_macro2::TokenStream>,
) -> TokenStream {
    let item = proc_macro2::TokenStream::from(item);
    match expand(attr.into(), item.clone()) {
        Ok(tokens) => tokens.into(),
        Err(error) => {
            let error = error.to_compile_error();
            quote::quote!(#error #item).into()
        }
    }
}

/// Embeds the project's files and starts the app. Called by `balise::run!()`.
#[doc(hidden)]
#[proc_macro]
pub fn __run(input: TokenStream) -> TokenStream {
    let input = proc_macro2::TokenStream::from(input);
    let result = match input.is_empty() {
        true => run::expand(),
        false => Err(syn::Error::new_spanned(
            input,
            "`balise::run!()` takes no arguments",
        )),
    };
    result.unwrap_or_else(syn::Error::into_compile_error).into()
}

fn derive(
    item: TokenStream,
    expand: fn(syn::DeriveInput) -> syn::Result<proc_macro2::TokenStream>,
) -> TokenStream {
    syn::parse(item)
        .and_then(expand)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// A compile error with the code's message, fix and how to learn more.
fn error(
    span: Span,
    code: &ErrorCode,
    message_args: &[(&str, &str)],
    fix_args: &[(&str, &str)],
) -> syn::Error {
    syn::Error::new(span, code.report(message_args, fix_args))
}
