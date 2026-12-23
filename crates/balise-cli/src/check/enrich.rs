//! The compiler's diagnostics that Balise recognizes, rewritten with a Balise code and a fix
//! that says what to write.

use std::path::Path;

use balise_core::error_codes::{
    CMP0021, CMP0022, CMP0023, CMP0024, CMP0025, CMP0026, CMP0037, CMP0041, CMP0065, CMP0067,
};
use balise_core::json::Value;
use syn::ext::IdentExt;

use super::diagnostic::{Diagnostic, Severity, array, is_local, message_children, text};
use super::source;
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
        } else if diagnostic.code == "CMP0065" {
            upsert_key(root, message, diagnostic);
        }
        return;
    }
    if matches!(diagnostic.code.as_str(), "E0026" | "E0560" | "E0609") && renamed(root, diagnostic)
    {
        return;
    }
    if diagnostic.code == "E0277" && borrowed_owner(diagnostic) {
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

/// E0277 on `owned_by(&owner)`: the reference is to the very `Owner` expected, so removing it
/// is the fix. Whether the diagnostic was rewritten.
fn borrowed_owner(diagnostic: &mut Diagnostic) -> bool {
    // "the trait bound `&balise::Owner<User>: std::convert::Into<balise::Owner<User>>` is not
    // satisfied", `Into` alone where the name is not ambiguous.
    let Some((given, expected)) = quoted(&diagnostic.message)
        .and_then(|bound| bound.split_once(": "))
        .and_then(|(given, bound)| {
            let (path, expected) = bound.strip_suffix('>')?.split_once('<')?;
            (last_segment(path) == "Into").then_some((given, expected))
        })
    else {
        return false;
    };
    let mut owned = given;
    while let Some(inner) = owned.strip_prefix('&') {
        owned = inner.strip_prefix("mut ").unwrap_or(inner);
    }
    let is_owner = expected
        .split_once('<')
        .is_some_and(|(path, _)| last_segment(path) == "Owner");
    if owned == given || owned != expected || !is_owner {
        return false;
    }
    diagnostic.recode(CMP0067, &[], &[]);
    diagnostic.label = Some("a reference to an `Owner`".to_string());
    true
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

/// The model of a type the derive writes for it: `Order` for `&OrderColumns`, `&OrderKeyColumns`,
/// `NewOrder`, `OrderInsert` or `OrderRelations`.
fn model_of(ty: &str) -> Option<String> {
    let ty = ty.trim_start_matches('&').trim_start_matches("mut ").trim();
    let ty = last_segment(ty.split('<').next().unwrap_or(ty));
    let ty = ty
        .strip_prefix("New")
        .filter(|rest| rest.starts_with(|c: char| c.is_ascii_uppercase()))
        .unwrap_or(ty);
    let ty = ["KeyColumns", "Columns", "Relations", "Insert"]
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

/// Enriches `CMP0065` with the exact field names (including the owner on an owned model)
/// and the `#[unique(…)]` or partial-key fix when the model and its `KeyColumn` indices can
/// be resolved unambiguously from the project's source.
fn upsert_key(root: &Path, message: &Value, diagnostic: &mut Diagnostic) {
    let Some(first) = quoted(&diagnostic.message) else {
        return;
    };
    let Some(model_path) = first.strip_suffix("::upsert") else {
        return;
    };
    let model = last_segment(model_path);
    let Some(indices) = key_column_indices(message, model) else {
        return;
    };
    let Some(info) = find_model(root, diagnostic.file.as_deref(), model) else {
        return;
    };
    let mut fields: Vec<String> = Vec::new();
    for idx in indices {
        let Some(name) = info.columns.get(idx) else {
            return;
        };
        if !fields.contains(name) {
            fields.push(name.clone());
        }
    }
    if let Some(owner) = &info.owner_field
        && !fields.contains(owner)
    {
        fields.insert(0, owner.clone());
    }
    let shown: Vec<String> = fields.iter().map(|f| format!("`{f}`")).collect();
    let shown = shown.join(" and ");
    let joined = fields.join(", ");
    let matches_partial = info.partial_keys.iter().any(|partial| {
        let mut unique_partial: Vec<&str> = Vec::new();
        for f in partial {
            if !unique_partial.contains(&f.as_str()) {
                unique_partial.push(f.as_str());
            }
        }
        unique_partial.len() == fields.len()
            && fields.iter().all(|f| unique_partial.contains(&f.as_str()))
    });
    let model = model.to_string();
    diagnostic.recode(
        CMP0065,
        &[("model", &model), ("columns", &shown)],
        &[("fields", &joined)],
    );
    if matches_partial {
        diagnostic.fix = Some(format!(
            "A partial key (`when(…)`) cannot be an upsert key: insert, or read the row by its condition and update it, or declare a full `#[unique({joined})]`."
        ));
    }
}

/// Extracts `KeyColumn<Model, N>` indices from rustc's "the trait `…` is not implemented for `…`"
/// child note. Returns `None` if no such child exists or any part of the key type is not a
/// `KeyColumn` of `model`.
fn key_column_indices(message: &Value, model: &str) -> Option<Vec<usize>> {
    for child in message_children(message) {
        let Some(msg) = text(child, "message") else {
            continue;
        };
        let Some((_, rest)) = msg.split_once("is not implemented for ") else {
            continue;
        };
        let Some(self_ty) = quoted(rest) else {
            continue;
        };
        if let Some(indices) = parse_key_column_indices(self_ty, model) {
            return Some(indices);
        }
    }
    None
}

/// Parses `KeyColumn<M, 2>` or `(KeyColumn<M, 1>, KeyColumn<M, 2>)` into `[2]` or `[1, 2]`.
fn parse_key_column_indices(ty: &str, model: &str) -> Option<Vec<usize>> {
    let ty = ty.trim();
    let items: Vec<&str> =
        if let Some(inner) = ty.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
            split_top_level(inner)
                .into_iter()
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .collect()
        } else {
            vec![ty]
        };
    if items.is_empty() {
        return None;
    }
    let mut indices = Vec::with_capacity(items.len());
    for item in items {
        let (_, rest) = item.split_once("KeyColumn<")?;
        let inner = rest.strip_suffix('>')?;
        let (arg, idx) = inner.rsplit_once(',')?;
        let arg_name = last_segment(arg.trim().split('<').next().unwrap_or(arg.trim()));
        if arg_name != model {
            return None;
        }
        let idx = idx
            .trim()
            .trim_end_matches("usize")
            .trim_end_matches('_')
            .parse::<usize>()
            .ok()?;
        indices.push(idx);
    }
    Some(indices)
}

/// Splits `text` by `,` at `<…>` / `(…)` depth 0.
fn split_top_level(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth: usize = 0;
    let mut start = 0;
    for (i, ch) in text.char_indices() {
        match ch {
            '<' | '(' => depth += 1,
            '>' | ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&text[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

struct ModelKeyInfo {
    columns: Vec<String>,
    owner_field: Option<String>,
    partial_keys: Vec<Vec<String>>,
}

/// Finds the unique `#[derive(Model)] struct <model>` in the project's source.
fn find_model(root: &Path, file: Option<&str>, model: &str) -> Option<ModelKeyInfo> {
    let mut found = Vec::new();
    let in_tests = file.is_some_and(|f| f.starts_with("tests/"));
    if in_tests {
        if let Some(f) = file {
            collect_models_in_file(&root.join(f), model, &mut found);
        }
        if found.is_empty() {
            collect_models_in_src(root, model, &mut found);
        }
    } else {
        collect_models_in_src(root, model, &mut found);
        if found.is_empty()
            && let Some(f) = file
        {
            collect_models_in_file(&root.join(f), model, &mut found);
        }
    }
    (found.len() == 1).then(|| found.pop().expect("checked length"))
}

fn collect_models_in_src(root: &Path, model: &str, out: &mut Vec<ModelKeyInfo>) {
    let mut files = Vec::new();
    source::collect(&root.join("src"), &mut files);
    files.sort();
    for path in files {
        collect_models_in_file(&path, model, out);
    }
}

fn collect_models_in_file(path: &Path, model: &str, out: &mut Vec<ModelKeyInfo>) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let Ok(file) = syn::parse_file(&text) else {
        return;
    };
    collect_models_in_items(&file.items, model, out);
}

fn collect_models_in_items(items: &[syn::Item], model: &str, out: &mut Vec<ModelKeyInfo>) {
    for item in items {
        match item {
            syn::Item::Struct(s) if s.ident == model && derives_model(&s.attrs) => {
                if let Some(info) = extract_model_key_info(s) {
                    out.push(info);
                }
            }
            syn::Item::Mod(m) => {
                if let Some((_, nested)) = &m.content {
                    collect_models_in_items(nested, model, out);
                }
            }
            _ => {}
        }
    }
}

fn derives_model(attrs: &[syn::Attribute]) -> bool {
    attrs
        .iter()
        .filter(|a| a.path().is_ident("derive"))
        .any(|attr| {
            let mut found = false;
            let _ = attr.parse_nested_meta(|meta| {
                if meta
                    .path
                    .segments
                    .last()
                    .is_some_and(|seg| seg.ident == "Model")
                {
                    found = true;
                }
                Ok(())
            });
            found
        })
}

fn extract_model_key_info(s: &syn::ItemStruct) -> Option<ModelKeyInfo> {
    let syn::Fields::Named(named) = &s.fields else {
        return None;
    };
    let mut columns = Vec::new();
    let mut belongs_to: Vec<(String, String)> = Vec::new();
    for field in &named.named {
        if generic_of(&field.ty, "HasMany").is_some() {
            continue;
        }
        let name = field.ident.as_ref()?.unraw().to_string();
        if let Some(target) = generic_of(&field.ty, "BelongsTo").and_then(last_type_ident) {
            belongs_to.push((name.clone(), target.unraw().to_string()));
        }
        columns.push(name);
    }

    let mut owned_by: Option<String> = None;
    let mut owned_through: Option<String> = None;
    for attr in s.attrs.iter().filter(|a| a.path().is_ident("model")) {
        let _ = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("owned_by") {
                let user: syn::Ident = meta.value()?.parse()?;
                owned_by = Some(user.unraw().to_string());
            } else if meta.path.is_ident("owned_through") {
                let field: syn::Ident = meta.value()?.parse()?;
                owned_through = Some(field.unraw().to_string());
            } else if meta.input.peek(syn::Token![=]) {
                let _value: syn::Expr = meta.value()?.parse()?;
            } else if meta.input.peek(syn::token::Paren) {
                let _content;
                syn::parenthesized!(_content in meta.input);
            }
            Ok(())
        });
    }
    let owner_field = if let Some(user) = owned_by {
        belongs_to
            .into_iter()
            .find(|(_, target)| *target == user)
            .map(|(field, _)| field)
    } else {
        owned_through
    };

    let mut partial_keys = Vec::new();
    for attr in s.attrs.iter().filter(|a| a.path().is_ident("unique")) {
        if let Ok(Some(fields)) = attr.parse_args_with(parse_partial_unique_fields) {
            partial_keys.push(fields);
        }
    }

    Some(ModelKeyInfo {
        columns,
        owner_field,
        partial_keys,
    })
}

fn parse_partial_unique_fields(input: syn::parse::ParseStream) -> syn::Result<Option<Vec<String>>> {
    let mut fields = Vec::new();
    let mut has_when = false;
    while !input.is_empty() {
        let ident: syn::Ident = input.parse()?;
        if ident == "when" && input.peek(syn::token::Paren) {
            has_when = true;
            let _content;
            syn::parenthesized!(_content in input);
            // Consume remaining tokens inside `when(...)`.
            let _: proc_macro2::TokenStream = _content.parse()?;
            break;
        }
        fields.push(ident.unraw().to_string());
        if input.is_empty() {
            break;
        }
        input.parse::<syn::Token![,]>()?;
    }
    Ok((has_when && !fields.is_empty()).then_some(fields))
}

fn last_type_ident(ty: &syn::Type) -> Option<&syn::Ident> {
    match ty {
        syn::Type::Path(path) => path.path.segments.last().map(|s| &s.ident),
        _ => None,
    }
}

fn generic_of<'a>(ty: &'a syn::Type, wrapper: &str) -> Option<&'a syn::Type> {
    let syn::Type::Path(path) = ty else {
        return None;
    };
    let last = path.path.segments.last()?;
    if last.ident != wrapper {
        return None;
    }
    match &last.arguments {
        syn::PathArguments::AngleBracketed(args) => match args.args.first()? {
            syn::GenericArgument::Type(inner) => Some(inner),
            _ => None,
        },
        _ => None,
    }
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
            let mut diagnostic = Diagnostic::coded(Severity::Error, CMP0065, &[], &[]);
            diagnostic.code = "E0412".into();
            diagnostic.message = format!("cannot find type `{name}` in this scope");
            trap(&diagnostic, name).map(|(written, _)| written)
        };
        assert_eq!(not_found("Json"), None);
        assert_eq!(not_found("Router").as_deref(), Some("Router"));
    }

    #[test]
    fn only_a_reference_to_the_expected_owner_is_a_borrowed_owner() {
        let code = |bound: &str| {
            let mut diagnostic = Diagnostic::coded(Severity::Error, CMP0065, &[], &[]);
            diagnostic.code = "E0277".into();
            diagnostic.message = format!("the trait bound `{bound}` is not satisfied");
            borrowed_owner(&mut diagnostic);
            diagnostic.code
        };
        for bound in [
            "&balise::Owner<User>: Into<balise::Owner<User>>",
            "&&balise::Owner<User>: Into<balise::Owner<User>>",
            "&mut balise::Owner<User>: Into<balise::Owner<User>>",
            "&balise::Owner<users::model::User>: std::convert::Into<balise::Owner<users::model::User>>",
        ] {
            assert_eq!(code(bound), "CMP0067", "{bound}");
        }
        for bound in [
            "balise::Owner<User>: From<Id<User>>",
            "balise::Owner<User>: From<String>",
            "&balise::Owner<Team>: Into<balise::Owner<User>>",
            "&app::Owner<User>: Into<balise::Owner<User>>",
            "&String: Into<String>",
        ] {
            assert_eq!(code(bound), "E0277", "{bound}");
        }
    }

    #[test]
    fn a_renamed_field_is_found_from_the_types_of_its_model() {
        assert_eq!(model_of("&OrderColumns").as_deref(), Some("Order"));
        assert_eq!(model_of("&OrderKeyColumns").as_deref(), Some("Order"));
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

    /// `get(db, id).optional()`, awaited or not, as Diesel writes it.
    #[test]
    fn optional_on_a_read_says_to_use_first() {
        for found in [
            "struct `balise::orm::Get<Shop>`",
            "enum `Result<Shop, balise::Error>`",
        ] {
            let text = format!("no method named `optional` found for {found} in the current scope");
            let message = Value::Object(vec![("children".into(), Value::Array(Vec::new()))]);
            let mut diagnostic = Diagnostic::coded(Severity::Error, CMP0065, &[], &[]);
            diagnostic.code = "E0599".into();
            diagnostic.message = text;
            rustc(Path::new("."), &message, &mut diagnostic);
            assert_eq!(diagnostic.code, "CMP0021", "{found}");
            assert_eq!(
                diagnostic.fix.as_deref(),
                Some(trap_fix("optional")),
                "{found}"
            );
        }
    }

    fn trap_fix(name: &str) -> &'static str {
        traps::find(name, Kind::Method).expect("a trap").instead
    }

    #[test]
    fn key_column_indices_parse_single_and_tuple_types() {
        assert_eq!(
            parse_key_column_indices("KeyColumn<PropertyBudget, 2>", "PropertyBudget"),
            Some(vec![2])
        );
        assert_eq!(
            parse_key_column_indices(
                "(balise::__private::orm::KeyColumn<app::budgets::PropertyBudget, 1>, balise::__private::orm::KeyColumn<app::budgets::PropertyBudget, 2_usize>)",
                "PropertyBudget"
            ),
            Some(vec![1, 2])
        );
        assert_eq!(parse_key_column_indices("String", "PropertyBudget"), None);
        assert_eq!(
            parse_key_column_indices("(KeyColumn<PropertyBudget, 1>, i32)", "PropertyBudget"),
            None
        );
        assert_eq!(
            parse_key_column_indices("KeyColumn<OtherModel, 1>", "PropertyBudget"),
            None
        );
    }

    fn cmp0065_diagnostic(model: &str, self_ty: &str, file: &str) -> (Value, Diagnostic) {
        let message = Value::Object(vec![(
            "children".into(),
            Value::Array(vec![
                Value::Object(vec![(
                    "message".into(),
                    Value::Text(format!(
                        "the trait `Key<{model}>` is not implemented for `{self_ty}`"
                    )),
                )]),
                Value::Object(vec![(
                    "message".into(),
                    Value::Text("the following other types implement trait `Key<M>`:\n  <KeyColumn<Order, 0> as Key<Order>>".into()),
                )]),
            ]),
        )]);
        let mut diagnostic = Diagnostic::coded(Severity::Error, CMP0065, &[], &[]);
        diagnostic.message =
            format!("`{model}::upsert` is on columns that no unique key of `{model}` has");
        diagnostic.fix = Some("default fix".into());
        diagnostic.file = Some(file.into());
        (message, diagnostic)
    }

    #[test]
    fn upsert_key_enriches_owned_partial_and_fallback_cases() {
        let dir = std::env::temp_dir().join(format!("balise-enrich-upsert-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("src/models.rs"),
            r#"
#[derive(Model)]
#[model(owned_by = User)]
#[unique(property)]
pub struct PropertyBudget {
    pub id: PropertyBudgetId,
    pub notes: HasMany<Note>,
    pub user: BelongsTo<User>,
    pub property: BelongsTo<Property>,
    pub amount: i64,
}

#[derive(Model)]
#[model(owned_through = order)]
#[unique(sku)]
pub struct Line {
    pub id: LineId,
    pub order: BelongsTo<Order>,
    pub sku: String,
}

#[derive(Model)]
#[model(public, owned_by = User)]
pub struct Listing {
    pub id: ListingId,
    pub owner: BelongsTo<User>,
    pub slug: String,
}

#[derive(Model)]
#[model(public)]
#[unique(property, when(is_cover = true))]
pub struct Photo {
    pub id: PhotoId,
    pub property: BelongsTo<Property>,
    pub is_cover: bool,
}

#[derive(Model)]
#[model(public)]
pub struct Ambiguous {
    pub id: AmbiguousId,
    pub name: String,
}

mod other {
    #[derive(Model)]
    #[model(public)]
    pub struct Ambiguous {
        pub id: AmbiguousId,
        pub name: String,
    }
}
"#,
        )
        .unwrap();

        // owned_by: omits owner (HasMany skipped, so user=1, property=2)
        let (msg, mut diag) = cmp0065_diagnostic(
            "PropertyBudget",
            "KeyColumn<PropertyBudget, 2>",
            "src/budgets/mod.rs",
        );
        rustc(&dir, &msg, &mut diag);
        assert_eq!(
            diag.message,
            "`PropertyBudget::upsert` is on `user` and `property`, which no unique key of `PropertyBudget` has"
        );
        assert_eq!(
            diag.fix.as_deref(),
            Some(
                "Declare the key on the model, `#[unique(user, property)]`, or upsert on a key it has."
            )
        );

        // owned_by with explicit tuple + duplicate column deduplicated
        let (msg, mut diag) = cmp0065_diagnostic(
            "PropertyBudget",
            "(KeyColumn<PropertyBudget, 1>, KeyColumn<PropertyBudget, 2>, KeyColumn<PropertyBudget, 2>)",
            "src/budgets/mod.rs",
        );
        rustc(&dir, &msg, &mut diag);
        assert_eq!(
            diag.message,
            "`PropertyBudget::upsert` is on `user` and `property`, which no unique key of `PropertyBudget` has"
        );

        // owned_through: prepends parent field `order`
        let (msg, mut diag) = cmp0065_diagnostic("Line", "KeyColumn<Line, 2>", "src/lines.rs");
        rustc(&dir, &msg, &mut diag);
        assert_eq!(
            diag.message,
            "`Line::upsert` is on `order` and `sku`, which no unique key of `Line` has"
        );
        assert_eq!(
            diag.fix.as_deref(),
            Some(
                "Declare the key on the model, `#[unique(order, sku)]`, or upsert on a key it has."
            )
        );

        // public, owned_by = User: still prepends owner field `owner`
        let (msg, mut diag) =
            cmp0065_diagnostic("Listing", "KeyColumn<Listing, 2>", "src/listings.rs");
        rustc(&dir, &msg, &mut diag);
        assert_eq!(
            diag.message,
            "`Listing::upsert` is on `owner` and `slug`, which no unique key of `Listing` has"
        );
        assert_eq!(
            diag.fix.as_deref(),
            Some(
                "Declare the key on the model, `#[unique(owner, slug)]`, or upsert on a key it has."
            )
        );

        // partial unique key: specialized partial-key fix
        let (msg, mut diag) = cmp0065_diagnostic("Photo", "KeyColumn<Photo, 1>", "src/photos.rs");
        rustc(&dir, &msg, &mut diag);
        assert_eq!(
            diag.message,
            "`Photo::upsert` is on `property`, which no unique key of `Photo` has"
        );
        assert_eq!(
            diag.fix.as_deref(),
            Some(
                "A partial key (`when(…)`) cannot be an upsert key: insert, or read the row by its condition and update it, or declare a full `#[unique(property)]`."
            )
        );

        // ambiguous model name: leaves default diagnostic untouched
        let (msg, mut diag) =
            cmp0065_diagnostic("Ambiguous", "KeyColumn<Ambiguous, 1>", "src/models.rs");
        rustc(&dir, &msg, &mut diag);
        assert_eq!(diag.fix.as_deref(), Some("default fix"));

        // non-KeyColumn return type: leaves default diagnostic untouched
        let (msg, mut diag) = cmp0065_diagnostic("PropertyBudget", "String", "src/budgets/mod.rs");
        rustc(&dir, &msg, &mut diag);
        assert_eq!(diag.fix.as_deref(), Some("default fix"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
