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
        .find(|t| matches!(t, Value::Object(f) if f.iter().any(|(k, v)| k == "name" && *v == Value::Text("OrderView".into()))))
        .unwrap()
        .clone();
    if let Value::Object(fields) = &mut twin {
        for (key, value) in fields.iter_mut() {
            match key.as_str() {
                "path" => *value = Value::Text("demo::shops::OrderView".into()),
                "location" => *value = Value::Text("src/shops/mod.rs:70".into()),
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
    let import = rules.iter().find(|r| r.input == "ImportListing").unwrap();
    let field = |name: &str| &import.fields.iter().find(|(f, _)| f == name).unwrap().1;
    assert!(
        field("listingUrl").contains(
            r#"atLeastOne: [{ fields: ["listing_url", "content"], keys: ["listingUrl", "content"] }]"#
        ),
        "{:?}",
        import.fields
    );
    assert_eq!(field("content").matches("fields:").count(), 2);
    assert!(!field("notes").contains("listing_url"));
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
                                ("in".into(), Value::Text("service".into())),
                                ("name".into(), Value::Text("Headers".into())),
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

/// Renamed fields that are not TypeScript identifiers (`ban-id`, `@type`) are quoted in
/// interfaces, shapes, rules and file limits, while identifier names (`banId`) stay bare;
/// a struct that derives both `Input` and `Output` and renames an input field splits into
/// two types.
#[test]
fn renamed_fields_are_quoted_when_not_identifiers() {
    let description = json::parse(
        br#"{
            "base": "/api",
            "types": [
                {
                    "path": "demo::api::External",
                    "name": "External",
                    "location": "src/api.rs:1",
                    "input": {
                        "model": null,
                        "fields": [
                            {
                                "name": "banId",
                                "type": { "kind": "text" },
                                "absent": "required",
                                "rules": { "length": { "min": 1 } },
                                "inherited": {}
                            },
                            {
                                "name": "ban-id",
                                "type": { "kind": "text" },
                                "absent": "required",
                                "rules": { "length": { "min": 2 } },
                                "inherited": {}
                            },
                            {
                                "name": "@type",
                                "type": { "kind": "optional", "of": { "kind": "text" } },
                                "absent": "null",
                                "rules": {},
                                "inherited": {}
                            }
                        ]
                    }
                },
                {
                    "path": "demo::api::Upload",
                    "name": "Upload",
                    "location": "src/api.rs:10",
                    "input": {
                        "model": null,
                        "fields": [
                            {
                                "name": "avatar-file",
                                "type": { "kind": "file" },
                                "absent": "required",
                                "rules": {},
                                "inherited": {},
                                "file": {
                                    "max_size": 1024,
                                    "types": ["image/png"],
                                    "max_count": 1
                                }
                            }
                        ]
                    }
                },
                {
                    "path": "demo::api::Dual",
                    "name": "Dual",
                    "location": "src/api.rs:20",
                    "input": {
                        "model": null,
                        "fields": [
                            {
                                "name": "ban-id",
                                "type": { "kind": "text" },
                                "absent": "required",
                                "rules": {},
                                "inherited": {}
                            }
                        ]
                    },
                    "output": {
                        "from": null,
                        "fields": [
                            {
                                "name": "ban_id",
                                "type": { "kind": "text" }
                            }
                        ]
                    }
                }
            ],
            "routes": [
                {
                    "method": "POST",
                    "path": "/api/external",
                    "handler": "api::send",
                    "location": "src/api.rs:30",
                    "params": [
                        {
                            "in": "body",
                            "multipart": false,
                            "type": { "kind": "named", "path": "demo::api::External" }
                        }
                    ],
                    "responses": [{ "status": 204, "type": null }],
                    "errors": [],
                    "body_size": 1048576,
                    "timeout_ms": 30000
                },
                {
                    "method": "POST",
                    "path": "/api/upload",
                    "handler": "api::upload",
                    "location": "src/api.rs:40",
                    "params": [
                        {
                            "in": "body",
                            "multipart": true,
                            "type": { "kind": "named", "path": "demo::api::Upload" }
                        }
                    ],
                    "responses": [{ "status": 204, "type": null }],
                    "errors": [],
                    "body_size": 1048576,
                    "timeout_ms": 30000
                }
            ]
        }"#,
    )
    .unwrap();

    let files = generate(&description, None).unwrap();
    let file = |name: &str| files.iter().find(|f| f.name == name).unwrap().text.as_str();

    let types = file("types.ts");
    assert!(types.contains("  banId: string;\n"), "{types}");
    assert!(types.contains("  \"ban-id\": string;\n"), "{types}");
    assert!(types.contains("  \"@type\"?: string | null;\n"), "{types}");
    assert!(
        types.contains("export interface Dual {\n  banId: string;\n}"),
        "{types}"
    );
    assert!(
        types.contains("export interface DualInput {\n  \"ban-id\": string;\n}"),
        "{types}"
    );

    let shapes = file("shapes.ts");
    assert!(
        shapes.contains(
            "External: { banId: [\"banId\"], \"ban-id\": [\"ban-id\"], \"@type\": [\"@type\"] }"
        ),
        "{shapes}"
    );
    assert!(
        shapes.contains("Upload: { \"avatar-file\": [\"avatar-file\"] }"),
        "{shapes}"
    );

    let rules = file("rules.ts");
    assert!(rules.contains("    banId: {"), "{rules}");
    assert!(rules.contains("    \"ban-id\": {"), "{rules}");
    assert!(rules.contains("    \"@type\": {"), "{rules}");

    let routes = file("routes.ts");
    assert!(
        routes.contains("files: { \"avatar-file\": { maxSize: 1024"),
        "{routes}"
    );

    // Run the generated client in Node to confirm the emitted TypeScript parses and runs.
    let dir = std::env::temp_dir().join("balise-ts-rename-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for generated in &files {
        std::fs::write(dir.join(generated.name), &generated.text).unwrap();
    }
    let test_script = dir.join("check.ts");
    std::fs::write(
        &test_script,
        r#"
import assert from "node:assert/strict";
import { app, configure, validate } from "./index.ts";

let sentBody = "";
configure({
  fetch: async (_url, init) => {
    sentBody = String(init?.body ?? "");
    return new Response(null, { status: 204 });
  },
});

const res = await app.send({ body: { banId: "b1", "ban-id": "h1", "@type": "Place" } });
assert.equal(res.ok, true);
assert.deepEqual(JSON.parse(sentBody), { banId: "b1", "ban-id": "h1", "@type": "Place" });

const errs = validate("External", { banId: "", "ban-id": "x" });
assert.equal(errs["banId"]?.code, "VAL0006");
assert.equal(errs["ban-id"]?.code, "VAL0006");
"#,
    )
    .unwrap();
    let Ok(output) = Command::new("node").arg(&test_script).output() else {
        let _ = std::fs::remove_dir_all(&dir);
        return;
    };
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The rule names of a field error are one contract: the `Rule` type of the client lists
/// exactly those of the API's table (`balise explain VAL0006` lists them too).
#[test]
fn the_rule_names_of_the_client_are_the_apis() {
    let source = include_str!("../src/client.ts");
    let start = source.find("export type Rule =").expect("the type `Rule`");
    let union = &source[start..];
    let union = &union[..union.find(';').unwrap()];
    let in_client: Vec<&str> = union.split('"').skip(1).step_by(2).collect();
    let in_api: Vec<&str> = balise_core::extract::RULES
        .iter()
        .map(|(name, _)| *name)
        .collect();
    assert_eq!(
        in_client, in_api,
        "`Rule` in client.ts and RULES in balise-core differ"
    );
}

/// A `JsonValue` field is `JsonValue` in the client, imported from the client's own file, in an
/// input, an output and inside lists and options; its keys are never renamed.
#[test]
fn a_json_value_is_a_json_value_in_the_client() {
    let description = json::parse(
        br#"{
            "base": "/api",
            "types": [
                {
                    "path": "demo::api::Parcel",
                    "name": "Parcel",
                    "location": "src/api.rs:1",
                    "input": {
                        "model": null,
                        "fields": [
                            { "name": "geometry", "type": { "kind": "json" }, "absent": "required", "rules": {}, "inherited": {} },
                            { "name": "note", "type": { "kind": "optional", "of": { "kind": "json" } }, "absent": "null", "rules": {}, "inherited": {} }
                        ]
                    },
                    "output": {
                        "from": null,
                        "fields": [
                            { "name": "geometry", "type": { "kind": "json" } },
                            { "name": "history", "type": { "kind": "list", "of": { "kind": "json" } } }
                        ]
                    }
                }
            ],
            "routes": []
        }"#,
    )
    .unwrap();
    let files = generate(&description, None).unwrap();
    let file = |name: &str| {
        files
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("no {name}"))
            .text
            .clone()
    };
    let types = file("types.ts");
    assert!(
        types.contains("import type { JsonValue } from \"./client.ts\";"),
        "{types}"
    );
    assert!(types.contains("  geometry: JsonValue;"), "{types}");
    assert!(types.contains("  note?: JsonValue | null;"), "{types}");
    assert!(types.contains("  history: JsonValue[];"), "{types}");
    assert!(
        file("client.ts")
            .contains("export type JsonValue = null | boolean | number | string | JsonValue[]")
    );
    assert!(file("index.ts").contains("JsonValue"));
}

/// A route that creates several rows answers `201` with their list, typed as a list.
#[test]
fn a_created_list_is_typed_as_a_list() {
    let description = json::parse(
        br#"{
            "base": "/api",
            "types": [
                {
                    "path": "demo::api::ItemView",
                    "name": "ItemView",
                    "location": "src/api.rs:1",
                    "output": {
                        "from": null,
                        "fields": [{ "name": "file_name", "type": { "kind": "text" } }]
                    }
                }
            ],
            "routes": [
                {
                    "method": "POST",
                    "path": "/api/items",
                    "handler": "api::create",
                    "location": "src/api.rs:10",
                    "params": [],
                    "responses": [
                        {
                            "status": 201,
                            "type": {
                                "kind": "list",
                                "of": { "kind": "named", "path": "demo::api::ItemView" }
                            }
                        }
                    ],
                    "errors": [],
                    "body_size": 1048576,
                    "timeout_ms": 30000
                }
            ]
        }"#,
    )
    .unwrap();
    let files = generate(&description, None).unwrap();
    let routes = &files.iter().find(|f| f.name == "routes.ts").unwrap().text;
    assert!(routes.contains(", ItemView[], "), "{routes}");
    assert!(
        routes.contains("response: { status: 201, shape: \"ItemView\", page: null }"),
        "{routes}"
    );
}
