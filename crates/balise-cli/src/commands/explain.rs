//! `balise explain <CODE>`: the explanation of an error code, or of a topic: `api`, `config`,
//! `budgets`.

use balise_core::error_codes::{self, CLI0004};
use balise_core::json::Value;

use crate::args::{Arg, Parsed};
use crate::{Command, Context, Failure, Report, missing};

pub const COMMAND: Command = Command {
    name: "explain",
    summary: "Explain an error code, Balise's (`HTTP0003`), Rust's (`E0308`) or TypeScript's (`TS2322`): why it happens and how to fix it. `balise explain api` prints Balise's whole API, `balise explain config` every setting, `balise explain budgets` the budgets of routes.",
    arguments: "<CODE>",
    options: &[],
    for_agents: true,
    tool: Some(&[Arg::required(
        "code",
        "an error code, Balise's (`HTTP0003`), Rust's (`E0308`) or TypeScript's (`TS2322`); `api` for Balise's whole API, `config` for every setting, `budgets` for the budgets of routes",
    )]),
    exclusive: &[],
    writes: false,
    run,
};

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let Some(code) = parsed.positionals.first() else {
        return Err(missing(
            "explain",
            "an error code",
            "balise explain HTTP0003",
        ));
    };
    if code.eq_ignore_ascii_case("config") {
        return Ok(config());
    }
    if code.eq_ignore_ascii_case("api") {
        return Ok(api());
    }
    if code.eq_ignore_ascii_case("budgets") {
        let text = budgets();
        return Ok(Report {
            data: Value::Object(vec![
                ("topic".into(), Value::String("budgets".into())),
                ("explanation".into(), Value::String(text.clone())),
            ]),
            text,
            exit: 0,
        });
    }
    let code = code.to_ascii_uppercase();
    if crate::check::is_rustc_code(&code) {
        return rustc(&code);
    }
    if crate::check::is_typescript_code(&code) {
        return Ok(typescript(&code));
    }
    let Some(found) = error_codes::find(&code) else {
        return Err(Failure::usage(
            CLI0004,
            &[
                ("value", &code),
                ("option", "explain"),
                (
                    "expected",
                    "a Balise error code, such as `HTTP0003`, or a Rust one, such as `E0308`",
                ),
            ],
            &[],
        ));
    };
    let mut text = found.explain().trim_end().to_string();
    // Working on performance: production knows the sizes.
    if found.code().starts_with("PERF")
        && let Some(root) = crate::project::root(&context.cwd)
        && let Some(reminder) = crate::prod::remind(&root, crate::prod::Moment::Performance, &[])
    {
        text.push_str(&format!("\n\n{reminder}"));
    }
    Ok(Report {
        text,
        data: Value::Object(vec![
            ("code".into(), Value::String(found.code().into())),
            ("title".into(), Value::String(found.title().into())),
            ("message".into(), Value::String(found.message().into())),
            ("fix".into(), Value::String(found.fix().into())),
            (
                "explanation".into(),
                Value::String(found.explanation().trim().into()),
            ),
        ]),
        exit: 0,
    })
}

/// `balise explain budgets`, with the defaults of this version.
fn budgets() -> String {
    use balise_core::handler::{Answers, Method};
    use balise_core::limits::{default_queries, default_response_size};
    use balise_core::text::{format_duration, format_size};
    let config = balise_core::config::Config::default();
    let size = |answers| format_size(default_response_size(answers));
    format!(
        r#"Budgets: what each route may cost

Every route has a budget, deduced from its shape: its HTTP method and what it returns.

- `queries`: {read} to read (GET), {write} to write; checked by every test.
- `response_size`: {item} for an item, {list} for a list, none without a body
  (`NoContent`, `Redirect`); checked by every test, on responses that succeed.
- `body_size`: `limits.body_size` ({body}), plus the `File` fields of its body; enforced at
  run time, a larger body answers 413.
- `timeout`: `limits.timeout` ({timeout}), plus the time its files take to upload; enforced at
  run time, a longer request answers 503.

Every request a test makes is checked against its route's budget, and fails past it
(`PERF0010`): there is no assertion to write. In dev, the summary of a request says when it
went past one: `with 14 queries, budget 10`. `balise routes` shows each route's budgets.

`budgets.toml`, next to `Cargo.toml`, holds the routes that differ, one section per handler:

    ["orders::export"]
    queries = 40
    response_size = "5MB"
    body_size = "20MB"
    timeout = "2m"

Lowering a budget is free. Raising one above its default is a sensitive decision: it waits
in `balise check` (`DEV0019`) until it is approved by whom `.balise/policy.toml` says, the
user with `balise approve` in a terminal, or the agent with
`balise approve orders::export.queries --reason "…"`. Before raising one, read fewer rows:
`.with(…)` for the relations of the rows, `get_many` for rows by id, a page for a list."#,
        read = default_queries(Method::Get),
        write = default_queries(Method::Post),
        item = size(Answers::Item),
        list = size(Answers::List),
        body = format_size(config.body_size),
        timeout = format_duration(config.timeout),
    )
}

/// A Rust error code, explained by the compiler. Balise may add its own words to some later.
fn rustc(code: &str) -> Result<Report, Failure> {
    let output = std::process::Command::new("rustc")
        .args(["--explain", code])
        .output();
    let text = match output {
        Ok(output) if output.status.success() => format!(
            "{code}  (explained by rustc)\n\n{}",
            String::from_utf8_lossy(&output.stdout).trim_end()
        ),
        Ok(_) => {
            return Err(Failure::usage(
                CLI0004,
                &[
                    ("value", code),
                    ("option", "explain"),
                    ("expected", "an error code that exists"),
                ],
                &[],
            ));
        }
        // Without Rust on this machine, the same explanation online.
        Err(_) => format!(
            "{code} is a Rust error code, explained at https://doc.rust-lang.org/error_codes/{code}.html"
        ),
    };
    Ok(Report {
        data: Value::Object(vec![
            ("code".into(), Value::String(code.into())),
            ("explanation".into(), Value::String(text.clone())),
        ]),
        text,
        exit: 0,
    })
}

/// A TypeScript error code, which `balise check` reports from the front end. TypeScript
/// explains none: its message is the explanation.
fn typescript(code: &str) -> Report {
    let text = format!(
        "{code}  (TypeScript's)\n\n\
         `balise check` runs TypeScript on the front end, `tsc --noEmit` in `frontend/`, and\n\
         reports its errors as they are. TypeScript does not explain its codes: the message says\n\
         what is wrong, at the line shown.\n\n\
         The types in `frontend/src/balise/` are generated from the Rust types of the API. When a\n\
         page no longer follows them, fix the page; when the page is right, change the Rust type,\n\
         and `balise check` generates the client again. `frontend/src/balise/` is never edited by\n\
         hand."
    );
    Report {
        data: Value::Object(vec![
            ("code".into(), Value::String(code.into())),
            ("explanation".into(), Value::String(text.clone())),
        ]),
        text,
        exit: 0,
    }
}

/// `balise explain api`: Balise's whole API, from the index of this version.
fn api() -> Report {
    let items = crate::api::items(crate::api::INDEX);
    let text = format!(
        "# Balise {}: the API\n\nHandlers `use balise::prelude::*;`; the rest is reached as `balise::…`. One name: `balise search <name>`. Every setting: `balise explain config`. An error code: `balise explain <CODE>`.\n\n{}",
        env!("CARGO_PKG_VERSION"),
        crate::api::reference(&items, 2)
    );
    let traps = crate::traps::TRAPS
        .iter()
        .map(crate::traps::Trap::to_value)
        .collect();
    Report {
        text: text.trim_end().to_string(),
        data: Value::Object(vec![
            (
                "items".into(),
                Value::Array(items.iter().map(crate::api::Item::to_value).collect()),
            ),
            ("traps".into(), Value::Array(traps)),
        ]),
        exit: 0,
    }
}

/// `balise explain config`: every setting, its default in each environment, and its
/// variables.
pub(crate) fn config() -> Report {
    use balise_core::config::load::variable_name;
    use balise_core::config::{Config, Environment, settings};

    let environments = [Environment::Dev, Environment::Test, Environment::Prod];
    let mut lines = vec![
        "Settings of `balise.toml`, at the top for every environment or in `[env.dev]`, `[env.test]`, `[env.prod]`. Each one can also come from its variable, which wins.".to_string(),
        String::new(),
    ];
    let mut data = Vec::new();
    for setting in settings() {
        // As `balise.toml` writes it: text in quotes.
        let toml = |value: Option<String>| match value {
            None => "(not set)".to_string(),
            Some(value) if value.parse::<i64>().is_ok() => value,
            Some(value) => format!("\"{value}\""),
        };
        // Environments with the same default together: `"text" in dev, "json" in test, prod`.
        let mut groups: Vec<(String, Vec<&str>)> = Vec::new();
        for env in environments {
            let value = toml((setting.value)(&Config::defaults(env)));
            match groups.iter_mut().find(|(v, _)| *v == value) {
                Some((_, names)) => names.push(env.name()),
                None => groups.push((value, vec![env.name()])),
            }
        }
        let default = match groups.as_slice() {
            [(value, _)] => value.clone(),
            groups => groups
                .iter()
                .map(|(value, names)| format!("{value} in {}", names.join(", ")))
                .collect::<Vec<_>>()
                .join("; "),
        };
        let mut variables = vec![variable_name(setting.key)];
        variables.extend(setting.also.iter().map(|name| name.to_string()));
        lines.push(format!("{} = {default}", setting.key));
        lines.push(format!(
            "  {}; variable {}",
            setting.expected,
            variables.join(" or ")
        ));
        data.push(Value::Object(vec![
            ("default".into(), Value::String(default)),
            ("expected".into(), Value::String(setting.expected.into())),
            ("key".into(), Value::String(setting.key.into())),
            (
                "variables".into(),
                Value::Array(variables.into_iter().map(Value::String).collect()),
            ),
        ]));
    }
    Report {
        text: lines.join("\n"),
        data: Value::Array(data),
        exit: 0,
    }
}
