//! Procedural macros: route attributes and derives.
//!
//! The generated code only names items of `::balise::__private`, so that the facade stays the
//! single dependency of a project. Every error is a registered `CMP` code, with its fix.

use balise_core::error_codes::ErrorCode;
use proc_macro::TokenStream;
use proc_macro2::Span;

mod app_error;
mod auth;
mod enums;
mod guard;
mod input;
mod model;
mod output;
mod route;
mod row;
mod run;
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

/// `#[get("/orders/{id}")]`: a handler for `GET` requests on this path.
#[doc(alias("route", "endpoint", "handler"))]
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
/// - `one_of("a", "b")`: the values a text may take;
/// - `default = …`: the value when the field is absent;
/// - `secret`: the value is never repeated in messages;
/// - on a `File` field: `max_size = "2MB"`, `types("image/png", "image/jpeg")`, and
///   `max_count = …` on a `Vec<File>`. The route's body limit and timeout grow by the files'
///   sizes on their own: `budgets.toml` needs nothing for them.
///
/// Its fields are `String`, `bool`, integers (`u32`, `i64`, `usize`…), `f64`, and `Vec` of
/// them; in a body, `File` and `Vec<File>` too. `Option<T>` makes a field optional;
/// `Patch<T>` tells an absent field from `null`; `Map<T>` is an object of any keys,
/// `{"USD": 1.08}`. A field the struct does not declare is an error, unless the struct has
/// `#[input(allow_unknown_fields)]`.
///
/// JSON kept as text is read with the same rules by `from_json_text`, which the derive gives
/// the struct: `CreateOrder::from_json_text(&payload)?` (`422`, `VAL0008` when it is not a
/// JSON object). The JSON another service answers is read by `http.get(url).json::<T>()`,
/// without the rules.
///
/// Methods it writes:
///
/// - `Input::from_json_text(text: &str) -> Result<Input, Error>`: reads JSON text as the
///   struct, with its rules, as a request's body is: `CreateOrder::from_json_text(&payload)?`.
///   Text that is not a JSON object is a `422` `VAL0008`, a field that does not pass a `422`
///   `VAL0001` listing each one; `?` answers it.
/// - `Input::fake() -> Input`: a valid value of fake values, realistic for each field's name,
///   for tests and seeds: `CreateOrder::fake().set(|i| …)`. An input with files has none. Dev
///   and test builds only.
///   Emails and URLs use the reserved domains `example.com`, `example.org` or
///   `example.net`, so a fake value never lands on a real domain. A rule that accepts only
///   other domains, such as a company address, is set with `#[field(fake = …)]`.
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
/// row: `#[output(from = |product| product.photo.is_some())] has_photo: bool`.
#[doc(alias("response", "serialize", "dto", "json", "float", "decimal"))]
#[proc_macro_derive(Output, attributes(output))]
pub fn derive_output(item: TokenStream) -> TokenStream {
    derive(item, output::expand)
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
