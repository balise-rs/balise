//! The commands of a dev build that read the app itself, for the CLI: `routes`,
//! `why <METHOD> <path>` and `describe`. They answer in JSON on stdout, which the CLI renders; a problem
//! that stops them is `{"error":{"code":…,"message":…,"fix":…}}`, as the CLI writes its own.

use balise_core::config::load::{self, Files, Mode};
use balise_core::config::{Config, Environment};
use balise_core::describe;
use balise_core::event::{Event, Level};
use balise_core::handler::Method;
use balise_core::json::{Number, Value, write_value};
use balise_core::limits::RouteLimits;
use balise_core::registry::{self, Route};
use balise_core::router::{HEALTH_PATHS, Router, Why};

/// `routes`: every route, with its handler and limits.
pub fn routes(files: Files, build: Environment, variables: &[(String, String)]) -> i32 {
    let (router, limits) = match load_router(files, build, variables) {
        Ok(loaded) => loaded,
        Err(event) => return failed(&event),
    };
    let mut routes: Vec<&Route> = registry::routes().iter().collect();
    routes.sort_by_key(|route| (route.path, route.method));
    let routes = routes
        .into_iter()
        .map(|route| describe(route, router.base(), &limits))
        .collect();
    print(&Value::Object(vec![
        ("base".into(), text(router.base())),
        ("routes".into(), Value::Array(routes)),
    ]));
    0
}

/// `describe`: what the app is made of, for `balise introspect` and the generated client:
/// each route with its parameters, responses, errors and limits, the types they reach, what
/// the optional modules add, and the commands of the app.
pub fn description(files: Files, build: Environment, variables: &[(String, String)]) -> i32 {
    let config = match load_config(&files, build, variables) {
        Ok(config) => config,
        Err(event) => return failed(&event),
    };
    let (router, limits) = match load_router(files, build, variables) {
        Ok(loaded) => loaded,
        Err(event) => return failed(&event),
    };
    let mut routes: Vec<&Route> = registry::routes().iter().collect();
    routes.sort_by_key(|route| (route.path, route.method));
    let mut types = describe::Types::default();
    let routes = routes
        .into_iter()
        .map(|route| {
            let Value::Object(mut fields) = describe(route, router.base(), &limits) else {
                unreachable!("a route is an object")
            };
            if let Some(described) = describe::route(route, &mut types) {
                fields.extend(described.to_fields());
            }
            Value::Object(fields)
        })
        .collect();
    let mut modules = Vec::new();
    for module in describe::modules() {
        match (module.describe)(&config, &files) {
            Ok(Value::Object(fields)) => {
                let mut described = vec![("name".to_string(), text(module.name))];
                described.extend(fields);
                modules.push(Value::Object(described));
            }
            Ok(_) => modules.push(Value::Object(vec![("name".into(), text(module.name))])),
            Err(event) => return failed(&event),
        }
    }
    if let Err(event) = registry::check_commands() {
        return failed(&event);
    }
    let commands = registry::commands()
        .into_iter()
        .map(|command| {
            let usage = balise_core::command::synopsis(command.name, &(command.args)());
            Value::Object(vec![
                ("name".into(), text(command.name)),
                ("usage".into(), text(&usage)),
                ("description".into(), text(command.about)),
                (
                    "location".into(),
                    text(&format!("{}:{}", command.file, command.line)),
                ),
            ])
        })
        .collect();
    let secrets = secrets(&files).into_iter().map(text).collect();
    let declared = balise_core::settings::variables()
        .into_iter()
        .map(Value::Text)
        .collect();
    print(&Value::Object(vec![
        ("base".into(), text(router.base())),
        ("routes".into(), Value::Array(routes)),
        ("types".into(), types.to_value()),
        ("modules".into(), Value::Array(modules)),
        ("commands".into(), Value::Array(commands)),
        ("secrets".into(), Value::Array(secrets)),
        ("variables".into(), Value::Array(declared)),
    ]));
    0
}

/// The secrets the app reads from its environment in production: those of its modules first,
/// then the app's own (`BALISE_*`), sorted.
fn secrets(files: &Files) -> Vec<&'static str> {
    let config = load::load(
        files,
        Environment::Prod,
        Environment::Prod,
        &[],
        Mode::Start,
    )
    .map(|loaded| loaded.config)
    .unwrap_or_else(|_| Config::defaults(Environment::Prod));
    let mut secrets: Vec<&'static str> = registry::config_checks()
        .iter()
        .flat_map(|check| check(&config))
        .filter(|need| need.secret)
        .map(|need| need.name)
        .collect();
    secrets.sort_by_key(|name| (name.starts_with("BALISE_"), *name));
    secrets.dedup();
    secrets
}

/// A command of an optional module (`schema`), with the configuration of the app.
pub fn module_command(
    files: Files,
    build: Environment,
    variables: &[(String, String)],
    name: &str,
    args: &[String],
) -> i32 {
    let Some(command) = registry::app_commands().iter().find(|c| c.name == name) else {
        return 2;
    };
    let config = match load_config(&files, build, variables) {
        Ok(config) => config,
        Err(event) => return failed(&event),
    };
    match (command.run)(&config, &files, args) {
        Ok(value) => {
            print(&value);
            0
        }
        Err(event) => failed(&event),
    }
}

/// `why <METHOD> <path>`: the route a request reaches, or why none does.
pub fn why(
    files: Files,
    build: Environment,
    variables: &[(String, String)],
    method: &str,
    path: &str,
) -> i32 {
    let (router, limits) = match load_router(files, build, variables) {
        Ok(loaded) => loaded,
        Err(event) => return failed(&event),
    };
    let method = method.to_ascii_uppercase();
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let path = match path.starts_with('/') {
        true => path.to_string(),
        false => format!("/{path}"),
    };
    let mut fields = vec![
        ("method".into(), text(&method)),
        ("path".into(), text(&path)),
    ];
    // Balise answers these before routing, as the server does.
    let [health, ready] = HEALTH_PATHS;
    let builtin = match path.as_str() {
        p if p == health => Some("200 while the process runs, for orchestrators"),
        p if p == ready => {
            Some("200 while it accepts traffic, 503 once it shuts down, for orchestrators")
        }
        _ => None,
    };
    if let (Some(answer), Some(Method::Get | Method::Head)) = (builtin, Method::parse(&method)) {
        fields.push(("result".into(), text("health")));
        fields.push(("answer".into(), text(answer)));
        print(&Value::Object(fields));
        return 0;
    }
    match router.why(Method::parse(&method), &path) {
        Why::Found { route, params } => {
            fields.push(("result".into(), text("found")));
            fields.push(("route".into(), describe(route, router.base(), &limits)));
            fields.push((
                "params".into(),
                Value::Object(
                    params
                        .into_iter()
                        .map(|(name, value)| (name, Value::Text(value)))
                        .collect(),
                ),
            ));
        }
        Why::MethodNotAllowed { allowed } => {
            fields.push(("result".into(), text("method_not_allowed")));
            fields.push(("code".into(), text("HTTP0008")));
            fields.push((
                "allowed".into(),
                Value::Array(allowed.iter().map(|m| text(m.as_str())).collect()),
            ));
        }
        Why::NotFound { instead, near } => {
            fields.push(("result".into(), text("not_found")));
            fields.push(("code".into(), text("HTTP0003")));
            fields.push((
                "instead".into(),
                match instead {
                    Some((path, reason)) => Value::Object(vec![
                        ("path".into(), Value::Text(path)),
                        ("reason".into(), Value::Text(reason)),
                    ]),
                    None => Value::Null,
                },
            ));
            let near = near
                .into_iter()
                .map(|near| {
                    let routes = near
                        .routes
                        .iter()
                        .map(|route| {
                            Value::Object(vec![
                                ("method".into(), text(route.method.as_str())),
                                ("handler".into(), text(&route.handler_name())),
                                ("location".into(), text(&route.location())),
                            ])
                        })
                        .collect();
                    Value::Object(vec![
                        ("path".into(), Value::Text(near.path)),
                        ("reason".into(), Value::Text(near.reason)),
                        ("routes".into(), Value::Array(routes)),
                    ])
                })
                .collect();
            fields.push(("near".into(), Value::Array(near)));
        }
    }
    print(&Value::Object(fields));
    0
}

/// The router and limits the app would serve with, from the same configuration.
#[allow(clippy::result_large_err)] // once per command: the size costs nothing
fn load_router(
    files: Files,
    build: Environment,
    variables: &[(String, String)],
) -> Result<(Router, RouteLimits), Event> {
    let first = |events: Vec<Event>| {
        let none = || Event::new(Level::Error, "The configuration cannot be read");
        events.into_iter().next().unwrap_or_else(none)
    };
    let config = load_config(&files, build, variables)?;
    let limits = RouteLimits::resolve(registry::routes(), &config, files.budgets).map_err(first)?;
    let router = Router::build(registry::routes(), &config.api_base())?;
    Ok((router, limits))
}

fn describe(route: &Route, base: &str, routes: &RouteLimits) -> Value {
    let limits = &routes.get(route);
    let count = |n: u64| Value::Number(Number::Unsigned(n));
    let page = match limits.page {
        Some(page) => Value::Object(vec![
            ("default".into(), count(page.default.into())),
            ("max".into(), count(page.max.into())),
        ]),
        None => Value::Null,
    };
    let mut fields = vec![
        ("method".into(), text(route.method.as_str())),
        ("path".into(), text(&format!("{base}{}", route.path))),
        ("handler".into(), text(&route.handler_name())),
        ("location".into(), text(&route.location())),
        ("body_size".into(), count(limits.body_size as u64)),
        (
            "timeout_ms".into(),
            count(limits.timeout.as_millis() as u64),
        ),
        ("page".into(), page),
        ("queries".into(), count(u64::from(limits.queries))),
        ("response_size".into(), count(limits.response_size as u64)),
    ];
    // Where each limit comes from, and what it would be without `budgets.toml`: a budget
    // above that is a decision.
    let origins = routes.origins(route);
    fields.push((
        "origins".into(),
        Value::Object(vec![
            ("body_size".into(), text(&origins.body_size.shown())),
            ("timeout".into(), text(&origins.timeout.shown())),
            ("page".into(), text(&origins.page.shown())),
            ("queries".into(), text(&origins.queries.shown())),
            ("response_size".into(), text(&origins.response_size.shown())),
        ]),
    ));
    let defaults = routes.without_budgets(route);
    fields.push((
        "defaults".into(),
        Value::Object(vec![
            ("body_size".into(), count(defaults.body_size as u64)),
            (
                "timeout_ms".into(),
                count(defaults.timeout.as_millis() as u64),
            ),
            ("queries".into(), count(u64::from(defaults.queries))),
            ("response_size".into(), count(defaults.response_size as u64)),
        ]),
    ));
    // What runs before its handler, declared on its module.
    let guards: Vec<Value> = registry::guards_of(route.module)
        .iter()
        .map(|guard| text(&guard.name()))
        .collect();
    if !guards.is_empty() {
        fields.push(("guards".into(), Value::Array(guards)));
    }
    // A channel is subscribed to: its answer is the type of its events.
    if route.channel {
        fields.push(("channel".into(), Value::Bool(true)));
    }
    Value::Object(fields)
}

/// What stops the command, as the CLI writes its errors.
/// The configuration the app would start with, or the first problem that stops it.
#[allow(clippy::result_large_err)] // once per command: the size costs nothing
pub(crate) fn load_config(
    files: &Files,
    build: Environment,
    variables: &[(String, String)],
) -> Result<Config, Event> {
    let environment = load::environment(build, variables).map_err(|event| *event)?;
    load::load(files, environment, build, variables, Mode::Start)
        .map(|loaded| loaded.config)
        .map_err(|events| {
            let none = || Event::new(Level::Error, "The configuration cannot be read");
            events.into_iter().next().unwrap_or_else(none)
        })
}

pub(crate) fn failed(event: &Event) -> i32 {
    let code = event.code.map_or("EXT0001", |code| code.code());
    let mut error = vec![
        ("code".into(), text(code)),
        ("message".into(), text(&event.message)),
        ("fix".into(), text(event.fix.as_deref().unwrap_or_default())),
    ];
    if let Some(location) = &event.location {
        error.push(("location".into(), text(location)));
    }
    print(&Value::Object(vec![("error".into(), Value::Object(error))]));
    1
}

fn text(text: &str) -> Value {
    Value::Text(text.to_string())
}

pub(crate) fn print(value: &Value) {
    let mut out = String::new();
    write_value(&mut out, value);
    println!("{out}");
}
