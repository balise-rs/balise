//! The compiler's diagnostics that Balise recognizes, rewritten with a Balise code and a fix
//! that says what to write.

use std::path::Path;

use balise_core::error_codes::{
    CMP0021, CMP0022, CMP0023, CMP0024, CMP0025, CMP0026, CMP0037, CMP0041,
};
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
    if matches!(diagnostic.code.as_str(), "E0026" | "E0560" | "E0609") && renamed(root, diagnostic)
    {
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
        // A name Balise has too, `Json`, is not found because it is not imported: the
        // compiler's own suggestion stands.
        if kind == Kind::Type && crate::api::exists(last_segment(name)) {
            return None;
        }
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

/// A field a model no longer has, renamed by a migration: `no field `size` on type `Order``
/// (E0609), `struct `NewOrder` has no field named `size`` (E0560), and the same in a pattern
/// (E0026). Whether the diagnostic was rewritten.
fn renamed(root: &Path, diagnostic: &mut Diagnostic) -> bool {
    let names: Vec<String> = diagnostic
        .message
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect();
    let (ty, field) = match (diagnostic.code.as_str(), names.as_slice()) {
        ("E0609", [field, ty, ..]) => (ty.as_str(), field.as_str()),
        (_, [ty, field, ..]) => (ty.as_str(), field.as_str()),
        _ => return false,
    };
    let Some(model) = model_of(ty) else {
        return false;
    };
    let Some((new, migration)) = rename_of(&renames(root), &model, field) else {
        return false;
    };
    diagnostic.recode(
        CMP0041,
        &[
            ("model", &model),
            ("field", field),
            ("new", &new),
            ("migration", &migration),
        ],
        &[("new", &new)],
    );
    true
}

/// The model of a type the derive writes for it: `Order` for `&OrderColumns`, `NewOrder`,
/// `OrderInsert` or `OrderRelations`.
fn model_of(ty: &str) -> Option<String> {
    let ty = ty.trim_start_matches('&').trim_start_matches("mut ").trim();
    let ty = last_segment(ty.split('<').next().unwrap_or(ty));
    let ty = ty
        .strip_prefix("New")
        .filter(|rest| rest.starts_with(|c: char| c.is_ascii_uppercase()))
        .unwrap_or(ty);
    let ty = ["Columns", "Relations", "Insert"]
        .iter()
        .find_map(|suffix| ty.strip_suffix(suffix).filter(|rest| !rest.is_empty()))
        .unwrap_or(ty);
    ty.starts_with(|c: char| c.is_ascii_uppercase())
        .then(|| ty.to_string())
}

/// A rename of a column recorded by a migration: its table, the old column, the new one, and
/// the migration, `migration 0007_rename_orders_size` or `the draft migration`.
struct Rename {
    table: String,
    from: String,
    to: String,
    migration: String,
}

/// The renames of columns the project's migrations record, oldest first, the draft last.
fn renames(root: &Path) -> Vec<Rename> {
    let dir = root.join(crate::migrations::DIR);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.'))
        .collect();
    // The draft comes after the frozen migrations.
    names.sort_by_key(|name| (name == crate::migrations::DRAFT, name.clone()));
    let mut found = Vec::new();
    for name in names {
        let Ok(text) = std::fs::read_to_string(dir.join(&name).join("up.sql")) else {
            continue;
        };
        let migration = match name == crate::migrations::DRAFT {
            true => "the draft migration".to_string(),
            false => format!("migration {name}"),
        };
        for decision in balise_orm::migration::parse(&text).decisions {
            if let balise_orm::diff::Decision::Rename { from, to } = decision
                && let Some((table, column)) = from.split_once('.')
            {
                found.push(Rename {
                    table: table.to_string(),
                    from: column.to_string(),
                    to,
                    migration: migration.clone(),
                });
            }
        }
    }
    found
}

/// The field `field` of `model` is named now, and the migration that renamed it: the rename
/// of its column, `size` or `shop_id` for `shop`, in the model's table; in any table when
/// only one has it.
fn rename_of(renames: &[Rename], model: &str, field: &str) -> Option<(String, String)> {
    let reference = format!("{field}_id");
    let of_field = |rename: &&Rename| rename.from == field || rename.from == reference;
    let table = table_of(model);
    let candidates: Vec<&Rename> = renames.iter().filter(of_field).collect();
    let first = match candidates.iter().find(|r| r.table == table) {
        Some(found) => *found,
        None if candidates.len() == 1 => candidates[0],
        None => return None,
    };
    // Renamed again since: the last name.
    let mut column = first.to.clone();
    while let Some(next) = renames
        .iter()
        .find(|r| r.table == first.table && r.from == column && r.to != first.from)
    {
        column = next.to.clone();
    }
    let new = match first.from == reference {
        true => column.strip_suffix("_id").unwrap_or(&column).to_string(),
        false => column,
    };
    Some((new, first.migration.clone()))
}

/// The table `#[derive(Model)]` names after a model: `order_lines` for `OrderLine`.
fn table_of(model: &str) -> String {
    let mut snake = String::new();
    for (i, c) in model.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                snake.push('_');
            }
            snake.push(c.to_ascii_lowercase());
        } else {
            snake.push(c);
        }
    }
    let vowel_y = snake.len() > 1 && snake[..snake.len() - 1].ends_with(['a', 'e', 'i', 'o', 'u']);
    if snake.ends_with('y') && !vowel_y {
        format!("{}ies", &snake[..snake.len() - 1])
    } else if ["s", "x", "z", "ch", "sh"]
        .iter()
        .any(|end| snake.ends_with(end))
    {
        format!("{snake}es")
    } else {
        format!("{snake}s")
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn rename(table: &str, from: &str, to: &str, migration: &str) -> Rename {
        Rename {
            table: table.into(),
            from: from.into(),
            to: to.into(),
            migration: migration.into(),
        }
    }

    #[test]
    fn a_name_balise_has_is_never_a_trap_when_it_is_not_imported() {
        let not_found = |name: &str| {
            let mut diagnostic = Diagnostic::coded(Severity::Error, CMP0021, &[], &[]);
            diagnostic.code = "E0412".into();
            diagnostic.message = format!("cannot find type `{name}` in this scope");
            trap(&diagnostic, name).map(|(written, _)| written)
        };
        assert_eq!(not_found("Json"), None);
        assert_eq!(not_found("Router").as_deref(), Some("Router"));
    }

    #[test]
    fn a_renamed_field_is_found_from_the_types_of_its_model() {
        assert_eq!(model_of("&OrderColumns").as_deref(), Some("Order"));
        assert_eq!(model_of("NewOrderLine").as_deref(), Some("OrderLine"));
        assert_eq!(model_of("app::orders::Order").as_deref(), Some("Order"));
        assert_eq!(model_of("u32"), None);
        assert_eq!(table_of("OrderLine"), "order_lines");
        assert_eq!(table_of("Category"), "categories");

        let renames = [
            rename("orders", "size", "height", "migration 0002_rename"),
            rename("orders", "shop_id", "store_id", "the draft migration"),
            rename("lines", "height", "depth", "migration 0003_other"),
            rename("orders", "height", "tall", "the draft migration"),
        ];
        assert_eq!(
            rename_of(&renames, "Order", "size"),
            Some(("tall".into(), "migration 0002_rename".into()))
        );
        assert_eq!(
            rename_of(&renames, "Order", "shop"),
            Some(("store".into(), "the draft migration".into()))
        );
        assert_eq!(rename_of(&renames, "Order", "colour"), None);
    }
}
