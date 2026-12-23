//! `balise call <METHOD> <path> [--as <user>] [--body '<json>'] [--header 'Name: value']
//! [--bearer <token>]`: a request to a route of the app `balise dev` runs, signed in as a
//! user of the dev database as `balise page --as` is, answered with its status, its body and
//! its `request_id`.
//!
//! A header's value may be a secret: no error of this command says one.
//!
//! The sign-in is the one of `balise page`: the CLI leaves a token file in
//! `.balise/dev/pages/` and asks the app's `/__balise/page/enter` for it, which opens the
//! session and, for a call, answers with its cookie in JSON. The request that follows is
//! plain HTTP over a socket of this machine. No CSRF token exists, and none of the headers
//! a browser adds for a page of another site (`Origin`, `Sec-Fetch-Site`) is sent: the app
//! refuses only requests that say another site sent them.

use std::fmt::Write as _;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

use balise_core::error_codes::{CLI0002, CLI0004, CLI0005, DEV0023, DEV0028, DEV0029, DEV0030};
use balise_core::json::{self, Number, Value};
use balise_core::text::format_duration;

use super::mails::{self, Awaiting, Queued};
use super::page::{from_event, listens, session_line, session_name, token, unexpected};
use crate::args::{Arg, Opt, Parsed};
use crate::dev::docker::Compose;
use crate::value::{get, text};
use crate::{Command, Context, Failure, Report, missing, project};
use balise_core::sessions::Jar;

pub const COMMAND: Command = Command {
    name: "call",
    summary: "Call a route of the app `balise dev` runs, and read its status, its body and its `request_id`. `--as` signs in as a user of the dev database, as `balise page --as` does; `--body` sends JSON with POST, PUT, PATCH or DELETE, with the API's field names (snake_case), not the TypeScript client's. `--header` sends a request header, and `--bearer` a bearer token, to a route whose guard reads them.",
    arguments: "<METHOD> <path>",
    options: &[
        Opt::value(
            "--as",
            "identifier",
            &[],
            "the email or username of the user to sign in as, without a password, and without the checks of sign-in: an account whose email is not confirmed, which a real sign-in refuses (AUTH0002), is signed in anyway, with a note; without it, a visitor",
        ),
        Opt::value(
            "--body",
            "json",
            &[],
            "the JSON body to send, with POST, PUT, PATCH or DELETE",
        ),
        Opt::value(
            "--header",
            "name: value",
            &[],
            "a request header to send, `Name: value`, once for each header; `Accept`, `Content-Type` and `Host` replace the ones sent by default",
        )
        .repeated()
        .short("-H"),
        Opt::value(
            "--bearer",
            "token",
            &[],
            "send `Authorization: Bearer <token>`",
        ),
        Opt::value(
            "--session",
            "name",
            &[],
            "send the cookies of the session `.balise/dev/sessions/<name>.json`, which `balise page --session <name>` or an earlier call kept, and keep those the app sets; with `--as`, the sign-in replaces it. Without it nothing is kept. A name is lower-case letters, digits, `-` and `_`, up to 32",
        ),
    ],
    for_agents: true,
    tool: Some(&[
        Arg::required("method", "GET, POST, PUT, PATCH, DELETE or HEAD"),
        Arg::required(
            "path",
            "the route's path with its API base, as `balise routes` shows it: `/api/orders/order_1?status=open`",
        ),
    ]),
    exclusive: &[],
    writes: true,
    run,
};

const METHODS: [&str; 6] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"];

/// The body shown, at most: more is cut, and said.
const MAX_SHOWN: usize = 8000;

/// What is read of an answer, at most: a route that sends more is cut.
const MAX_READ: usize = 1024 * 1024;

/// The headers to send that `--header` and `--bearer` give.
fn given_headers(parsed: &Parsed) -> Result<Vec<(String, String)>, Failure> {
    // Only the start of the word: what is attached to it may be a secret (`-HName:value`).
    if let Some(word) = parsed.positionals.iter().find(|w| w.starts_with('-')) {
        let option: String = word.chars().take(2).collect();
        return Err(Failure::usage(
            CLI0002,
            &[
                ("option", &option),
                ("command", "call"),
                ("suggestion", "; a header is `--header 'Name: value'`"),
            ],
            &[("command", "call")],
        ));
    }
    let mut headers = Vec::new();
    for header in parsed.values_of("--header") {
        let expected = "`Name: value`, such as `X-Api-Key: dev-key`";
        let Some((name, value)) = header.split_once(':') else {
            return Err(invalid("…", "--header", expected));
        };
        // What is not a name may be a value written in its place.
        if name.is_empty() || !name.bytes().all(is_token) {
            return Err(invalid("…", "--header", expected));
        }
        let shown = format!("{name}: …");
        let value = value.trim_matches([' ', '\t']);
        if !value.bytes().all(|b| matches!(b, b' '..=b'~' | b'\t')) {
            return Err(invalid(
                &shown,
                "--header",
                "a value in visible ASCII, spaces and tabs, on one line",
            ));
        }
        if ["content-length", "transfer-encoding", "connection"]
            .iter()
            .any(|framing| name.eq_ignore_ascii_case(framing))
        {
            return Err(invalid(
                &shown,
                "--header",
                "another header: `balise call` frames the request itself",
            ));
        }
        headers.push((name.to_string(), value.to_string()));
    }
    if let Some(token) = parsed.value("--bearer") {
        if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(invalid(
                "…",
                "--bearer",
                "a token in visible ASCII, without spaces, and not empty",
            ));
        }
        if has(&headers, "authorization") {
            return Err(conflict("--bearer", "--header Authorization"));
        }
        headers.push(("Authorization".to_string(), format!("Bearer {token}")));
    }
    if has(&headers, "cookie")
        && let Some(other) = ["--as", "--session"].iter().find(|o| parsed.given(o))
    {
        return Err(conflict("--header Cookie", other));
    }
    Ok(headers)
}

/// A byte of an HTTP token, which a header's name is.
fn is_token(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

fn has(headers: &[(String, String)], name: &str) -> bool {
    headers
        .iter()
        .any(|(given, _)| given.eq_ignore_ascii_case(name))
}

fn conflict(first: &str, second: &str) -> Failure {
    Failure::usage(CLI0005, &[("first", first), ("second", second)], &[])
}

/// The headers of the request: what the command sends by itself, unless one of the same name
/// is given, then the given ones.
fn request_headers<'a>(
    cookie: Option<&str>,
    body: bool,
    given: &'a [(String, String)],
) -> Vec<(&'a str, String)> {
    let mut headers = Vec::new();
    if !has(given, "accept") {
        headers.push(("Accept", "application/json, text/plain, */*".to_string()));
    }
    if let Some(cookie) = cookie {
        headers.push(("Cookie", cookie.to_string()));
    }
    if body && !has(given, "content-type") {
        headers.push(("Content-Type", "application/json".to_string()));
    }
    headers.extend(
        given
            .iter()
            .map(|(name, value)| (name.as_str(), value.clone())),
    );
    headers
}

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    // Before the positional arguments: an unknown short option is one of them.
    let given = given_headers(parsed)?;
    let (Some(method), Some(path)) = (parsed.positionals.first(), parsed.positionals.get(1)) else {
        return Err(missing(
            "call",
            "the method and the path of the route",
            "balise call GET /api/orders",
        ));
    };
    let method = method.to_ascii_uppercase();
    if !METHODS.contains(&method.as_str()) {
        return Err(invalid(
            &method,
            "<METHOD>",
            "GET, POST, PUT, PATCH, DELETE or HEAD",
        ));
    }
    if !path.starts_with('/')
        || path.starts_with("//")
        || path.bytes().any(|b| b <= b' ' || b == 0x7f)
    {
        return Err(invalid(
            path,
            "<path>",
            "a path of the app that starts with `/`, without spaces, such as `/api/orders`",
        ));
    }
    let body = parsed.value("--body");
    if let Some(body) = body {
        if let Err(cause) = json::parse(body.as_bytes()) {
            return Err(Failure::usage(DEV0028, &[("cause", &cause)], &[]));
        }
        if matches!(method.as_str(), "GET" | "HEAD") {
            return Err(Failure::usage(DEV0029, &[("method", &method)], &[]));
        }
    }
    let user = parsed.value("--as");
    let session = session_name(parsed)?;

    let root = project::require(&context.cwd, "call")?;
    let variables: Vec<(String, String)> = std::env::vars().collect();
    let config = project::loaded(&root, &variables)
        .map_err(|mut events| Failure::from_event(events.remove(0)))?;
    // Where the app listens on this machine: the port its container publishes, else the
    // one of `balise.toml`, `balise dev --native`.
    let mut port = config.port;
    if context.machine.installed("docker")
        && context.machine.docker_running()
        && let Ok(mut compose) = Compose::new(&root, context.machine, false)
        && compose.running(context.machine).unwrap_or(false)
    {
        compose.attach(context.machine);
        port = compose.port();
    }
    if !listens(port) {
        return Err(Failure::problem(DEV0023, &[], &[]));
    }
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let timeout = config.call_timeout;
    let deadline = Instant::now() + timeout;
    let timed_out = |cause: &str| {
        Failure::problem(
            DEV0030,
            &[
                ("method", &method),
                ("path", path),
                ("timeout", &format_duration(timeout)),
                ("cause", cause),
            ],
            &[(
                "fix",
                "Read `balise logs`: the request is there if the app received it, and `balise trace` says what happened to it. A route that never answers is a handler waiting for something; a slow machine gets a longer `call.timeout` in `balise.toml`.",
            )],
        )
    };

    let folder = root.join(balise_core::journal::DIR);
    // The session kept, which `--as` replaces.
    let mut jar = session
        .and_then(|name| Jar::read(&folder, name))
        .unwrap_or_default();
    let session_user = signed_in(&jar);
    let (cookie, notes) = match user {
        Some(user) => {
            let (cookie, notes) = sign_in(&root, address, user, deadline, &timed_out)?;
            if session.is_some() {
                jar = Jar {
                    user: Some(user.to_string()),
                    cookies: Vec::new(),
                };
                jar.set(&cookie);
            }
            (Some(cookie), notes)
        }
        None => (jar.header(), Vec::new()),
    };
    let headers = request_headers(cookie.as_deref(), body.is_some(), &given);
    let mut reply = send(
        address,
        &method,
        path,
        &headers,
        body.map(str::as_bytes),
        deadline,
    )
    .map_err(|fault| match fault {
        Fault::TimedOut => timed_out("the app did not answer in time"),
        Fault::Closed(cause) => timed_out(&cause),
    })?;
    // An error of the dev app says where it was raised.
    if reply.status >= 400 {
        let prefix = project::prefix(&root);
        if let Ok(body) = std::str::from_utf8(&reply.body)
            && let std::borrow::Cow::Owned(local) = project::without_prefix(&prefix, body)
        {
            reply.body = local.into_bytes();
        }
    }
    // What the app set, kept for the next command.
    // Who the session is, when `--as` did not say.
    let user = user.or(session_user.as_deref());
    let session_said = session.map(|name| {
        for (header, value) in &reply.headers {
            if header.eq_ignore_ascii_case("set-cookie") {
                jar.set(value);
            }
        }
        let _ = jar.write(&folder, name);
        session_line(name, Some(&jar))
    });
    // The mails this request queued: waited for while it succeeded, since a failed one never
    // sends them.
    let queued = match reply.header("x-request-id") {
        Some(id) if !reply.streaming => {
            let settle = if reply.status < 400 {
                config.call_settle
            } else {
                Duration::ZERO
            };
            mails::awaited(&root, Awaiting::Request(id), settle)
        }
        _ => Vec::new(),
    };
    let mails = Mails {
        queued,
        failed: reply.status >= 400,
        settle: config.call_settle,
    };
    Ok(Report::new(
        show(
            &reply,
            &method,
            path,
            user,
            &notes,
            session_said.as_deref(),
            &mails,
        ),
        data(
            &reply,
            &method,
            path,
            user,
            &notes,
            session_said.as_deref(),
            &mails,
        ),
    ))
}

/// The mails the call's request queued.
struct Mails {
    queued: Vec<Queued>,
    /// The request failed: nothing is sent.
    failed: bool,
    settle: Duration,
}

impl Mails {
    /// `captured`, `queued` (not captured yet) or `not_sent` (the request failed).
    fn state(&self, mail: &Queued) -> &'static str {
        match (&mail.mail, self.failed) {
            (Some(_), _) => "captured",
            (None, true) => "not_sent",
            (None, false) => "queued",
        }
    }
}

/// Who a kept session is signed in as: only while it holds the cookies that say so.
fn signed_in(jar: &Jar) -> Option<String> {
    jar.user.clone().filter(|_| !jar.cookies.is_empty())
}

fn invalid(value: &str, option: &str, expected: &str) -> Failure {
    Failure::usage(
        CLI0004,
        &[("value", value), ("option", option), ("expected", expected)],
        &[],
    )
}

/// The session of `user`, as the `Cookie` header's value, from the app's own sign-in.
fn sign_in(
    root: &Path,
    address: SocketAddr,
    user: &str,
    deadline: Instant,
    timed_out: &dyn Fn(&str) -> Failure,
) -> Result<(String, Vec<String>), Failure> {
    let token = token();
    let pages = root
        .join(balise_core::journal::DIR)
        .join(balise_core::journal::PAGES);
    let asked = pages.join(format!("{token}.json"));
    let mut request = String::new();
    json::write_value(
        &mut request,
        &Value::Object(vec![
            ("to".into(), Value::Text("/".into())),
            ("as".into(), Value::Text(user.to_string())),
            ("call".into(), Value::Bool(true)),
        ]),
    );
    std::fs::create_dir_all(&pages)
        .and_then(|()| std::fs::write(&asked, request))
        .map_err(|error| unexpected(&format!("cannot write {}: {error}", asked.display())))?;
    let reply = send(
        address,
        "GET",
        &format!("/__balise/page/enter?token={token}"),
        &[],
        None,
        deadline,
    );
    // Never read when the app did not get that far.
    let _ = std::fs::remove_file(&asked);
    let reply = reply.map_err(|fault| match fault {
        Fault::TimedOut => timed_out("the sign-in did not answer in time"),
        Fault::Closed(cause) => timed_out(&cause),
    })?;
    let answer = json::parse(&reply.body).ok();
    match (reply.status, &answer) {
        (200, Some(answer)) => match text(answer, "cookie") {
            // `balise_session=…; Path=/; HttpOnly`: the pair is what a client sends back.
            Some(cookie) => {
                let notes = match get(answer, "notes") {
                    Some(Value::Array(notes)) => notes
                        .iter()
                        .filter_map(|note| match note {
                            Value::Text(note) => Some(note.clone()),
                            _ => None,
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                Ok((
                    cookie.split(';').next().unwrap_or(cookie).to_string(),
                    notes,
                ))
            }
            None => Err(unexpected("the app's sign-in gave no session")),
        },
        (400, Some(event)) if text(event, "code").is_some() => Err(from_event(event)),
        _ => Err(unexpected(&format!(
            "the app does not answer the sign-in of `balise call` (status {}): it is not a build with `dev` that `balise dev` runs",
            reply.status
        ))),
    }
}

/// What the app answered.
struct Reply {
    status: u16,
    reason: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    /// A stream of events: read up to its head, never followed.
    streaming: bool,
    /// More than [`MAX_READ`] came, and was dropped.
    cut: bool,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

enum Fault {
    TimedOut,
    Closed(String),
}

/// One request over a socket, in HTTP/1.0 so that the answer is never chunked and ends with
/// the connection, and its answer, read until `deadline`.
fn send(
    address: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: Option<&[u8]>,
    deadline: Instant,
) -> Result<Reply, Fault> {
    let remaining = |deadline: Instant| {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
            .ok_or(Fault::TimedOut)
    };
    let closed = |error: std::io::Error| match error.kind() {
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => Fault::TimedOut,
        _ => Fault::Closed(format!("the connection failed: {error}")),
    };
    let mut stream = TcpStream::connect_timeout(&address, remaining(deadline)?).map_err(closed)?;
    let mut head = format!("{method} {path} HTTP/1.0\r\n");
    if !headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("host"))
    {
        let _ = write!(head, "Host: {address}\r\n");
    }
    for (name, value) in headers {
        let _ = write!(head, "{name}: {value}\r\n");
    }
    if let Some(body) = body {
        let _ = write!(head, "Content-Length: {}\r\n", body.len());
    }
    head.push_str("\r\n");
    stream.set_write_timeout(Some(remaining(deadline)?)).ok();
    stream.write_all(head.as_bytes()).map_err(closed)?;
    if let Some(body) = body {
        stream.write_all(body).map_err(closed)?;
    }
    let mut answer = Vec::new();
    let mut buffer = [0u8; 16 * 1024];
    let mut parsed: Option<(Reply, usize)> = None;
    loop {
        stream
            .set_read_timeout(Some(remaining(deadline)?))
            .map_err(closed)?;
        let read = match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) => return Err(closed(error)),
        };
        answer.extend_from_slice(&buffer[..read]);
        if parsed.is_none()
            && let Some(end) = answer.windows(4).position(|w| w == b"\r\n\r\n")
        {
            let reply = head_of(&answer[..end]).ok_or_else(|| {
                Fault::Closed("the app answered something that is not HTTP".into())
            })?;
            if reply
                .header("content-type")
                .is_some_and(|t| t.contains("text/event-stream"))
            {
                return Ok(Reply {
                    streaming: true,
                    ..reply
                });
            }
            parsed = Some((reply, end + 4));
        }
        if let Some((_, start)) = &parsed
            && answer.len() - start > MAX_READ
        {
            break;
        }
    }
    let Some((mut reply, start)) = parsed else {
        return Err(Fault::Closed(
            "the app closed the connection without an answer".into(),
        ));
    };
    reply.cut = answer.len() - start > MAX_READ;
    reply.body = answer[start..answer.len().min(start + MAX_READ)].to_vec();
    Ok(reply)
}

/// The status and headers of an answer.
fn head_of(head: &[u8]) -> Option<Reply> {
    let head = String::from_utf8_lossy(head);
    let mut lines = head.lines();
    let mut status = lines.next()?.splitn(3, ' ');
    let version = status.next()?;
    let code = status.next()?.parse().ok()?;
    if !version.starts_with("HTTP/") {
        return None;
    }
    Some(Reply {
        status: code,
        reason: status.next().unwrap_or_default().to_string(),
        headers: lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.trim().to_string(), value.trim().to_string()))
            .collect(),
        body: Vec::new(),
        streaming: false,
        cut: false,
    })
}

/// The body as text, when it is: the part shown, and how many characters were cut.
fn shown(reply: &Reply) -> Option<(String, usize)> {
    let all = std::str::from_utf8(&reply.body).ok()?;
    let count = all.chars().count();
    Some(match count > MAX_SHOWN {
        true => (all.chars().take(MAX_SHOWN).collect(), count - MAX_SHOWN),
        false => (all.to_string(), 0),
    })
}

/// The answer as an agent reads it: the call, the `request_id`, the body.
fn show(
    reply: &Reply,
    method: &str,
    path: &str,
    user: Option<&str>,
    notes: &[String],
    session: Option<&str>,
    mails: &Mails,
) -> String {
    let who = match user {
        Some(user) => format!("signed in as {user}"),
        None => "as a visitor".to_string(),
    };
    let mut out = format!("{method} {path} → {} {}, {who}", reply.status, reply.reason);
    // Right under the status: a long body must not bury it.
    for note in notes {
        let _ = write!(out, "\nnote: {note}");
    }
    if let Some(session) = session {
        let _ = write!(out, "\nsession: {session}");
    }
    if let Some(id) = reply.header("x-request-id") {
        let _ = write!(out, "\nrequest_id: {id}, `balise trace {id}`");
    }
    if let Some(location) = reply.header("location") {
        let _ = write!(out, "\nlocation: {location}");
    }
    if reply.streaming {
        out.push_str(
            "\n\n(a stream of events: `balise call` reads no further than its head; a browser or the client listens to it)",
        );
        return out;
    }
    match (reply.body.is_empty(), shown(reply)) {
        (true, _) => out.push_str("\n\n(no body)"),
        (false, Some((body, cut))) => {
            let _ = write!(out, "\n\n{}", body.trim_end());
            if cut > 0 {
                let _ = write!(out, "\n… {cut} more characters");
            }
        }
        (false, None) => {
            let _ = write!(
                out,
                "\n\n(binary, {} bytes, {})",
                reply.body.len(),
                reply.header("content-type").unwrap_or("no content type")
            );
        }
    }
    if reply.cut {
        let _ = write!(
            out,
            "\n… the body is longer than {MAX_READ} bytes: the rest is dropped"
        );
    }
    if !mails.queued.is_empty() {
        out.push_str("\n\nMails of this call:");
        for queued in &mails.queued {
            out.push_str("\n\n");
            match (&queued.mail, mails.state(queued)) {
                (Some(mail), _) => out.push_str(&mails::show(mail)),
                (None, "not_sent") => {
                    let _ = write!(
                        out,
                        "To: {}\nqueued, not sent: the request failed",
                        queued.to
                    );
                }
                (None, _) => {
                    let _ = write!(
                        out,
                        "To: {}\nqueued, not captured yet: `balise mails` shows it once it is (waited {}, `call.settle`)",
                        queued.to,
                        format_duration(mails.settle)
                    );
                }
            }
        }
    }
    out
}

fn data(
    reply: &Reply,
    method: &str,
    path: &str,
    user: Option<&str>,
    notes: &[String],
    session: Option<&str>,
    mails: &Mails,
) -> Value {
    let (body, cut) = match shown(reply) {
        None => (Value::Null, 0),
        Some((body, cut)) => match (cut, json::parse(body.as_bytes())) {
            (0, Ok(value)) if !body.is_empty() => (value, 0),
            (_, _) => (Value::Text(body), cut),
        },
    };
    let string = |value: Option<&str>| value.map_or(Value::Null, |v| Value::Text(v.to_string()));
    Value::Object(vec![
        ("method".into(), Value::Text(method.to_string())),
        ("path".into(), Value::Text(path.to_string())),
        ("as".into(), string(user)),
        ("session".into(), string(session)),
        (
            "notes".into(),
            Value::Array(notes.iter().cloned().map(Value::Text).collect()),
        ),
        (
            "status".into(),
            Value::Number(Number::Unsigned(reply.status.into())),
        ),
        ("request_id".into(), string(reply.header("x-request-id"))),
        ("content_type".into(), string(reply.header("content-type"))),
        ("location".into(), string(reply.header("location"))),
        ("body".into(), body),
        (
            "body_bytes".into(),
            Value::Number(Number::Unsigned(reply.body.len() as u64)),
        ),
        (
            "body_cut".into(),
            Value::Number(Number::Unsigned(cut as u64)),
        ),
        ("streaming".into(), Value::Bool(reply.streaming)),
        (
            "mails".into(),
            Value::Array(
                mails
                    .queued
                    .iter()
                    .map(|queued| {
                        let mut fields = vec![
                            ("to".into(), Value::Text(queued.to.clone())),
                            ("state".into(), Value::Text(mails.state(queued).into())),
                        ];
                        if let Some(Value::Object(mail)) = &queued.mail {
                            fields.extend(
                                mail.iter()
                                    .filter(|(key, _)| !matches!(key.as_str(), "kind" | "to"))
                                    .cloned(),
                            );
                            let links = mails::links(queued.mail.as_ref().unwrap_or(&Value::Null));
                            let pages = links
                                .iter()
                                .map(|link| mails::page_of(link).map_or(Value::Null, Value::Text))
                                .collect();
                            fields.push((
                                "links".into(),
                                Value::Array(links.into_iter().map(Value::Text).collect()),
                            ));
                            fields.push(("page".into(), Value::Array(pages)));
                        }
                        Value::Object(fields)
                    })
                    .collect(),
            ),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::get;
    use std::net::TcpListener;
    use std::time::Duration;

    /// A server that answers the next request with `raw`, and gives the request it got.
    fn serve(raw: &'static [u8]) -> (SocketAddr, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 1024];
            loop {
                let read = stream.read(&mut buffer).unwrap();
                request.extend_from_slice(&buffer[..read]);
                let text = String::from_utf8_lossy(&request).to_string();
                let Some((head, body)) = text.split_once("\r\n\r\n") else {
                    continue;
                };
                let length = head
                    .lines()
                    .find_map(|l| l.strip_prefix("Content-Length: "))
                    .and_then(|n| n.parse::<usize>().ok())
                    .unwrap_or(0);
                if body.len() >= length {
                    break;
                }
            }
            stream.write_all(raw).unwrap();
            String::from_utf8_lossy(&request).to_string()
        });
        (address, handle)
    }

    fn none() -> Mails {
        Mails {
            queued: Vec::new(),
            failed: false,
            settle: Duration::from_secs(2),
        }
    }

    fn later() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    #[test]
    fn a_request_is_sent_with_its_cookie_and_body_and_the_answer_read() {
        let (address, request) = serve(
            b"HTTP/1.0 201 Created\r\ncontent-type: application/json\r\nx-request-id: req_1\r\n\r\n{\"id\":\"order_1\"}",
        );
        let headers = [
            ("Cookie", "balise_session=abc".to_string()),
            ("Content-Type", "application/json".to_string()),
        ];
        let reply = send(
            address,
            "POST",
            "/api/orders",
            &headers,
            Some(b"{\"n\":2}"),
            later(),
        )
        .ok()
        .unwrap();
        let request = request.join().unwrap();
        assert!(
            request.starts_with("POST /api/orders HTTP/1.0\r\n"),
            "{request}"
        );
        assert!(
            request.contains("Cookie: balise_session=abc\r\n"),
            "{request}"
        );
        assert!(request.contains("Content-Length: 7\r\n"), "{request}");
        assert!(request.ends_with("\r\n\r\n{\"n\":2}"), "{request}");
        // What a browser says of a page of another site is never sent.
        assert!(!request.to_lowercase().contains("origin"), "{request}");
        assert!(!request.to_lowercase().contains("sec-fetch"), "{request}");
        assert_eq!((reply.status, reply.reason.as_str()), (201, "Created"));
        assert_eq!(
            show(
                &reply,
                "POST",
                "/api/orders",
                Some("ann@example.com"),
                &[],
                None,
                &none()
            ),
            "POST /api/orders → 201 Created, signed in as ann@example.com\nrequest_id: req_1, `balise trace req_1`\n\n{\"id\":\"order_1\"}"
        );
        let note = "this account has not confirmed its email (AUTH0002)".to_string();
        assert_eq!(
            show(
                &reply,
                "POST",
                "/api/orders",
                Some("bob@example.com"),
                std::slice::from_ref(&note),
                None,
                &none()
            ),
            format!(
                "POST /api/orders → 201 Created, signed in as bob@example.com\nnote: {note}\nrequest_id: req_1, `balise trace req_1`\n\n{{\"id\":\"order_1\"}}"
            )
        );
        let noted = data(
            &reply,
            "POST",
            "/api/orders",
            Some("bob@example.com"),
            std::slice::from_ref(&note),
            None,
            &none(),
        );
        assert_eq!(
            get(&noted, "notes"),
            Some(&Value::Array(vec![Value::Text(note)]))
        );
        assert_eq!(
            get(&data(&reply, "GET", "/", None, &[], None, &none()), "notes"),
            Some(&Value::Array(Vec::new()))
        );
        let data = data(&reply, "POST", "/api/orders", None, &[], None, &none());
        assert_eq!(
            get(&data, "body"),
            Some(&json::parse(b"{\"id\":\"order_1\"}").unwrap())
        );
        assert_eq!(text(&data, "request_id"), Some("req_1"));
    }

    fn headers_of(args: &[&str]) -> Result<Vec<(String, String)>, String> {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        crate::args::parse("call", &args, COMMAND.options, COMMAND.exclusive)
            .and_then(|parsed| given_headers(&parsed))
            .map_err(|failure| failure.report())
    }

    fn pair(name: &str, value: &str) -> (String, String) {
        (name.to_string(), value.to_string())
    }

    #[test]
    fn headers_are_read_from_header_its_short_form_and_bearer() {
        assert_eq!(
            headers_of(&[
                "--header",
                "X-Api-Key:  a b:c ",
                "-H",
                "x-empty:",
                "--bearer",
                "dev-secret",
            ]),
            Ok(vec![
                pair("X-Api-Key", "a b:c"),
                pair("x-empty", ""),
                pair("Authorization", "Bearer dev-secret"),
            ])
        );
    }

    #[test]
    fn a_wrong_header_is_refused_without_saying_its_value() {
        let cases: &[(&[&str], &str)] = &[
            (&["--header", "s3cret"], "CLI0004"),
            (&["--header", ": s3cret"], "CLI0004"),
            (&["--header", "Bearer s3cret: x"], "CLI0004"),
            (&["--header", "X-Key: s3cret\r\nX-Other: 1"], "CLI0004"),
            (&["--header", "X-Key: s3cret\n"], "CLI0004"),
            (&["-H", "X-Key: s3cr\u{e9}t"], "CLI0004"),
            (&["--header", "Content-Length: 3"], "CLI0004"),
            (&["--header", "transfer-encoding: s3cret"], "CLI0004"),
            (&["--header", "Connection: s3cret"], "CLI0004"),
            (&["--bearer", "s3cret s3cret"], "CLI0004"),
            (&["--bearer", ""], "CLI0004"),
            (
                &["--bearer", "s3cret", "-H", "authorization: s3cret"],
                "CLI0005",
            ),
            (&["-H", "Cookie: a=s3cret", "--as", "ann"], "CLI0005"),
            (
                &["--header", "cookie: a=s3cret", "--session", "s"],
                "CLI0005",
            ),
            (&["-HAuthorization: Bearer s3cret"], "CLI0002"),
            (&["-X", "POST"], "CLI0002"),
        ];
        for (args, code) in cases {
            let error = headers_of(args).unwrap_err();
            assert!(error.starts_with(code), "{args:?}: {error}");
            assert!(!error.contains("s3cr"), "{args:?}: {error}");
        }
        assert!(headers_of(&["-X"]).unwrap_err().contains("`-X` is not"));
    }

    #[test]
    fn a_given_header_is_sent_once_and_replaces_the_default() {
        let (address, request) = serve(b"HTTP/1.0 200 OK\r\n\r\n");
        let given = [
            pair("accept", "text/csv"),
            pair("Content-Type", "text/plain"),
            pair("HOST", "shop.test"),
            pair("Authorization", "Bearer dev-secret"),
        ];
        let headers = request_headers(None, true, &given);
        send(address, "POST", "/", &headers, Some(b"{}"), later())
            .ok()
            .unwrap();
        let request = request.join().unwrap().to_ascii_lowercase();
        for line in [
            "accept: text/csv",
            "content-type: text/plain",
            "host: shop.test",
            "authorization: bearer dev-secret",
        ] {
            let name = line.split_once(' ').unwrap().0;
            let lines: Vec<&str> = request.lines().filter(|l| l.starts_with(name)).collect();
            assert_eq!(lines, [line], "{request}");
        }
    }

    #[test]
    fn an_error_status_is_an_answer() {
        let (address, _) = serve(
            b"HTTP/1.0 404 Not Found\r\nx-request-id: req_2\r\n\r\n{\"error\":{\"code\":\"HTTP0003\"}}",
        );
        let reply = send(address, "GET", "/api/nope", &[], None, later())
            .ok()
            .unwrap();
        let shown = show(&reply, "GET", "/api/nope", None, &[], None, &none());
        assert!(
            shown.starts_with("GET /api/nope → 404 Not Found, as a visitor\nrequest_id: req_2"),
            "{shown}"
        );
        assert!(shown.contains("HTTP0003"), "{shown}");
    }

    #[test]
    fn a_stream_is_not_followed_and_binary_is_not_shown() {
        let (address, _) = serve(b"HTTP/1.0 200 OK\r\ncontent-type: text/event-stream\r\n\r\n");
        let reply = send(address, "GET", "/api/live", &[], None, later())
            .ok()
            .unwrap();
        assert!(reply.streaming);
        assert!(
            show(&reply, "GET", "/api/live", None, &[], None, &none())
                .contains("a stream of events")
        );
        let (address, _) =
            serve(b"HTTP/1.0 200 OK\r\ncontent-type: image/png\r\n\r\n\x89PNG\xff\xfe");
        let reply = send(address, "GET", "/api/logo", &[], None, later())
            .ok()
            .unwrap();
        let shown = show(&reply, "GET", "/api/logo", None, &[], None, &none());
        assert!(shown.ends_with("(binary, 6 bytes, image/png)"), "{shown}");
        assert_eq!(
            get(&data(&reply, "GET", "/", None, &[], None, &none()), "body"),
            Some(&Value::Null)
        );
    }

    #[test]
    fn a_long_body_is_cut_and_said() {
        let long = format!("HTTP/1.0 200 OK\r\n\r\n{}", "a".repeat(MAX_SHOWN + 3));
        let (address, _) = serve(Box::leak(long.into_bytes().into_boxed_slice()));
        let reply = send(address, "GET", "/", &[], None, later()).ok().unwrap();
        assert!(
            show(&reply, "GET", "/", None, &[], None, &none()).ends_with("\n… 3 more characters")
        );
    }

    #[test]
    fn no_answer_in_time_or_a_closed_connection_is_a_fault() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        // Accepts and says nothing.
        let silent = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            std::thread::sleep(Duration::from_millis(600));
            drop(stream);
        });
        let short = Instant::now() + Duration::from_millis(200);
        assert!(matches!(
            send(address, "GET", "/", &[], None, short),
            Err(Fault::TimedOut)
        ));
        silent.join().unwrap();
        let (address, _) = serve(b"");
        assert!(matches!(
            send(address, "GET", "/", &[], None, later()),
            Err(Fault::Closed(_))
        ));
    }

    fn answer(status: &str) -> Reply {
        let raw = format!("HTTP/1.0 {status}\r\nx-request-id: req_9\r\n\r\n");
        let mut reply = head_of(raw.trim_end().as_bytes()).unwrap();
        reply.body = Vec::new();
        reply
    }

    fn captured() -> Queued {
        Queued {
            to: "ann@example.com".into(),
            mail: json::parse(
                br#"{"kind":"mail","to":"ann@example.com","from":"app@localhost","subject":"Confirm","text":"Go to https://app.test/confirm?t=1","html":null}"#,
            )
            .ok(),
        }
    }

    #[test]
    fn the_mails_of_a_call_are_shown_after_the_body_and_in_the_data() {
        let waiting = Queued {
            to: "bob@example.com".into(),
            mail: None,
        };
        let mails = Mails {
            queued: vec![captured(), waiting],
            failed: false,
            settle: Duration::from_secs(2),
        };
        let reply = answer("204 No Content");
        let shown = show(&reply, "POST", "/api/auth/sign-up", None, &[], None, &mails);
        assert!(
            shown.contains("\n\n(no body)\n\nMails of this call:\n\nTo: ann@example.com"),
            "{shown}"
        );
        assert!(
            shown.contains("Links:\n  https://app.test/confirm?t=1"),
            "{shown}"
        );
        assert!(
            shown.contains("To: bob@example.com\nqueued, not captured yet"),
            "{shown}"
        );
        let data = data(&reply, "POST", "/x", None, &[], None, &mails);
        let Some(Value::Array(list)) = get(&data, "mails") else {
            panic!("{data:?}")
        };
        assert_eq!(text(&list[0], "state"), Some("captured"));
        assert_eq!(text(&list[0], "subject"), Some("Confirm"));
        assert_eq!(
            get(&list[0], "links"),
            Some(&Value::Array(vec![Value::Text(
                "https://app.test/confirm?t=1".into()
            )]))
        );
        assert_eq!(text(&list[1], "state"), Some("queued"));
        // No mail queued: nothing is said, and the data holds an empty list.
        let empty = data_of_none();
        assert_eq!(get(&empty, "mails"), Some(&Value::Array(Vec::new())));
        assert!(!show(&reply, "GET", "/", None, &[], None, &none()).contains("Mails of"));
    }

    fn data_of_none() -> Value {
        data(&answer("200 OK"), "GET", "/", None, &[], None, &none())
    }

    #[test]
    fn a_mail_of_a_failed_request_is_said_not_sent() {
        let mails = Mails {
            queued: vec![Queued {
                to: "ann@example.com".into(),
                mail: None,
            }],
            failed: true,
            settle: Duration::from_secs(2),
        };
        let shown = show(&answer("500 Error"), "POST", "/", None, &[], None, &mails);
        assert!(
            shown.ends_with("To: ann@example.com\nqueued, not sent: the request failed"),
            "{shown}"
        );
    }

    #[test]
    fn a_session_without_cookies_is_nobody() {
        let mut jar = Jar {
            user: Some("ann".into()),
            cookies: vec![("balise_session".into(), "abc".into())],
        };
        assert_eq!(signed_in(&jar).as_deref(), Some("ann"));
        // A file the app left with a user and no cookie: expired by a sign-out.
        jar.cookies.clear();
        assert_eq!(signed_in(&jar), None);
    }
}
