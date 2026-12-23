//! `balise mcp`: the MCP server agents are configured with, on standard input and output.
//!
//! Its tools are the commands declared with `tool`, under the same names: a tool takes the
//! command's arguments and options as parameters, and answers with the command's text as
//! `content`, never its data as `structuredContent`: agents give the model the data when it
//! is there (Claude Code does), and the text is written for it, at half the tokens. A
//! program wants `balise <command> --json`. A command's failure is a tool error with the
//! same text as in the terminal: code, fix and `more`.
//!
//! JSON-RPC, one message per line. Requests are answered one at a time, in order.

use std::io::{BufRead, Write};
use std::path::PathBuf;

use balise_core::error_codes::{CLI0002, CLI0004};
use balise_core::json::{self, Value};
use balise_core::text::closest;

use crate::args::{Arg, Opt, Parsed};
use crate::value::{get, text};
use crate::{COMMANDS, Command, Context, Failure, Machine, Report};

pub const COMMAND: Command = Command {
    name: "mcp",
    summary: "Serve Balise's tools to an agent over MCP (stdio): the commands for agents, under the same names.",
    arguments: "",
    options: &[],
    for_agents: false,
    tool: None,
    exclusive: &[],
    writes: false,
    run,
};

/// The protocol versions served, newest first.
const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18"];

/// What the agent is told when it connects.
const INSTRUCTIONS: &str = "Tools of the Balise project in the current folder. Each one is the `balise` command of the same name and answers as it does: `check` after a change, `explain` for an error code, `search` before guessing a name of Balise's API, `introspect` for the routes. A tool error has a code, a fix, and `more: balise explain <CODE>`.";

// JSON-RPC error codes.
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

fn run(_: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    serve(
        context.input,
        &mut std::io::stdout(),
        &context.cwd,
        context.machine,
    );
    // Everything was said on standard output, as MCP messages.
    Ok(Report {
        text: String::new(),
        data: Value::Null,
        exit: 0,
    })
}

/// Answers each message of `input` on `output`, until `input` ends.
pub fn serve(
    input: &mut dyn BufRead,
    output: &mut dyn Write,
    cwd: &std::path::Path,
    machine: &dyn Machine,
) {
    let mut line = String::new();
    loop {
        line.clear();
        match input.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) if line.trim().is_empty() => continue,
            Ok(_) => {}
        }
        let Some(reply) = handle(line.trim(), cwd, machine) else {
            continue;
        };
        let mut out = String::new();
        json::write_value(&mut out, &reply);
        if writeln!(output, "{out}")
            .and_then(|()| output.flush())
            .is_err()
        {
            return;
        }
    }
}

/// The answer to one message; nothing for a notification.
fn handle(line: &str, cwd: &std::path::Path, machine: &dyn Machine) -> Option<Value> {
    let message = match json::parse(line.as_bytes()) {
        Ok(message) => message,
        Err(cause) => return Some(error(Value::Null, PARSE_ERROR, &cause)),
    };
    let Value::Object(_) = message else {
        let cause = "a message is a JSON object; batches are not part of MCP";
        return Some(error(Value::Null, INVALID_REQUEST, cause));
    };
    // A notification has no id, and gets no answer: `notifications/initialized`…
    let id = get(&message, "id")?.clone();
    let Some(method) = text(&message, "method") else {
        return Some(error(id, INVALID_REQUEST, "a request has a `method`"));
    };
    let params = get(&message, "params").unwrap_or(&Value::Null);
    let result = match method {
        "initialize" => Ok(initialize(params)),
        "ping" => Ok(object(vec![])),
        "tools/list" => Ok(object(vec![(
            "tools",
            Value::Array(tools().map(describe).collect()),
        )])),
        "tools/call" => call(params, cwd, machine),
        _ => Err((METHOD_NOT_FOUND, format!("unknown method `{method}`"))),
    };
    Some(match result {
        Ok(result) => object(vec![
            ("jsonrpc", string("2.0")),
            ("id", id),
            ("result", result),
        ]),
        Err((code, message)) => error(id, code, &message),
    })
}

fn initialize(params: &Value) -> Value {
    // The client's version when it is served, the newest one otherwise: the client decides.
    let asked = text(params, "protocolVersion").unwrap_or_default();
    let version = VERSIONS
        .iter()
        .find(|version| **version == asked)
        .unwrap_or(&VERSIONS[0]);
    object(vec![
        ("protocolVersion", string(version)),
        ("capabilities", object(vec![("tools", object(vec![]))])),
        (
            "serverInfo",
            object(vec![
                ("name", string("balise")),
                ("version", string(env!("CARGO_PKG_VERSION"))),
            ]),
        ),
        ("instructions", string(INSTRUCTIONS)),
    ])
}

/// The commands that are tools, in the order help lists them.
fn tools() -> impl Iterator<Item = (&'static Command, &'static [Arg])> {
    COMMANDS
        .iter()
        .filter_map(|command| Some((*command, command.tool?)))
}

/// The options of a command that are parameters of its tool.
fn tool_options(command: &Command) -> impl Iterator<Item = &'static Opt> + use<> {
    command.options.iter().filter(|opt| !opt.cli_only)
}

/// An option's parameter: `--level` is `level`.
fn parameter(opt: &Opt) -> String {
    opt.name.trim_start_matches('-').replace('-', "_")
}

/// A tool as `tools/list` describes it, with the JSON schema of its parameters.
fn describe((command, args): (&Command, &[Arg])) -> Value {
    let mut properties = Vec::new();
    let mut required = Vec::new();
    for arg in args.iter().filter(|arg| !arg.name.is_empty()) {
        let described = match arg.list {
            false => schema("string", arg.help, arg.values),
            true => object(vec![
                ("type", string("array")),
                ("description", string(arg.help)),
                ("items", schema("string", "one word", &[])),
            ]),
        };
        properties.push((arg.name.to_string(), described));
        if arg.required {
            required.push(string(arg.name));
        }
    }
    for opt in tool_options(command) {
        if opt.tool_list {
            let items = schema("string", "an action in the command line's words", &[]);
            let list = vec![
                ("type", string("array")),
                ("description", string(opt.help)),
                ("items", items),
            ];
            properties.push((parameter(opt), object(list)));
            continue;
        }
        if opt.repeated {
            let items = schema("string", "one value", opt.values);
            let list = vec![
                ("type", string("array")),
                ("description", string(opt.help)),
                ("items", items),
            ];
            properties.push((parameter(opt), object(list)));
            continue;
        }
        let kind = match opt.value {
            Some(_) => "string",
            None => "boolean",
        };
        properties.push((parameter(opt), schema(kind, opt.help, opt.values)));
    }
    object(vec![
        ("name", string(command.name)),
        ("description", string(command.summary)),
        (
            "inputSchema",
            object(vec![
                ("type", string("object")),
                ("properties", Value::Object(properties)),
                ("required", Value::Array(required)),
                ("additionalProperties", Value::Bool(false)),
            ]),
        ),
        (
            "annotations",
            object(vec![
                ("readOnlyHint", Value::Bool(!command.writes)),
                ("openWorldHint", Value::Bool(false)),
            ]),
        ),
    ])
}

fn schema(kind: &str, help: &str, values: &[&str]) -> Value {
    let mut fields = vec![("type", string(kind)), ("description", string(help))];
    if !values.is_empty() {
        fields.push((
            "enum",
            Value::Array(values.iter().map(|v| string(v)).collect()),
        ));
    }
    object(fields)
}

/// Runs the tool as its command, with the parameters as arguments.
fn call(
    params: &Value,
    cwd: &std::path::Path,
    machine: &dyn Machine,
) -> Result<Value, (i64, String)> {
    let name = text(params, "name").unwrap_or_default();
    let Some((command, args)) = tools().find(|(command, _)| command.name == name) else {
        let names: Vec<&str> = tools().map(|(command, _)| command.name).collect();
        return Err((
            INVALID_PARAMS,
            format!("unknown tool `{name}`; the tools are {}", names.join(", ")),
        ));
    };
    let given = match get(params, "arguments") {
        None | Some(Value::Null) => &[][..],
        Some(Value::Object(fields)) => fields.as_slice(),
        Some(_) => return Err((INVALID_PARAMS, "`arguments` is an object".into())),
    };
    let result = command_line(command, args, given).and_then(|argv| {
        let mut input = std::io::empty();
        let mut progress = std::io::sink();
        let mut context = Context {
            cwd: PathBuf::from(cwd),
            interactive: false,
            input: &mut input,
            output: &mut progress,
            color: false,
            machine,
            passthrough: false,
        };
        crate::dispatch(&argv, &mut context)
    });
    Ok(match result {
        Ok(report) => answer(report.text, false),
        Err(failure) => answer(failure.report(), true),
    })
}

/// The command line a call stands for: `why GET /api/orders/5`, `logs --level=warn`.
fn command_line(
    command: &Command,
    args: &[Arg],
    given: &[(String, Value)],
) -> Result<Vec<String>, Failure> {
    let mut argv = vec![command.name.to_string()];
    let find = |name: &str| given.iter().find(|(key, _)| key == name).map(|(_, v)| v);
    // In order, up to the first one missing: the command says which one it needs.
    for arg in args {
        if arg.list {
            match find(arg.name) {
                None => {}
                Some(Value::Array(words)) => argv.extend(words.iter().map(as_argument)),
                Some(_) => {
                    return Err(Failure::usage(
                        CLI0004,
                        &[
                            ("value", "…"),
                            ("option", arg.name),
                            ("expected", "an array"),
                        ],
                        &[],
                    ));
                }
            }
            break;
        }
        let value = match arg.values {
            [fixed] if arg.name.is_empty() => Some(fixed.to_string()),
            _ => find(arg.name).map(as_argument),
        };
        match value {
            Some(value) => argv.push(value),
            None => break,
        }
    }
    let options: Vec<&Opt> = tool_options(command).collect();
    for (key, value) in given {
        if args
            .iter()
            .any(|arg| !arg.name.is_empty() && arg.name == key)
        {
            continue;
        }
        let Some(opt) = options.iter().find(|opt| parameter(opt) == *key) else {
            let mut names: Vec<String> = args
                .iter()
                .filter(|arg| !arg.name.is_empty())
                .map(|arg| arg.name.to_string())
                .collect();
            names.extend(options.iter().map(|opt| parameter(opt)));
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let suggestion = match closest(key, &names) {
                Some(name) => format!("; did you mean `{name}`?"),
                None if names.is_empty() => "; it takes none".to_string(),
                None => format!("; it takes {}", names.join(", ")),
            };
            return Err(Failure::usage(
                CLI0002,
                &[
                    ("option", key),
                    ("command", command.name),
                    ("suggestion", &suggestion),
                ],
                &[("command", command.name)],
            ));
        };
        if opt.tool_list {
            // `["fill Quantity=2", "click Add"]` is `--fill=Quantity=2 --click=Add`, in order.
            let Value::Array(items) = value else {
                return Err(Failure::usage(
                    CLI0004,
                    &[
                        ("value", &as_argument(value)),
                        ("option", key),
                        (
                            "expected",
                            "an array of actions, `[\"fill Quantity=2\", \"click Add\"]`",
                        ),
                    ],
                    &[],
                ));
            };
            for item in items {
                let item = as_argument(item);
                let (name, rest) = item.split_once(' ').unwrap_or((&item, ""));
                argv.push(format!("--{name}={rest}"));
            }
            continue;
        }
        if opt.repeated {
            // The value is not said: it may be a secret.
            let Value::Array(items) = value else {
                return Err(Failure::usage(
                    CLI0004,
                    &[("value", "…"), ("option", key), ("expected", "an array")],
                    &[],
                ));
            };
            for item in items {
                argv.push(format!("{}={}", opt.name, as_argument(item)));
            }
            continue;
        }
        match (opt.value, value) {
            (None, Value::Bool(true)) => argv.push(opt.name.to_string()),
            (None, _) => {}
            (Some(_), value) => argv.push(format!("{}={}", opt.name, as_argument(value))),
        }
    }
    Ok(argv)
}

/// A parameter as the command line writes it: text as it is, anything else as JSON.
fn as_argument(value: &Value) -> String {
    match value {
        Value::Text(text) => text.clone(),
        value => {
            let mut out = String::new();
            json::write_value(&mut out, value);
            out
        }
    }
}

/// A tool's result: the text the model reads.
fn answer(text: String, is_error: bool) -> Value {
    object(vec![
        (
            "content",
            Value::Array(vec![object(vec![
                ("type", string("text")),
                ("text", Value::Text(text)),
            ])]),
        ),
        ("isError", Value::Bool(is_error)),
    ])
}

fn error(id: Value, code: i64, message: &str) -> Value {
    object(vec![
        ("jsonrpc", string("2.0")),
        ("id", id),
        (
            "error",
            object(vec![
                ("code", Value::Number(json::Number::Integer(code))),
                ("message", string(message)),
            ]),
        ),
    ])
}

fn object(fields: Vec<(&str, Value)>) -> Value {
    Value::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

fn string(text: &str) -> Value {
    Value::Text(text.to_string())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::value::array;

    /// A machine with nothing installed.
    struct Bare;

    impl Machine for Bare {
        fn installed(&self, _: &str) -> bool {
            false
        }
        fn docker_running(&self) -> bool {
            false
        }
        fn os(&self) -> String {
            "Linux".into()
        }
        fn run(&self, _: &str, _: &[&str], _: &Path) -> Result<(), String> {
            Ok(())
        }
        fn output(
            &self,
            _: &str,
            _: &[&str],
            _: &Path,
            _: &[(String, String)],
        ) -> Result<String, String> {
            Ok(String::new())
        }
    }

    /// What the server answers to these messages, one value per answer.
    fn exchange(messages: &[&str]) -> Vec<Value> {
        let input = messages.join("\n");
        let mut output = Vec::new();
        serve(
            &mut input.as_bytes(),
            &mut output,
            &std::env::temp_dir(),
            &Bare,
        );
        String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| json::parse(line.as_bytes()).unwrap())
            .collect()
    }

    fn call(name: &str, arguments: &str) -> Value {
        let message = format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"{name}","arguments":{arguments}}}}}"#
        );
        let [answer] = exchange(&[&message]).try_into().unwrap();
        get(&answer, "result").unwrap().clone()
    }

    fn content(result: &Value) -> &str {
        text(&array(result, "content")[0], "text").unwrap()
    }

    fn is_error(result: &Value) -> bool {
        get(result, "isError") == Some(&Value::Bool(true))
    }

    #[test]
    fn the_version_is_the_clients_when_served() {
        let initialize = |version: &str| {
            let message = format!(
                r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"{version}"}}}}"#
            );
            let [answer] = exchange(&[&message]).try_into().unwrap();
            let result = get(&answer, "result").unwrap().clone();
            text(&result, "protocolVersion").unwrap().to_string()
        };
        assert_eq!(initialize("2025-06-18"), "2025-06-18");
        assert_eq!(initialize("2024-11-05"), VERSIONS[0]);
    }

    #[test]
    fn notifications_get_no_answer_and_mistakes_their_error() {
        let answers = exchange(&[
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "",
            "not json",
            r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"resources/list"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"new"}}"#,
        ]);
        let codes: Vec<Option<Value>> = answers
            .iter()
            .map(|answer| {
                get(answer, "error")
                    .and_then(|error| get(error, "code"))
                    .cloned()
            })
            .collect();
        let code = |n: i64| Some(Value::Number(json::Number::Integer(n)));
        assert_eq!(
            codes,
            [
                code(PARSE_ERROR),
                code(INVALID_REQUEST),
                code(METHOD_NOT_FOUND),
                None,
                code(INVALID_PARAMS)
            ]
        );
        assert_eq!(
            get(&answers[3], "id"),
            Some(&Value::Number(json::Number::Integer(3)))
        );
    }

    /// The tools are the commands for agents that say so, each with the schema of its
    /// arguments and options; `audit --hook` stays a command-line option.
    #[test]
    fn tools_are_the_commands_for_agents() {
        let [answer] = exchange(&[r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#])
            .try_into()
            .unwrap();
        let tools = array(get(&answer, "result").unwrap(), "tools").to_vec();
        let names: Vec<&str> = tools
            .iter()
            .map(|tool| text(tool, "name").unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "dev",
                "check",
                "introspect",
                "search",
                "routes",
                "schema",
                "migrate",
                "rename",
                "generate",
                "add",
                "remove",
                "seed",
                "test",
                "run",
                "audit",
                "fix",
                "build",
                "why",
                "logs",
                "mails",
                "jobs",
                "page",
                "call",
                "trace",
                "config",
                "explain",
                "approve",
                "approvals"
            ]
        );
        // A tool that changes the project says so.
        let read_only = |name: &str| {
            let tool = tools
                .iter()
                .find(|tool| text(tool, "name") == Some(name))
                .unwrap();
            get(get(tool, "annotations").unwrap(), "readOnlyHint").cloned()
        };
        assert_eq!(read_only("migrate"), Some(Value::Bool(false)));
        assert_eq!(read_only("audit"), Some(Value::Bool(false)));
        assert_eq!(read_only("approvals"), Some(Value::Bool(true)));
        for command in COMMANDS.iter().filter(|command| command.tool.is_some()) {
            assert!(
                command.for_agents,
                "`{}` is a tool, not for agents",
                command.name
            );
        }
        let schema = |name: &str| {
            let tool = tools
                .iter()
                .find(|tool| text(tool, "name") == Some(name))
                .unwrap();
            get(tool, "inputSchema").unwrap().clone()
        };
        let why = schema("why");
        assert_eq!(
            array(&why, "required"),
            [Value::Text("method".into()), Value::Text("path".into())]
        );
        let check = schema("check");
        let properties = get(&check, "properties").unwrap();
        assert!(get(properties, "ci").is_some());
        assert!(get(properties, "hook").is_none());
        // `config` always runs `config check`: only its option is a parameter.
        let config = schema("config");
        let Some(Value::Object(properties)) = get(&config, "properties") else {
            panic!("{config:?}");
        };
        let names: Vec<&str> = properties.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["env"]);
        let logs = schema("logs");
        let level = get(get(&logs, "properties").unwrap(), "level").unwrap();
        assert_eq!(array(level, "enum").len(), 4);
    }

    #[test]
    fn a_tool_answers_as_its_command() {
        let result = call("explain", r#"{"code":"HTTP0003"}"#);
        assert!(!is_error(&result));
        assert!(content(&result).starts_with("HTTP0003  No route"));
        // The text only: an agent would give the model the data instead.
        assert!(get(&result, "structuredContent").is_none());

        let result = call("search", r#"{"name":"Router"}"#);
        assert!(content(&result).starts_with("Balise has no `Router`: it comes from Axum"));
    }

    #[test]
    fn a_failure_is_a_tool_error_with_its_code() {
        let result = call("why", r#"{"method":"GET"}"#);
        assert!(is_error(&result));
        assert!(content(&result).starts_with("CLI0003: "));

        let result = call("logs", r#"{"levl":"warn"}"#);
        assert!(is_error(&result));
        assert!(content(&result).contains("did you mean `level`?"));

        // An option for a hook only is not a parameter.
        let result = call("check", r#"{"hook":true}"#);
        assert!(content(&result).starts_with("CLI0002: `hook` is not an option of `balise check`"));

        // Outside a project.
        let result = call("routes", "{}");
        assert!(content(&result).starts_with("CLI0010: "));
    }

    #[test]
    fn a_page_takes_a_window_a_theme_a_time_zone_a_safe_area_and_what_to_read() {
        let (command, args) = tools().find(|(command, _)| command.name == "page").unwrap();
        let schema = describe((command, args));
        let properties = get(get(&schema, "inputSchema").unwrap(), "properties").unwrap();
        for name in [
            "phone",
            "width",
            "height",
            "theme",
            "timezone",
            "safe_area",
            "inspect",
            "style",
            "screenshot",
        ] {
            assert!(get(properties, name).is_some(), "{name}");
        }
        assert_eq!(
            text(get(properties, "phone").unwrap(), "type"),
            Some("boolean")
        );
        assert_eq!(
            text(get(properties, "screenshot").unwrap(), "type"),
            Some("boolean")
        );
        assert_eq!(
            text(get(properties, "width").unwrap(), "type"),
            Some("string")
        );
        let theme = get(get(properties, "theme").unwrap(), "enum").unwrap();
        assert_eq!(
            theme,
            &Value::Array(vec![
                Value::Text("light".into()),
                Value::Text("dark".into())
            ])
        );
        let given = vec![
            ("path".to_string(), Value::Text("/orders".into())),
            ("phone".to_string(), Value::Bool(true)),
            ("theme".to_string(), Value::Text("dark".into())),
            (
                "safe_area".to_string(),
                Value::Text("top=47,bottom=34".into()),
            ),
            ("inspect".to_string(), Value::Text(".phone-shell".into())),
            ("screenshot".to_string(), Value::Bool(true)),
        ];
        assert_eq!(
            command_line(command, args, &given).unwrap(),
            [
                "page",
                "/orders",
                "--phone",
                "--theme=dark",
                "--safe-area=top=47,bottom=34",
                "--inspect=.phone-shell",
                "--screenshot"
            ]
        );
    }

    #[test]
    fn the_headers_of_a_call_are_an_array_and_the_bearer_a_string() {
        let (command, args) = tools().find(|(command, _)| command.name == "call").unwrap();
        let tool = describe((command, args));
        let properties = get(get(&tool, "inputSchema").unwrap(), "properties").unwrap();
        let header = get(properties, "header").unwrap();
        assert_eq!(text(header, "type"), Some("array"));
        assert_eq!(text(get(header, "items").unwrap(), "type"), Some("string"));
        let bearer = get(properties, "bearer").unwrap();
        assert_eq!(text(bearer, "type"), Some("string"));
        assert!(get(properties, "H").is_none());

        let given = vec![
            ("method".to_string(), string("GET")),
            ("path".to_string(), string("/api/orders")),
            (
                "header".to_string(),
                Value::Array(vec![string("X-B: 2"), string("X-A: a=1")]),
            ),
            ("bearer".to_string(), string("dev-secret")),
        ];
        assert_eq!(
            command_line(command, args, &given).unwrap(),
            [
                "call",
                "GET",
                "/api/orders",
                "--header=X-B: 2",
                "--header=X-A: a=1",
                "--bearer=dev-secret"
            ]
        );
        let result = call(
            "call",
            r#"{"method":"GET","path":"/","header":"Authorization: Bearer s3cret"}"#,
        );
        assert!(is_error(&result));
        assert!(content(&result).starts_with("CLI0004: "));
        assert!(!content(&result).contains("s3cret"));
    }

    #[test]
    fn the_actions_of_a_page_are_one_ordered_array_of_the_command_lines_words() {
        let (command, args) = tools().find(|(command, _)| command.name == "page").unwrap();
        let given = vec![
            ("path".to_string(), Value::Text("/orders/new".into())),
            ("session".to_string(), Value::Text("ann".into())),
            (
                "actions".to_string(),
                Value::Array(vec![
                    Value::Text("fill Quantity=2".into()),
                    Value::Text("click Add".into()),
                    Value::Text("click Create".into()),
                ]),
            ),
        ];
        assert_eq!(
            command_line(command, args, &given).unwrap(),
            [
                "page",
                "/orders/new",
                "--session=ann",
                "--fill=Quantity=2",
                "--click=Add",
                "--click=Create"
            ]
        );
        // The answers to dialogs are actions too.
        let dialogs = vec![(
            "actions".to_string(),
            Value::Array(
                [
                    "click Delete",
                    "dialog accept",
                    "click Rename",
                    "dialog accept=New name",
                ]
                .map(|action| Value::Text(action.into()))
                .to_vec(),
            ),
        )];
        assert_eq!(
            command_line(command, args, &dialogs).unwrap(),
            [
                "page",
                "--click=Delete",
                "--dialog=accept",
                "--click=Rename",
                "--dialog=accept=New name"
            ]
        );
        // Wait, point-click and drag actions pass through to their CLI flags in order.
        let pointer = vec![(
            "actions".to_string(),
            Value::Array(
                [
                    "fill Search=Lyon",
                    "wait 500ms",
                    "click canvas@50%,50%",
                    "drag Radius handle -> +100,0",
                ]
                .map(|action| Value::Text(action.into()))
                .to_vec(),
            ),
        )];
        assert_eq!(
            command_line(command, args, &pointer).unwrap(),
            [
                "page",
                "--fill=Search=Lyon",
                "--wait=500ms",
                "--click=canvas@50%,50%",
                "--drag=Radius handle -> +100,0",
            ]
        );
        // An action that is none of these is the command line's own refusal.
        let hover = vec![(
            "actions".to_string(),
            Value::Array(vec![Value::Text("hover Add".into())]),
        )];
        let argv = command_line(command, args, &hover).unwrap();
        assert_eq!(argv, ["page", "--hover=Add"]);
        let tool = describe((command, args));
        let actions = get(
            get(get(&tool, "inputSchema").unwrap(), "properties").unwrap(),
            "actions",
        );
        assert_eq!(text(actions.unwrap(), "type"), Some("array"));
        let not_a_list = vec![("actions".to_string(), Value::Text("fill a=b".into()))];
        assert!(command_line(command, args, &not_a_list).is_err());
    }
}
