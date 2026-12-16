//! `balise page <path> [--as <user>] [--fill "label=value"] [--click "text"]`: a page of the
//! front end rendered in a headless browser, on the app `balise dev` runs, and what it showed:
//! its text, its links, the values of its fields, its console errors, its calls to the API
//! with their status, and the channels it listens to. The actions run in order once the page
//! has settled, each by the page's own script, and the report is of the page they lead to. The browser is the `browser` service of
//! `compose.yaml`, started at the first use; the page's own script, added by `balise dev`,
//! says once the page has settled.

use std::fmt::Write as _;
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

use balise_core::error_codes::{
    self, CLI0004, DEV0023, DEV0024, DEV0027, DEV0031, DEV0032, DEV0033, EXT0001,
};
use balise_core::json::{Number, Value};
use balise_core::sessions::{self, Jar};
use balise_core::text::format_duration;

use crate::args::{Arg, Opt, Parsed};
use crate::dev::docker::Compose;
use crate::value::{get, number, text};
use crate::{Command, Context, Failure, Report, journal, missing, project};

pub const COMMAND: Command = Command {
    name: "page",
    summary: "Render a page of the front end in a headless browser, on the app `balise dev` runs: its text, its links, the values of its fields, its console errors, its calls to the API with their status, and the channels it listens to. `--as` signs in as a user of the dev database. `--fill` and `--click` act on the page as a person does, in order, once it has settled, and the report is of the page they lead to, with the calls they made; the whole rendering, actions included, has `page.timeout` (15 s): a longer flow raises it in `balise.toml`.",
    arguments: "<path>",
    options: &[
        Opt::value(
            "--as",
            "identifier",
            &[],
            "the email or username of the user to sign in as, without a password, and without the checks of sign-in: an account whose email is not confirmed, which a real sign-in refuses (AUTH0002), is signed in anyway, with a note; without it, a visitor",
        ),
        Opt::value(
            "--fill",
            "label=value",
            &[],
            "type into a field, as a person does; repeatable, run in order with `--click`. The field is found by its label, else its `name` (a list's lines: `lines.1.product`), else its placeholder, whole, ignoring case and extra spaces. A checkbox or a radio takes `checked` or `not checked`, a select an option's text or value. Several fields (DEV0032) or none (DEV0031) stop the run",
        )
        .cli_only(),
        Opt::value(
            "--click",
            "text",
            &[],
            "press the button, link or control whose visible text (or aria-label) is this, whole, ignoring case and extra spaces; a checkbox's label clicks it; repeatable, in order with `--fill`. The report is of the page it leads to",
        )
        .cli_only(),
        Opt::value(
            "--session",
            "name",
            &[],
            "keep the session in `.balise/dev/sessions/<name>.json` for the next `balise page` and `balise call` that pass the same name: the sign-in of `--as` (which replaces it), and the cookies the app sets, such as the session a confirmation page opens. Without it nothing is kept. A name is lower-case letters, digits, `-` and `_`, up to 32",
        ),
        Opt::tool_list(
            "--actions",
            "what to do on the page, in order, once it has settled: `[\"fill Quantity=2\", \"click Add\", \"click Create\"]`; `fill label=value` and `click text` as the command line's `--fill` and `--click`",
        ),
    ],
    for_agents: true,
    tool: Some(&[Arg::required(
        "path",
        "the page's path, as the browser's address bar shows it: `/orders/42`",
    )]),
    // A click can send what the page sends: a change of the dev database.
    exclusive: &[],
    writes: true,
    run,
};

/// The page's text shown, at most: more is cut, and said.
const MAX_TEXT: usize = 8000;

/// How long the CLI waits past `page.timeout`: the page's script sends what it saw just
/// before it, and the journal takes a moment.
const MARGIN: Duration = Duration::from_secs(3);

/// How long the browser's port takes to answer once its container runs.
const BROWSER_START: Duration = Duration::from_secs(10);

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let Some(path) = parsed.positionals.first() else {
        return Err(missing("page", "the page's path", "balise page /orders"));
    };
    if !path.starts_with('/') || path.starts_with("//") {
        return Err(Failure::usage(
            CLI0004,
            &[
                ("value", path),
                ("option", "<path>"),
                (
                    "expected",
                    "a path of the app that starts with `/`, such as `/orders`",
                ),
            ],
            &[],
        ));
    }
    let user = parsed.value("--as");
    let actions = actions(parsed)?;
    let session = session_name(parsed)?;
    let root = project::require(&context.cwd, "page")?;
    if !crate::dev::front::wanted(&root) {
        return Err(Failure::problem(DEV0024, &[], &[]));
    }
    let variables: Vec<(String, String)> = std::env::vars().collect();
    let config = project::loaded(&root, &variables)
        .map_err(|mut events| Failure::from_event(events.remove(0)))?;
    let mut compose = Compose::new(&root, context.machine, false)?;
    // In the app's container, which the browser reaches by its name; else on this machine,
    // `balise dev --native`.
    let app = match compose.running(context.machine)? {
        true => {
            compose.attach(context.machine);
            format!("http://dev-app:{}", compose.port())
        }
        false if listens(compose.port()) => {
            format!("http://host.docker.internal:{}", compose.port())
        }
        false => return Err(Failure::problem(DEV0023, &[], &[])),
    };
    // A front end that does not listen yet cannot load the page: said now, with why, and not
    // after the timeout.
    let waiting = match crate::dev::ready::front_now(&root) {
        crate::dev::ready::Front::Ready => None,
        crate::dev::ready::Front::Starting(cause) => {
            Some(format!("{cause}: `balise dev status` waits for it"))
        }
        crate::dev::ready::Front::Failed(failure) => Some(format!(
            "the front end does not run, {}: {}",
            failure.code.code(),
            failure.message
        )),
    };
    if let Some(cause) = waiting {
        let mut failure = Failure::problem(
            DEV0027,
            &[("page", path), ("timeout", "0 s"), ("cause", &cause)],
            &[(
                "fix",
                "Run `balise dev status`: it waits until the front end listens, or says why it does not. `balise logs` has its lines.",
            )],
        );
        failure.message = format!("`{path}` was not opened: {cause}");
        return Err(failure);
    }
    let browser = compose.browser_up(context.machine)?;
    wait_for_browser(&browser)?;

    let token = token();
    let pages = root
        .join(balise_core::journal::DIR)
        .join(balise_core::journal::PAGES);
    let asked = pages.join(format!("{token}.json"));
    let mut request = vec![
        ("to".to_string(), Value::String(path.clone())),
        (
            "settle_ms".to_string(),
            Value::Number(Number::Unsigned(config.page_timeout.as_millis() as u64)),
        ),
    ];
    if let Some(user) = user {
        request.push(("as".to_string(), Value::String(user.to_string())));
    }
    if !actions.is_empty() {
        let list = actions.iter().cloned().map(Value::String).collect();
        request.push(("actions".to_string(), Value::Array(list)));
    }
    if let Some(name) = session {
        request.push(("session".to_string(), Value::String(name.to_string())));
    }
    let mut body = String::new();
    balise_core::json::write_value(&mut body, &Value::Object(request));
    std::fs::create_dir_all(&pages)
        .and_then(|()| std::fs::write(&asked, body))
        .map_err(|error| unexpected(&format!("cannot write {}: {error}", asked.display())))?;

    let enter = format!("{app}/__balise/page/enter?token={token}");
    let opened = http(&browser, "PUT", &format!("/json/new?{enter}"));
    let tab = opened
        .as_deref()
        .and_then(|body| balise_core::json::parse(body.as_bytes()).ok())
        .and_then(|tab| text(&tab, "id").map(str::to_string));
    let Some(tab) = tab else {
        let _ = std::fs::remove_file(&asked);
        return Err(unexpected("the headless browser did not open a tab"));
    };
    let found = wait_for_report(&root, &token, config.page_timeout + MARGIN);
    let _ = http(&browser, "GET", &format!("/json/close/{tab}"));
    // Never read: the page did not even start.
    let unread = std::fs::remove_file(&asked).is_ok();
    let Some(mut found) = found else {
        let cause = match unread {
            true => "the app never received the browser",
            false => "the page never reported: it did not load, or its scripts failed first",
        };
        return Err(Failure::problem(
            DEV0027,
            &[
                ("page", path),
                ("timeout", &format_duration(config.page_timeout)),
                ("cause", cause),
            ],
            &[(
                "fix",
                "Read `balise logs`: the front end's dev server, or the app, says why the page did not load.",
            )],
        ));
    };
    // What the app said of the session `--as` opened, said with the page.
    if let (Value::Object(fields), Some(notes)) = (&mut found, session_notes(&root, &token)) {
        fields.push(("notes".into(), notes));
    }
    if let Some(failed) = get(&found, "failed") {
        return Err(from_event(failed));
    }
    // What the session keeps after this rendering, said with the page.
    if let (Value::Object(fields), Some(name)) = (&mut found, session) {
        let jar = Jar::read(&root.join(balise_core::journal::DIR), name);
        fields.push((
            "session".into(),
            Value::String(session_line(name, jar.as_ref())),
        ));
    }
    if let Some(action) = get(&found, "failed_action").filter(|action| **action != Value::Null) {
        let mut failure = refused_action(action, path);
        failure.message = format!("{}\n\n{}", failure.message, show(&found, path, user));
        return Err(failure);
    }
    if get(&found, "settled") == Some(&Value::Bool(false)) {
        let waiting: Vec<String> = calls(&found)
            .filter(|call| get(call, "status").is_none_or(|s| *s == Value::Null))
            .filter(|call| get(call, "cancelled") != Some(&Value::Bool(true)))
            .map(|call| {
                format!(
                    "`{} {}`",
                    text(call, "method").unwrap_or("GET"),
                    text(call, "path").unwrap_or_default()
                )
            })
            .collect();
        let (cause, fix) = match waiting.is_empty() {
            true => match grouped(calls(&found).map(|call| (call_line(call), None)))
                .into_iter()
                .max_by_key(|(_, _, times)| *times)
            {
                Some((line, _, times)) => {
                    let call = line.split(" → ").next().unwrap_or_default().to_string();
                    (
                        format!("it kept calling, `{call}` {times} times"),
                        format!(
                            "Find what calls `{call}` again and again: a hook whose key or options change at each render, or a timer. A page that polls on purpose settles in its tests, not here."
                        ),
                    )
                }
                None => (
                    "it was still loading".to_string(),
                    "Read `balise logs`: a script of the page may still be loading, from the front end's dev server.".to_string(),
                ),
            },
            false => (
                format!("{} waiting", waiting.join(", ")),
                format!(
                    "Find why {} does not answer: `balise logs` has its request. A page slow on this machine, and not wrong, gets a longer `page.timeout` in `balise.toml`.",
                    waiting[0]
                ),
            ),
        };
        let mut failure = Failure::problem(
            DEV0027,
            &[
                ("page", path),
                ("timeout", &format_duration(config.page_timeout)),
                ("cause", &cause),
            ],
            &[("fix", &fix)],
        );
        failure.message = format!("{}\n\n{}", failure.message, show(&found, path, user));
        return Err(failure);
    }
    Ok(Report::new(
        show(&found, path, user),
        data(&found, path, user),
    ))
}

/// The actions asked, in the order of the command line: `fill label=value`, `click text`.
fn actions(parsed: &Parsed) -> Result<Vec<String>, Failure> {
    let mut out = Vec::new();
    for (name, value) in &parsed.values {
        match *name {
            "--fill" => {
                let labeled = value
                    .split_once('=')
                    .is_some_and(|(label, _)| !label.trim().is_empty());
                if !labeled {
                    return Err(Failure::usage(
                        CLI0004,
                        &[
                            ("value", value),
                            ("option", "--fill"),
                            ("expected", "a label and a value, `\"Quantity=2\"`"),
                        ],
                        &[],
                    ));
                }
                out.push(format!("fill {value}"));
            }
            "--click" => {
                if value.trim().is_empty() {
                    return Err(Failure::usage(
                        CLI0004,
                        &[
                            ("value", value),
                            ("option", "--click"),
                            ("expected", "the text of a button or a link, `\"Create\"`"),
                        ],
                        &[],
                    ));
                }
                out.push(format!("click {value}"));
            }
            _ => {}
        }
    }
    Ok(out)
}

/// The name given to `--session`, when it is one.
pub(crate) fn session_name(parsed: &Parsed) -> Result<Option<&str>, Failure> {
    match parsed.value("--session") {
        Some(name) if !sessions::valid_name(name) => Err(Failure::usage(
            CLI0004,
            &[
                ("value", name),
                ("option", "--session"),
                (
                    "expected",
                    "lower-case letters, digits, `-` and `_`, up to 32, such as `ann`",
                ),
            ],
            &[],
        )),
        name => Ok(name),
    }
}

/// What a command says of the session it kept: who it is, and how to go on with it.
pub(crate) fn session_line(name: &str, jar: Option<&Jar>) -> String {
    let who = match jar {
        Some(Jar {
            user: Some(user), ..
        }) => format!("signed in as {user}"),
        Some(jar) if !jar.cookies.is_empty() => format!(
            "cookies {}",
            jar.cookies
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => "nothing set yet".to_string(),
    };
    format!(
        "`{name}` kept in .balise/dev/sessions ({who}); `--session {name}` continues it, with `balise page` or `balise call`"
    )
}

/// The failure of an action the page's script could not do, with what the page has.
fn refused_action(action: &Value, path: &str) -> Failure {
    let kind = text(action, "kind").unwrap_or("fill");
    let given = text(action, "text").unwrap_or_default();
    let label = given
        .split_once('=')
        .filter(|_| kind == "fill")
        .map_or(given, |(l, _)| l);
    let detail = text(action, "detail").unwrap_or_default();
    let candidates: Vec<String> = match get(action, "candidates") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Value::String(item) => Some(format!("`{item}`")),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let what = match kind {
        "fill" => "fields",
        _ => "controls",
    };
    let list = match candidates.is_empty() {
        true => format!("The page shows no {what}."),
        false => format!("The page has these {what}: {}.", candidates.join(", ")),
    };
    let quoted = format!("\"{given}\"");
    match text(action, "cause") {
        Some("none") => {
            let fix = match kind {
                "fill" => {
                    "Use one of these labels or names as written; if the field comes after another action (a click on Add, a page that loads it), put that action first."
                }
                _ => {
                    "Use the text of one of these controls as the page shows it, whole; if it appears after another action, put that action first."
                }
            };
            Failure::problem(
                DEV0031,
                &[
                    ("page", path),
                    ("action", kind),
                    ("text", &quoted),
                    ("have", &list),
                ],
                &[("fix", fix)],
            )
        }
        Some("several") => {
            let fix = match kind {
                "fill" => format!(
                    "Name the field by its `name`, the part in brackets, which tells a list's lines apart: `--fill \"lines.1.product=pear\"`; `{label}` is the label of several."
                ),
                _ => "Change the page so that two controls do not say the same, or click the one that is alone with its text.".to_string(),
            };
            Failure::problem(
                DEV0032,
                &[
                    ("page", path),
                    ("action", kind),
                    ("text", &quoted),
                    ("count", &candidates.len().to_string()),
                    ("have", &candidates.join(", ")),
                ],
                &[("fix", &fix)],
            )
        }
        _ => {
            let cause = match candidates.is_empty() {
                true => detail.to_string(),
                false => format!("{detail}; it has {}", candidates.join(", ")),
            };
            Failure::problem(
                DEV0033,
                &[
                    ("page", path),
                    ("action", kind),
                    ("text", &quoted),
                    ("cause", &cause),
                ],
                &[(
                    "fix",
                    "Do what the page allows: a field or a control that is disabled waits for an earlier action (a field filled, a form sent), a file is not filled, a checkbox is `checked` or `not checked`, a select takes one of its options.",
                )],
            )
        }
    }
}

/// The page as an agent reads it: who saw it, its text, its errors, its calls.
fn show(found: &Value, path: &str, user: Option<&str>) -> String {
    let mut out = match user {
        Some(user) => format!("{path}, signed in as {user}"),
        None => format!("{path}, as a visitor"),
    };
    for note in list(found, "notes") {
        if let Value::String(note) = note {
            let _ = write!(out, "\nnote: {note}");
        }
    }
    if let Some(session) = text(found, "session") {
        let _ = write!(out, "\nsession: {session}");
    }
    let actions = list(found, "actions");
    if !actions.is_empty() {
        out.push_str("\n\nActions:");
        for action in actions {
            let _ = write!(
                out,
                "\n  {} {}",
                text(action, "kind").unwrap_or_default(),
                text(action, "text").unwrap_or_default()
            );
        }
    }
    let visited: Vec<&str> = list(found, "visited")
        .iter()
        .filter_map(|page| match page {
            Value::String(page) => Some(page.as_str()),
            _ => None,
        })
        .collect();
    if visited.len() > 1 {
        let _ = write!(out, "\n\nPages: {}", visited.join(" → "));
    }
    let (shown, cut) = page_text(found);
    out.push_str("\n\nText:\n");
    match shown.trim() {
        "" => out.push_str("  (none)\n"),
        shown => {
            for line in shown.lines().filter(|line| !line.trim().is_empty()) {
                let _ = writeln!(out, "  {}", line.trim_end());
            }
        }
    }
    if cut > 0 {
        let _ = writeln!(out, "  … {cut} more characters");
    }
    // Where the page leads, and what its forms hold: shown when it has some.
    let links = list(found, "links");
    if !links.is_empty() {
        let _ = writeln!(out, "\nLinks ({}):", links.len());
        for link in links {
            let label = text(link, "text")
                .filter(|t| !t.is_empty())
                .unwrap_or("(no text)");
            let _ = writeln!(
                out,
                "  {label} → {}",
                text(link, "href").unwrap_or_default()
            );
        }
    }
    let fields = list(found, "fields");
    if !fields.is_empty() {
        let _ = writeln!(out, "\nFields ({}):", fields.len());
        for field in fields {
            let value = match text(field, "value").unwrap_or_default() {
                "" => "(empty)".to_string(),
                value => format!("\"{value}\""),
            };
            let disabled = match get(field, "disabled") == Some(&Value::Bool(true)) {
                true => ", disabled",
                false => "",
            };
            let _ = writeln!(
                out,
                "  {}: {value}{disabled}",
                text(field, "label").unwrap_or("a field")
            );
        }
    }
    let errors: Vec<&Value> = match get(found, "errors") {
        Some(Value::Array(errors)) => errors.iter().collect(),
        _ => Vec::new(),
    };
    match errors.len() {
        0 => out.push_str("\nConsole errors: none\n"),
        count => {
            let _ = writeln!(out, "\nConsole errors ({count}):");
            let lines = errors.iter().map(|error| {
                let message = text(error, "message").unwrap_or_default();
                match text(error, "location") {
                    Some(location) => (format!("{message}, at {location}"), None),
                    None => (message.to_string(), None),
                }
            });
            for (line, _, times) in grouped(lines) {
                let _ = writeln!(out, "  {line}{}", repeated(times));
            }
        }
    }
    let calls: Vec<&Value> = calls(found).collect();
    match calls.len() {
        0 => out.push_str("\nAPI calls: none"),
        count => {
            let _ = write!(out, "\nAPI calls ({count}):");
            let lines = calls
                .iter()
                .map(|call| (call_line(call), text(call, "request_id")));
            for (line, request_id, times) in grouped(lines) {
                let _ = write!(out, "\n  {line}{}", repeated(times));
                if let Some(id) = request_id {
                    let _ = write!(out, ", `balise trace {id}`");
                }
            }
        }
    }
    // The channels the page listens to, and what the API answered for each.
    let channels = list(found, "channels");
    if !channels.is_empty() {
        let _ = write!(out, "\n\nChannels ({}):", channels.len());
        for channel in channels {
            let _ = write!(
                out,
                "\n  {} → {}",
                text(channel, "channel").unwrap_or_default(),
                text(channel, "state").unwrap_or("connecting")
            );
        }
    }
    out
}

/// The items of a list of the report, none when it has none.
fn list<'a>(found: &'a Value, key: &str) -> &'a [Value] {
    match get(found, key) {
        Some(Value::Array(items)) => items,
        _ => &[],
    }
}

/// A call as it is shown: `GET /api/orders → 401 AUTH0004`.
fn call_line(call: &Value) -> String {
    let status = match get(call, "status") {
        Some(Value::Number(_)) if number(call, "status") == 0 => "failed, no answer".to_string(),
        Some(Value::Number(_)) => number(call, "status").to_string(),
        _ if get(call, "cancelled") == Some(&Value::Bool(true)) => {
            "cancelled by the page".to_string()
        }
        _ => "waiting".to_string(),
    };
    let mut line = format!(
        "{} {} → {status}",
        text(call, "method").unwrap_or("GET"),
        text(call, "path").unwrap_or_default()
    );
    if let Some(code) = text(call, "code") {
        let _ = write!(line, " {code}");
    }
    line
}

/// The same lines once, in the order they first came, each with the `request_id` of its
/// last time and how many times it came: React runs a page's effects twice in dev.
fn grouped<'a>(
    lines: impl Iterator<Item = (String, Option<&'a str>)>,
) -> Vec<(String, Option<&'a str>, usize)> {
    let mut out: Vec<(String, Option<&str>, usize)> = Vec::new();
    for (line, request_id) in lines {
        match out.iter_mut().find(|(seen, _, _)| *seen == line) {
            Some(seen) => {
                seen.2 += 1;
                seen.1 = request_id.or(seen.1);
            }
            None => out.push((line, request_id, 1)),
        }
    }
    out
}

fn repeated(times: usize) -> String {
    match times {
        1 => String::new(),
        times => format!(" ×{times}"),
    }
}

fn data(found: &Value, path: &str, user: Option<&str>) -> Value {
    let (shown, cut) = page_text(found);
    let kept = |key: &str| get(found, key).cloned().unwrap_or(Value::Array(Vec::new()));
    Value::Object(vec![
        ("page".into(), Value::String(path.to_string())),
        (
            "as".into(),
            user.map_or(Value::Null, |user| Value::String(user.to_string())),
        ),
        ("notes".into(), kept("notes")),
        (
            "session".into(),
            get(found, "session").cloned().unwrap_or(Value::Null),
        ),
        ("actions".into(), kept("actions")),
        ("visited".into(), kept("visited")),
        ("text".into(), Value::String(shown)),
        (
            "text_cut".into(),
            Value::Number(Number::Unsigned(cut as u64)),
        ),
        ("links".into(), kept("links")),
        ("fields".into(), kept("fields")),
        ("errors".into(), kept("errors")),
        ("calls".into(), kept("calls")),
        ("channels".into(), kept("channels")),
    ])
}

/// The page's text, at most [`MAX_TEXT`] characters, and how many more it has.
fn page_text(found: &Value) -> (String, usize) {
    let all = text(found, "text").unwrap_or_default();
    let count = all.chars().count();
    match count > MAX_TEXT {
        true => (all.chars().take(MAX_TEXT).collect(), count - MAX_TEXT),
        false => (all.to_string(), 0),
    }
}

fn calls(found: &Value) -> impl Iterator<Item = &Value> {
    match get(found, "calls") {
        Some(Value::Array(calls)) => calls.as_slice(),
        _ => &[],
    }
    .iter()
}

/// The failure the app recorded: a user unknown, no user model.
pub(crate) fn from_event(event: &Value) -> Failure {
    let code = text(event, "code").and_then(error_codes::find);
    match code {
        Some(code) => Failure {
            code,
            message: text(event, "message").unwrap_or_default().to_string(),
            fix: text(event, "fix").unwrap_or_default().to_string(),
            exit: 1,
        },
        None => unexpected(text(event, "message").unwrap_or("the rendering failed")),
    }
}

pub(crate) fn unexpected(cause: &str) -> Failure {
    Failure::problem(EXT0001, &[("cause", cause)], &[])
}

/// The journal's record of the rendering `token`, once the page sent it.
fn wait_for_report(root: &Path, token: &str, timeout: Duration) -> Option<Value> {
    let deadline = Instant::now() + timeout;
    loop {
        let found = journal::read(root)
            .unwrap_or_default()
            .into_iter()
            .find(|record| record.kind() == "page" && text(&record.value, "token") == Some(token));
        if let Some(record) = found {
            return Some(record.value);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The notes the app recorded for the session of the rendering `token`, when it has any.
fn session_notes(root: &Path, token: &str) -> Option<Value> {
    journal::read(root)
        .unwrap_or_default()
        .into_iter()
        .find(|record| record.kind() == "page_note" && text(&record.value, "token") == Some(token))
        .and_then(|record| get(&record.value, "notes").cloned())
}

/// Waits until the browser's port answers, once its container runs.
fn wait_for_browser(address: &str) -> Result<(), Failure> {
    let deadline = Instant::now() + BROWSER_START;
    while Instant::now() < deadline {
        if http(address, "GET", "/json/version").is_some() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(unexpected(&format!(
        "the headless browser does not answer on {address}"
    )))
}

/// Whether something listens on this machine's `port`: the app of `balise dev --native`.
pub(crate) fn listens(port: u16) -> bool {
    let address = (Ipv4Addr::LOCALHOST, port).into();
    TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok()
}

/// One request to the browser's port, `127.0.0.1:49153`: the body of its answer, when it
/// is a success.
fn http(address: &str, method: &str, path: &str) -> Option<String> {
    let mut stream = TcpStream::connect(address).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let host = address.split(':').next().unwrap_or("127.0.0.1");
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).ok()?;
    // Read up to the length the head gives: the browser may keep the connection open.
    let mut answer = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        if let Some(end) = answer.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&answer[..end]).to_string();
            let length = head.lines().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())?
            });
            if length.is_some_and(|length| answer.len() >= end + 4 + length) {
                break;
            }
        }
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => answer.extend_from_slice(&buffer[..read]),
        }
    }
    let answer = String::from_utf8_lossy(&answer);
    let (head, body) = answer.split_once("\r\n\r\n")?;
    let status = head.split(' ').nth(1)?;
    status.starts_with('2').then(|| body.to_string())
}

/// 128 bits for the rendering's token, from the seeds the standard library draws from the
/// system for its hash maps: a token another page of this machine cannot guess.
pub(crate) fn token() -> String {
    let mut out = String::new();
    for round in 0..2u64 {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u64(round);
        hasher.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |time| time.as_nanos()),
        );
        let _ = write!(out, "{:016x}", hasher.finish());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(json: &str) -> Value {
        balise_core::json::parse(json.as_bytes()).unwrap()
    }

    #[test]
    fn a_token_is_32_hexadecimal_digits_never_the_same() {
        let (one, two) = (token(), token());
        assert_eq!(one.len(), 32);
        assert!(one.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(one, two);
    }

    #[test]
    fn a_page_says_the_notes_of_its_session_under_who_saw_it() {
        let page = found(
            r#"{"settled":true,"text":"Orders\n","notes":["this account has not confirmed its email (AUTH0002)"]}"#,
        );
        assert!(
            show(&page, "/orders", Some("bob@example.com")).starts_with(
                "/orders, signed in as bob@example.com\nnote: this account has not confirmed its email (AUTH0002)\n\nText:"
            )
        );
        assert_eq!(
            get(&data(&page, "/orders", Some("bob@example.com")), "notes"),
            get(&page, "notes")
        );
    }

    #[test]
    fn a_page_shows_its_text_errors_and_calls() {
        let page = found(
            r#"{"kind":"page","token":"t","settled":true,"text":"Orders\n\nNo order yet\n","errors":[{"message":"x is undefined","location":"frontend/src/pages/Orders.tsx:12"}],"calls":[{"method":"GET","path":"/api/orders","status":200},{"method":"POST","path":"/api/orders","status":403,"code":"AUTH0002","request_id":"req_1"}]}"#,
        );
        assert_eq!(
            show(&page, "/orders", Some("ann@example.com")),
            "/orders, signed in as ann@example.com\n\nText:\n  Orders\n  No order yet\n\nConsole errors (1):\n  x is undefined, at frontend/src/pages/Orders.tsx:12\n\nAPI calls (2):\n  GET /api/orders → 200\n  POST /api/orders → 403 AUTH0002, `balise trace req_1`"
        );
        let empty =
            found(r#"{"kind":"page","token":"t","settled":true,"text":"","errors":[],"calls":[]}"#);
        assert_eq!(
            show(&empty, "/", None),
            "/, as a visitor\n\nText:\n  (none)\n\nConsole errors: none\n\nAPI calls: none"
        );
    }

    #[test]
    fn what_comes_again_is_shown_once_with_its_count() {
        let page = found(
            r#"{"text":"x","errors":[{"message":"boom","location":"frontend/src/a.tsx:3"},{"message":"boom","location":"frontend/src/a.tsx:3"}],"calls":[{"method":"GET","path":"/api/me","cancelled":true},{"method":"GET","path":"/api/orders","status":401,"code":"AUTH0004","request_id":"req_1"},{"method":"GET","path":"/api/orders","status":401,"code":"AUTH0004","request_id":"req_2"},{"method":"GET","path":"/api/me"}]}"#,
        );
        let shown = show(&page, "/", None);
        assert!(
            shown.ends_with("Console errors (2):\n  boom, at frontend/src/a.tsx:3 ×2\n\nAPI calls (4):\n  GET /api/me → cancelled by the page\n  GET /api/orders → 401 AUTH0004 ×2, `balise trace req_2`\n  GET /api/me → waiting"),
            "{shown}"
        );
    }

    #[test]
    fn links_fields_and_channels_are_shown_when_the_page_has_some() {
        let page = found(
            r#"{"text":"Orders","links":[{"text":"New order","href":"/orders/new"},{"text":"","href":"/orders/order_1"}],"fields":[{"label":"Quantity","value":"2","disabled":false},{"label":"Password","value":"(hidden)"},{"label":"Note","value":"","disabled":true}],"calls":[],"channels":[{"channel":"/orders/live","state":"open, 2 events"},{"channel":"/shops/1/live","state":"refused 403 SHP0001"}]}"#,
        );
        let shown = show(&page, "/orders", None);
        assert!(
            shown.contains("\n\nLinks (2):\n  New order → /orders/new\n  (no text) → /orders/order_1\n\nFields (3):\n  Quantity: \"2\"\n  Password: \"(hidden)\"\n  Note: (empty), disabled\n"),
            "{shown}"
        );
        assert!(
            shown.ends_with("API calls: none\n\nChannels (2):\n  /orders/live → open, 2 events\n  /shops/1/live → refused 403 SHP0001"),
            "{shown}"
        );
        // A page without them says nothing of them.
        let bare = show(&found(r#"{"text":"x"}"#), "/", None);
        assert!(
            !bare.contains("Links") && !bare.contains("Fields") && !bare.contains("Channels"),
            "{bare}"
        );
    }

    #[test]
    fn a_long_text_is_cut_and_said() {
        let long = "a".repeat(MAX_TEXT + 5);
        let page = found(&format!(r#"{{"text":"{long}"}}"#));
        let (shown, cut) = page_text(&page);
        assert_eq!((shown.len(), cut), (MAX_TEXT, 5));
        assert!(show(&page, "/", None).contains("  … 5 more characters\n"));
    }

    #[test]
    fn a_failure_the_app_recorded_keeps_its_code() {
        let failure = from_event(&found(
            r#"{"level":"error","code":"DEV0025","message":"`--as bob`: no user has this email","fix":"Use the email of a user."}"#,
        ));
        assert_eq!(failure.code.code(), "DEV0025");
        assert_eq!(failure.fix, "Use the email of a user.");
    }

    #[test]
    fn the_browser_port_answers_with_its_body() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            for (body, status) in [("{\"id\":\"T1\"}", "200 OK"), ("", "404 Not Found")] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        assert_eq!(
            http(&address, "PUT", "/json/new?http://app:3000/").as_deref(),
            Some("{\"id\":\"T1\"}")
        );
        assert_eq!(http(&address, "GET", "/json/close/T1"), None);
    }

    fn parsed(args: &[&str]) -> Result<Parsed, Failure> {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        crate::args::parse("page", &args, COMMAND.options, COMMAND.exclusive)
    }

    #[test]
    fn actions_run_in_the_order_the_command_line_gives_them() {
        let given = parsed(&[
            "/orders/new",
            "--fill",
            "Quantity=2",
            "--click",
            "Add",
            "--fill=Note=a=b",
            "--click",
            "Create",
        ])
        .unwrap();
        assert_eq!(
            actions(&given).unwrap(),
            [
                "fill Quantity=2",
                "click Add",
                "fill Note=a=b",
                "click Create"
            ]
        );
        assert!(actions(&parsed(&["/"]).unwrap()).unwrap().is_empty());
        for bad in [["--fill", "no value"], ["--fill", "=2"], ["--click", " "]] {
            let failure = actions(&parsed(&["/", bad[0], bad[1]]).unwrap()).unwrap_err();
            assert_eq!(failure.code.code(), "CLI0004");
        }
    }

    #[test]
    fn a_session_name_is_a_file_name_and_the_command_says_what_it_kept() {
        let name =
            |args: &[&str]| session_name(&parsed(args).unwrap()).map(|n| n.map(str::to_string));
        assert_eq!(
            name(&["/", "--session", "ann"]).unwrap().as_deref(),
            Some("ann")
        );
        assert_eq!(name(&["/"]).unwrap(), None);
        assert_eq!(
            name(&["/", "--session", "../x"]).unwrap_err().code.code(),
            "CLI0004"
        );
        let mut jar = Jar {
            user: Some("ann".into()),
            cookies: Vec::new(),
        };
        assert!(session_line("ann", Some(&jar)).starts_with(
            "`ann` kept in .balise/dev/sessions (signed in as ann); `--session ann` continues it"
        ));
        jar.user = None;
        jar.set("balise_session=abc");
        assert!(session_line("s", Some(&jar)).contains("(cookies balise_session)"));
        assert!(session_line("s", None).contains("(nothing set yet)"));
    }

    #[test]
    fn the_actions_and_the_way_they_went_are_shown() {
        let page = found(
            r#"{"text":"New order","actions":[{"kind":"fill","text":"Quantity=0"},{"kind":"click","text":"Create"}],"visited":["/orders/new","/orders/order_1"],"session":"`s` kept"}"#,
        );
        let shown = show(&page, "/orders/new", None);
        assert!(
            shown.starts_with("/orders/new, as a visitor\nsession: `s` kept\n\nActions:\n  fill Quantity=0\n  click Create\n\nPages: /orders/new → /orders/order_1\n\nText:"),
            "{shown}"
        );
        assert_eq!(
            get(&data(&page, "/orders/new", None), "visited"),
            get(&page, "visited")
        );
    }

    #[test]
    fn an_action_that_cannot_be_done_has_its_own_code_and_lists_what_the_page_has() {
        let refused = |json: &str| refused_action(&found(json), "/restock");
        let none = refused(
            r#"{"kind":"fill","text":"Colour=red","cause":"none","candidates":["product (lines.0.product)","quantity"]}"#,
        );
        assert_eq!(none.code.code(), "DEV0031");
        assert!(
            none.message
                .contains("`--fill \"Colour=red\"` matches nothing"),
            "{}",
            none.message
        );
        assert!(
            none.message
                .contains("`product (lines.0.product)`, `quantity`"),
            "{}",
            none.message
        );
        let several = refused(
            r#"{"kind":"fill","text":"Product=a","cause":"several","candidates":["product (lines.0.product)","product (lines.1.product)"]}"#,
        );
        assert_eq!(several.code.code(), "DEV0032");
        assert!(
            several.message.contains("matches 2 on the page"),
            "{}",
            several.message
        );
        assert!(several.fix.contains("lines.1.product"), "{}", several.fix);
        let click = refused(
            r#"{"kind":"click","text":"Go","cause":"several","candidates":["go (a)","go (button)"]}"#,
        );
        assert!(!click.fix.contains("--fill"), "{}", click.fix);
        let unusable = refused(
            r#"{"kind":"click","text":"Create","cause":"unusable","detail":"`Create` is disabled"}"#,
        );
        assert_eq!(unusable.code.code(), "DEV0033");
        assert!(
            unusable.message.contains("`Create` is disabled"),
            "{}",
            unusable.message
        );
    }
}
