//! The client generated from the description of a project: the example resource, and a
//! resource with what the example lacks (files, nested inputs, `Json`-like structs that are
//! both read and written, numbered pages). It is kept in `tests/client/`; after a change of
//! the generator or the runtime: `BALISE_UPDATE_CLIENT=1 cargo test -p balise-ts`. Node runs
//! it against a fake `fetch` and `EventSource` when it is installed.

use std::path::Path;
use std::process::Command;

use balise_core::json::{self, Value};
use balise_ts::{Clash, Framework, generate};

fn description() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/description.json");
    json::parse(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn the_client_follows_the_description() {
    let update = std::env::var_os("BALISE_UPDATE_CLIENT").is_some();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/client");
    for file in generate(&description(), Some(Framework::React)).unwrap() {
        let path = dir.join(file.name);
        if update {
            std::fs::write(&path, &file.text).unwrap();
        }
        let kept = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            kept == file.text,
            "{} is out of date: BALISE_UPDATE_CLIENT=1 cargo test -p balise-ts",
            path.display()
        );
    }
}

/// The client, run: names converted field by field, pages, multipart, files refused before
/// they are sent, errors under the client's names, the rules.
#[test]
fn the_client_runs() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/client.test.ts");
    let Ok(output) = Command::new("node").arg(&script).output() else {
        eprintln!("node is not installed: the generated client is not run");
        return;
    };
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The hooks of React, rendered over the client: what they read, keep, read again and send.
/// They need their packages, which `pnpm` installs: run with `TEST_BALISE_FRONTEND=1`, or
/// `just test-frontend`.
#[test]
fn the_hooks_run() {
    if std::env::var_os("TEST_BALISE_FRONTEND").is_none() {
        eprintln!("the hooks are not run: set TEST_BALISE_FRONTEND, or run `just test-frontend`");
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let run = |program: &str, args: &[&str]| {
        let output = Command::new(program)
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap_or_else(|error| panic!("cannot run {program}: {error}"));
        assert!(
            output.status.success(),
            "{program} {}: {}{}",
            args.join(" "),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };
    run("pnpm", &["install", "--frozen-lockfile"]);
    run("node", &["--test", "hooks.test.ts", "actions.test.ts"]);
}

/// Two types of one name, and two routes of a resource of one name, are one in the client.
#[test]
fn names_that_meet_are_refused() {
    let mut description = description();
    let Value::Object(fields) = &mut description else {
        unreachable!()
    };
    let (_, Value::Array(types)) = fields.iter_mut().find(|(k, _)| k == "types").unwrap() else {
        unreachable!()
    };
    let mut twin = types
        .iter()
        .find(|t| matches!(t, Value::Object(f) if f.iter().any(|(k, v)| k == "name" && *v == Value::String("OrderView".into()))))
        .unwrap()
        .clone();
    if let Value::Object(fields) = &mut twin {
        for (key, value) in fields.iter_mut() {
            match key.as_str() {
                "path" => *value = Value::String("demo::shops::OrderView".into()),
                "location" => *value = Value::String("src/shops/mod.rs:70".into()),
                _ => {}
            }
        }
    }
    types.push(twin);
    assert_eq!(
        generate(&description, None).unwrap_err(),
        Clash {
            name: "OrderView".into(),
            what: "types".into(),
            first: "src/orders/api.rs:30".into(),
            second: "src/shops/mod.rs:70".into(),
        }
    );
}

/// What the CLI reads to name the client's routes and types in its diagnostics.
#[test]
fn routes_and_structs_are_named_as_the_client_names_them() {
    let calls = balise_ts::calls(&description());
    let get = calls
        .iter()
        .find(|call| call.path == "/api/orders/{id}" && call.method == "GET")
        .unwrap();
    assert_eq!(
        (get.group.as_str(), get.function.as_str()),
        ("orders", "get")
    );
    let declarations = balise_ts::declarations(&description());
    let view = declarations.iter().find(|d| d.name == "OrderView").unwrap();
    assert!(view.fields.iter().any(|f| f == "unitPriceCents"));
    assert!(view.location.starts_with("src/orders/"));
}

/// What the audit compares from one run to the next: each input's rules by field, and the
/// inputs a route takes, the nested ones too.
#[test]
fn the_rules_of_each_input_and_the_inputs_of_each_route_are_given() {
    let rules = balise_ts::input_rules(&description());
    let update = rules.iter().find(|r| r.input == "UpdateOrder").unwrap();
    let fields: Vec<&str> = update.fields.iter().map(|(f, _)| f.as_str()).collect();
    assert_eq!(
        fields,
        ["quantity", "note", "shipping", "lines", "updatedAt"]
    );
    assert!(
        update.fields[0].1.contains("max: 100"),
        "{:?}",
        update.fields
    );
    assert!(
        update.fields[1].1.contains("clearable: true"),
        "{:?}",
        update.fields
    );
    assert!(
        !update.fields[0].1.contains("clearable"),
        "{:?}",
        update.fields
    );
    let routes = balise_ts::route_inputs(&description());
    let inputs = |handler: &str| {
        routes
            .iter()
            .find(|(h, _)| h == handler)
            .map(|(_, inputs)| inputs.clone())
            .unwrap()
    };
    assert_eq!(
        inputs("orders::update"),
        ["LineNote", "Shipping", "UpdateOrder"]
    );
    assert_eq!(inputs("orders::delete"), Vec::<String>::new());
    assert_eq!(
        inputs("shops::create"),
        ["AddressInput", "CreateShop", "LineInput"]
    );
}

/// A service the route takes, `Headers` for one, is the server's: the client neither sends
/// it nor changes for it.
#[test]
fn a_headers_service_is_not_in_the_client() {
    let mut described = description();
    let mut changed = 0;
    if let Value::Object(fields) = &mut described {
        for (_, value) in fields.iter_mut() {
            if let Value::Array(routes) = value {
                for route in routes.iter_mut() {
                    let Value::Object(route) = route else {
                        continue;
                    };
                    for (key, params) in route.iter_mut() {
                        if let (true, Value::Array(params)) = (key == "params", params) {
                            params.push(Value::Object(vec![
                                ("in".into(), Value::String("service".into())),
                                ("name".into(), Value::String("Headers".into())),
                            ]));
                            changed += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(changed > 0, "the description has routes");
    let files = |description: &Value| -> Vec<(String, String)> {
        generate(description, Some(Framework::React))
            .unwrap()
            .into_iter()
            .map(|file| (file.name.to_string(), file.text))
            .collect()
    };
    assert_eq!(files(&description()), files(&described));
}
