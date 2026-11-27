//! `balise rename orders.size height`: renames a field in its model's declaration, and
//! records the rename of its column in the draft migration, so that its data is kept. The
//! code that uses the old name is left as it is: `balise check` reports each use with the new
//! name, read from the migrations (`CMP0041`).

use balise_core::error_codes::{CLI0003, CLI0004, DB0002, DB0033};
use balise_core::json::Value;
use balise_orm::diff::Decision;
use balise_orm::migration;

use crate::args::{Arg, Parsed};
use crate::commands::routes::as_text;
use crate::migrations;
use crate::style::Painter;
use crate::value::{array, get};
use crate::{Command, Context, Failure, Report, app, project};

pub const COMMAND: Command = Command {
    name: "rename",
    summary: "Rename a field of a model, `balise rename orders.size height`, and record the rename of its column in the draft migration; `balise check` then shows each use of the old name.",
    arguments: "<table.field> <new_name>",
    options: &[],
    for_agents: true,
    tool: Some(&[
        Arg::required("field", "the field to rename, `table.field`: `shops.name`"),
        Arg::required("new_name", "its new name: `title`"),
    ]),
    exclusive: &[],
    writes: true,
    run,
};

const EXAMPLE: &str = "balise rename orders.size height";

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let (target, new) = match parsed.positionals.as_slice() {
        [target, new] => (target.as_str(), new.as_str()),
        [] | [_] => {
            return Err(Failure::usage(
                CLI0003,
                &[
                    ("command", "rename"),
                    ("missing", "the field, `table.field`, and its new name"),
                ],
                &[("example", EXAMPLE)],
            ));
        }
        [_, _, extra, ..] => {
            return Err(Failure::usage(
                CLI0004,
                &[
                    ("value", extra),
                    ("option", "balise rename"),
                    ("expected", "two arguments: `table.field` and the new name"),
                ],
                &[],
            ));
        }
    };
    let Some((table, field)) = target
        .split_once('.')
        .filter(|(t, f)| !t.is_empty() && !f.is_empty())
    else {
        return Err(Failure::usage(
            CLI0004,
            &[
                ("value", target),
                ("option", "balise rename"),
                ("expected", "`table.field`, such as `orders.size`"),
            ],
            &[],
        ));
    };
    if !snake_case(new) {
        return Err(Failure::usage(
            CLI0004,
            &[
                ("value", new),
                ("option", "balise rename"),
                ("expected", "a field name in snake case, such as `height`"),
            ],
            &[],
        ));
    }
    let root = project::require(&context.cwd, "rename")?;
    if !project::has_orm(&root) {
        return Err(Failure::problem(DB0002, &[("command", "rename")], &[]));
    }
    let answer = app::ask(context, &root, "rename", &["schema"])?;
    let schema = answer.json("rename")?;
    let refused = |reason: &str, fix: &str| {
        Failure::problem(
            DB0033,
            &[("target", target), ("reason", reason)],
            &[("fix", fix)],
        )
    };

    let text = |value: &Value, key| get(value, key).and_then(as_text).map(str::to_string);
    let tables = array(&schema, "tables");
    let Some(found) = tables
        .iter()
        .find(|t| text(t, "name").as_deref() == Some(table))
    else {
        let names: Vec<String> = tables
            .iter()
            .filter_map(|t| text(t, "name"))
            .map(|name| format!("`{name}`"))
            .collect();
        return Err(refused(
            &format!("no model has the table `{table}`"),
            &format!("Name the table of the model: {}.", names.join(", ")),
        ));
    };
    let model = text(found, "model").unwrap_or_default();
    // Each field with its column: `shop` and `shop_id`.
    let fields: Vec<(String, String)> = array(found, "columns")
        .iter()
        .filter_map(|c| {
            let column = text(c, "name")?;
            Some((text(c, "field").unwrap_or_else(|| column.clone()), column))
        })
        .collect();
    let Some((_, column)) = fields.iter().find(|(f, _)| f == field) else {
        let names: Vec<String> = fields.iter().map(|(f, _)| format!("`{f}`")).collect();
        return Err(refused(
            &format!("`{model}` has no field `{field}`"),
            &format!("Name one of its fields: {}.", names.join(", ")),
        ));
    };
    if fields.iter().any(|(f, c)| f == new || c == new) {
        return Err(refused(
            &format!("`{model}` already has a field `{new}`"),
            "Choose a name the model does not have.",
        ));
    }
    if matches!(field, "id" | "created_at" | "updated_at") {
        return Err(refused(
            &format!("Balise fills in `{field}`, under this name"),
            "Rename another field.",
        ));
    }
    // The column follows its field, `shop_id` for `shop`, unless the model names it.
    let new_column = if column == field {
        Some(new.to_string())
    } else if *column == format!("{field}_id") {
        Some(format!("{new}_id"))
    } else {
        None
    };

    let location = text(found, "location").unwrap_or_default();
    let (file, line) = location
        .rsplit_once(':')
        .and_then(|(file, line)| Some((file.to_string(), line.parse::<usize>().ok()?)))
        .ok_or_else(|| {
            refused(
                "the app does not say where the model is declared",
                "Rename the field by hand, then run `balise migrate --rename`.",
            )
        })?;
    let path = root.join(&file);
    let source = std::fs::read_to_string(&path).map_err(|error| {
        refused(
            &format!("`{file}` cannot be read: {error}"),
            "Rename the field by hand, then run `balise migrate --rename`.",
        )
    })?;
    let mut words = vec![(field.to_string(), new.to_string())];
    if let Some(new_column) = &new_column
        && column != field
    {
        words.push((column.clone(), new_column.clone()));
    }
    let Some(edited) = rename_in_model(&source, line, &model, field, &words) else {
        return Err(refused(
            &format!("the declaration of `{model}` in `{file}` has no field `{field}`"),
            "Rename the field by hand, then run `balise migrate --rename`.",
        ));
    };

    // The rename of the column, when a frozen migration has it: in the draft, with the
    // schema the models will have.
    let mut recorded = None;
    if let Some(new_column) = &new_column {
        let found_migrations = migrations::read(&root)?;
        let models = migrations::models(&schema)?;
        let engine = models.engine;
        let renamed = models.with_column_renamed(table, column, new_column);
        let base = found_migrations.base(engine);
        let pending = found_migrations
            .draft
            .as_ref()
            .map(|draft| migration::parse(&draft.text).decisions)
            .unwrap_or_default();
        // A rename of the draft that led to this name now leads to the new one.
        let earlier = pending.iter().find_map(|decision| match decision {
            Decision::Rename { from, to }
                if to == column && from.split_once('.').is_some_and(|(t, _)| t == table) =>
            {
                Some(from.clone())
            }
            _ => None,
        });
        let decision = match earlier {
            Some(from) => Some(Decision::Rename {
                from,
                to: new_column.clone(),
            }),
            None => base
                .table(table)
                .is_some_and(|t| t.columns.iter().any(|c| c.name == *column))
                .then(|| Decision::Rename {
                    from: format!("{table}.{column}"),
                    to: new_column.clone(),
                }),
        };
        let given: Vec<Decision> = decision.iter().cloned().collect();
        let rewrite = migrations::rewrite(&found_migrations, renamed, &given, false)?;
        migrations::write_draft(&root, &found_migrations, &rewrite)?;
        recorded = decision;
    }
    std::fs::write(&path, edited).map_err(|error| {
        refused(
            &format!("`{file}` cannot be written: {error}"),
            "Check the permissions of the file.",
        )
    })?;

    let p = Painter(context.color);
    let mut lines = vec![format!(
        "Renamed `{model}.{field}` to `{new}` in {}",
        p.bold(&format!("{file}:{line}"))
    )];
    match &recorded {
        Some(decision) => lines.push(format!(
            "Recorded in the draft migration: {}, which keeps the data",
            decision.option()
        )),
        None if new_column.is_some() => {
            lines.push("Nothing to keep: no frozen migration has the column, so no database outside dev has its data; the draft creates it under its new name. To keep the rows of a deployed database, freeze what it has first, `balise migrate freeze`, then rename".to_string())
        }
        None => lines.push(format!(
            "Its column keeps its name, `{column}`, which the model sets"
        )),
    }
    lines.push(format!(
        "Next: `balise check` shows each use of `{field}` left in the code, with the new name"
    ));
    let to_value = |text: Option<String>| text.map_or(Value::Null, Value::String);
    Ok(Report {
        text: lines.join("\n"),
        data: Value::Object(vec![
            ("model".into(), Value::String(model.clone())),
            ("from".into(), Value::String(field.to_string())),
            ("to".into(), Value::String(new.to_string())),
            ("file".into(), Value::String(file.clone())),
            (
                "recorded".into(),
                to_value(recorded.as_ref().map(Decision::option)),
            ),
        ]),
        exit: 0,
    })
}

/// A field name: lowercase letters, digits and `_`, starting with a letter.
fn snake_case(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// `source` with the declaration of `model`, found from `line`, its attributes included,
/// using the new names of `words`; `None` when it has no field `field`.
fn rename_in_model(
    source: &str,
    line: usize,
    model: &str,
    field: &str,
    words: &[(String, String)],
) -> Option<String> {
    let lines: Vec<&str> = source.split_inclusive('\n').collect();
    let declared = |text: &str| {
        let text = text.trim_start();
        let text = text.strip_prefix("pub ").unwrap_or(text).trim_start();
        text.strip_prefix("struct ")
            .and_then(|rest| rest.trim_start().strip_prefix(model))
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
    };
    let start = line.saturating_sub(1).min(lines.len());
    let struct_line = (start..lines.len()).find(|&i| declared(lines[i]))?;
    // The attributes and doc comments above it.
    let mut first = struct_line;
    while first > 0 {
        let above = lines[first - 1].trim_start();
        if above.starts_with('#') || above.starts_with("//") {
            first -= 1;
        } else {
            break;
        }
    }
    // The body, to its closing brace.
    let offset = |i: usize| lines[..i].iter().map(|l| l.len()).sum::<usize>();
    let from = offset(first);
    let body_start = offset(struct_line) + source[offset(struct_line)..].find('{')?;
    let mut depth = 0;
    let mut end = None;
    for (i, c) in source[body_start..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(body_start + i + 1);
                    break;
                }
            }
            _ => {}
        }
    }
    let end = end?;
    let body = &source[body_start..end];
    let has_field = find_words(body, field).any(|at| {
        body[at + field.len()..].trim_start().starts_with(':')
            && !body[at + field.len()..].trim_start().starts_with("::")
    });
    if !has_field {
        return None;
    }
    let mut region = source[from..end].to_string();
    for (old, new) in words {
        region = replace_words(&region, old, new);
    }
    Some(format!("{}{region}{}", &source[..from], &source[end..]))
}

/// Where `word` appears in `text` as a whole word.
fn find_words<'a>(text: &'a str, word: &'a str) -> impl Iterator<Item = usize> + 'a {
    let part = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(word).filter_map(move |(at, _)| {
        let before = text[..at].chars().last();
        let after = text[at + word.len()..].chars().next();
        (!before.is_some_and(part) && !after.is_some_and(part)).then_some(at)
    })
}

fn replace_words(text: &str, old: &str, new: &str) -> String {
    let mut out = String::new();
    let mut last = 0;
    for at in find_words(text, old).collect::<Vec<_>>() {
        out.push_str(&text[last..at]);
        out.push_str(new);
        last = at + old.len();
    }
    out.push_str(&text[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODEL: &str = r#"use balise::prelude::*;

/// An order.
#[derive(Model)]
#[model(owned_by = User)]
#[index(shop, size)]
pub struct Order {
    pub id: OrderId,
    pub user: BelongsTo<User>,
    pub shop: BelongsTo<Shop>,
    /// The size, at least 1.
    #[field(check = "size > 0")]
    pub size: u32,
    pub sizes_seen: u32,
}

pub fn size(order: &Order) -> u32 {
    order.size
}
"#;

    #[test]
    fn a_field_is_renamed_in_its_declaration_only() {
        let words = [("size".to_string(), "height".to_string())];
        let edited = rename_in_model(MODEL, 4, "Order", "size", &words).unwrap();
        assert!(edited.contains("#[index(shop, height)]"), "{edited}");
        assert!(edited.contains("    pub height: u32,"), "{edited}");
        assert!(
            edited.contains("#[field(check = \"height > 0\")]"),
            "{edited}"
        );
        assert!(edited.contains("    pub sizes_seen: u32,"), "{edited}");
        // The code that uses it is left to `balise check`.
        assert!(edited.contains("pub fn size(order: &Order) -> u32 {\n    order.size\n}"));
        assert!(rename_in_model(MODEL, 4, "Order", "colour", &words).is_none());
        assert!(rename_in_model(MODEL, 4, "Shop", "size", &words).is_none());
    }

    #[test]
    fn a_reference_renames_its_column_too() {
        let words = [
            ("shop".to_string(), "store".to_string()),
            ("shop_id".to_string(), "store_id".to_string()),
        ];
        let edited = rename_in_model(MODEL, 1, "Order", "shop", &words).unwrap();
        assert!(edited.contains("#[index(store, size)]"), "{edited}");
        assert!(
            edited.contains("    pub store: BelongsTo<Shop>,"),
            "{edited}"
        );
    }
}
