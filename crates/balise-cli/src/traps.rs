//! The hallucination traps: names agents bring from other frameworks, and what to write in
//! Balise instead. `balise check` rewrites the compiler's error on one of them, and
//! `balise search` answers with it.
//!
//! A trap says what kind of name it is, read from the compiler's message: `info` is a trap as
//! a macro (`info!`), never as a variable of the project.

/// What the compiler could not find.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A crate or a module: `tracing`, `web`.
    Crate,
    /// A type, a trait, or a tuple struct used as a function: `Json`, `Json(x)`.
    Type,
    Derive,
    Attribute,
    Macro,
    Method,
    Field,
}

impl Kind {
    /// What the compiler could not find, from its message; `None` for any other message.
    pub fn of(message: &str) -> Option<Kind> {
        const KINDS: &[(&str, Kind)] = &[
            ("cannot find derive macro", Kind::Derive),
            ("cannot find attribute", Kind::Attribute),
            ("cannot find macro", Kind::Macro),
            ("cannot find module or crate", Kind::Crate),
            ("unresolved import", Kind::Crate),
            ("cannot find type", Kind::Type),
            ("cannot find trait", Kind::Type),
            ("cannot find struct", Kind::Type),
            ("cannot find function, tuple struct", Kind::Type),
            ("failed to resolve: use of undeclared type", Kind::Type),
            ("failed to resolve", Kind::Crate),
            ("no method named", Kind::Method),
            ("no function or associated item named", Kind::Method),
            ("no field", Kind::Field),
        ];
        KINDS
            .iter()
            .find(|(start, _)| message.starts_with(start))
            .map(|(_, kind)| *kind)
    }

    /// `name` as code writes it: `info!`, `#[validate]`, `into_inner()`.
    pub fn written(self, name: &str) -> String {
        match self {
            Kind::Derive => format!("#[derive({name})]"),
            Kind::Attribute => format!("#[{name}]"),
            Kind::Macro => format!("{name}!"),
            Kind::Method => format!("{name}()"),
            Kind::Field => format!(".{name}"),
            Kind::Crate | Kind::Type => name.to_string(),
        }
    }
}

/// A name from another framework, and what to write in Balise instead.
pub struct Trap {
    pub name: &'static str,
    /// What it is a trap as: `Serialize` as a type and as a derive.
    pub kinds: &'static [Kind],
    pub origin: &'static str,
    pub instead: &'static str,
}

impl Trap {
    /// As code writes it, for its first kind.
    pub fn written(&self) -> String {
        self.kinds[0].written(self.name)
    }

    pub fn to_value(&self) -> balise_core::json::Value {
        use balise_core::json::Value;
        Value::Object(vec![
            ("instead".into(), Value::Text(self.instead.into())),
            ("name".into(), Value::Text(self.written())),
            ("origin".into(), Value::Text(self.origin.into())),
        ])
    }
}

const fn trap(
    name: &'static str,
    kinds: &'static [Kind],
    origin: &'static str,
    instead: &'static str,
) -> Trap {
    Trap {
        name,
        kinds,
        origin,
        instead,
    }
}

use Kind::{Attribute, Crate, Derive, Field, Macro, Method, Type};

const ROUTES: &str = "Use `balise::prelude::*`: a route is an `async fn` with `#[get(\"/path\")]`, `#[post(\"/path\")]`…, found on its own once its module is declared in `main.rs`; nothing is registered.";
const ROUTE_ATTRIBUTE: &str = "One attribute per method, on an `async fn`: `#[get(\"/orders/{id}\")]`, `#[post(…)]`, `#[put(…)]`, `#[patch(…)]` or `#[delete(…)]`.";
const MAIN: &str = "`main.rs` declares one module per resource, then calls `balise::run!()`, which starts the runtime and the server.";
const RESPONSES: &str = "Return a struct that derives `Output`, a `Vec` of them, `Created<T>`, `NoContent` or `Redirect`, or a `Result` of one of these: the status comes from the type, an error's from its `#[derive(AppError)]` declaration.";
const JSON: &str = "Take a request's body as `Body<T>`, where `T` derives `Input`; return a struct that derives `Output`. Balise reads and writes the JSON. `Json<T>` is a field of a model stored as a JSON document.";
const REQUEST: &str = "A handler reads a request through its typed parameters: `Path<T>`, `Query<T>`, `Body<T>`, `RequestId`, `headers: Headers`, `page: PageParams`.";
const FORM: &str = "A form or an upload is a `Body<T>` whose `T` derives `Input`; a file is a `File` field, read from `multipart/form-data`.";
const UNWRAPPED: &str = "Balise gives `Path<T>`, `Query<T>` and `Body<T>` unwrapped: write `id: Path<u32>` and use `id` itself, without `.0`, `.into_inner()` or a `Path(id)` pattern.";
const STATE: &str = "Shared state is a `#[balise::state]` function, read by a handler with `State<T>`; when it changes, return `Shared<T>` and read it with `State<Shared<T>>`.";
const SERDE: &str = "Derive `Input` for what a request sends or another service answers, and `Output` for what a response returns: Balise reads and writes the JSON. JSON whose shape you don't declare is a `JsonValue`.";
const SERDE_ATTRIBUTE: &str = "Fields are read and written under their Rust name. On a field of an `Input`, `#[input(rename = \"…\")]` reads it from another key and `#[input(default = …)]` gives its default; `Output` has no `rename`.";
const VALIDATION: &str = "Declare rules on the fields of an `Input`: `#[input(min = 1, max = 100)]`, `#[input(length(max = 500))]`, `#[input(email)]`, `#[input(one_of(\"a\", \"b\"))]`, and a refused text with its own message, `#[input(refuse(ends_with(\"@gmail.com\"), message = \"must be a work address\"))]`. Balise checks them before the handler runs, and answers `422` with every field in error.";
const ERRORS: &str = "Declare errors as an enum that derives `AppError`, each variant with `#[error(status = 409, code = \"ORD0001\", message = \"…\", fix = \"…\")]`; return `Result<T>`, and `?` converts any error.";
const HTTP_CLIENT: &str = "Call another service with `Http`, a handler parameter, `http: Http`: `http.get(url).bearer(&key).json::<T>().await?`, where `T` derives `Input`; a service that fails is a `502` with a `UPS` code. `.bytes()` reads a file (`.max_size(n)` for a large one) and `StoredFile::from_bytes(folder, &bytes, types)` keeps it, in a task too. In a test, `app.fake_http(url)` says what it answers, `.query(name, value)` for one parameter's answer, `.once()` for the next call only, `.bytes(content_type, &bytes)` for a file; a task a request spawns is done when `send()` returns.";
const LOGS: &str = "Log with `balise::log::info!(order_id = id, \"Order {id} paid\")`, and `debug!`, `warn!`, `error!`: fields first, then the message. Each line carries the request's ID and handler.";
const CONFIG: &str = "Balise reads `balise.toml` and the `BALISE_…` variables itself: `balise explain config` lists every setting.";
const MODELS: &str = "A table is a struct that derives `Model`, with the `orm` module: `#[derive(Model)] pub struct Order { pub id: OrderId, … }`. Balise writes its SQL for the project's engine: `balise schema` shows it.";
const QUERIES: &str = "Read rows through the model: `Shop::get(db, id)` (missing: `404`), or `Shop::query().filter(|s| s.name.eq(name))` then `.page(db, page)`, `.one(db)`, `.first(db)` (an `Option`), `.limit(n).all(db)`; on a model owned by its users, start with `Order::owned_by(owner)`. Raw SQL with `db.sql::<T>(sql, params)` and `#[derive(Row)]`.";
const MAYBE_MISSING: &str = "A row that may be gone is read with `Shop::query().filter(|s| s.id.eq(id)).first(db)`, an `Option`; other errors stay errors.";
const WRITES: &str = "Write rows through the model: `Order::create(db, NewOrder { … })` inserts one; a row read with `.for_update()` is written with `order.update(db, |o| o.quantity = 2)` or `order.delete(db)`; bulk writes go through a query: `.filter(…).update(db, |o| o.stock.decrement(1))`. A request's writes commit together when its handler returns `Ok`.";
const MIGRATIONS: &str = "Migrations are written by Balise from the models, never by hand: `balise dev` writes the draft migration after each build and applies it; `balise migrate` outside it, `balise migrate freeze` once the change works.";
const IDS: &str = "A model's id is the type `#[derive(Model)]` declares with it, `OrderId` for `Order`: a UUIDv7 written `order_01jb…`. A field to another model's row is `BelongsTo<Shop>`.";
const DATES: &str = "Use `DateTime`, an instant in UTC (`DateTime::now()`), and `Date`, a day of the calendar: both in the prelude, written in ISO 8601.";
const DURATIONS: &str = "A `Duration` is `std::time::Duration`, in the prelude: `Duration::from_hours(2)`, `Duration::from_mins(30)`, `Duration::from_secs(10)`; `DateTime::days_ago(7)` is seven days before now, `DateTime::days_from_now(7)` seven days after, and `DateTime::now() - Duration::from_hours(2)` any instant before.";
const FILES_SERVED: &str = "A handler returns a stored file as `Result<StoredFile>`, read from a `StoredFile` field of its model: Balise streams it from `storage.dir` with the type it was stored as, and the browser may keep it. Never read `storage.dir` or store the bytes in a column.";
const PLACES: &str = "A place is a `Point` (`Point::lat_lon(48.85, 2.35)?`), an area a `Polygon` (`Polygon::from_geojson(&text)?`, one or several parts): fields of a model on PostgreSQL with PostGIS, read and written as GeoJSON; queries filter with `s.location.within(here, 1_000.0)`, `s.location.inside(&zone)`, `p.outline.intersects(&zone)` and read the distance with `.with_distance(…)`. No geometry crate. The dev database needs the PostGIS image (`DB0051`): `balise add postgis` switches it, checks it and puts everything back if a step fails.";
const ENUMS: &str = "An enum without data derives `Enum`: each variant is written as its name in snake_case, in JSON, a query string, a path and the database.";

/// Names agents bring from other frameworks. Built from what agents write; each `instead`
/// names only what exists in Balise, which a test checks.
pub const TRAPS: &[Trap] = &[
    trap("axum", &[Crate], "Axum", ROUTES),
    trap("actix_web", &[Crate], "Actix Web", ROUTES),
    trap("rocket", &[Crate], "Rocket", ROUTES),
    trap("warp", &[Crate], "warp", ROUTES),
    trap("poem", &[Crate], "Poem", ROUTES),
    trap("salvo", &[Crate], "Salvo", ROUTES),
    trap(
        "hyper",
        &[Crate],
        "hyper, which Balise runs for you",
        ROUTES,
    ),
    trap("Router", &[Type], "Axum", ROUTES),
    trap("App", &[Type], "Actix Web", ROUTES),
    trap("HttpServer", &[Type], "Actix Web", MAIN),
    trap("handler", &[Attribute], "Poem and Salvo", ROUTES),
    trap("debug_handler", &[Attribute], "Axum", ROUTES),
    trap(
        "route",
        &[Attribute],
        "Actix Web and Rocket",
        ROUTE_ATTRIBUTE,
    ),
    trap("launch", &[Attribute], "Rocket", MAIN),
    trap(
        "tokio",
        &[Crate],
        "Tokio, which Balise runs for you",
        "`balise::run!()` starts the runtime; run background work with `balise::spawn`, and blocking code with `balise::blocking`.",
    ),
    trap(
        "web",
        &[Crate],
        "Actix Web",
        "`web::Json`, `web::Path`, `web::Data`: take `Body<T>`, `Path<T>` or `State<T>`, from `balise::prelude::*`.",
    ),
    trap("Json", &[Type], "Axum and Actix Web", JSON),
    trap("Form", &[Type], "Axum and Actix Web", FORM),
    trap("Multipart", &[Type], "Axum and Actix Web", FORM),
    trap("HttpRequest", &[Type], "Actix Web", REQUEST),
    trap("Request", &[Type], "Axum and the `http` crate", REQUEST),
    trap("HeaderMap", &[Type], "Axum and the `http` crate", REQUEST),
    trap("TypedHeader", &[Type], "Axum", REQUEST),
    trap("into_inner", &[Method], "Axum and Actix Web", UNWRAPPED),
    trap("0", &[Field], "Axum and Actix Web", UNWRAPPED),
    trap("IntoResponse", &[Type], "Axum", RESPONSES),
    trap("Response", &[Type], "Axum and the `http` crate", RESPONSES),
    trap("HttpResponse", &[Type], "Actix Web", RESPONSES),
    trap("Responder", &[Type], "Actix Web", RESPONSES),
    trap(
        "StatusCode",
        &[Type],
        "Axum and the `http` crate",
        RESPONSES,
    ),
    trap("http", &[Crate], "the `http` crate", RESPONSES),
    trap("json", &[Macro], "serde_json", RESPONSES),
    trap("Extension", &[Type], "Axum", STATE),
    trap("Data", &[Type], "Actix Web", STATE),
    trap("lazy_static", &[Macro, Crate], "lazy_static", STATE),
    trap("once_cell", &[Crate], "once_cell", STATE),
    trap("Serialize", &[Derive, Type], "serde", SERDE),
    trap("Deserialize", &[Derive, Type], "serde", SERDE),
    trap("serde", &[Crate], "serde", SERDE),
    trap("serde", &[Attribute], "serde", SERDE_ATTRIBUTE),
    trap("serde_json", &[Crate], "serde_json", SERDE),
    trap("Validate", &[Derive, Type], "validator", VALIDATION),
    trap("validate", &[Attribute], "validator", VALIDATION),
    trap("validator", &[Crate], "validator", VALIDATION),
    trap("anyhow", &[Crate, Macro], "anyhow", ERRORS),
    trap("bail", &[Macro], "anyhow", ERRORS),
    trap("thiserror", &[Crate], "thiserror", ERRORS),
    trap("tracing", &[Crate], "tracing", LOGS),
    trap("log", &[Crate], "the `log` crate", LOGS),
    trap("instrument", &[Attribute], "tracing", LOGS),
    trap("info", &[Macro], "tracing and the `log` crate", LOGS),
    trap("warn", &[Macro], "tracing and the `log` crate", LOGS),
    trap("error", &[Macro], "tracing and the `log` crate", LOGS),
    trap("debug", &[Macro], "tracing and the `log` crate", LOGS),
    trap("trace", &[Macro], "tracing and the `log` crate", LOGS),
    trap("dotenv", &[Crate], "dotenv", CONFIG),
    trap("dotenvy", &[Crate], "dotenvy", CONFIG),
    trap("reqwest", &[Crate], "reqwest", HTTP_CLIENT),
    trap("ureq", &[Crate], "ureq", HTTP_CLIENT),
    trap("surf", &[Crate], "surf", HTTP_CLIENT),
    trap("isahc", &[Crate], "isahc", HTTP_CLIENT),
    trap("sqlx", &[Crate], "SQLx", MODELS),
    trap("FromRow", &[Derive, Type], "SQLx", MODELS),
    trap("diesel", &[Crate], "Diesel", MODELS),
    trap("table", &[Macro], "Diesel", MODELS),
    trap("Queryable", &[Derive, Type], "Diesel", MODELS),
    trap("Insertable", &[Derive, Type], "Diesel", MODELS),
    trap("query", &[Macro], "SQLx", QUERIES),
    trap("query_as", &[Macro, Method], "SQLx", QUERIES),
    trap("fetch_all", &[Method], "SQLx", QUERIES),
    trap("fetch_one", &[Method], "SQLx", QUERIES),
    trap("fetch_optional", &[Method], "SQLx", QUERIES),
    trap("find", &[Method], "Rails, Diesel and SeaORM", QUERIES),
    trap("find_by", &[Method], "Rails", QUERIES),
    trap("filter_by", &[Method], "SQLAlchemy", QUERIES),
    trap("objects", &[Method, Field], "Django", QUERIES),
    trap("load", &[Method], "Diesel", QUERIES),
    trap("optional", &[Method], "Diesel", MAYBE_MISSING),
    trap("save", &[Method], "Rails, Django and SeaORM", WRITES),
    trap("save_changes", &[Method], "Diesel", WRITES),
    trap("create", &[Macro], "Rails", WRITES),
    trap("insert_into", &[Type], "Diesel", WRITES),
    trap("destroy", &[Method], "Rails", WRITES),
    trap("migrate", &[Macro], "SQLx", MIGRATIONS),
    trap("embed_migrations", &[Macro], "Diesel", MIGRATIONS),
    trap("refinery", &[Crate], "refinery", MIGRATIONS),
    trap("sea_orm", &[Crate], "SeaORM", MODELS),
    trap("DeriveEntityModel", &[Derive], "SeaORM", MODELS),
    trap("uuid", &[Crate], "the uuid crate", IDS),
    trap("Uuid", &[Type], "the uuid crate", IDS),
    trap("chrono", &[Crate], "chrono", DATES),
    trap("hours", &[Method], "chrono's `Duration`", DURATIONS),
    trap("days", &[Method], "chrono's `Duration`", DURATIONS),
    trap("minutes", &[Method], "chrono's `Duration`", DURATIONS),
    trap("NamedFile", &[Type], "Actix Web", FILES_SERVED),
    trap("ServeDir", &[Type], "tower-http", FILES_SERVED),
    trap("ServeFile", &[Type], "tower-http", FILES_SERVED),
    trap("FileResponse", &[Type], "Starlette", FILES_SERVED),
    trap("send_file", &[Method], "Flask", FILES_SERVED),
    trap("NaiveDateTime", &[Type], "chrono", DATES),
    trap("NaiveDate", &[Type], "chrono", DATES),
    trap("Utc", &[Type], "chrono", DATES),
    trap("time", &[Crate], "the time crate", DATES),
    trap("OffsetDateTime", &[Type], "the time crate", DATES),
    trap("geo", &[Crate], "the geo crate", PLACES),
    trap("geo_types", &[Crate], "the geo-types crate", PLACES),
    trap("geojson", &[Crate], "the geojson crate", PLACES),
    trap("postgis", &[Crate], "the postgis crate", PLACES),
    trap("Geometry", &[Type], "geo-types and GeoAlchemy", PLACES),
    trap("MultiPolygon", &[Type], "geo-types", PLACES),
    trap("strum", &[Crate], "strum", ENUMS),
    trap("EnumString", &[Derive], "strum", ENUMS),
];

/// The trap for a name the compiler could not find as `kind`: the name whole, or its last or
/// first segment (`axum::Json` is Axum's `Json`). The case counts: `router` may well be a
/// variable of the project.
pub fn find(name: &str, kind: Kind) -> Option<&'static Trap> {
    candidates(name).find_map(|candidate| {
        TRAPS
            .iter()
            .find(|trap| trap.name == candidate && trap.kinds.contains(&kind))
    })
}

/// The trap for a name someone searches, of any kind, in any case.
pub fn find_any_case(name: &str) -> Option<&'static Trap> {
    candidates(name).find_map(|candidate| {
        TRAPS
            .iter()
            .find(|trap| trap.name.eq_ignore_ascii_case(candidate))
    })
}

fn candidates(name: &str) -> impl Iterator<Item = &str> {
    let first = name.split("::").next().unwrap_or(name);
    [name, name.rsplit("::").next().unwrap_or(name), first].into_iter()
}

/// Names of one origin, as code writes them.
type ByOrigin = (&'static str, Vec<String>);

/// Traps that share their answer, together, each with its names by origin: `Form`,
/// `Multipart` (Axum and Actix Web). An origin that is the name itself is not repeated:
/// `serde`.
pub fn grouped() -> Vec<(&'static str, String)> {
    let mut groups: Vec<(&str, Vec<ByOrigin>)> = Vec::new();
    for trap in TRAPS {
        let group = match groups
            .iter_mut()
            .position(|(instead, _)| *instead == trap.instead)
        {
            Some(i) => &mut groups[i].1,
            None => {
                groups.push((trap.instead, Vec::new()));
                &mut groups.last_mut().expect("just pushed").1
            }
        };
        let written = format!("`{}`", trap.written());
        match group.iter_mut().find(|(origin, _)| *origin == trap.origin) {
            Some((_, names)) => names.push(written),
            None => group.push((trap.origin, vec![written])),
        }
    }
    groups
        .into_iter()
        .map(|(instead, origins)| {
            let names = origins
                .into_iter()
                .map(|(origin, names)| {
                    let alone = names.len() == 1
                        && names[0]
                            .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                            .eq_ignore_ascii_case(origin);
                    match alone {
                        true => names[0].clone(),
                        false => format!("{} ({origin})", names.join(", ")),
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            (instead, names)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traps_match_the_most_precise_segment_of_their_kind() {
        let name = |name, kind| find(name, kind).map(|t| t.name);
        assert_eq!(name("axum::Json", Type), Some("Json"));
        assert_eq!(name("axum", Crate), Some("axum"));
        assert_eq!(name("serde::Serialize", Derive), Some("Serialize"));
        assert_eq!(
            find("Json", Type).map(|t| t.origin),
            Some("Axum and Actix Web")
        );
        assert!(find("Order", Type).is_none());
        // A variable of the project, for `balise check`; a name searched, for `balise search`.
        assert!(find("router", Type).is_none());
        assert_eq!(find_any_case("router").map(|t| t.name), Some("Router"));
        // `error` is a trap as a macro only: a value named `error` is the project's.
        assert!(find("error", Type).is_none());
        assert_eq!(name("error", Macro), Some("error"));
        assert_eq!(
            find("serde", Attribute).map(|t| t.instead),
            Some(SERDE_ATTRIBUTE)
        );
    }

    /// What a trap says to write exists in Balise.
    #[test]
    fn traps_name_only_what_exists() {
        for trap in TRAPS {
            let (_, unknown) = crate::api::names_in(trap.instead);
            assert!(
                unknown.is_empty(),
                "the trap `{}` names {unknown:?}",
                trap.name
            );
        }
    }

    #[test]
    fn the_kind_comes_from_the_compilers_message() {
        for (message, kind) in [
            ("cannot find derive macro `Validate` in this scope", Derive),
            ("cannot find attribute `validate` in this scope", Attribute),
            ("cannot find macro `info` in this scope", Macro),
            ("cannot find module or crate `tracing` in this scope", Crate),
            ("cannot find type `Extension` in this scope", Type),
            ("cannot find trait `IntoResponse` in this scope", Type),
            (
                "no method named `into_inner` found for type `u32` in the current scope",
                Method,
            ),
            ("no field `0` on type `OrderId`", Field),
        ] {
            assert_eq!(Kind::of(message), Some(kind), "{message}");
        }
        assert_eq!(Kind::of("mismatched types"), None);
    }
}
