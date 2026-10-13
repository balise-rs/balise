//! `balise introspect`: the map of the project, by resource, as its dev build serves it. The
//! map of each build that succeeds is kept in `.balise/dev/`: while the code does not compile,
//! the last one answers, with `stale_since`.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use balise_core::error_codes::DEV0009;
use balise_core::event::rfc3339;
use balise_core::journal::DIR;
use balise_core::json::{self, Number, Value};

use crate::args::Parsed;
use crate::style::Painter;
use crate::value::{array, get, number, text};
use crate::{Command, Context, Failure, Report, app, project};

pub const COMMAND: Command = Command {
    name: "introspect",
    summary: "Show the map of the project: its routes by resource, with their handler and where it is. Answers from the last build that succeeded while the code does not compile.",
    arguments: "",
    options: &[],
    for_agents: true,
    tool: Some(&[]),
    exclusive: &[],
    run,
};

/// The map of the last build that succeeded, in the project.
const CACHE: &str = "map.json";

fn run(_: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let root = project::require(&context.cwd, "introspect")?;
    let (routes, built, note) = match app::ask(context, &root, "introspect", &["routes"]) {
        Ok(answer) => {
            let routes = answer.json("introspect")?;
            let built = now_ms();
            keep(&root, &routes, built);
            (routes, None, answer.note)
        }
        Err(failure) if failure.code.code() == DEV0009.code() => match kept(&root) {
            Some((routes, built)) => (routes, Some(built), None),
            None => return Err(failure),
        },
        Err(failure) => return Err(failure),
    };
    let name = project::package_name(&root).unwrap_or_default();
    let p = Painter(context.color);
    let mut text = render(&name, &routes, p);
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
        Some(built) => Value::String(rfc3339(built)),
        None => Value::Null,
    };
    let data = Value::Object(vec![
        ("project".into(), Value::String(name)),
        (
            "balise".into(),
            Value::String(env!("CARGO_PKG_VERSION").into()),
        ),
        (
            "base".into(),
            get(&routes, "base").cloned().unwrap_or(Value::Null),
        ),
        ("stale_since".into(), stale_since),
        (
            "routes".into(),
            Value::Array(array(&routes, "routes").to_vec()),
        ),
    ]);
    Ok(Report::new(text, data))
}

/// The map as text: one line per route, by resource.
fn render(name: &str, routes: &Value, p: Painter) -> String {
    let base = text(routes, "base").unwrap_or_default();
    let routes = array(routes, "routes");
    // `orders::create` is `create` in `orders`.
    let split = |route: &Value| -> (String, String) {
        let handler = text(route, "handler").unwrap_or_default();
        match handler.rsplit_once("::") {
            Some((resource, name)) => (resource.to_string(), name.to_string()),
            None => (String::new(), handler.to_string()),
        }
    };
    let mut resources: Vec<String> = Vec::new();
    for route in routes {
        let (resource, _) = split(route);
        if !resources.contains(&resource) {
            resources.push(resource);
        }
    }
    let field = |route: &Value, key| text(route, key).unwrap_or_default().to_string();
    let rows: Vec<[String; 5]> = resources
        .iter()
        .flat_map(|resource| {
            routes
                .iter()
                .filter(move |route| split(route).0 == *resource)
                .enumerate()
                .map(move |(i, route)| {
                    let shown = match (i, resource.as_str()) {
                        (0, "") => "(root)".to_string(),
                        (0, resource) => resource.to_string(),
                        _ => String::new(),
                    };
                    [
                        shown,
                        field(route, "method"),
                        field(route, "path"),
                        split(route).1,
                        field(route, "location"),
                    ]
                })
        })
        .collect();
    let width = |i: usize| {
        rows.iter()
            .map(|row| row[i].chars().count())
            .max()
            .unwrap_or(0)
    };
    let (w0, w1, w2, w3) = (width(0), width(1), width(2), width(3));
    let count = match routes.len() {
        1 => "1 route".to_string(),
        n => format!("{n} routes"),
    };
    let mut lines = vec![
        p.bold(&format!(
            "{name} · Balise {} · {count} under {base}",
            env!("CARGO_PKG_VERSION")
        )),
        String::new(),
    ];
    if rows.is_empty() {
        lines.push(
            "No routes: a route is an `async fn` with `#[get(\"/path\")]`, in a module declared in `main.rs`."
                .into(),
        );
    }
    for [resource, method, path, handler, location] in &rows {
        lines.push(
            format!(
                "  {resource:<w0$}  {}  {}  {handler:<w3$}  {}",
                p.bold(&format!("{method:<w1$}")),
                p.command(&format!("{path:<w2$}")),
                p.dim(location)
            )
            .trim_end()
            .to_string(),
        );
    }
    lines.push(String::new());
    lines.push(
        "Limits of each route: `balise routes`. Which route answers a request: `balise why <METHOD> <path>`."
            .into(),
    );
    lines.join("\n")
}

/// Keeps the map of a build that succeeded.
fn keep(root: &Path, routes: &Value, built: u64) {
    let value = Value::Object(vec![
        ("built_ms".into(), Value::Number(Number::Unsigned(built))),
        ("routes".into(), routes.clone()),
    ]);
    let mut out = String::new();
    json::write_value(&mut out, &value);
    let dir = root.join(DIR);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(CACHE), out);
}

/// The map of the last build that succeeded, and when it was built.
fn kept(root: &Path) -> Option<(Value, u64)> {
    let content = std::fs::read(root.join(DIR).join(CACHE)).ok()?;
    let value = json::parse(&content).ok()?;
    let built = number(&value, "built_ms") as u64;
    Some((get(&value, "routes")?.clone(), built))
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
