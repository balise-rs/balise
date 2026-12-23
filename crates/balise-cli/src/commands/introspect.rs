//! `balise introspect`: the map of the project, by resource, as its dev build describes it:
//! each route with its input, status and output, and each model; with `--resource`, the
//! details of one: its routes' parameters, errors and limits, its types with their fields
//! and rules, its model, its tests. The description of each build that succeeds is kept in
//! `.balise/dev/`: while the code does not compile, the last one answers, with `stale_since`.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use balise_core::error_codes::{CLI0014, DEV0009, RESERVED_PREFIXES};
use balise_core::event::rfc3339;
use balise_core::journal::DIR;
use balise_core::json::{self, Number, Value};
use balise_core::text::{format_duration, format_size};

use crate::args::{Opt, Parsed};
use crate::commands::remove;
use crate::frontend::{self, HandCall, Page};
use crate::style::Painter;
use crate::value::{array, get, number, text};
use crate::{Command, Context, Failure, Report, app, project};

pub const COMMAND: Command = Command {
    name: "introspect",
    summary: "Show the map of the project: each route with its input, status and output and its name in the TypeScript client (`orders.list`), each model, and each page of the front end with the routes it calls, by resource; with `--resource`, the details of one: parameters, fields and rules, errors, limits, tests. Answers from the last build that succeeded while the code does not compile.",
    arguments: "",
    options: &[Opt::value(
        "--resource",
        "name",
        &[],
        "the details of one resource, a folder of `src/`: `orders`",
    )],
    for_agents: true,
    tool: Some(&[]),
    exclusive: &[],
    writes: false,
    run,
};

/// The description of the last build that succeeded, in the project.
const CACHE: &str = "map.json";

/// Beyond this, about 3,000 tokens, the map has one line per resource.
const MAP_LIMIT: usize = 12_000;

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let root = project::require(&context.cwd, "introspect")?;
    let resource = parsed.value("--resource");
    if let Some(name) = resource {
        let resources = remove::resources(&root);
        if !resources.iter().any(|r| r == name) {
            let known = match resources.is_empty() {
                true => "it has none".to_string(),
                false => format!("it has {}", quoted(&resources)),
            };
            return Err(Failure::problem(
                CLI0014,
                &[("name", name), ("known", &known)],
                &[],
            ));
        }
    }
    let (description, built, note) = match app::ask(context, &root, "introspect", &["describe"]) {
        Ok(answer) => {
            let description = with_clients(answer.json("introspect")?);
            keep(&root, &description);
            (description, None, answer.note)
        }
        Err(failure) if failure.code.code() == DEV0009.code() => match kept(&root) {
            Some((description, built)) => (with_clients(description), Some(built), None),
            None => return Err(failure),
        },
        Err(failure) => return Err(failure),
    };
    let name = project::package_name(&root).unwrap_or_default();
    let p = Painter(context.color);
    let pages = frontend::pages(&root);
    let base = text(&description, "base").unwrap_or_default();
    let allowed: Vec<HandCall> = frontend::hand_calls(&root, base)
        .into_iter()
        .filter(|hand| {
            hand.allowed
                .as_deref()
                .is_some_and(|reason| !reason.is_empty())
        })
        .collect();
    let (mut text, data) = match resource {
        None => {
            let mut data = description.clone();
            if let Value::Object(fields) = &mut data {
                let resources = resources(&description);
                let pages = pages.iter().map(|page| page_value(page, &resources));
                fields.push(("pages".into(), Value::Array(pages.collect())));
                let allowed = allowed.iter().map(hand_value).collect();
                fields.push(("allowed_calls".into(), Value::Array(allowed)));
            }
            (map(&name, &description, &pages, &allowed, p), data)
        }
        Some(resource) => {
            let tests = tests(&root, resource);
            // The calls allowed in its pages.
            let known = resources(&description);
            let files: Vec<&str> = pages
                .iter()
                .filter(|page| page.resource(&known) == resource)
                .map(|page| page.file.as_str())
                .collect();
            let allowed: Vec<HandCall> = allowed
                .into_iter()
                .filter(|hand| files.contains(&hand.file.as_str()))
                .collect();
            (
                details(resource, &description, &pages, &allowed, &tests, p),
                only(&description, resource, &pages, &allowed, &tests),
            )
        }
    };
    if let Some(built) = built {
        let age = age(Duration::from_millis(now_ms().saturating_sub(built)));
        text.push_str(&format!(
            "\n\n{}",
            p.warn(&format!(
                "The code does not compile: this map is from the last build that did, {age} ago. `balise check` says why."
            ))
        ));
    }
    if let Some(note) = note {
        text.push_str(&format!("\n\nnote: {note}"));
    }
    let stale_since = match built {
        Some(built) => Value::Text(rfc3339(built)),
        None => Value::Null,
    };
    let mut fields = vec![
        ("project".into(), Value::Text(name)),
        (
            "balise".into(),
            Value::Text(env!("CARGO_PKG_VERSION").into()),
        ),
        ("stale_since".into(), stale_since),
    ];
    if let Value::Object(described) = data {
        fields.extend(described);
    }
    Ok(Report::new(text, Value::Object(fields)))
}

/// The description with `client` on each route: the name the generated TypeScript client
/// gives it, `orders.list`, as the generator computes it.
fn with_clients(mut description: Value) -> Value {
    let calls = balise_ts::calls(&description);
    if let Value::Object(fields) = &mut description
        && let Some((_, Value::Array(routes))) = fields.iter_mut().find(|(k, _)| k == "routes")
    {
        for route in routes {
            let client = calls.iter().find(|call| {
                text(route, "handler") == Some(call.handler.as_str())
                    && text(route, "location") == Some(call.location.as_str())
            });
            if let (Some(call), Value::Object(fields)) = (client, route) {
                fields.retain(|(k, _)| k != "client");
                fields.push(("client".into(), Value::Text(call.client())));
            }
        }
    }
    description
}

/// The resource of what is declared at `location`: `orders` for `src/orders/api.rs:12`, and
/// nothing for `src/main.rs:3`.
fn resource_of(location: &str) -> &str {
    let path = location.strip_prefix("src/").unwrap_or(location);
    path.split_once('/').map_or("", |(resource, _)| resource)
}

fn located(item: &Value) -> &str {
    resource_of(text(item, "location").unwrap_or_default())
}

/// The models of the ORM, when it is built in.
fn models(description: &Value) -> &[Value] {
    array(description, "modules")
        .iter()
        .find(|module| text(module, "name") == Some("orm"))
        .map_or(&[], |orm| array(orm, "models"))
}

/// The resources of the app: the folders of `src/` with routes, models or commands, in the
/// order of the description.
fn resources(description: &Value) -> Vec<&str> {
    let mut resources: Vec<&str> = Vec::new();
    for resource in array(description, "routes")
        .iter()
        .chain(models(description))
        .chain(array(description, "commands"))
        .map(located)
    {
        if !resources.contains(&resource) {
            resources.push(resource);
        }
    }
    resources
}

/// A page as data, with its resource.
fn page_value(page: &Page, resources: &[&str]) -> Value {
    let text = |text: &str| Value::Text(text.to_string());
    let calls = page
        .calls
        .iter()
        .map(|call| {
            Value::Object(vec![
                ("route".into(), text(&call.route)),
                (
                    "hook".into(),
                    call.hook.as_deref().map_or(Value::Null, text),
                ),
            ])
        })
        .collect();
    Value::Object(vec![
        ("file".into(), text(&page.file)),
        ("resource".into(), text(page.resource(resources))),
        (
            "urls".into(),
            Value::Array(page.urls.iter().map(|u| text(u)).collect()),
        ),
        ("calls".into(), Value::Array(calls)),
    ])
}

/// A call to the API by hand, allowed, as data.
fn hand_value(hand: &HandCall) -> Value {
    let text = |text: &str| Value::Text(text.to_string());
    Value::Object(vec![
        ("file".into(), text(&hand.file)),
        (
            "line".into(),
            Value::Number(Number::Unsigned(hand.call.line as u64)),
        ),
        ("call".into(), text(&hand.call.call)),
        ("url".into(), text(&shown_url(&hand.call.url))),
        (
            "reason".into(),
            text(hand.allowed.as_deref().unwrap_or_default()),
        ),
    ])
}

/// `/api/orders/${…}`, as a template writes it.
fn shown_url(url: &str) -> String {
    url.replace("{}", "${…}")
}

/// The calls to the API by hand that are allowed, each with what the client lacks.
fn allowed_lines(allowed: &[HandCall], p: Painter) -> Vec<String> {
    let rows: Vec<(String, String, String)> = allowed
        .iter()
        .map(|hand| {
            (
                format!("{}:{}", hand.file, hand.call.line),
                format!("{} {}", hand.call.call, shown_url(&hand.call.url)),
                hand.allowed.clone().unwrap_or_default(),
            )
        })
        .collect();
    let mut lines = vec![
        String::new(),
        p.bold("Calls to the API by hand, allowed (`balise:allow WEB0001`)"),
    ];
    lines.extend(table(&rows));
    lines
}

/// `/orders → orders.list, orders.create`: where a page is, and what it calls.
fn page_shown(page: &Page) -> (String, String) {
    let urls = match page.urls.is_empty() {
        true => "(no route)".to_string(),
        false => page.urls.join(", "),
    };
    let calls: Vec<&str> = page.calls.iter().map(|call| call.route.as_str()).collect();
    let calls = match calls.is_empty() {
        true => String::new(),
        false => format!("→ {}", calls.join(", ")),
    };
    (urls, calls)
}

/// The map: one line per route, per model and per page, by resource; one line per resource
/// when it would be too long to read.
fn map(
    name: &str,
    description: &Value,
    pages: &[Page],
    allowed: &[HandCall],
    p: Painter,
) -> String {
    let base = text(description, "base").unwrap_or_default();
    let routes = array(description, "routes");
    let models = models(description);
    let known = resources(description);
    let mut resources = known.clone();
    for page in pages {
        let resource = page.resource(&known);
        if !resources.contains(&resource) {
            resources.push(resource);
        }
    }
    let count = match routes.len() {
        1 => "1 route".to_string(),
        n => format!("{n} routes"),
    };
    let modules: Vec<String> = array(description, "modules")
        .iter()
        .map(|module| {
            let name = text(module, "name").unwrap_or_default();
            match text(module, "engine") {
                Some(engine) => format!("{name} ({engine})"),
                None => name.to_string(),
            }
        })
        .collect();
    let mut header = format!(
        "{name} · Balise {} · {count} under {base}",
        env!("CARGO_PKG_VERSION")
    );
    if !modules.is_empty() {
        header.push_str(&format!(" · {}", modules.join(", ")));
    }
    let mut lines = vec![p.bold(&header), String::new()];
    if routes.is_empty() {
        lines.push(
            "No routes: a route is an `async fn` with `#[get(\"/path\")]`, in a module declared in `main.rs`."
                .into(),
        );
    }

    let shown = |resource: &str| match resource {
        "" => "(root)".to_string(),
        resource => resource.to_string(),
    };
    // By resource: its routes, then its models.
    let groups: Vec<(&str, Vec<[String; 6]>)> = resources
        .iter()
        .map(|resource| {
            let rows = routes
                .iter()
                .filter(|route| located(route) == *resource)
                .map(|route| {
                    let field = |key| text(route, key).unwrap_or_default().to_string();
                    let function = field("client");
                    [
                        crate::commands::routes::method(route).to_string(),
                        field("path"),
                        input(route),
                        answer(route),
                        function,
                        field("location"),
                    ]
                })
                .collect();
            (*resource, rows)
        })
        .collect();
    let width = |i: usize| {
        let labels = resources.iter().map(|r| shown(r).chars().count());
        let cells = groups
            .iter()
            .flat_map(|(_, rows)| rows.iter().map(move |row| row[i].chars().count()));
        match i {
            6 => labels.max().unwrap_or(0),
            _ => cells.max().unwrap_or(0),
        }
    };
    let (w, w0, w1, w2, w3, w4) = (width(6), width(0), width(1), width(2), width(3), width(4));
    let mut detailed = Vec::new();
    for (resource, rows) in &groups {
        let mut label = shown(resource);
        for [method, path, input, answer, function, location] in rows {
            detailed.push(
                format!(
                    "  {label:<w$}  {}  {}  {input:<w2$}  {answer:<w3$}  {function:<w4$}  {}",
                    p.bold(&format!("{method:<w0$}")),
                    p.command(&format!("{path:<w1$}")),
                    p.dim(location),
                )
                .trim_end()
                .to_string(),
            );
            label.clear();
        }
        for model in models.iter().filter(|model| located(model) == *resource) {
            let fields: Vec<&str> = array(model, "fields")
                .iter()
                .filter_map(|field| text(field, "name"))
                .collect();
            detailed.push(format!(
                "  {label:<w$}  model {} ({}): {}  {}",
                p.bold(text(model, "name").unwrap_or_default()),
                text(model, "table").unwrap_or_default(),
                fields.join(", "),
                p.dim(text(model, "location").unwrap_or_default()),
            ));
            label.clear();
        }
        for command in array(description, "commands")
            .iter()
            .filter(|command| located(command) == *resource)
        {
            detailed.push(format!(
                "  {label:<w$}  command {}  {}  {}",
                p.command(text(command, "usage").unwrap_or_default()),
                first_line(command),
                p.dim(text(command, "location").unwrap_or_default()),
            ));
            label.clear();
        }
        for page in pages
            .iter()
            .filter(|page| page.resource(&known) == *resource)
        {
            let (urls, calls) = page_shown(page);
            let mut line = format!("  {label:<w$}  page {}  ", p.command(&urls));
            if !calls.is_empty() {
                line.push_str(&format!("{calls}  "));
            }
            line.push_str(&p.dim(&page.file));
            detailed.push(line);
            label.clear();
        }
    }
    let length: usize = detailed.iter().map(|line| line.chars().count() + 1).sum();
    if length <= MAP_LIMIT {
        lines.extend(detailed);
    } else {
        for resource in &resources {
            let count = routes.iter().filter(|r| located(r) == *resource).count();
            let mut summary = match count {
                1 => "1 route".to_string(),
                n => format!("{n} routes"),
            };
            let named: Vec<&str> = models
                .iter()
                .filter(|model| located(model) == *resource)
                .filter_map(|model| text(model, "name"))
                .collect();
            match named.as_slice() {
                [] => {}
                [one] => summary.push_str(&format!(", model {one}")),
                many => summary.push_str(&format!(", models {}", many.join(", "))),
            }
            match array(description, "commands")
                .iter()
                .filter(|command| located(command) == *resource)
                .count()
            {
                0 => {}
                1 => summary.push_str(", 1 command"),
                n => summary.push_str(&format!(", {n} commands")),
            }
            match pages
                .iter()
                .filter(|page| page.resource(&known) == *resource)
                .count()
            {
                0 => {}
                1 => summary.push_str(", 1 page"),
                n => summary.push_str(&format!(", {n} pages")),
            }
            lines.push(format!("  {}: {summary}", p.bold(&shown(resource))));
        }
    }

    if !allowed.is_empty() {
        lines.extend(allowed_lines(allowed, p));
    }
    let example = resources
        .iter()
        .find(|resource| !resource.is_empty())
        .copied()
        .unwrap_or("<name>");
    lines.push(String::new());
    lines.push(format!(
        "Details of a resource, its fields, rules, errors, limits and tests: {}. Which route answers a request: {}.",
        p.command(&format!("balise introspect --resource {example}")),
        p.command("balise why <METHOD> <path>"),
    ));
    lines.join("\n")
}

/// The first line of the description of a command.
fn first_line(command: &Value) -> &str {
    let about = text(command, "description").unwrap_or_default();
    about.lines().next().unwrap_or_default()
}

/// What a route reads from the client: its body, `?` its query.
fn input(route: &Value) -> String {
    let mut parts = Vec::new();
    for param in array(route, "params") {
        let ty = get(param, "type").map(type_name).unwrap_or_default();
        match text(param, "in") {
            Some("body") => parts.push(ty),
            Some("query") => parts.push(format!("?{ty}")),
            _ => {}
        }
    }
    parts.join(" ")
}

/// `→ 201 OrderView`, `→ 204`; `→ events OrderEvent` for a channel.
fn answer(route: &Value) -> String {
    if matches!(get(route, "channel"), Some(Value::Bool(true))) {
        let event = array(route, "responses")
            .iter()
            .find_map(|answer| get(answer, "type").filter(|ty| **ty != Value::Null))
            .map(type_name)
            .unwrap_or_default();
        return format!("→ events {event}");
    }
    let answers: Vec<String> = array(route, "responses")
        .iter()
        .map(|answer| {
            let status = number(answer, "status");
            match get(answer, "type").filter(|ty| **ty != Value::Null) {
                Some(ty) => format!("{status} {}", type_name(ty)),
                None => status.to_string(),
            }
        })
        .collect();
    match answers.is_empty() {
        true => String::new(),
        false => format!("→ {}", answers.join(", ")),
    }
}

/// A type as Rust writes it, with the short names of the app's types: `Option<OrderView>`.
fn type_name(ty: &Value) -> String {
    let of = || get(ty, "of").map(type_name).unwrap_or_default();
    match text(ty, "kind").unwrap_or_default() {
        "text" => "String".into(),
        "bool" => "bool".into(),
        "integer" => {
            let signed = matches!(get(ty, "signed"), Some(Value::Bool(true)));
            format!("{}{}", if signed { 'i' } else { 'u' }, number(ty, "bits"))
        }
        "float" => "f64".into(),
        "datetime" => "DateTime".into(),
        "date" => "Date".into(),
        "time" => "Time".into(),
        "id" => format!("Id<{}>", text(ty, "model").unwrap_or_default()),
        "file" => "File".into(),
        "point" => "Point".into(),
        "polygon" => "Polygon".into(),
        "json" => "JsonValue".into(),
        "stored_file" => "StoredFile".into(),
        "optional" => format!("Option<{}>", of()),
        "list" => format!("Vec<{}>", of()),
        "map" => format!("Map<{}>", of()),
        "named" => short(text(ty, "path").unwrap_or_default()).into(),
        "page" => match get(ty, "numbered") {
            Some(Value::Bool(true)) => format!("NumberedPage<{}>", of()),
            _ => format!("Page<{}>", of()),
        },
        _ => short(text(ty, "rust").unwrap_or_default()).into(),
    }
}

/// `OrderView`, from `shop::orders::api::OrderView`.
fn short(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

/// The paths of the named types `ty` reaches.
fn named_in<'a>(ty: &'a Value, found: &mut Vec<&'a str>) {
    if let Some(path) = text(ty, "path")
        && !found.contains(&path)
    {
        found.push(path);
    }
    if let Some(of) = get(ty, "of") {
        named_in(of, found);
    }
}

/// The details of one resource: its routes, its types, its model, its tests.
fn details(
    resource: &str,
    description: &Value,
    pages: &[Page],
    allowed: &[HandCall],
    tests: &[(String, String)],
    p: Painter,
) -> String {
    let routes: Vec<&Value> = array(description, "routes")
        .iter()
        .filter(|route| located(route) == resource)
        .collect();
    let models: Vec<&Value> = models(description)
        .iter()
        .filter(|model| located(model) == resource)
        .collect();
    let mut summary = vec![match routes.len() {
        1 => "1 route".to_string(),
        n => format!("{n} routes"),
    }];
    for model in &models {
        summary.push(format!("model {}", text(model, "name").unwrap_or_default()));
    }
    let mut lines = vec![p.bold(&format!("{resource} · {}", summary.join(" · ")))];

    let mut db_errors: Option<Vec<String>> = None;
    for route in &routes {
        lines.push(String::new());
        lines.push(format!(
            "{} {}  {}  {}  {}",
            p.bold(crate::commands::routes::method(route)),
            p.command(text(route, "path").unwrap_or_default()),
            text(route, "client").unwrap_or_default(),
            text(route, "handler").unwrap_or_default(),
            p.dim(text(route, "location").unwrap_or_default()),
        ));
        let mut rows: Vec<(&str, String)> = Vec::new();
        let mut services = Vec::new();
        for param in array(route, "params") {
            let ty = get(param, "type").map(type_name).unwrap_or_default();
            let name = text(param, "name").unwrap_or_default();
            match text(param, "in").unwrap_or_default() {
                "path" => rows.push(("path", format!("{name}: {ty}"))),
                "query" => rows.push(("query", ty)),
                "body" => {
                    let multipart = matches!(get(param, "multipart"), Some(Value::Bool(true)));
                    match multipart {
                        true => rows.push(("body", format!("{ty}, multipart/form-data"))),
                        false => rows.push(("body", ty)),
                    }
                }
                "page" => {
                    let page = get(route, "page").filter(|page| **page != Value::Null);
                    let origin = origin(route, "page");
                    rows.push((
                        "page",
                        match page {
                            Some(page) => format!(
                                "{} per page, at most {} ({origin})",
                                number(page, "default"),
                                number(page, "max")
                            ),
                            None => "PageParams".into(),
                        },
                    ));
                }
                _ => services.push(name.to_string()),
            }
        }
        let guards = crate::commands::routes::guards(route);
        if !guards.is_empty() {
            rows.push(("after", format!("{guards}, the guards of its module")));
        }
        if !services.is_empty() {
            rows.push(("uses", services.join(", ")));
        }
        let answers = answer(route);
        rows.push(("answers", answers.trim_start_matches("→ ").to_string()));

        // The errors of `Db` are the same on every route: said once, under the routes.
        let mut errors: Vec<(String, Vec<&str>)> = Vec::new();
        let mut from_db = Vec::new();
        for error in array(route, "errors") {
            let by = text(error, "raised_by").unwrap_or_default();
            let shown = error_shown(error);
            if by == "Db" {
                from_db.push(shown);
                continue;
            }
            match errors.iter_mut().find(|(s, _)| *s == shown) {
                Some((_, by_all)) => by_all.push(by),
                None => errors.push((shown, vec![by])),
            }
        }
        if !from_db.is_empty() {
            db_errors.get_or_insert(from_db);
        }
        for (i, (shown, by)) in errors.iter().enumerate() {
            let label = if i == 0 { "errors" } else { "" };
            rows.push((label, format!("{shown}: {}", by.join(", "))));
        }
        let size = format_size(number(route, "body_size"));
        let timeout = format_duration(Duration::from_millis(number(route, "timeout_ms") as u64));
        rows.push((
            "limits",
            format!(
                "body {size} ({}), timeout {timeout} ({})",
                origin(route, "body_size"),
                origin(route, "timeout")
            ),
        ));
        for (label, value) in rows {
            lines.push(format!("  {:<8} {value}", p.dim(label)));
        }
    }
    if let Some(db_errors) = db_errors {
        lines.push(String::new());
        lines.push(format!(
            "With `Db`, each route can also answer: {}.",
            db_errors.join(", ")
        ));
    }

    // Its types: those declared in its folder, and those its routes reach.
    let mut reached = Vec::new();
    for route in &routes {
        for param in array(route, "params") {
            if let Some(ty) = get(param, "type") {
                named_in(ty, &mut reached);
            }
        }
        for answer in array(route, "responses") {
            if let Some(ty) = get(answer, "type") {
                named_in(ty, &mut reached);
            }
        }
    }
    let all = array(description, "types");
    let mut at = 0;
    while at < reached.len() {
        if let Some(named) = all.iter().find(|t| text(t, "path") == Some(reached[at])) {
            for part in ["input", "output"] {
                let fields = get(named, part).map_or(&[][..], |part| array(part, "fields"));
                for field in fields {
                    if let Some(ty) = get(field, "type") {
                        named_in(ty, &mut reached);
                    }
                }
            }
        }
        at += 1;
    }
    let types: Vec<&Value> = all
        .iter()
        .filter(|t| {
            located(t) == resource || text(t, "path").is_some_and(|path| reached.contains(&path))
        })
        .collect();
    if !types.is_empty() {
        lines.push(String::new());
        lines.push(p.bold("Types"));
        for named in types {
            lines.extend(named_type(named, p));
        }
    }

    for model in &models {
        lines.push(String::new());
        lines.push(format!(
            "{} · table {}, {} · {}",
            p.bold(&format!(
                "Model {}",
                text(model, "name").unwrap_or_default()
            )),
            text(model, "table").unwrap_or_default(),
            text(model, "owner").unwrap_or_default(),
            p.dim(text(model, "location").unwrap_or_default()),
        ));
        let rows: Vec<(String, String, String)> = array(model, "fields")
            .iter()
            .map(|field| {
                let mut notes = Vec::new();
                if let Some(default) = text(field, "default") {
                    notes.push(format!("default {default}"));
                }
                if matches!(get(field, "unique"), Some(Value::Bool(true))) {
                    notes.push("unique".into());
                }
                if let Some(rules) = get(field, "rules") {
                    notes.push(rules_shown(rules));
                }
                if let Some(on_delete) = text(field, "on_delete") {
                    notes.push(format!("on delete {on_delete}"));
                }
                (
                    text(field, "name").unwrap_or_default().to_string(),
                    text(field, "type").unwrap_or_default().to_string(),
                    notes.join(" · "),
                )
            })
            .collect();
        lines.extend(table(&rows));
    }

    let known = resources(description);
    let pages: Vec<&Page> = pages
        .iter()
        .filter(|page| page.resource(&known) == resource)
        .collect();
    if !pages.is_empty() {
        lines.push(String::new());
        lines.push(p.bold("Pages"));
        let rows: Vec<(String, String, String)> = pages
            .iter()
            .map(|page| {
                let (urls, _) = page_shown(page);
                let calls: Vec<String> = page
                    .calls
                    .iter()
                    .map(|call| match &call.hook {
                        Some(hook) => format!("{} ({hook})", call.route),
                        None => call.route.clone(),
                    })
                    .collect();
                (urls, page.file.clone(), calls.join(", "))
            })
            .collect();
        lines.extend(table(&rows));
    }
    if !allowed.is_empty() {
        lines.extend(allowed_lines(allowed, p));
    }

    let commands: Vec<&Value> = array(description, "commands")
        .iter()
        .filter(|command| located(command) == resource)
        .collect();
    if !commands.is_empty() {
        lines.push(String::new());
        lines.push(p.bold("Commands"));
        for command in commands {
            lines.push(format!(
                "  {}  {}",
                p.command(text(command, "usage").unwrap_or_default()),
                p.dim(text(command, "location").unwrap_or_default()),
            ));
            let about = text(command, "description").unwrap_or_default();
            lines.extend(
                about
                    .lines()
                    .map(|line| format!("    {line}").trim_end().to_string()),
            );
        }
    }

    lines.push(String::new());
    match tests.is_empty() {
        true => lines.push(format!(
            "No tests: a test is an `async fn` with `#[balise::test]`, in `src/{resource}/tests.rs`."
        )),
        false => {
            lines.push(p.bold("Tests"));
            let width = tests.iter().map(|(_, n)| n.chars().count()).max();
            for (location, name) in tests {
                let width = width.unwrap_or(0);
                lines.push(format!("  {name:<width$}  {}", p.dim(location)));
            }
        }
    }
    lines.join("\n")
}

/// `409 ORD0001 This order is cancelled`: Balise's codes by their title, the app's by their
/// message.
fn error_shown(error: &Value) -> String {
    let code = text(error, "code").unwrap_or_default();
    let prefix: String = code.chars().take_while(char::is_ascii_uppercase).collect();
    let what = match RESERVED_PREFIXES.contains(&prefix.as_str()) {
        true => text(error, "title"),
        false => text(error, "message"),
    };
    format!(
        "{} {code} {}",
        number(error, "status"),
        what.unwrap_or_default()
    )
}

/// Where a limit of `route` comes from: `config`, `files`, `route`, `budgets.toml:12`.
fn origin<'a>(route: &'a Value, limit: &str) -> &'a str {
    get(route, "origins")
        .and_then(|origins| text(origins, limit))
        .unwrap_or("config")
}

/// A type of the app, with its fields.
fn named_type(named: &Value, p: Painter) -> Vec<String> {
    let name = text(named, "name").unwrap_or_default();
    let location = p.dim(text(named, "location").unwrap_or_default());
    let mut lines = Vec::new();
    if let Some(Value::Array(values)) = get(named, "values") {
        let values: Vec<&str> = values
            .iter()
            .filter_map(crate::commands::routes::as_text)
            .collect();
        lines.push(format!(
            "  {} · enum: {} · {location}",
            p.bold(name),
            values.join(", ")
        ));
        return lines;
    }
    if let Some(input) = get(named, "input") {
        let model = text(input, "model");
        let what = match model {
            Some(model) => format!("input, with the rules of {model}"),
            None => "input".into(),
        };
        lines.push(format!("  {} · {what} · {location}", p.bold(name)));
        let rows: Vec<(String, String, String)> = array(input, "fields")
            .iter()
            .map(|field| {
                let mut notes = Vec::new();
                match text(field, "absent").unwrap_or_default() {
                    "null" => notes.push("optional".to_string()),
                    "unchanged" => notes.push("optional: unchanged when left out".into()),
                    "default" => notes.push(format!(
                        "default {}",
                        text(field, "default").unwrap_or_default()
                    )),
                    _ => {}
                }
                if let Some(rules) = get(field, "rules") {
                    notes.push(rules_shown(rules));
                }
                if let (Some(rules), Some(model)) = (get(field, "inherited"), model) {
                    notes.push(format!("{} ({model})", rules_shown(rules)));
                }
                if matches!(get(field, "secret"), Some(Value::Bool(true))) {
                    notes.push("secret".into());
                }
                if let Some(file) = get(field, "file") {
                    let types: Vec<&str> = array(file, "types")
                        .iter()
                        .filter_map(crate::commands::routes::as_text)
                        .collect();
                    let mut shown = format!(
                        "max_size = {}, types({})",
                        format_size(number(file, "max_size")),
                        types.join(", ")
                    );
                    if number(file, "max_count") > 1 {
                        shown.push_str(&format!(", max_count = {}", number(file, "max_count")));
                    }
                    notes.push(shown);
                }
                (
                    text(field, "name").unwrap_or_default().to_string(),
                    get(field, "type").map(type_name).unwrap_or_default(),
                    notes.join(" · "),
                )
            })
            .collect();
        lines.extend(table(&rows).into_iter().map(|line| format!("  {line}")));
    }
    if let Some(output) = get(named, "output") {
        let what = match text(output, "from") {
            Some(from) => format!("output, from {from}"),
            None => "output".into(),
        };
        lines.push(format!("  {} · {what} · {location}", p.bold(name)));
        let rows: Vec<(String, String, String)> = array(output, "fields")
            .iter()
            .map(|field| {
                (
                    text(field, "name").unwrap_or_default().to_string(),
                    get(field, "type").map(type_name).unwrap_or_default(),
                    String::new(),
                )
            })
            .collect();
        lines.extend(table(&rows).into_iter().map(|line| format!("  {line}")));
    }
    lines
}

/// Rules as the attributes write them: `min = 1, length(max = 500), email`.
fn rules_shown(rules: &Value) -> String {
    let Value::Object(rules) = rules else {
        return String::new();
    };
    // In the order the attributes are documented: JSON read back has its keys sorted.
    const ORDER: [&str; 6] = ["min", "max", "length", "email", "url", "one_of"];
    let mut rules: Vec<&(String, Value)> = rules.iter().collect();
    rules.sort_by_key(|(rule, _)| ORDER.iter().position(|r| r == rule));
    let number = |value: &Value| match value {
        Value::Number(Number::Integer(n)) => n.to_string(),
        Value::Number(Number::Unsigned(n)) => n.to_string(),
        Value::Number(Number::Float(n)) => n.to_string(),
        _ => String::new(),
    };
    rules
        .iter()
        .map(|(rule, value)| match (rule.as_str(), value) {
            ("length", Value::Object(bounds)) => {
                let mut bounds: Vec<&(String, Value)> = bounds.iter().collect();
                bounds.sort_by_key(|(bound, _)| bound != "min");
                let bounds: Vec<String> = bounds
                    .into_iter()
                    .map(|(bound, value)| format!("{bound} = {}", number(value)))
                    .collect();
                format!("length({})", bounds.join(", "))
            }
            ("one_of", Value::Array(values)) => {
                let values: Vec<String> = values
                    .iter()
                    .filter_map(crate::commands::routes::as_text)
                    .map(|v| format!("\"{v}\""))
                    .collect();
                format!("one_of({})", values.join(", "))
            }
            (rule, Value::Bool(true)) => rule.to_string(),
            (rule, value) => format!("{rule} = {}", number(value)),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Rows of three columns, aligned: a name, a type, notes.
fn table(rows: &[(String, String, String)]) -> Vec<String> {
    let w0 = rows.iter().map(|r| r.0.chars().count()).max().unwrap_or(0);
    let w1 = rows.iter().map(|r| r.1.chars().count()).max().unwrap_or(0);
    rows.iter()
        .map(|(name, ty, notes)| {
            format!("  {name:<w0$}  {ty:<w1$}  {notes}")
                .trim_end()
                .to_string()
        })
        .collect()
}

/// The tests of a resource: each `#[balise::test]` of its folder, with where it is.
fn tests(root: &Path, resource: &str) -> Vec<(String, String)> {
    let folder = root.join("src").join(resource);
    let mut found = Vec::new();
    for path in remove::sources(root)
        .into_iter()
        .filter(|path| path.starts_with(&folder))
    {
        let Ok(source) = std::fs::read_to_string(&path) else {
            continue;
        };
        let lines: Vec<&str> = source.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            if !line.trim_start().starts_with("#[balise::test") {
                continue;
            }
            // The function that follows, past its other attributes.
            let function = lines[i + 1..].iter().enumerate().find_map(|(j, line)| {
                let (_, after) = line.split_once("fn ")?;
                let name: String = after
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                Some((i + 2 + j, name))
            });
            if let Some((line, name)) = function {
                let location = format!("{}:{line}", remove::relative(root, &path));
                found.push((location, name));
            }
        }
    }
    found
}

/// The description, as JSON, of what is in `resource`, with its pages and tests.
fn only(
    description: &Value,
    resource: &str,
    pages: &[Page],
    allowed: &[HandCall],
    tests: &[(String, String)],
) -> Value {
    let keep = |items: &[Value]| {
        Value::Array(
            items
                .iter()
                .filter(|item| located(item) == resource)
                .cloned()
                .collect(),
        )
    };
    let known = resources(description);
    let pages = pages
        .iter()
        .filter(|page| page.resource(&known) == resource)
        .map(|page| page_value(page, &known))
        .collect();
    let tests = tests
        .iter()
        .map(|(location, name)| {
            Value::Object(vec![
                ("name".into(), Value::Text(name.clone())),
                ("location".into(), Value::Text(location.clone())),
            ])
        })
        .collect();
    Value::Object(vec![
        ("resource".into(), Value::Text(resource.to_string())),
        (
            "base".into(),
            get(description, "base").cloned().unwrap_or(Value::Null),
        ),
        ("routes".into(), keep(array(description, "routes"))),
        ("types".into(), keep(array(description, "types"))),
        ("models".into(), keep(models(description))),
        ("commands".into(), keep(array(description, "commands"))),
        ("pages".into(), Value::Array(pages)),
        (
            "allowed_calls".into(),
            Value::Array(allowed.iter().map(hand_value).collect()),
        ),
        ("tests".into(), Value::Array(tests)),
    ])
}

fn quoted(names: &[String]) -> String {
    names
        .iter()
        .map(|n| format!("`{n}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Keeps the description of a build that succeeded, built now.
pub fn keep(root: &Path, description: &Value) {
    let value = Value::Object(vec![
        ("built_ms".into(), Value::Number(Number::Unsigned(now_ms()))),
        ("description".into(), description.clone()),
    ]);
    let mut out = String::new();
    json::write_value(&mut out, &value);
    let dir = root.join(DIR);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(CACHE), out);
}

/// The description of the last build that succeeded, and when it was built.
pub fn kept(root: &Path) -> Option<(Value, u64)> {
    let content = std::fs::read(root.join(DIR).join(CACHE)).ok()?;
    let value = json::parse(&content).ok()?;
    let built = number(&value, "built_ms") as u64;
    Some((get(&value, "description")?.clone(), built))
}

/// How long ago, rounded: `40 s`, `12 min`, `3 h`, `2 days`.
fn age(age: Duration) -> String {
    match age.as_secs() {
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min", s / 60),
        s if s < 2 * 86_400 => format!("{} h", s / 3600),
        s => format!("{} days", s / 86_400),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}
