//! `balise page <path> [--as <user>] [--fill "label=value"] [--click "text"] [--drag "from -> to"] [--wait 1s] [--dialog accept]`:
//! a page of the front end rendered in a headless browser, on the app `balise dev` runs, and
//! what it showed: its text, its links, the values of its fields, its console errors, its calls
//! to the API with their status, and the channels it listens to. The actions run in order once
//! the page has settled, each by the page's own script (with point clicks and drags sent as real
//! mouse input over the browser's protocol), and the report is of the page they lead to. The
//! dialogs the page opens are answered over the browser's protocol, since they block that script.
//! The browser is the `browser` service of `compose.yaml`, started at the first use; the page's
//! own script, added by `balise dev`, says once the page has settled.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

use balise_core::error_codes::{
    self, CLI0004, DEV0023, DEV0024, DEV0027, DEV0031, DEV0032, DEV0033, DEV0041, DEV0042, DEV0043,
    EXT0001,
};
use balise_core::json::{Number, Value};
use balise_core::sessions::{self, Jar};
use balise_core::text::{format_duration, parse_duration};

use crate::args::{Arg, Opt, Parsed};
use crate::dev::cdp::{self, Cdp, CdpError};
use crate::dev::dialogs::{self, Answer, Dialogs};
use crate::dev::docker::Compose;
use crate::value::{array, get, number, text};
use crate::{Command, Context, Failure, Report, journal, missing, project};

pub const COMMAND: Command = Command {
    name: "page",
    summary: "Render a page of the front end in a headless browser, on the app `balise dev` runs: its text, its links, the values of its fields, its console errors, its calls to the API with their status, and the channels it listens to. `--as` signs in as a user of the dev database. `--fill`, `--click` (by name or at `@x,y`), `--drag` and `--wait` act on the page as a person does, in order, once it has settled, and the report is of the page they lead to, with the calls they made. The dialogs of the page (`alert`, `confirm`, `prompt`, `beforeunload`) are reported under `Dialogs`; `--dialog` answers them, else they are dismissed. The whole rendering, actions included, has `page.timeout` (15 s): a longer flow raises it in `balise.toml`. The window is 1280×800, light, in this machine's time zone unless `--width`, `--height`, `--theme`, `--timezone`, `--safe-area` or `--phone` say otherwise; the first line of the report gives what the page measured. `--inspect` gives the box and computed style of elements, `--screenshot` a PNG of the window.",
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
            "type into a field, as a person does; repeatable, run in order with `--click`, `--drag` and `--wait`. The field is found by its accessible name (`aria-labelledby`, `aria-label`, or `<label>` without hidden content), else its `name` (a list's lines: `lines.1.product`), else its placeholder, whole, ignoring case and extra spaces. `name#2=value` fills the second of the fields that name matches, counted from 1 in document order. A checkbox or a radio takes `checked` or `not checked`, a select an option's text or value. Several fields (DEV0032, which numbers them) or none (DEV0031) stop the run. If typing triggers a search or a save that waits before calling the API, follow it with `--wait` (such as `--wait 1s`)",
        )
        .cli_only(),
        Opt::value(
            "--click",
            "target",
            &[],
            "press the button, link or control whose accessible name (visible text without hidden content, `aria-labelledby` or `aria-label`) is this, whole, ignoring case and extra spaces; a checkbox's label clicks it, and `text#2` picks the second in document order (DEV0032 lists them). To click a point of an element or the window, write `<target>@x,y` or `@x,y` in CSS px or `0%`–`100%` (such as `canvas@50%,50%`, `canvas#2@10,20`, `@400,300`): the target tries accessible name first, else a CSS selector, and clicks as real mouse input. Repeatable, in order with `--fill`, `--drag` and `--wait`. The report is of the page it leads to",
        )
        .cli_only(),
        Opt::value(
            "--drag",
            "from -> to",
            &[],
            "press at `<from>`, move to `<to>` and release, as real mouse input; repeatable, in order with `--fill`, `--click` and `--wait`. Each end is a target (accessible name, else CSS selector, with `#N` for the Nth) at its centre or at `<target>@x,y`, or a window point `@x,y`; `<to>` can also be a relative offset in CSS px (`+100,0`, `-50,+20`). Examples: `\"canvas@50%,50% -> canvas@70%,50%\"`, `\"Radius handle -> +100,0\"`",
        )
        .cli_only(),
        Opt::value(
            "--wait",
            "duration",
            &[],
            "wait this long (`500ms`, `2s`), then until the page's calls have settled; repeatable, in order with `--fill`, `--click` and `--drag`, between two actions or at the end before the report and the screenshot (for a search or a save that waits after typing, or a map loading tiles)",
        )
        .cli_only(),
        Opt::value(
            "--dialog",
            "answer",
            &[],
            "answer a dialog of the page: `accept`, `dismiss`, or `accept=<text>` to type the text in a `prompt` (`accept` alone keeps its default). Repeatable: each answers the next `confirm`, `prompt` or `beforeunload` opened, in order. One that nothing answers is dismissed; an `alert` is closed and uses up no answer. Every dialog is listed under `Dialogs`",
        )
        .cli_only(),
        Opt::value(
            "--session",
            "name",
            &[],
            "keep the session in `.balise/dev/sessions/<name>.json` for the next `balise page` and `balise call` that pass the same name: the sign-in of `--as` (which replaces it), and the cookies the app sets, such as the session a confirmation page opens. Without it nothing is kept. A name is lower-case letters, digits, `-` and `_`, up to 32",
        ),
        Opt::flag(
            "--phone",
            "render as a phone: 390×844 px with a safe area of 47 px at the top and 34 px at the bottom (the notch and the home bar). `--width`, `--height` and `--safe-area` replace what the preset sets; `--theme`, `--timezone` and the others combine with it",
        ),
        Opt::value(
            "--width",
            "px",
            &[],
            "the window's width in CSS px, 200 to 4000; 1280 by default (390 with `--phone`). The report's first line says the size the page measured",
        ),
        Opt::value(
            "--height",
            "px",
            &[],
            "the window's height in CSS px, 200 to 4000; 800 by default (844 with `--phone`)",
        ),
        Opt::value(
            "--theme",
            "scheme",
            &["light", "dark"],
            "the page's `prefers-color-scheme`; `light` by default",
        ),
        Opt::value(
            "--timezone",
            "IANA name",
            &[],
            "the time zone the page runs in, `Europe/Paris`; this machine's by default, which the browser's container cannot know. A name the browser does not know is CLI0004",
        ),
        Opt::value(
            "--safe-area",
            "top=47,bottom=34",
            &[],
            "the `env(safe-area-inset-*)` of the page, in px: any of `top`, `right`, `bottom`, `left`, the missing ones 0. Replaces the safe area of `--phone` whole. A browser that cannot emulate it is DEV0043",
        ),
        Opt::value(
            "--inspect",
            "selector",
            &[],
            "the box (`x`, `y`, size, from the window's top left) and the computed style of the elements a CSS selector matches (the first 5), read once the page has settled and its actions have run; repeatable on the command line. A selector that is invalid or matches nothing is DEV0041, with the ids and classes the page has",
        ),
        Opt::value(
            "--style",
            "properties",
            &[],
            "more computed properties for the `--inspect` elements, comma-separated: `height,line-height`. Without them: display, position, overflow, padding, margin, color, background-color, font-size, z-index",
        ),
        Opt::flag(
            "--screenshot",
            "write the window as a PNG to `.balise/dev/screenshots/<page>-<width>x<height>-<theme>.png`, after the actions, so that it shows the page the report is of; the report gives the path, to read with your file tool. A rerun overwrites it. Only the window, not the whole page",
        ),
        Opt::tool_list(
            "--actions",
            "what to do on the page, in order, once it has settled: `[\"fill Quantity=2\", \"wait 1s\", \"click canvas@50%,50%\", \"drag Radius handle -> +100,0\", \"click Create\"]`; `fill label=value`, `click text` (or `click <target>@x,y` / `click @x,y`), `drag <from> -> <to>` (with optional `+dx,+dy` end) and `wait <duration>` as the command line's `--fill`, `--click`, `--drag` and `--wait`, `name#2` for the second of several with one name (before `@`); `dialog accept`, `dialog dismiss` or `dialog accept=<text>` answers the next dialog the page opens (`[\"click Delete\", \"dialog accept\"]`), else it is dismissed",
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

/// How long the CLI waits for one answer of the browser to a command.
const CDP_TIMEOUT: Duration = Duration::from_secs(20);

/// The window of a plain `balise page`.
const DESKTOP: (u32, u32) = (1280, 800);

/// What `--phone` sets: the size of a phone, and the safe area of its notch and home bar.
const PHONE: (u32, u32, [u32; 4]) = (390, 844, [47, 0, 34, 0]);

/// The sizes `--width` and `--height` accept.
const SIZES: std::ops::RangeInclusive<u32> = 200..=4000;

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
    let (actions, answers) = actions(parsed)?;
    let session = session_name(parsed)?;
    let window = Window::parse(parsed)?;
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
        ("to".to_string(), Value::Text(path.clone())),
        (
            "settle_ms".to_string(),
            Value::Number(Number::Unsigned(config.page_timeout.as_millis() as u64)),
        ),
    ];
    if let Some(user) = user {
        request.push(("as".to_string(), Value::Text(user.to_string())));
    }
    if !actions.is_empty() {
        let list = actions.iter().cloned().map(Value::Text).collect();
        request.push(("actions".to_string(), Value::Array(list)));
    }
    if let Some(name) = session {
        request.push(("session".to_string(), Value::Text(name.to_string())));
    }
    for (key, items) in [("inspect", &window.inspect), ("style", &window.style)] {
        if !items.is_empty() {
            let list = items.iter().cloned().map(Value::Text).collect();
            request.push((key.to_string(), Value::Array(list)));
        }
    }
    let mut body = String::new();
    balise_core::json::write_value(&mut body, &Value::Object(request));
    std::fs::create_dir_all(&pages)
        .and_then(|()| std::fs::write(&asked, body))
        .map_err(|error| unexpected(&format!("cannot write {}: {error}", asked.display())))?;

    let enter = format!("{app}/__balise/page/enter?token={token}");
    let opened = http(&browser, "PUT", "/json/new?about:blank");
    let tab = opened
        .as_deref()
        .and_then(|body| balise_core::json::parse(body.as_bytes()).ok());
    let id = tab
        .as_ref()
        .and_then(|tab| text(tab, "id"))
        .map(str::to_string);
    let Some(id) = id else {
        let _ = std::fs::remove_file(&asked);
        return Err(unexpected("the headless browser did not open a tab"));
    };
    // The browser says its own address in `webSocketDebuggerUrl`, which is not the one this
    // machine reaches it by: only the path is kept.
    let socket = tab
        .as_ref()
        .and_then(|tab| text(tab, "webSocketDebuggerUrl"))
        .and_then(|url| url.find("/devtools/").map(|at| url[at..].to_string()))
        .unwrap_or_else(|| format!("/devtools/page/{id}"));
    let close = |browser: &str| {
        let _ = http(browser, "GET", &format!("/json/close/{id}"));
    };
    let driven = Cdp::connect(&browser, &socket, CDP_TIMEOUT)
        .map_err(|error| refused_by_browser("the connection", &error))
        .and_then(|mut cdp| {
            let notes = window.apply(&mut cdp, &enter)?;
            Ok((cdp, notes))
        });
    let (mut cdp, mut notes) = match driven {
        Ok(driven) => driven,
        Err(failure) => {
            close(&browser);
            let _ = std::fs::remove_file(&asked);
            return Err(failure);
        }
    };
    let mut dialogs = Dialogs::new(answers, !actions.is_empty());
    let waited = wait_for_report(
        &root,
        &token,
        config.page_timeout + MARGIN,
        &mut cdp,
        &mut dialogs,
    );
    let found = match waited {
        Ok(found) => found,
        Err(failure) => {
            drop(cdp);
            close(&browser);
            let _ = std::fs::remove_file(&asked);
            return Err(failure);
        }
    };
    // The screenshot is of the page the report is of: taken before the tab is closed.
    let shot = match (&found, window.screenshot) {
        (Some(found), true) if get(found, "failed").is_none() => {
            Some(window.take_screenshot(&mut cdp, &root, path))
        }
        _ => None,
    };
    drop(cdp);
    close(&browser);
    // Never read: the page did not even start.
    let unread = std::fs::remove_file(&asked).is_ok();
    let Some(mut found) = found else {
        let cause = match unread {
            true => "the app never received the browser",
            false => "the page never reported: it did not load, or its scripts failed first",
        };
        let mut failure = Failure::problem(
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
        );
        if !dialogs.seen.is_empty() {
            let block = dialogs::block(&dialogs.seen);
            failure.message = format!("{}\n\n{block}", failure.message);
        }
        return Err(failure);
    };
    // What the app said of the session `--as` opened, said with the page.
    if let (Value::Object(fields), Some(notes)) = (&mut found, session_notes(&root, &token)) {
        fields.push(("notes".into(), notes));
    }
    if let Some(failed) = get(&found, "failed") {
        return Err(from_event(failed));
    }
    let unused = dialogs.unused();
    if let Value::Object(fields) = &mut found {
        let complete = fields.iter().all(|(key, value)| match key.as_str() {
            "settled" => *value != Value::Bool(false),
            "failed_action" => *value == Value::Null,
            _ => true,
        });
        if unused > 0 && complete {
            notes.push(dialogs::unused_note(unused));
        }
        fields.push(("dialogs".into(), Value::Array(dialogs.seen)));
        for note in notes.drain(..) {
            add_note(fields, note);
        }
        if let Some(source) = &window.zone_source {
            fields.push(("timezone_from".into(), Value::Text(source.clone())));
        }
    }
    match shot {
        Some(Ok(taken)) => {
            if let Value::Object(fields) = &mut found {
                fields.push(("screenshot".into(), taken));
            }
        }
        Some(Err(failure)) => return Err(failure),
        None => {}
    }
    if let Some(failure) = missed_selector(&found, path, user) {
        return Err(failure);
    }
    // What the session keeps after this rendering, said with the page.
    if let (Value::Object(fields), Some(name)) = (&mut found, session) {
        let jar = Jar::read(&root.join(balise_core::journal::DIR), name);
        fields.push((
            "session".into(),
            Value::Text(session_line(name, jar.as_ref())),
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

/// How the page is rendered: what `--width`, `--height`, `--theme`, `--timezone`,
/// `--safe-area` and `--phone` ask, and what is to be read from it.
struct Window {
    width: u32,
    height: u32,
    dark: bool,
    /// The time zone applied, and whether `--timezone` named it.
    timezone: String,
    zone_given: bool,
    /// Where an unnamed time zone comes from, for the report.
    zone_source: Option<String>,
    /// `top, right, bottom, left`, when `--safe-area` or `--phone` set them.
    safe: Option<[u32; 4]>,
    inspect: Vec<String>,
    style: Vec<String>,
    screenshot: bool,
    notes: Vec<String>,
}

impl Window {
    fn parse(parsed: &Parsed) -> Result<Window, Failure> {
        let size = |option: &str, default: u32| match parsed.value(option) {
            None => Ok(default),
            Some(value) => value
                .parse::<u32>()
                .ok()
                .filter(|px| SIZES.contains(px))
                .ok_or_else(|| {
                    Failure::usage(
                        CLI0004,
                        &[
                            ("value", value),
                            ("option", option),
                            ("expected", "a size in CSS px from 200 to 4000, `390`"),
                        ],
                        &[],
                    )
                }),
        };
        let (width, height, preset) = match parsed.has("--phone") {
            true => (PHONE.0, PHONE.1, Some(PHONE.2)),
            false => (DESKTOP.0, DESKTOP.1, None),
        };
        let safe = match parsed.value("--safe-area") {
            Some(value) => Some(safe_area(value)?),
            None => preset,
        };
        let mut notes = Vec::new();
        let (timezone, zone_given, zone_source) = match parsed.value("--timezone") {
            Some(name) => {
                let plain = name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_+-/".contains(&b))
                    && !name.is_empty()
                    && name.len() <= 64;
                if !plain {
                    return Err(unknown_zone(name));
                }
                (name.to_string(), true, None)
            }
            None => match host_time_zone() {
                Some(zone) => (zone, false, Some("the machine's".to_string())),
                None => {
                    notes.push("this machine's time zone could not be read (`TZ`, `/etc/localtime`, `/etc/timezone`): the page runs in UTC".to_string());
                    ("UTC".to_string(), false, Some("the browser's".to_string()))
                }
            },
        };
        let mut style = Vec::new();
        for list in parsed
            .values
            .iter()
            .filter(|(name, _)| *name == "--style")
            .map(|(_, value)| value)
        {
            for property in list.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                let plain = property
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
                if !plain {
                    return Err(Failure::usage(
                        CLI0004,
                        &[
                            ("value", property),
                            ("option", "--style"),
                            (
                                "expected",
                                "CSS property names in lower case, comma-separated: `height,line-height`",
                            ),
                        ],
                        &[],
                    ));
                }
                style.push(property.to_string());
            }
        }
        let inspect: Vec<String> = parsed
            .values
            .iter()
            .filter(|(name, _)| *name == "--inspect")
            .map(|(_, value)| value.trim().to_string())
            .collect();
        if inspect.iter().any(String::is_empty) {
            return Err(Failure::usage(
                CLI0004,
                &[
                    ("value", ""),
                    ("option", "--inspect"),
                    ("expected", "a CSS selector, `\".phone-shell\"`"),
                ],
                &[],
            ));
        }
        Ok(Window {
            width: size("--width", width)?,
            height: size("--height", height)?,
            dark: parsed.value("--theme") == Some("dark"),
            timezone,
            zone_given,
            zone_source,
            safe,
            inspect,
            style,
            screenshot: parsed.has("--screenshot"),
            notes,
        })
    }

    fn theme(&self) -> &'static str {
        match self.dark {
            true => "dark",
            false => "light",
        }
    }

    /// Gives the tab its window, colour scheme, time zone and safe area, then opens the page:
    /// the overrides last while the connection does. The notes to say with the report.
    fn apply(&self, cdp: &mut Cdp, enter: &str) -> Result<Vec<String>, Failure> {
        let mut notes = self.notes.clone();
        fn run(cdp: &mut Cdp, method: &str, params: Vec<(&str, Value)>) -> Result<Value, CdpError> {
            let params = Value::Object(params.into_iter().map(|(k, v)| (k.into(), v)).collect());
            cdp.call(method, params)
        }
        let fail = |method: &str, error: &CdpError| refused_by_browser(method, error);
        let unsigned = |n: u32| Value::Number(Number::Unsigned(u64::from(n)));
        let text = |s: &str| Value::Text(s.to_string());
        run(
            cdp,
            "Emulation.setDeviceMetricsOverride",
            vec![
                ("width", unsigned(self.width)),
                ("height", unsigned(self.height)),
                ("deviceScaleFactor", unsigned(1)),
                ("mobile", Value::Bool(false)),
            ],
        )
        .map_err(|e| fail("Emulation.setDeviceMetricsOverride", &e))?;
        let feature = Value::Object(vec![
            ("name".into(), text("prefers-color-scheme")),
            ("value".into(), text(self.theme())),
        ]);
        run(
            cdp,
            "Emulation.setEmulatedMedia",
            vec![("features", Value::Array(vec![feature]))],
        )
        .map_err(|e| fail("Emulation.setEmulatedMedia", &e))?;
        let zone = |name: &str| vec![("timezoneId", text(name))];
        // The browser takes any name for an override and runs in UTC for one it does not know,
        // so the name is tried first, with the browser's own `Intl`.
        let known = self
            .zone_is_known(cdp)
            .map_err(|e| fail("Runtime.evaluate", &e))?;
        match (known, self.zone_given) {
            (true, _) => {
                run(cdp, "Emulation.setTimezoneOverride", zone(&self.timezone))
                    .map_err(|e| fail("Emulation.setTimezoneOverride", &e))?;
            }
            (false, true) => return Err(unknown_zone(&self.timezone)),
            // This machine's, which the browser does not know: its own UTC, said.
            (false, false) => notes.push(format!(
                "this machine's time zone `{}` is not one the browser knows: the page runs in UTC; `--timezone` names another",
                self.timezone
            )),
        }
        if let Some([top, right, bottom, left]) = self.safe {
            let insets = Value::Object(vec![
                ("top".into(), unsigned(top)),
                ("right".into(), unsigned(right)),
                ("bottom".into(), unsigned(bottom)),
                ("left".into(), unsigned(left)),
            ]);
            run(
                cdp,
                "Emulation.setSafeAreaInsetsOverride",
                vec![("insets", insets)],
            )
            .map_err(|error| {
                let cause = match &error {
                    CdpError::Refused { message, .. } => message.clone(),
                    CdpError::Connection(cause) => cause.clone(),
                };
                Failure::problem(DEV0043, &[("cause", &cause)], &[])
            })?;
        }
        // For the events of the page's dialogs, from its load on.
        run(cdp, "Page.enable", Vec::new()).map_err(|e| fail("Page.enable", &e))?;
        // For pointer actions (point clicks and drags) that `dev.js` asks the browser to dispatch.
        run(cdp, "Runtime.enable", Vec::new()).map_err(|e| fail("Runtime.enable", &e))?;
        run(
            cdp,
            "Runtime.addBinding",
            vec![("name", text("__baliseCdp"))],
        )
        .map_err(|e| fail("Runtime.addBinding", &e))?;
        run(cdp, "Page.navigate", vec![("url", text(enter))])
            .map_err(|e| fail("Page.navigate", &e))?;
        Ok(notes)
    }

    /// Whether the browser knows the time zone, by the `Intl` the page will read it with.
    fn zone_is_known(&self, cdp: &mut Cdp) -> Result<bool, CdpError> {
        let mut name = String::new();
        balise_core::json::write_value(&mut name, &Value::Text(self.timezone.clone()));
        let expression = format!(
            "(() => {{ try {{ new Intl.DateTimeFormat('en', {{ timeZone: {name} }}); return true; }} catch (error) {{ return false; }} }})()"
        );
        let answer = cdp.call(
            "Runtime.evaluate",
            Value::Object(vec![
                ("expression".into(), Value::Text(expression)),
                ("returnByValue".into(), Value::Bool(true)),
            ]),
        )?;
        Ok(
            get(&answer, "result").and_then(|result| get(result, "value"))
                == Some(&Value::Bool(true)),
        )
    }

    /// The window as a PNG in `.balise/dev/screenshots/`: its path and size.
    fn take_screenshot(&self, cdp: &mut Cdp, root: &Path, path: &str) -> Result<Value, Failure> {
        let method = "Page.captureScreenshot";
        let answer = cdp
            .call(
                method,
                Value::Object(vec![("format".into(), Value::Text("png".into()))]),
            )
            .map_err(|e| refused_by_browser(method, &e))?;
        let bytes = text(&answer, "data").and_then(cdp::base64_decode);
        let Some((bytes, (width, height))) = bytes.and_then(|b| Some((b.clone(), png_size(&b)?)))
        else {
            return Err(Failure::problem(
                DEV0042,
                &[("cause", "answered `Page.captureScreenshot` with no PNG")],
                &[],
            ));
        };
        let name = format!(
            "{}-{}x{}-{}.png",
            slug(path),
            self.width,
            self.height,
            self.theme()
        );
        let relative = format!("{}/screenshots/{name}", balise_core::journal::DIR);
        let file = root.join(&relative);
        std::fs::create_dir_all(file.parent().unwrap_or(root))
            .and_then(|()| std::fs::write(&file, bytes))
            .map_err(|error| unexpected(&format!("cannot write {}: {error}", file.display())))?;
        let size = |n: u32| Value::Number(Number::Unsigned(u64::from(n)));
        Ok(Value::Object(vec![
            ("path".into(), Value::Text(relative)),
            ("width".into(), size(width)),
            ("height".into(), size(height)),
        ]))
    }
}

/// `top=47,bottom=34`: the four sides in px, the ones not named 0.
fn safe_area(value: &str) -> Result<[u32; 4], Failure> {
    let mut sides = [0u32; 4];
    let bad = || {
        Failure::usage(
            CLI0004,
            &[
                ("value", value),
                ("option", "--safe-area"),
                (
                    "expected",
                    "sides in px, from `top`, `right`, `bottom` and `left`: `top=47,bottom=34`",
                ),
            ],
            &[],
        )
    };
    for part in value.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (side, px) = part.split_once('=').ok_or_else(bad)?;
        let at = ["top", "right", "bottom", "left"]
            .iter()
            .position(|name| *name == side.trim())
            .ok_or_else(bad)?;
        sides[at] = px
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|px| *px <= 1000)
            .ok_or_else(bad)?;
    }
    Ok(sides)
}

fn unknown_zone(name: &str) -> Failure {
    Failure::usage(
        CLI0004,
        &[
            ("value", name),
            ("option", "--timezone"),
            (
                "expected",
                "a time zone name of the IANA database that the browser knows, `Europe/Paris`",
            ),
        ],
        &[],
    )
}

/// A failure of the browser's side: the connection, or a command it refused.
fn refused_by_browser(method: &str, error: &CdpError) -> Failure {
    let cause = match error {
        CdpError::Refused { message, .. } => format!("refused `{method}`: {message}"),
        CdpError::Connection(cause) => cause.clone(),
    };
    Failure::problem(DEV0042, &[("cause", &cause)], &[])
}

/// The width and height a PNG says in its header.
fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.get(..8)? != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let side = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    Some((side(16)?, side(20)?))
}

/// A page's path as a file name: `/orders/42` is `orders-42`, `/` is `index`.
fn slug(path: &str) -> String {
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let slug: String = path
        .trim_matches('/')
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(60)
        .collect();
    match slug.trim_matches('-') {
        "" => "index".to_string(),
        slug => slug.to_string(),
    }
}

/// The time zone of this machine: `TZ`, else the link `/etc/localtime` is, else
/// `/etc/timezone`.
fn host_time_zone() -> Option<String> {
    zone_from(
        std::env::var("TZ").ok(),
        Path::new("/etc/localtime"),
        Path::new("/etc/timezone"),
    )
}

fn zone_from(tz: Option<String>, localtime: &Path, timezone_file: &Path) -> Option<String> {
    if let Some(zone) = tz
        .as_deref()
        .map(|zone| zone.trim().trim_start_matches(':'))
        .filter(|zone| !zone.is_empty())
    {
        return Some(zone.to_string());
    }
    if let Ok(target) = std::fs::read_link(localtime)
        && let Some((_, zone)) = target.to_string_lossy().rsplit_once("zoneinfo/")
        && !zone.is_empty()
    {
        return Some(zone.to_string());
    }
    std::fs::read_to_string(timezone_file)
        .ok()
        .map(|zone| zone.trim().to_string())
        .filter(|zone| !zone.is_empty())
}

/// Adds a note to the report's `notes`.
fn add_note(fields: &mut Vec<(String, Value)>, note: String) {
    match fields.iter_mut().find(|(key, _)| key == "notes") {
        Some((_, Value::Array(notes))) => notes.push(Value::Text(note)),
        _ => fields.push(("notes".into(), Value::Array(vec![Value::Text(note)]))),
    }
}

/// `--inspect` that matched nothing, or was not a selector, with what the page has.
fn missed_selector(found: &Value, path: &str, user: Option<&str>) -> Option<Failure> {
    let miss = list(found, "elements")
        .iter()
        .find(|group| text(group, "error").is_some() || number(group, "count") == 0)?;
    let cause = text(miss, "error").unwrap_or("matches nothing on the page");
    let selector = text(miss, "selector").unwrap_or_default();
    let have: Vec<String> = list(found, "inspect_candidates")
        .iter()
        .filter_map(|name| match name {
            Value::Text(name) => Some(format!("`{name}`")),
            _ => None,
        })
        .collect();
    let have = match have.is_empty() {
        true => "The page has no element with an id or a class.".to_string(),
        false => format!("The page has these ids and classes: {}.", have.join(", ")),
    };
    let mut failure = Failure::problem(DEV0041, &[("selector", selector), ("cause", cause)], &[]);
    failure.message = format!("{}\n{have}\n\n{}", failure.message, show(found, path, user));
    Some(failure)
}

/// The actions asked, in the order of the command line: `fill label=value`, `click target`,
/// `drag from -> to`, `wait duration`. A `name#2` is left as written: the page reads it. The
/// answers to the dialogs, in their own order, are apart: the page's script, which a dialog
/// blocks, cannot give them.
fn actions(parsed: &Parsed) -> Result<(Vec<String>, VecDeque<Answer>), Failure> {
    let mut out = Vec::new();
    let mut answers = VecDeque::new();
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
                validate_click(value)?;
                out.push(format!("click {value}"));
            }
            "--drag" => {
                validate_drag(value)?;
                out.push(format!("drag {value}"));
            }
            "--wait" => {
                if parse_duration(value).filter(|d| !d.is_zero()).is_none() {
                    return Err(Failure::usage(
                        CLI0004,
                        &[
                            ("value", value),
                            ("option", "--wait"),
                            (
                                "expected",
                                "a positive duration with a unit, `500ms` or `2s`",
                            ),
                        ],
                        &[],
                    ));
                }
                out.push(format!("wait {}", value.trim()));
            }
            "--dialog" => answers.push_back(Answer::parse(value).ok_or_else(|| {
                Failure::usage(
                    CLI0004,
                    &[
                        ("value", value),
                        ("option", "--dialog"),
                        (
                            "expected",
                            "`accept`, `dismiss`, or `accept=<text>` for a prompt",
                        ),
                    ],
                    &[],
                )
            })?),
            _ => {}
        }
    }
    Ok((out, answers))
}

/// Splits `<target>@<x>,<y>` when the text after the last `@` holds a comma and every part
/// looks like a coordinate (digits, `.`, `%`, `+`, `-`, spaces, with at least one digit), so
/// labels such as `ann@example.com`, `Write to ann@example.com, Bob` or `canvas@a,b` stay
/// plain names while malformed points (`@-1,5`, `canvas@120%,50%`, `canvas@10,20,30`) are
/// refused.
fn point_suffix(target: &str) -> Option<(&str, &str)> {
    let (before, after) = target.rsplit_once('@')?;
    let looks_like_coords = after.contains(',')
        && after.bytes().any(|b| b.is_ascii_digit())
        && after
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'%' | b'+' | b'-' | b' ' | b','));
    looks_like_coords.then_some((before, after))
}

fn valid_number(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty()
        || text == "."
        || !text.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || text.bytes().filter(|&b| b == b'.').count() > 1
    {
        return None;
    }
    text.parse::<f64>().ok().filter(|n| n.is_finite())
}

fn valid_axis(text: &str) -> bool {
    let text = text.trim();
    match text.strip_suffix('%') {
        Some(pct) => valid_number(pct).is_some_and(|n| (0.0..=100.0).contains(&n)),
        None => valid_number(text).is_some_and(|n| n >= 0.0),
    }
}

fn valid_point_coords(coords: &str) -> bool {
    let mut parts = coords.split(',');
    let (Some(x), Some(y), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    valid_axis(x) && valid_axis(y)
}

fn valid_signed_number(text: &str) -> bool {
    let text = text.trim();
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    valid_number(unsigned).is_some()
}

fn looks_like_delta(to: &str) -> bool {
    !to.contains('@')
        && to.split_once(',').is_some_and(|(a, b)| {
            a.trim().starts_with(['+', '-']) || b.trim().starts_with(['+', '-'])
        })
}

fn valid_delta(to: &str) -> bool {
    let mut parts = to.split(',');
    let (Some(dx), Some(dy), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    (dx.trim().starts_with(['+', '-']) || dy.trim().starts_with(['+', '-']))
        && valid_signed_number(dx)
        && valid_signed_number(dy)
}

fn validate_click(value: &str) -> Result<(), Failure> {
    let bad = |expected: &str| {
        Failure::usage(
            CLI0004,
            &[
                ("value", value),
                ("option", "--click"),
                ("expected", expected),
            ],
            &[],
        )
    };
    if value.trim().is_empty() {
        return Err(bad(
            "the text of a button or a link, `\"Create\"`, or a point `\"canvas@50%,50%\"`",
        ));
    }
    if let Some((_, coords)) = point_suffix(value)
        && !valid_point_coords(coords)
    {
        return Err(bad(
            "a point `<target>@x,y` or `@x,y` with non-negative CSS px or `0%`–`100%`, such as `\"canvas@50%,50%\"`",
        ));
    }
    Ok(())
}

fn validate_drag(value: &str) -> Result<(), Failure> {
    let bad = || {
        Failure::usage(
            CLI0004,
            &[
                ("value", value),
                ("option", "--drag"),
                (
                    "expected",
                    "`<from> -> <to>` with targets, `@x,y` points, or a relative `+dx,+dy` end, such as `\"canvas@50%,50% -> canvas@70%,50%\"` or `\"Radius handle -> +100,0\"`",
                ),
            ],
            &[],
        )
    };
    let Some((from, to)) = value.split_once("->") else {
        return Err(bad());
    };
    let (from, to) = (from.trim(), to.trim());
    if from.is_empty() || to.is_empty() || to.contains("->") {
        return Err(bad());
    }
    if let Some((_, coords)) = point_suffix(from)
        && !valid_point_coords(coords)
    {
        return Err(bad());
    }
    if looks_like_delta(to) {
        if !valid_delta(to) {
            return Err(bad());
        }
    } else if let Some((_, coords)) = point_suffix(to)
        && !valid_point_coords(coords)
    {
        return Err(bad());
    }
    Ok(())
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
    let detail = text(action, "detail").unwrap_or_default();
    let candidates: Vec<String> = match get(action, "candidates") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Value::Text(item) => Some(format!("`{item}`")),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let is_point = kind == "click" && point_suffix(given).is_some();
    let what = match kind {
        "fill" => "fields",
        "drag" => "elements",
        _ if is_point => "elements",
        _ => "controls",
    };
    // How many match the name: then the candidates are these matches, `name#1`, `name#2`…
    let total = number(action, "total");
    let matches = {
        let mut listed: Vec<String> = candidates
            .iter()
            .zip(array(action, "about"))
            .map(|(candidate, about)| match about {
                Value::Text(about) => format!("{candidate} ({about})"),
                _ => candidate.clone(),
            })
            .collect();
        if total > listed.len() {
            listed.push(format!("and {} more, up to #{total}", total - listed.len()));
        }
        listed.join(", ")
    };
    let list = match (total, candidates.is_empty()) {
        (0, true) => format!("The page shows no {what}."),
        (0, false) => format!("The page has these {what}: {}.", candidates.join(", ")),
        (1, _) => format!("Only 1 matches the name before the `#`: {matches}."),
        _ => format!("Only {total} match the name before the `#`: {matches}."),
    };
    let quoted = format!("\"{given}\"");
    match text(action, "cause") {
        Some("none") => {
            let fix = match kind {
                _ if total > 0 => "Give one of the numbers listed, as written.",
                "fill" => {
                    "Use one of these labels or names as written; if the field comes after another action (a click on Add, a page that loads it), put that action first."
                }
                "drag" => {
                    "Use an element's accessible name, a CSS selector (`canvas`, `.handle`), or `@x,y` as written; if it appears after another action, put that action first."
                }
                _ if is_point => {
                    "Use an element's accessible name, a CSS selector (`canvas@50%,50%`), or `@x,y` as written; if it appears after another action, put that action first."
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
                "fill" => {
                    "Give the number of the one meant, as listed: `--fill \"quantity#2=3\"`; a `name` that only one field has also names it."
                }
                "drag" => {
                    "Give the number of the one meant, as listed: `--drag \".handle#2 -> +100,0\"`."
                }
                _ if is_point => {
                    "Give the number of the one meant before `@`, as listed: `--click \"canvas#2@50%,50%\"`."
                }
                _ => "Give the number of the one meant, as listed: `--click \"delete#2\"`.",
            };
            Failure::problem(
                DEV0032,
                &[
                    ("page", path),
                    ("action", kind),
                    ("text", &quoted),
                    ("count", &total.to_string()),
                    ("have", &matches),
                ],
                &[("fix", fix)],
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
                    "Do what the page allows: a field or a control that is disabled waits for an earlier action (a field filled, a form sent), a file is not filled, a checkbox is `checked` or `not checked`, a select takes one of its options, and a point or drag needs a sized element inside the window.",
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
    if let Some(environment) = get(found, "environment") {
        let _ = write!(
            out,
            " — {}",
            environment_line(environment, text(found, "timezone_from"))
        );
    }
    for note in list(found, "notes") {
        if let Value::Text(note) = note {
            let _ = write!(out, "\nnote: {note}");
        }
    }
    if let Some(session) = text(found, "session") {
        let _ = write!(out, "\nsession: {session}");
    }
    if let Some(shot) = get(found, "screenshot") {
        let _ = write!(
            out,
            "\nscreenshot: {} ({}×{})",
            text(shot, "path").unwrap_or_default(),
            number(shot, "width"),
            number(shot, "height")
        );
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
            Value::Text(page) => Some(page.as_str()),
            _ => None,
        })
        .collect();
    if visited.len() > 1 {
        let _ = write!(out, "\n\nPages: {}", visited.join(" → "));
    }
    // Before the text: a dialog dismissed is often why it did not change.
    let seen = list(found, "dialogs");
    if !seen.is_empty() {
        let _ = write!(out, "\n\n{}", dialogs::block(seen));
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
    let elements = list(found, "elements");
    if !elements.is_empty() {
        out.push_str("\nElements:\n");
        for group in elements {
            out.push_str(&elements_block(group));
        }
    }
    let collapsed = list(found, "collapsed");
    if !collapsed.is_empty() {
        let _ = writeln!(out, "\nNo size ({}):", collapsed.len());
        let lines = collapsed
            .iter()
            .map(|element| (collapsed_line(element), None));
        for (line, _, times) in grouped(lines) {
            let _ = writeln!(out, "  {line}{}", repeated(times));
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

/// What the page measured of itself: `390×844 px, dark, Europe/Paris (the machine's), safe area
/// 47 0 34 0`.
fn environment_line(environment: &Value, zone_from: Option<&str>) -> String {
    let mut out = format!(
        "{}×{} px, {}, {}",
        number(environment, "width"),
        number(environment, "height"),
        match get(environment, "dark") == Some(&Value::Bool(true)) {
            true => "dark",
            false => "light",
        },
        text(environment, "timezone").unwrap_or("an unknown time zone"),
    );
    if let Some(from) = zone_from {
        let _ = write!(out, " ({from})");
    }
    if let Some(safe) = get(environment, "safe") {
        let sides = ["top", "right", "bottom", "left"].map(|side| number(safe, side));
        if sides.iter().any(|px| *px != 0) {
            let _ = write!(
                out,
                ", safe area {} {} {} {}",
                sides[0], sides[1], sides[2], sides[3]
            );
        }
    }
    out
}

/// A number of the page's script as it is shown: `12`, `12.5`.
fn plain_number(value: Option<&Value>) -> String {
    match value {
        Some(Value::Number(Number::Float(n))) if n.fract() != 0.0 => format!("{n}"),
        Some(Value::Number(Number::Float(n))) => format!("{}", *n as i64),
        Some(Value::Number(Number::Integer(n))) => n.to_string(),
        Some(Value::Number(Number::Unsigned(n))) => n.to_string(),
        _ => "?".to_string(),
    }
}

/// The elements of one `--inspect`: how many matched, each one's box and style.
fn elements_block(group: &Value) -> String {
    let selector = text(group, "selector").unwrap_or_default();
    let count = number(group, "count");
    let shown = list(group, "shown");
    let matches = match count {
        1 => "1 match".to_string(),
        count if count > shown.len() => {
            format!("{count} matches, first {} shown", shown.len())
        }
        count => format!("{count} matches"),
    };
    let mut out = format!("  {selector} ({matches})");
    for (i, element) in shown.iter().enumerate() {
        let name = text(element, "name").unwrap_or_default();
        let boxed = format!(
            "x {}, y {}, {}×{} px",
            plain_number(get(element, "x")),
            plain_number(get(element, "y")),
            plain_number(get(element, "width")),
            plain_number(get(element, "height"))
        );
        let style: Vec<String> = list(element, "style")
            .iter()
            .filter_map(|pair| match pair {
                Value::Array(pair) => match pair.as_slice() {
                    [Value::Text(name), Value::Text(value)] => Some(format!("{name}: {value}")),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        let indent = match count {
            1 => {
                let _ = write!(out, ": {boxed}");
                "    "
            }
            _ => {
                let _ = write!(out, "\n    {}. {name}: {boxed}", i + 1);
                "       "
            }
        };
        if !style.is_empty() {
            let _ = write!(out, "\n{indent}{}", style.join("; "));
        }
    }
    out.push('\n');
    out
}

/// An element with no size: `div.maplibregl-map is 1280×0 px, in div#shell (1280×0 px); …`.
fn collapsed_line(element: &Value) -> String {
    let size = |of: &Value| {
        format!(
            "{}×{}",
            plain_number(get(of, "width")),
            plain_number(get(of, "height"))
        )
    };
    let mut out = format!(
        "{} is {} px",
        text(element, "name").unwrap_or_default(),
        size(element)
    );
    if let Some(parent @ Value::Object(_)) = get(element, "parent") {
        let _ = write!(
            out,
            ", in {} ({} px)",
            text(parent, "name").unwrap_or_default(),
            size(parent)
        );
    }
    out.push_str("; a map or canvas with no size draws nothing");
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
pub(crate) fn grouped<'a>(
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

pub(crate) fn repeated(times: usize) -> String {
    match times {
        1 => String::new(),
        times => format!(" ×{times}"),
    }
}

fn data(found: &Value, path: &str, user: Option<&str>) -> Value {
    let (shown, cut) = page_text(found);
    let kept = |key: &str| get(found, key).cloned().unwrap_or(Value::Array(Vec::new()));
    Value::Object(vec![
        ("page".into(), Value::Text(path.to_string())),
        (
            "as".into(),
            user.map_or(Value::Null, |user| Value::Text(user.to_string())),
        ),
        ("notes".into(), kept("notes")),
        (
            "session".into(),
            get(found, "session").cloned().unwrap_or(Value::Null),
        ),
        ("actions".into(), kept("actions")),
        ("visited".into(), kept("visited")),
        ("dialogs".into(), kept("dialogs")),
        ("text".into(), Value::Text(shown)),
        (
            "text_cut".into(),
            Value::Number(Number::Unsigned(cut as u64)),
        ),
        ("links".into(), kept("links")),
        ("fields".into(), kept("fields")),
        (
            "viewport".into(),
            get(found, "environment").cloned().unwrap_or(Value::Null),
        ),
        (
            "screenshot".into(),
            get(found, "screenshot").cloned().unwrap_or(Value::Null),
        ),
        ("elements".into(), kept("elements")),
        (
            "collapsed".into(),
            match get(found, "collapsed") {
                Some(list @ Value::Array(_)) => list.clone(),
                _ => Value::Array(Vec::new()),
            },
        ),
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

/// A failure of one CDP command inside the page event loop, keeping the method name for DEV0042.
struct DispatchError {
    method: &'static str,
    error: CdpError,
}

impl From<CdpError> for DispatchError {
    fn from(error: CdpError) -> Self {
        DispatchError {
            method: "Input.dispatchMouseEvent",
            error,
        }
    }
}

/// Sends one `Input.dispatchMouseEvent` and answers any dialog it opens before returning.
#[allow(clippy::too_many_arguments)]
fn dispatch_mouse(
    cdp: &mut Cdp,
    dialogs: &mut Dialogs,
    kind: &str,
    x: f64,
    y: f64,
    button: Option<&str>,
    buttons: Option<u64>,
    click_count: Option<u64>,
) -> Result<(), DispatchError> {
    let mut params = vec![
        ("type".into(), Value::Text(kind.into())),
        ("x".into(), Value::Number(Number::Float(x))),
        ("y".into(), Value::Number(Number::Float(y))),
    ];
    if let Some(button) = button {
        params.push(("button".into(), Value::Text(button.into())));
    }
    if let Some(buttons) = buttons {
        params.push(("buttons".into(), Value::Number(Number::Unsigned(buttons))));
    }
    if let Some(count) = click_count {
        params.push(("clickCount".into(), Value::Number(Number::Unsigned(count))));
    }
    cdp.call_while(
        "Input.dispatchMouseEvent",
        Value::Object(params),
        |cdp, event| {
            dialogs.handle(cdp, event).map_err(|error| DispatchError {
                method: "Page.handleJavaScriptDialog",
                error,
            })
        },
    )?;
    Ok(())
}

/// Dispatches a point click or drag requested by `dev.js` through `window.__baliseCdp`, answering
/// any dialogs opened along the way, then resumes `dev.js`.
fn dispatch_pointer(
    cdp: &mut Cdp,
    params: &Value,
    dialogs: &mut Dialogs,
    deadline: Instant,
) -> Result<(), DispatchError> {
    let Some(raw) = text(params, "payload") else {
        return Ok(());
    };
    let Ok(payload) = balise_core::json::parse(raw.as_bytes()) else {
        return Ok(());
    };
    let id = get(&payload, "id").and_then(Value::as_u64);
    let coord = |key: &str| {
        get(&payload, key)
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite())
    };
    match text(&payload, "op") {
        Some("click") => {
            if let (Some(x), Some(y)) = (coord("x"), coord("y")) {
                dispatch_mouse(cdp, dialogs, "mouseMoved", x, y, None, None, None)?;
                dispatch_mouse(
                    cdp,
                    dialogs,
                    "mousePressed",
                    x,
                    y,
                    Some("left"),
                    Some(1),
                    Some(1),
                )?;
                dispatch_mouse(
                    cdp,
                    dialogs,
                    "mouseReleased",
                    x,
                    y,
                    Some("left"),
                    Some(0),
                    Some(1),
                )?;
            }
        }
        Some("drag") => {
            if let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                (coord("x1"), coord("y1"), coord("x2"), coord("y2"))
            {
                const STEPS: usize = 10;
                dispatch_mouse(cdp, dialogs, "mouseMoved", x1, y1, None, None, None)?;
                dispatch_mouse(
                    cdp,
                    dialogs,
                    "mousePressed",
                    x1,
                    y1,
                    Some("left"),
                    Some(1),
                    Some(1),
                )?;
                for step in 1..=STEPS {
                    cdp.wait_while(Duration::from_millis(16), deadline, |cdp, event| {
                        dialogs.handle(cdp, event).map_err(|error| DispatchError {
                            method: "Page.handleJavaScriptDialog",
                            error,
                        })
                    })?;
                    let t = step as f64 / STEPS as f64;
                    let x = x1 + (x2 - x1) * t;
                    let y = y1 + (y2 - y1) * t;
                    dispatch_mouse(
                        cdp,
                        dialogs,
                        "mouseMoved",
                        x,
                        y,
                        Some("left"),
                        Some(1),
                        None,
                    )?;
                }
                dispatch_mouse(
                    cdp,
                    dialogs,
                    "mouseReleased",
                    x2,
                    y2,
                    Some("left"),
                    Some(0),
                    Some(1),
                )?;
            }
        }
        _ => {}
    }
    if let Some(id) = id {
        // Not waited for: the click may have navigated away or opened a dialog.
        cdp.send(
            "Runtime.evaluate",
            Value::Object(vec![(
                "expression".into(),
                Value::Text(format!("window.__baliseCdpDone?.({id})")),
            )]),
        )
        .map_err(|error| DispatchError {
            method: "Runtime.evaluate",
            error,
        })?;
    }
    Ok(())
}

/// The journal's record of the rendering `token`, once the page sent it. Meanwhile the dialogs
/// of the page are answered and pointer actions (`--click` at `@x,y`, `--drag`) are dispatched
/// over the same DevTools connection.
fn wait_for_report(
    root: &Path,
    token: &str,
    timeout: Duration,
    cdp: &mut Cdp,
    dialogs: &mut Dialogs,
) -> Result<Option<Value>, Failure> {
    let deadline = Instant::now() + timeout;
    let mut connected = true;
    // A lost connection leaves the report to wait for; a command refused does not.
    let mut pump = |connected: &mut bool, wait: Duration| -> Result<(), Failure> {
        if !*connected {
            std::thread::sleep(wait);
            return Ok(());
        }
        let result = cdp.wait_while(wait, deadline, |cdp, event| {
            let Some(event) = dialogs.handle(cdp, event).map_err(|error| DispatchError {
                method: "Page.handleJavaScriptDialog",
                error,
            })?
            else {
                return Ok(None);
            };
            if text(&event, "method") == Some("Runtime.bindingCalled")
                && let Some(params) = get(&event, "params")
                && text(params, "name") == Some("__baliseCdp")
            {
                dispatch_pointer(cdp, params, dialogs, deadline)?;
            }
            Ok(None)
        });
        match result {
            Ok(()) => Ok(()),
            Err(DispatchError {
                error: CdpError::Connection(_),
                ..
            }) => {
                *connected = false;
                Ok(())
            }
            Err(DispatchError { method, error }) => Err(refused_by_browser(method, &error)),
        }
    };
    loop {
        pump(&mut connected, Duration::from_millis(50))?;
        let found = journal::read(root)
            .unwrap_or_default()
            .into_iter()
            .find(|record| record.kind() == "page" && text(&record.value, "token") == Some(token));
        if let Some(record) = found {
            // One opened since the report would hold back the screenshot.
            if connected {
                pump(&mut connected, Duration::from_millis(10))?;
            }
            return Ok(Some(record.value));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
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
    fn the_dialogs_are_shown_before_the_text_when_the_page_opened_some() {
        let page = found(
            r#"{"text":"x","dialogs":[{"kind":"confirm","message":"Delete?","accepted":false,"answered":false}]}"#,
        );
        let shown = show(&page, "/", None);
        assert!(
            shown.starts_with("/, as a visitor\n\nDialogs (1):\n  confirm \"Delete?\" → dismissed (nothing answered it: `--dialog accept` accepts it)\n\nText:\n"),
            "{shown}"
        );
        assert_eq!(
            get(&data(&page, "/", None), "dialogs"),
            get(&page, "dialogs")
        );
        let none = found(r#"{"text":"x","dialogs":[]}"#);
        assert!(!show(&none, "/", None).contains("Dialogs"));
        assert_eq!(
            get(&data(&found("{}"), "/", None), "dialogs"),
            Some(&Value::Array(Vec::new()))
        );
    }

    #[test]
    fn the_answers_to_dialogs_are_read_apart_from_the_actions() {
        let given = parsed(&[
            "/",
            "--click",
            "Delete",
            "--dialog",
            "accept",
            "--fill",
            "Name=a",
            "--dialog",
            "dismiss",
            "--dialog=accept=Villa = 2",
            "--dialog",
            "accept=",
        ])
        .unwrap();
        let (out, answers) = actions(&given).unwrap();
        assert_eq!(out, ["click Delete", "fill Name=a"]);
        assert_eq!(
            Vec::from(answers),
            [
                Answer::Accept(None),
                Answer::Dismiss,
                Answer::Accept(Some("Villa = 2".into())),
                Answer::Accept(Some(String::new())),
            ]
        );
        for wrong in ["", "yes", "Accept", "dismiss=a"] {
            let given = parsed(&["/", "--dialog", wrong]).unwrap();
            let failure = actions(&given).unwrap_err();
            assert_eq!(failure.code.code(), "CLI0004", "{wrong}");
        }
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
            "--wait",
            "500ms",
            "--click",
            "Add",
            "--click",
            "ann@example.com",
            "--click",
            "Write to ann@example.com, Bob",
            "--click",
            "canvas@a,b",
            "--click",
            "canvas@50%,50%",
            "--click",
            "canvas#2@10,20",
            "--click",
            "@400,300",
            "--drag",
            "canvas@50%,50% -> canvas@70%,50%",
            "--drag",
            "Radius handle -> +100,0",
            "--drag",
            "Write to ann@example.com, Bob -> +50,0",
            "--drag",
            "Radius handle -> Write to ann@example.com, Bob",
            "--drag",
            ".handle#2 -> -50,+20",
            "--drag",
            ".handle -> 0,-40",
            "--fill=Note=a=b",
            "--wait",
            "2s",
            "--click",
            "Create",
        ])
        .unwrap();
        assert_eq!(
            actions(&given).unwrap().0,
            [
                "fill Quantity=2",
                "wait 500ms",
                "click Add",
                "click ann@example.com",
                "click Write to ann@example.com, Bob",
                "click canvas@a,b",
                "click canvas@50%,50%",
                "click canvas#2@10,20",
                "click @400,300",
                "drag canvas@50%,50% -> canvas@70%,50%",
                "drag Radius handle -> +100,0",
                "drag Write to ann@example.com, Bob -> +50,0",
                "drag Radius handle -> Write to ann@example.com, Bob",
                "drag .handle#2 -> -50,+20",
                "drag .handle -> 0,-40",
                "fill Note=a=b",
                "wait 2s",
                "click Create",
            ]
        );
        assert!(actions(&parsed(&["/"]).unwrap()).unwrap().0.is_empty());
        let numbered = parsed(&["/", "--fill", "Quantity#2=3", "--click", "Add#2"]).unwrap();
        assert_eq!(
            actions(&numbered).unwrap().0,
            ["fill Quantity#2=3", "click Add#2"]
        );
        for bad in [
            ["--fill", "no value"],
            ["--fill", "=2"],
            ["--click", " "],
            ["--click", "canvas@120%,50%"],
            ["--click", "@-1,5"],
            ["--click", "canvas@10,20,30"],
            ["--drag", "no arrow"],
            ["--drag", "a -> "],
            ["--drag", " -> b"],
            ["--drag", "a -> b -> c"],
            ["--drag", "a -> +100,abc"],
            ["--drag", "canvas@120%,0 -> +10,0"],
            ["--drag", "@-1,5 -> +10,0"],
            ["--drag", "Radius handle -> canvas@120%,50%"],
            ["--drag", "canvas@10,20,30 -> +10,0"],
            ["--wait", "0s"],
            ["--wait", "0ms"],
            ["--wait", "3"],
            ["--wait", "abc"],
            ["--wait", "-1s"],
        ] {
            let failure = actions(&parsed(&["/", bad[0], bad[1]]).unwrap()).unwrap_err();
            assert_eq!(failure.code.code(), "CLI0004", "{bad:?}");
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
            r#"{"kind":"fill","text":"Product=a","cause":"several","candidates":["product#1","product#2"],"total":2,"about":["input, name lines.0.product","input, name lines.1.product"]}"#,
        );
        assert_eq!(several.code.code(), "DEV0032");
        assert!(
            several.message.contains("matches 2 on the page"),
            "{}",
            several.message
        );
        assert!(several.fix.contains("--fill"), "{}", several.fix);
        assert!(
            several
                .message
                .contains("`product#2` (input, name lines.1.product)"),
            "{}",
            several.message
        );
        let click = refused(
            r#"{"kind":"click","text":"Go","cause":"several","candidates":["go#1","go#2"],"total":40,"about":["a, under \"Cadastre\"","button"]}"#,
        );
        assert!(
            click.message.contains(
                "matches 40 on the page: `go#1` (a, under \"Cadastre\"), `go#2` (button), and 38 more, up to #40"
            ),
            "{}",
            click.message
        );
        assert!(click.fix.contains("--click"), "{}", click.fix);
        let past = refused(
            r#"{"kind":"click","text":"Go#3","cause":"none","candidates":["go#1","go#2"],"total":2,"about":["a","button"]}"#,
        );
        assert_eq!(past.code.code(), "DEV0031");
        assert!(
            past.message.contains(
                "`--click \"Go#3\"` matches nothing on the page. Only 2 match the name before the `#`: `go#1` (a), `go#2` (button)."
            ),
            "{}",
            past.message
        );
        let unusable = refused(
            r#"{"kind":"click","text":"Create","cause":"unusable","detail":"`Create` is disabled"}"#,
        );
        assert_eq!(unusable.code.code(), "DEV0033");
        assert!(
            unusable.message.contains("`Create` is disabled"),
            "{}",
            unusable.message
        );
        let drag_none = refused(
            r#"{"kind":"drag","text":".missing -> +100,0","cause":"none","candidates":["canvas",".handle"]}"#,
        );
        assert_eq!(drag_none.code.code(), "DEV0031");
        assert!(
            drag_none
                .message
                .contains("The page has these elements: `canvas`, `.handle`."),
            "{}",
            drag_none.message
        );
        assert!(drag_none.fix.contains("CSS selector"), "{}", drag_none.fix);
        let drag_several = refused(
            r#"{"kind":"drag","text":".handle -> +100,0","cause":"several","candidates":[".handle#1",".handle#2"],"total":2,"about":["div","div"]}"#,
        );
        assert_eq!(drag_several.code.code(), "DEV0032");
        assert!(
            drag_several.fix.contains("--drag \".handle#2 -> +100,0\""),
            "{}",
            drag_several.fix
        );
        let point_several = refused(
            r#"{"kind":"click","text":"canvas@50%,50%","cause":"several","candidates":["canvas#1","canvas#2"],"total":2,"about":["canvas","canvas"]}"#,
        );
        assert_eq!(point_several.code.code(), "DEV0032");
        assert!(
            point_several.fix.contains("--click \"canvas#2@50%,50%\""),
            "{}",
            point_several.fix
        );
        let drag_unusable = refused(
            r#"{"kind":"drag","text":"canvas@50%,50% -> +5000,0","cause":"unusable","detail":"`+5000,0` (5100, 100) is outside the window (1280×800 px)"}"#,
        );
        assert_eq!(drag_unusable.code.code(), "DEV0033");
        assert!(
            drag_unusable.fix.contains("sized element"),
            "{}",
            drag_unusable.fix
        );
    }

    #[test]
    fn show_lists_wait_point_click_and_drag_actions() {
        let page = found(
            r#"{"text":"Done","actions":[{"kind":"fill","text":"Search=Lyon"},{"kind":"wait","text":"500ms"},{"kind":"click","text":"canvas@50%,50%"},{"kind":"drag","text":"Radius handle -> +100,0"}]}"#,
        );
        let shown = show(&page, "/map", None);
        assert!(
            shown.contains("\nActions:\n  fill Search=Lyon\n  wait 500ms\n  click canvas@50%,50%\n  drag Radius handle -> +100,0\n"),
            "{shown}"
        );
    }

    #[test]
    fn pointer_click_and_drag_dispatch_mouse_events_and_answer_dialogs() {
        use crate::dev::cdp::tests::{browser, read_sent, server_frame};
        let address = browser(|mut stream| {
            let send = |stream: &mut TcpStream, message: &str| {
                stream
                    .write_all(&server_frame(true, 1, message.as_bytes()))
                    .unwrap();
            };
            let reply_ok = |stream: &mut TcpStream, command: &Value| {
                let mut id = String::new();
                balise_core::json::write_value(&mut id, get(command, "id").unwrap());
                send(stream, &format!(r#"{{"id":{id},"result":{{}}}}"#));
            };

            // 1. Point click: mouseMoved -> mousePressed -> mouseReleased (which opens a confirm!).
            let moved = read_sent(&mut stream);
            assert_eq!(text(&moved, "method"), Some("Input.dispatchMouseEvent"));
            assert_eq!(
                text(get(&moved, "params").unwrap(), "type"),
                Some("mouseMoved")
            );
            reply_ok(&mut stream, &moved);

            let pressed = read_sent(&mut stream);
            assert_eq!(
                text(get(&pressed, "params").unwrap(), "type"),
                Some("mousePressed")
            );
            assert_eq!(
                text(get(&pressed, "params").unwrap(), "button"),
                Some("left")
            );
            reply_ok(&mut stream, &pressed);

            let released = read_sent(&mut stream);
            assert_eq!(
                text(get(&released, "params").unwrap(), "type"),
                Some("mouseReleased")
            );
            // Dialog opens while mouseReleased is in flight.
            send(
                &mut stream,
                r#"{"method":"Page.javascriptDialogOpening","params":{"type":"confirm","message":"Pick parcel?","defaultPrompt":""}}"#,
            );
            let dialog = read_sent(&mut stream);
            assert_eq!(text(&dialog, "method"), Some("Page.handleJavaScriptDialog"));
            assert_eq!(
                get(get(&dialog, "params").unwrap(), "accept"),
                Some(&Value::Bool(true))
            );
            reply_ok(&mut stream, &dialog);
            reply_ok(&mut stream, &released);

            let done = read_sent(&mut stream);
            assert_eq!(text(&done, "method"), Some("Runtime.evaluate"));
            assert_eq!(
                text(get(&done, "params").unwrap(), "expression"),
                Some("window.__baliseCdpDone?.(1)")
            );

            // 2. Drag: mouseMoved + mousePressed + 10 intermediate mouseMoved + mouseReleased.
            let mut types = Vec::new();
            for _ in 0..13 {
                let cmd = read_sent(&mut stream);
                assert_eq!(text(&cmd, "method"), Some("Input.dispatchMouseEvent"));
                types.push(
                    text(get(&cmd, "params").unwrap(), "type")
                        .unwrap()
                        .to_string(),
                );
                reply_ok(&mut stream, &cmd);
            }
            assert_eq!(types[0], "mouseMoved");
            assert_eq!(types[1], "mousePressed");
            assert!(types[2..12].iter().all(|t| t == "mouseMoved"));
            assert_eq!(types[12], "mouseReleased");

            let done = read_sent(&mut stream);
            assert_eq!(
                text(get(&done, "params").unwrap(), "expression"),
                Some("window.__baliseCdpDone?.(2)")
            );
            let _ = stream.read(&mut [0u8; 1]);
        });

        let mut cdp = Cdp::connect(&address, "/devtools/page/T1", Duration::from_secs(5)).unwrap();
        let mut answers = VecDeque::new();
        answers.push_back(Answer::Accept(None));
        let mut dialogs = Dialogs::new(answers, true);
        let deadline = Instant::now() + Duration::from_secs(5);

        let click_params = found(
            r#"{"name":"__baliseCdp","payload":"{\"id\":1,\"op\":\"click\",\"x\":150,\"y\":80}"}"#,
        );
        dispatch_pointer(&mut cdp, &click_params, &mut dialogs, deadline)
            .map_err(|e| e.error)
            .unwrap();
        assert_eq!(dialogs.seen.len(), 1);
        assert_eq!(dialogs.unused(), 0);

        let drag_params = found(
            r#"{"name":"__baliseCdp","payload":"{\"id\":2,\"op\":\"drag\",\"x1\":10,\"y1\":20,\"x2\":110,\"y2\":20}"}"#,
        );
        dispatch_pointer(&mut cdp, &drag_params, &mut dialogs, deadline)
            .map_err(|e| e.error)
            .unwrap();
    }

    fn window(args: &[&str]) -> Result<Window, Failure> {
        let mut all = vec!["/"];
        all.extend_from_slice(args);
        Window::parse(&parsed(&all).unwrap())
    }

    #[test]
    fn a_window_is_a_desktop_unless_asked_and_the_phone_is_a_preset() {
        let plain = window(&["--timezone", "Europe/Paris"]).unwrap();
        assert_eq!((plain.width, plain.height, plain.dark), (1280, 800, false));
        assert_eq!(plain.safe, None);
        assert_eq!(plain.timezone, "Europe/Paris");
        assert!(plain.zone_given && plain.zone_source.is_none());
        let phone = window(&["--phone", "--theme", "dark", "--timezone", "Asia/Tokyo"]).unwrap();
        assert_eq!((phone.width, phone.height, phone.dark), (390, 844, true));
        assert_eq!(phone.safe, Some([47, 0, 34, 0]));
        // What is given replaces the preset's, a safe area whole.
        let wide = window(&["--phone", "--width", "430", "--safe-area", "top=59"]).unwrap();
        assert_eq!((wide.width, wide.height), (430, 844));
        assert_eq!(wide.safe, Some([59, 0, 0, 0]));
        assert_eq!(window(&["--height=600"]).unwrap().height, 600);
    }

    #[test]
    fn a_size_a_side_or_a_name_that_is_not_one_is_cli0004() {
        for args in [
            &["--width", "100"][..],
            &["--width", "4001"],
            &["--height", "tall"],
            &["--safe-area", "top"],
            &["--safe-area", "middle=3"],
            &["--safe-area", "top=-3"],
            &["--safe-area", "top=47px"],
            &["--timezone", "Europe Paris"],
            &["--style", "Height"],
            &["--inspect", " "],
        ] {
            let failure = window(args).err().unwrap_or_else(|| panic!("{args:?}"));
            assert_eq!(failure.code.code(), "CLI0004", "{args:?}");
        }
        assert_eq!(
            parsed(&["/", "--theme", "blue"]).unwrap_err().code.code(),
            "CLI0004"
        );
        assert_eq!(safe_area("top=47, bottom=34").unwrap(), [47, 0, 34, 0]);
        assert_eq!(
            safe_area("left=1,right=2,top=3,bottom=4").unwrap(),
            [3, 2, 4, 1]
        );
    }

    #[test]
    fn inspect_is_repeatable_and_style_names_properties() {
        let given = window(&[
            "--timezone=UTC",
            "--inspect",
            ".phone-shell",
            "--inspect=nav, footer",
            "--style",
            "height, line-height",
            "--style=top",
            "--screenshot",
        ])
        .unwrap();
        assert_eq!(given.inspect, [".phone-shell", "nav, footer"]);
        assert_eq!(given.style, ["height", "line-height", "top"]);
        assert!(given.screenshot);
    }

    #[test]
    fn the_machines_time_zone_is_the_variable_then_the_link_then_the_file() {
        let dir = std::env::temp_dir().join(format!("balise-zone-{}", token()));
        std::fs::create_dir_all(&dir).unwrap();
        let (link, file) = (dir.join("localtime"), dir.join("timezone"));
        let zone = |tz: Option<&str>| zone_from(tz.map(str::to_string), &link, &file);
        assert_eq!(zone(None), None);
        std::fs::write(&file, "Europe/Berlin\n").unwrap();
        assert_eq!(zone(None).as_deref(), Some("Europe/Berlin"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/usr/share/zoneinfo/America/New_York", &link).unwrap();
            assert_eq!(zone(None).as_deref(), Some("America/New_York"));
            assert_eq!(zone(Some("")).as_deref(), Some("America/New_York"));
        }
        assert_eq!(zone(Some(":Asia/Tokyo")).as_deref(), Some("Asia/Tokyo"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_first_line_says_what_the_page_measured() {
        let page = found(
            r#"{"text":"x","environment":{"width":390,"height":844,"scale":1,"dark":true,"timezone":"Europe/Paris","safe":{"top":47,"right":0,"bottom":34,"left":0}},"timezone_from":"the machine's","screenshot":{"path":".balise/dev/screenshots/orders-390x844-dark.png","width":390,"height":844}}"#,
        );
        let shown = show(&page, "/orders", Some("ann"));
        assert!(
            shown.starts_with("/orders, signed in as ann — 390×844 px, dark, Europe/Paris (the machine's), safe area 47 0 34 0\nscreenshot: .balise/dev/screenshots/orders-390x844-dark.png (390×844)\n\nText:"),
            "{shown}"
        );
        let data = data(&page, "/orders", Some("ann"));
        assert_eq!(number(get(&data, "viewport").unwrap(), "width"), 390);
        assert_eq!(
            text(get(&data, "screenshot").unwrap(), "path"),
            Some(".balise/dev/screenshots/orders-390x844-dark.png")
        );
        // Without a safe area, the line does not mention one.
        let light = found(
            r#"{"text":"x","environment":{"width":1280,"height":800,"dark":false,"timezone":"UTC","safe":{"top":0,"right":0,"bottom":0,"left":0}}}"#,
        );
        assert!(
            show(&light, "/", None)
                .starts_with("/, as a visitor — 1280×800 px, light, UTC\n\nText:")
        );
    }

    #[test]
    fn a_page_says_what_has_no_size() {
        let page = found(
            r#"{"text":"x","collapsed":[{"name":"div.maplibregl-map","width":1280,"height":0,"display":"block","position":"relative","parent":{"name":"div#map-shell","width":1280,"height":0}}],"errors":[],"calls":[]}"#,
        );
        let shown = show(&page, "/map", None);
        assert!(
            shown.contains("\nNo size (1):\n  div.maplibregl-map is 1280×0 px, in div#map-shell (1280×0 px); a map or canvas with no size draws nothing\n\nConsole errors: none"),
            "{shown}"
        );
        let data = data(&page, "/map", None);
        assert!(matches!(get(&data, "collapsed"), Some(Value::Array(c)) if c.len() == 1));
    }

    #[test]
    fn a_page_with_everything_sized_has_no_such_section() {
        let page = found(r#"{"text":"x","collapsed":[],"errors":[],"calls":[]}"#);
        assert!(!show(&page, "/", None).contains("No size"));
        let bare = found(r#"{"text":"x"}"#);
        assert!(!show(&bare, "/", None).contains("No size"));
        assert!(matches!(
            get(&data(&bare, "/", None), "collapsed"),
            Some(Value::Array(c)) if c.is_empty()
        ));
    }

    #[test]
    fn the_elements_are_shown_with_their_box_and_style() {
        let page = found(
            r#"{"text":"x","elements":[{"selector":".phone-shell","count":1,"shown":[{"name":"div.phone-shell","x":0,"y":0,"width":390,"height":844,"style":[["display","flex"],["padding","47px 0px 34px 0px"]]}]},{"selector":"nav a","count":7,"shown":[{"name":"a","x":0,"y":10.5,"width":50,"height":20,"style":[]},{"name":"a","x":50,"y":10.5,"width":50.25,"height":20,"style":[["display","inline"]]}]}],"errors":[],"calls":[]}"#,
        );
        let shown = show(&page, "/", None);
        assert!(
            shown.contains("\nElements:\n  .phone-shell (1 match): x 0, y 0, 390×844 px\n    display: flex; padding: 47px 0px 34px 0px\n  nav a (7 matches, first 2 shown)\n    1. a: x 0, y 10.5, 50×20 px\n    2. a: x 50, y 10.5, 50.25×20 px\n       display: inline\n\nConsole errors: none"),
            "{shown}"
        );
        assert!(missed_selector(&page, "/", None).is_none());
    }

    #[test]
    fn an_inspect_that_matches_nothing_is_dev0041_and_lists_what_the_page_has() {
        let page = found(
            r##"{"text":"Orders","elements":[{"selector":".ok","count":1,"shown":[]},{"selector":".shell","count":0,"shown":[]}],"inspect_candidates":["#root",".orders"]}"##,
        );
        let failure = missed_selector(&page, "/orders", None).unwrap();
        assert_eq!(failure.code.code(), "DEV0041");
        assert!(
            failure
                .message
                .starts_with("`--inspect \".shell\"` matches nothing on the page\nThe page has these ids and classes: `#root`, `.orders`.\n\n/orders, as a visitor"),
            "{}",
            failure.message
        );
        let invalid = found(
            r#"{"elements":[{"selector":"a[","count":0,"error":"is not a valid CSS selector"}]}"#,
        );
        let failure = missed_selector(&invalid, "/", None).unwrap();
        assert!(
            failure
                .message
                .starts_with("`--inspect \"a[\"` is not a valid CSS selector"),
            "{}",
            failure.message
        );
        assert!(failure.message.contains("no element with an id or a class"));
    }

    #[test]
    fn a_screenshot_has_a_name_from_the_page_and_a_size_from_its_png() {
        assert_eq!(slug("/"), "index");
        assert_eq!(slug("/orders/42?tab=a#x"), "orders-42");
        assert_eq!(slug("/é/ü"), "index");
        assert_eq!(slug(&format!("/{}", "a".repeat(100))).len(), 60);
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend_from_slice(&390u32.to_be_bytes());
        png.extend_from_slice(&844u32.to_be_bytes());
        assert_eq!(png_size(&png), Some((390, 844)));
        assert_eq!(png_size(b"GIF89a, and then some more bytes"), None);
        assert_eq!(png_size(&png[..20]), None);
    }

    #[test]
    fn a_browser_that_refuses_is_dev0042_and_dev0043_names_the_safe_area() {
        let refused = CdpError::Refused {
            code: -32601,
            message: "'X.y' wasn't found".into(),
        };
        let failure = refused_by_browser("X.y", &refused);
        assert_eq!(failure.code.code(), "DEV0042");
        assert!(
            failure
                .message
                .contains("refused `X.y`: 'X.y' wasn't found"),
            "{}",
            failure.message
        );
        let closed = refused_by_browser(
            "A.b",
            &CdpError::Connection("the browser closed the connection".into()),
        );
        assert!(
            closed
                .message
                .ends_with("the browser closed the connection")
        );
        let none = Failure::problem(
            DEV0043,
            &[(
                "cause",
                "'Emulation.setSafeAreaInsetsOverride' wasn't found",
            )],
            &[],
        );
        assert!(
            none.message
                .contains("safe area (`--safe-area` or `--phone`)")
        );
        assert!(none.message.contains("wasn't found"));
    }
}
