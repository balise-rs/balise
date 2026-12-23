//! The JavaScript dialogs of the page `balise page` renders (`alert`, `confirm`, `prompt`,
//! `beforeunload`): each blocks the page's script until the browser is told what to answer,
//! over its protocol, and each is kept for the report.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use balise_core::json::Value;

use crate::commands::page::{grouped, repeated};
use crate::dev::cdp::{Cdp, CdpError};
use crate::value::{get, text};

/// What `--dialog` says of one dialog.
#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    /// `accept`, or `accept=<text>` with what a prompt is typed.
    Accept(Option<String>),
    Dismiss,
}

impl Answer {
    pub fn parse(value: &str) -> Option<Answer> {
        match value {
            "accept" => Some(Answer::Accept(None)),
            "dismiss" => Some(Answer::Dismiss),
            _ => value
                .strip_prefix("accept=")
                .map(|typed| Answer::Accept(Some(typed.to_string()))),
        }
    }
}

/// The dialogs of one rendering.
pub struct Dialogs {
    /// The answers not used yet, the next one first.
    answers: VecDeque<Answer>,
    /// The page is acted on.
    acting: bool,
    /// The dialogs opened, in order: `kind`, `message`, `accepted`, `answered`, and the `text`
    /// an accepted prompt was given.
    pub seen: Vec<Value>,
}

impl Dialogs {
    pub fn new(answers: VecDeque<Answer>, acting: bool) -> Dialogs {
        Dialogs {
            answers,
            acting,
            seen: Vec::new(),
        }
    }

    /// How many answers no dialog used.
    pub fn unused(&self) -> usize {
        self.answers.len()
    }

    /// Answers what the page opens, until nothing comes for `wait`, or `deadline` passes: a
    /// page can open dialogs without end.
    pub fn answer(
        &mut self,
        cdp: &mut Cdp,
        wait: Duration,
        deadline: Instant,
    ) -> Result<(), CdpError> {
        while let Some(event) = cdp.next_event(wait)? {
            match text(&event, "method") {
                Some("Page.javascriptDialogOpening") => {
                    if let Some(params) = get(&event, "params") {
                        self.close(cdp, params)?;
                    }
                }
                // The browser asks `beforeunload` only of a page a person has used, which the
                // page's own `click()` does not make it: each document acted on is said to be.
                // Not waited for: a dialog the page opens now would hold the answer back.
                Some("Page.loadEventFired") if self.acting => {
                    cdp.send(
                        "Runtime.evaluate",
                        Value::Object(vec![
                            ("expression".into(), Value::Text("0".into())),
                            ("userGesture".into(), Value::Bool(true)),
                        ]),
                    )?;
                }
                _ => {}
            }
            if Instant::now() >= deadline {
                break;
            }
        }
        Ok(())
    }

    /// Closes the dialog `opening` describes, with the next answer when it asks for one.
    fn close(&mut self, cdp: &mut Cdp, opening: &Value) -> Result<(), CdpError> {
        let kind = text(opening, "type").unwrap_or("alert");
        // An alert has nothing to choose: it takes no answer from a dialog that has.
        let answer = match kind {
            "alert" => None,
            _ => self.answers.pop_front(),
        };
        let answered = answer.is_some();
        let accepted = kind == "alert" || matches!(answer, Some(Answer::Accept(_)));
        let typed = match (kind, answer) {
            ("prompt", Some(Answer::Accept(typed))) => Some(typed.unwrap_or_else(|| {
                text(opening, "defaultPrompt")
                    .unwrap_or_default()
                    .to_string()
            })),
            _ => None,
        };
        let mut params = vec![("accept".to_string(), Value::Bool(accepted))];
        let mut seen = vec![
            ("kind".to_string(), Value::Text(kind.to_string())),
            (
                "message".to_string(),
                Value::Text(text(opening, "message").unwrap_or_default().to_string()),
            ),
            ("accepted".to_string(), Value::Bool(accepted)),
            ("answered".to_string(), Value::Bool(answered)),
        ];
        if let Some(typed) = typed {
            params.push(("promptText".into(), Value::Text(typed.clone())));
            seen.push(("text".into(), Value::Text(typed)));
        }
        self.seen.push(Value::Object(seen));
        cdp.call("Page.handleJavaScriptDialog", Value::Object(params))?;
        Ok(())
    }
}

/// The note of answers that were given for nothing.
pub fn unused_note(count: usize) -> String {
    let answers = match count {
        1 => "answer was",
        _ => "answers were",
    };
    format!("{count} `--dialog` {answers} not used: no `confirm`, `prompt` or `beforeunload` asked")
}

/// The `Dialogs (n):` section of the report.
pub fn block(seen: &[Value]) -> String {
    let mut out = format!("Dialogs ({}):", seen.len());
    for (line, _, times) in grouped(seen.iter().map(|dialog| (line(dialog), None))) {
        let _ = write!(out, "\n  {line}{}", repeated(times));
    }
    out
}

/// `confirm "Delete this property?" → accepted`.
fn line(dialog: &Value) -> String {
    let kind = text(dialog, "kind").unwrap_or_default();
    let message = text(dialog, "message").unwrap_or_default();
    let mut out = kind.to_string();
    // The browser gives a `beforeunload` no message.
    if kind != "beforeunload" || !message.is_empty() {
        let _ = write!(out, " \"{}\"", one_line(message));
    }
    let is = |key: &str| get(dialog, key) == Some(&Value::Bool(true));
    let outcome = match (kind, is("accepted")) {
        ("alert", _) => "closed",
        (_, true) => "accepted",
        (_, false) => "dismissed",
    };
    let _ = write!(out, " → {outcome}");
    if let Some(typed) = text(dialog, "text") {
        let _ = write!(out, " with \"{}\"", one_line(typed));
    }
    if kind != "alert" && !is("answered") {
        out.push_str(match kind {
            "prompt" => " (nothing answered it: `--dialog \"accept=<text>\"` answers it)",
            _ => " (nothing answered it: `--dialog accept` accepts it)",
        });
    }
    out
}

fn one_line(text: &str) -> String {
    text.replace('\r', "").replace('\n', "\\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dev::cdp::tests::{browser, read_sent, server_frame};
    use balise_core::json;
    use std::io::{Read, Write};
    use std::net::TcpStream;

    fn parsed(json: &str) -> Value {
        json::parse(json.as_bytes()).unwrap()
    }

    fn send(stream: &mut TcpStream, message: &str) {
        stream
            .write_all(&server_frame(true, 1, message.as_bytes()))
            .unwrap();
    }

    fn opening(kind: &str, message: &str) -> String {
        format!(
            r#"{{"method":"Page.javascriptDialogOpening","params":{{"type":"{kind}","message":"{message}","defaultPrompt":"old"}}}}"#
        )
    }

    /// Answers the next command, which it gives.
    fn answered(stream: &mut TcpStream) -> Value {
        let command = read_sent(stream);
        let mut id = String::new();
        json::write_value(&mut id, get(&command, "id").unwrap());
        send(stream, &format!(r#"{{"id":{id},"result":{{}}}}"#));
        command
    }

    #[test]
    fn each_dialog_takes_the_next_answer_and_an_alert_none() {
        let dialogs = [
            ("alert", "Saved", r#"{"accept":true}"#),
            ("confirm", "one", r#"{"accept":false}"#),
            ("confirm", "two", r#"{"accept":true}"#),
            ("prompt", "kept", r#"{"accept":true,"promptText":"old"}"#),
            ("prompt", "typed", r#"{"accept":true,"promptText":"Villa"}"#),
            ("prompt", "no", r#"{"accept":false}"#),
            ("beforeunload", "", r#"{"accept":true}"#),
            ("confirm", "left", r#"{"accept":false}"#),
        ];
        let address = browser(move |mut stream| {
            // The second comes before the answer of the first: it is not lost.
            send(&mut stream, &opening(dialogs[0].0, dialogs[0].1));
            for (i, (_, _, expected)) in dialogs.iter().enumerate() {
                if let Some((kind, message, _)) = dialogs.get(i + 1) {
                    send(&mut stream, &opening(kind, message));
                }
                let command = answered(&mut stream);
                assert_eq!(
                    text(&command, "method"),
                    Some("Page.handleJavaScriptDialog")
                );
                assert_eq!(get(&command, "params"), Some(&parsed(expected)), "{i}");
            }
            let _ = stream.read(&mut [0u8; 1]);
        });
        let mut cdp = Cdp::connect(&address, "/devtools/page/T1", Duration::from_secs(5)).unwrap();
        let answers = [
            "dismiss",
            "accept",
            "accept",
            "accept=Villa",
            "dismiss",
            "accept",
        ];
        let answers = answers.iter().map(|a| Answer::parse(a).unwrap()).collect();
        let mut seen = Dialogs::new(answers, false);
        let deadline = Instant::now() + Duration::from_secs(5);
        seen.answer(&mut cdp, Duration::from_millis(200), deadline)
            .unwrap();
        assert_eq!(seen.unused(), 0);
        assert_eq!(
            block(&seen.seen),
            "Dialogs (8):\n  alert \"Saved\" → closed\n  confirm \"one\" → dismissed\n  confirm \"two\" → accepted\n  prompt \"kept\" → accepted with \"old\"\n  prompt \"typed\" → accepted with \"Villa\"\n  prompt \"no\" → dismissed\n  beforeunload → accepted\n  confirm \"left\" → dismissed (nothing answered it: `--dialog accept` accepts it)"
        );
    }

    #[test]
    fn a_document_acted_on_is_said_to_be_used_by_a_person() {
        let address = browser(|mut stream| {
            send(&mut stream, r#"{"method":"Page.loadEventFired"}"#);
            let command = read_sent(&mut stream);
            assert_eq!(text(&command, "method"), Some("Runtime.evaluate"));
            let params = get(&command, "params").unwrap();
            assert_eq!(get(params, "userGesture"), Some(&Value::Bool(true)));
            let _ = stream.read(&mut [0u8; 1]);
        });
        let mut cdp = Cdp::connect(&address, "/devtools/page/T1", Duration::from_secs(5)).unwrap();
        let mut dialogs = Dialogs::new(VecDeque::new(), true);
        let deadline = Instant::now() + Duration::from_secs(5);
        dialogs
            .answer(&mut cdp, Duration::from_millis(200), deadline)
            .unwrap();
    }

    #[test]
    fn what_nothing_answered_says_how_to_answer_and_comes_once() {
        let unanswered = |kind: &str, message: &str| {
            parsed(&format!(
                r#"{{"kind":"{kind}","message":"{message}","accepted":false,"answered":false}}"#
            ))
        };
        assert_eq!(
            block(&[
                unanswered("prompt", "Name?\\nNow"),
                unanswered("beforeunload", ""),
                unanswered("beforeunload", ""),
            ]),
            "Dialogs (3):\n  prompt \"Name?\\nNow\" → dismissed (nothing answered it: `--dialog \"accept=<text>\"` answers it)\n  beforeunload → dismissed (nothing answered it: `--dialog accept` accepts it) ×2"
        );
        assert!(unused_note(1).starts_with("1 `--dialog` answer was not used"));
        assert!(unused_note(2).starts_with("2 `--dialog` answers were not used"));
    }
}
