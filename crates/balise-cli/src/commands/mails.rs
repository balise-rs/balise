//! `balise mails`: the mails the app sent in dev, captured in the dev journal instead of
//! sent. Works whether the app runs or not: an agent reads the last mail and follows its
//! link, a whole sign-up or password reset tested on its own.

use std::path::Path;
use std::time::{Duration, Instant};

use balise_core::error_codes::CLI0004;
use balise_core::json::{Number, Value};

use crate::args::{Opt, Parsed};
use crate::journal;
use crate::value::text;
use crate::{Command, Context, Failure, Report, project};

pub const COMMAND: Command = Command {
    name: "mails",
    summary: "Show the last mails the app sent in dev, captured and never sent, with their links.",
    arguments: "",
    options: &[
        Opt::value("--to", "address", &[], "only the mails to this address"),
        Opt::value(
            "--limit",
            "count",
            &[],
            "the number of mails shown, the last ones (default: 5)",
        ),
    ],
    for_agents: true,
    tool: Some(&[]),
    exclusive: &[],
    writes: false,
    run,
};

const LIMIT: usize = 5;

/// `call.settle` when the configuration cannot be read.
const DEFAULT_SETTLE: Duration = Duration::from_secs(2);

/// How often the journal is read while a queued mail is awaited.
const POLL: Duration = Duration::from_millis(25);

/// A mail a request queued, as the journal says: whether it was captured since.
pub struct Queued {
    pub to: String,
    /// The `mail` record, once captured.
    pub mail: Option<Value>,
}

/// Which queued mails a wait is about.
pub enum Awaiting<'a> {
    /// Those of this request.
    Request(&'a str),
    /// Those queued less than the settle time ago, whoever's request.
    Recent,
}

/// The mails queued as `which` says, waiting until each is captured or `settle` is over: no
/// queued mail, no wait. A mail queued by a request that failed is never captured, so the
/// caller does not wait for those (`settle` zero reads once).
pub fn awaited(root: &Path, which: Awaiting, settle: Duration) -> Vec<Queued> {
    let started = Instant::now();
    loop {
        let records = journal::read(root).unwrap_or_default();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let queued: Vec<Queued> = records
            .iter()
            .filter(|record| record.kind() == "mail_queued")
            .filter(|record| match which {
                Awaiting::Request(id) => text(&record.value, "request_id") == Some(id),
                Awaiting::Recent => now.saturating_sub(record.ms()) <= settle.as_millis() as u64,
            })
            .map(|record| Queued {
                to: text(&record.value, "to").unwrap_or_default().to_string(),
                mail: text(&record.value, "message_id").and_then(|id| {
                    records
                        .iter()
                        .find(|r| r.kind() == "mail" && text(&r.value, "message_id") == Some(id))
                        .map(|r| r.value.clone())
                }),
            })
            .collect();
        if queued.iter().all(|q| q.mail.is_some()) || started.elapsed() >= settle {
            return queued;
        }
        std::thread::sleep(POLL);
    }
}

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let root = project::require(&context.cwd, "mails")?;
    let limit = match parsed.value("--limit") {
        Some(given) => given
            .parse::<usize>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| {
                Failure::usage(
                    CLI0004,
                    &[
                        ("value", given),
                        ("option", "--limit"),
                        ("expected", "a whole number from 1"),
                    ],
                    &[],
                )
            })?,
        None => LIMIT,
    };
    let to = parsed.value("--to");
    // A mail queued a moment ago is captured within ms: wait for it, never say "none" first.
    let variables: Vec<(String, String)> = std::env::vars().collect();
    let settle = project::loaded(&root, &variables).map_or(DEFAULT_SETTLE, |c| c.call_settle);
    if !settle.is_zero() {
        awaited(&root, Awaiting::Recent, settle);
    }
    let records = journal::read(&root).unwrap_or_default();
    let mails: Vec<&Value> = records
        .iter()
        .filter(|record| record.kind() == "mail")
        .map(|record| &record.value)
        .filter(|mail| {
            to.is_none_or(|to| text(mail, "to").is_some_and(|t| t.eq_ignore_ascii_case(to)))
        })
        .collect();
    if mails.is_empty() {
        let text = match to {
            Some(to) => format!("No mail to {to} yet."),
            None => {
                "No mail yet: in dev, the mails the app sends are captured here, never sent.".into()
            }
        };
        return Ok(crate::text(text));
    }
    let shown = &mails[mails.len().saturating_sub(limit)..];
    let mut out: Vec<String> = shown.iter().map(|mail| show(mail)).collect();
    out.push(match (mails.len(), shown.len()) {
        (total, count) if count < total => {
            format!("The last {count} of {total} mails, the latest last; `--limit {total}` shows them all.")
        }
        (total, _) => format!("{total} mail(s), the latest last; captured in dev, never sent."),
    });
    let data = shown
        .iter()
        .map(|mail| {
            let mut fields = match mail {
                Value::Object(fields) => fields.clone(),
                _ => Vec::new(),
            };
            fields.retain(|(key, _)| key != "kind");
            let links = links(mail);
            let pages = links
                .iter()
                .map(|link| page_of(link).map_or(Value::Null, Value::String))
                .collect();
            fields.push((
                "links".into(),
                Value::Array(links.into_iter().map(Value::String).collect()),
            ));
            fields.push(("page".into(), Value::Array(pages)));
            Value::Object(fields)
        })
        .collect();
    Ok(Report {
        text: out.join("\n\n"),
        data: Value::Object(vec![
            ("mails".into(), Value::Array(data)),
            (
                "total".into(),
                Value::Number(Number::Unsigned(mails.len() as u64)),
            ),
        ]),
        exit: 0,
    })
}

/// A mail as the terminal shows it: who it is to, its subject, its text, its links.
pub(super) fn show(mail: &Value) -> String {
    let field = |key| text(mail, key).unwrap_or_default();
    let mut out = format!(
        "To: {}\nFrom: {}\nSubject: {}\n\n{}",
        field("to"),
        field("from"),
        field("subject"),
        field("text").trim_end()
    );
    let links = links(mail);
    if !links.is_empty() {
        out.push_str("\n\nLinks:");
        for link in links {
            out.push_str("\n  ");
            out.push_str(&link);
            // A page of the app: opened and acted on by `balise page`, a mail's confirmation
            // pressed, its session kept with `--session`.
            if let Some(path) = page_of(&link) {
                out.push_str(&format!(
                    "\n    to open it: balise page '{}'",
                    path.replace('\'', "'\\''")
                ));
            }
        }
    }
    out
}

/// The path of a link that is a page of the app in dev, which listens on this machine: the
/// address `balise page` takes. A link to anywhere else has none.
pub(super) fn page_of(link: &str) -> Option<String> {
    let rest = link
        .strip_prefix("http://")
        .or_else(|| link.strip_prefix("https://"))?;
    let (host, path) = match rest.find(['/', '?', '#']) {
        Some(at) => rest.split_at(at),
        None => (rest, "/"),
    };
    let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
    if !matches!(name, "localhost" | "127.0.0.1" | "[::1]") {
        return None;
    }
    let path = match path.starts_with('/') {
        true => path.to_string(),
        false => format!("/{path}"),
    };
    // The fragment stays in the browser.
    Some(path.split('#').next().unwrap_or("/").to_string())
}

/// The links of a mail, in its text then its HTML, each once.
pub(super) fn links(mail: &Value) -> Vec<String> {
    let mut links: Vec<String> = Vec::new();
    for part in ["text", "html"].iter().filter_map(|key| text(mail, key)) {
        let mut rest = part;
        while let Some(at) = ["https://", "http://"]
            .iter()
            .filter_map(|scheme| rest.find(scheme))
            .min()
        {
            let link = &rest[at..];
            let end = link
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')'))
                .unwrap_or(link.len());
            let found = link[..end].trim_end_matches(['.', ',', ';']);
            if !links.iter().any(|l| l == found) {
                links.push(found.to_string());
            }
            rest = &link[end..];
        }
    }
    links
}

#[cfg(test)]
mod tests {
    use super::*;
    use balise_core::json;

    #[test]
    fn a_mail_shows_its_links_once() {
        let mail = json::parse(
            br#"{"kind":"mail","to":"ann@example.com","from":"app@localhost","subject":"Reset","text":"Go to https://app.test/reset?t=1.","html":"<a href=\"https://app.test/reset?t=1\">x</a>"}"#,
        )
        .unwrap();
        assert_eq!(links(&mail), ["https://app.test/reset?t=1"]);
        let shown = show(&mail);
        assert!(
            shown.starts_with("To: ann@example.com\nFrom: app@localhost\nSubject: Reset\n\nGo to"),
            "{shown}"
        );
        assert!(
            shown.ends_with("Links:\n  https://app.test/reset?t=1"),
            "{shown}"
        );
    }

    fn now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    }

    fn project(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("balise-mails-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(balise_core::journal::DIR)).unwrap();
        root
    }

    fn append(root: &Path, line: &str) {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(
                root.join(balise_core::journal::DIR)
                    .join(balise_core::journal::FILE),
            )
            .unwrap();
        writeln!(file, "{line}").unwrap();
    }

    fn queued(request: &str, id: &str, ms: u64) -> String {
        format!(
            r#"{{"kind":"mail_queued","ms":{ms},"request_id":"{request}","message_id":"{id}","to":"ann@example.com"}}"#
        )
    }

    fn captured(id: &str) -> String {
        format!(
            r#"{{"kind":"mail","ms":{},"message_id":"{id}","to":"ann@example.com","subject":"S","text":"t"}}"#,
            now()
        )
    }

    #[test]
    fn a_queued_mail_captured_late_is_waited_for() {
        let root = project("late");
        append(&root, &queued("req_1", "<m1>", now()));
        let writer = {
            let root = root.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                append(&root, &captured("<m1>"));
            })
        };
        let found = awaited(&root, Awaiting::Request("req_1"), Duration::from_secs(5));
        writer.join().unwrap();
        assert_eq!(found.len(), 1);
        assert!(found[0].mail.is_some());
    }

    #[test]
    fn no_mail_queued_means_no_wait() {
        let root = project("none");
        append(&root, &queued("req_other", "<m1>", now()));
        let started = Instant::now();
        let found = awaited(&root, Awaiting::Request("req_1"), Duration::from_secs(5));
        assert!(found.is_empty());
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn a_queued_mail_never_captured_is_given_up_at_the_settle_time() {
        let root = project("never");
        append(&root, &queued("req_1", "<m1>", now()));
        let started = Instant::now();
        let found = awaited(
            &root,
            Awaiting::Request("req_1"),
            Duration::from_millis(200),
        );
        assert!(started.elapsed() >= Duration::from_millis(200));
        assert_eq!(found.len(), 1);
        assert!(found[0].mail.is_none());
        // A settle of zero reads once and does not wait.
        let started = Instant::now();
        assert_eq!(
            awaited(&root, Awaiting::Request("req_1"), Duration::ZERO).len(),
            1
        );
        assert!(started.elapsed() < Duration::from_millis(100));
    }

    #[test]
    fn an_old_orphan_is_not_waited_for_by_balise_mails() {
        let root = project("orphan");
        // Queued by a request that failed, a minute ago.
        append(&root, &queued("req_1", "<m1>", now() - 60_000));
        let started = Instant::now();
        let found = awaited(&root, Awaiting::Recent, Duration::from_secs(5));
        assert!(found.is_empty());
        assert!(started.elapsed() < Duration::from_millis(500));
        // A fresh one is waited for.
        append(&root, &queued("req_2", "<m2>", now()));
        let started = Instant::now();
        awaited(&root, Awaiting::Recent, Duration::from_millis(200));
        assert!(started.elapsed() >= Duration::from_millis(150));
    }

    #[test]
    fn a_link_of_the_app_in_dev_says_how_to_open_it() {
        assert_eq!(
            page_of("http://localhost:3000/confirm-email?token=a%20b#x").as_deref(),
            Some("/confirm-email?token=a%20b")
        );
        assert_eq!(page_of("http://127.0.0.1:3000").as_deref(), Some("/"));
        assert_eq!(page_of("https://app.test/reset?t=1"), None);
        let mail = json::parse(
            br#"{"kind":"mail","to":"a@example.com","from":"x","subject":"Confirm","text":"http://localhost:3000/confirm-email?token=t1 and https://elsewhere.test/x"}"#,
        )
        .unwrap();
        let shown = show(&mail);
        assert!(
            shown.ends_with("Links:\n  http://localhost:3000/confirm-email?token=t1\n    to open it: balise page '/confirm-email?token=t1'\n  https://elsewhere.test/x"),
            "{shown}"
        );
    }
}
