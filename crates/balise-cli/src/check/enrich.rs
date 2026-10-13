//! The compiler's diagnostics that Balise recognizes, rewritten with a Balise code and a fix
//! that says what to write.

use std::path::Path;

use balise_core::error_codes::{CMP0021, CMP0022, CMP0023, CMP0024, CMP0025, CMP0026};
use balise_core::json::Value;

use super::diagnostic::{Diagnostic, Severity, array, is_local, message_children, text};

/// Rewrites `diagnostic`, read from `message`, when Balise knows better.
pub fn rustc(root: &Path, message: &Value, diagnostic: &mut Diagnostic) {
    if diagnostic.code.starts_with("CMP") {
        return;
    }
    let first_name = quoted(&diagnostic.message).map(str::to_string);
    let name = first_name.as_deref().unwrap_or_default();
    match diagnostic.code.as_str() {
        "clippy::disallowed_types" => {
            let what = format!("`{}`", last_segment(name));
            diagnostic.recode(CMP0024, &[("what", &what)], &[]);
            diagnostic.severity = Severity::Error;
            return;
        }
        "clippy::disallowed_macros" => {
            diagnostic.recode(CMP0025, &[("name", last_segment(name))], &[]);
            diagnostic.severity = Severity::Error;
            return;
        }
        "clippy::disallowed_methods" => {
            diagnostic.recode(CMP0026, &[("name", name)], &[]);
            diagnostic.severity = Severity::Error;
            return;
        }
        "E0603" | "E0616" => {
            private(message, diagnostic, name);
            return;
        }
        _ => {}
    }
    if diagnostic.message == "future cannot be sent between threads safely" {
        not_send(root, message, diagnostic);
        return;
    }
    let unknown = ["cannot find", "unresolved import", "failed to resolve"]
        .iter()
        .any(|start| diagnostic.message.starts_with(start));
    if unknown && let Some((trap, origin, instead)) = crate::traps::find(name) {
        diagnostic.recode(
            CMP0021,
            &[("name", trap), ("origin", origin)],
            &[("instead", instead)],
        );
    }
}

/// E0603 (`function `secret` is private`) and E0616 (`field `x` of struct `Y` is private`):
/// where to add `pub`.
fn private(message: &Value, diagnostic: &mut Diagnostic, name: &str) {
    let defined = message_children(message).iter().find_map(|child| {
        let note = text(child, "message")?;
        if !note.ends_with("is defined here") {
            return None;
        }
        let span = array(child, "spans").iter().find(|span| is_local(span))?;
        let file = text(span, "file_name")?;
        let line = super::diagnostic::number(span, "line_start");
        Some(format!(" ({file}:{line})"))
    });
    diagnostic.recode(
        CMP0023,
        &[("name", name)],
        &[
            ("name", name),
            ("at", defined.as_deref().unwrap_or_default()),
        ],
    );
}

/// "future cannot be sent between threads safely": the variable kept across an `.await`,
/// reported where it is declared, where the fix starts.
fn not_send(root: &Path, message: &Value, diagnostic: &mut Diagnostic) {
    let spans: Vec<&Value> = message_children(message)
        .iter()
        .flat_map(|child| array(child, "spans"))
        .filter(|span| is_local(span))
        .collect();
    let label = |span: &&Value| text(span, "label").unwrap_or_default().to_string();
    let Some(held) = spans
        .iter()
        .find(|span| label(span).contains("which is not `Send`"))
    else {
        return;
    };
    let Some(awaited) = spans
        .iter()
        .find(|span| label(span).starts_with("await occurs here"))
    else {
        return;
    };
    let held_label = label(held);
    let ty = quoted(&held_label).unwrap_or("?");
    let await_label = label(awaited);
    let variable = quoted(&await_label).unwrap_or("this value");
    let await_line = super::diagnostic::number(awaited, "line_start").to_string();
    diagnostic.recode(
        CMP0022,
        &[("variable", variable), ("type", ty)],
        &[("variable", variable), ("await_line", &await_line)],
    );
    diagnostic.locate(root, held);
    diagnostic.label = Some(format!("kept until the `.await` on line {await_line}"));
}

/// The first name between backticks.
fn quoted(text: &str) -> Option<&str> {
    let (_, rest) = text.split_once('`')?;
    rest.split_once('`').map(|(name, _)| name)
}

fn last_segment(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}
