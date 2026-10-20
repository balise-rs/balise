//! The compiler's diagnostics that Balise recognizes, rewritten with a Balise code and a fix
//! that says what to write.

use std::path::Path;

use balise_core::error_codes::{CMP0021, CMP0022, CMP0023, CMP0024, CMP0025, CMP0026, CMP0037};
use balise_core::json::Value;

use super::diagnostic::{Diagnostic, Severity, array, is_local, message_children, text};
use crate::traps::{self, Kind, Trap};

/// Rewrites `diagnostic`, read from `message`, when Balise knows better.
pub fn rustc(root: &Path, message: &Value, diagnostic: &mut Diagnostic) {
    if diagnostic.code.starts_with("CMP") {
        // A parameter or a return type from another framework, its crate a dependency: what
        // to write instead says more than the list of what Balise accepts.
        if matches!(diagnostic.code.as_str(), "CMP0006" | "CMP0007")
            && let Some(ty) = quoted(&diagnostic.message)
            && let Some(trap) = traps::find(type_name(ty), Kind::Type)
        {
            diagnostic.fix = Some(trap.instead.to_string());
        }
        return;
    }
    if diagnostic.code == "E0560" && new_row(diagnostic) {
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
    if let Some((written, trap)) = trap(diagnostic, name) {
        diagnostic.recode(
            CMP0021,
            &[("name", &written), ("origin", trap.origin)],
            &[("instead", trap.instead)],
        );
    }
}

/// The trap the diagnostic falls in, with the name as the code wrote it.
fn trap(diagnostic: &Diagnostic, name: &str) -> Option<(String, &'static Trap)> {
    if let Some(kind) = Kind::of(&diagnostic.message) {
        let trap = traps::find(name, kind)?;
        return Some((kind.written(trap.name), trap));
    }
    // A parameter Balise gives unwrapped, read as Axum's: `Path(id): Path<u32>` matches a
    // struct whose field is private (E0532), `id.0` reads a field of a number (E0610).
    let (before, underlined, after) = underlined(diagnostic)?;
    let unwrapped = traps::find("0", Kind::Field)?;
    match diagnostic.code.as_str() {
        "E0532"
            if ["Path", "Query", "Body"].contains(&underlined.as_str())
                && after.starts_with('(') =>
        {
            Some((format!("{underlined}(…)"), unwrapped))
        }
        "E0610" if underlined == "0" && before.ends_with('.') => {
            Some((".0".to_string(), unwrapped))
        }
        _ => None,
    }
}

/// E0560 on the struct of a new row, `NewOrder`: the field has a default, or Balise fills
/// it in. Whether the diagnostic was rewritten.
fn new_row(diagnostic: &mut Diagnostic) -> bool {
    // `struct `NewOrder` has no field named `status``
    let mut names = diagnostic.message.split('`').skip(1).step_by(2);
    let (Some(new), Some(field)) = (names.next(), names.next()) else {
        return false;
    };
    let new = last_segment(new);
    let is_new_row = new
        .strip_prefix("New")
        .is_some_and(|model| model.starts_with(|c: char| c.is_ascii_uppercase()));
    if !is_new_row {
        return false;
    }
    let (new, field) = (new.to_string(), field.to_string());
    let (why, fix) = match field.as_str() {
        "id" | "created_at" | "updated_at" => (
            "Balise fills it in".to_string(),
            format!(
                "Remove `{field}`: a new row gets its id and its timestamps when it is created."
            ),
        ),
        _ => (
            "it has a default".to_string(),
            format!("Set it after the struct: `{new} {{ … }}.with_{field}(value)`."),
        ),
    };
    diagnostic.recode(
        CMP0037,
        &[("new", &new), ("field", &field), ("why", &why)],
        &[("fix", &fix)],
    );
    true
}

/// The first line the diagnostic underlines: before, underlined, after.
fn underlined(diagnostic: &Diagnostic) -> Option<(String, String, String)> {
    let line = diagnostic.snippet.first()?;
    let chars: Vec<char> = line.text.chars().collect();
    let start = line.start.saturating_sub(1).min(chars.len());
    let end = line.end.saturating_sub(1).clamp(start, chars.len());
    let text = |range: std::ops::Range<usize>| chars[range].iter().collect::<String>();
    Some((text(0..start), text(start..end), text(end..chars.len())))
}

/// The type's own name: `axum::Json<u32>` is `Json`.
fn type_name(ty: &str) -> &str {
    let ty = ty.split('<').next().unwrap_or(ty);
    last_segment(ty.trim_start_matches('&').trim())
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
