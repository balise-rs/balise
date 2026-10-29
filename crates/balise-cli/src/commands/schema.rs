//! `balise schema`: each model's table, with the exact SQL type of each column for the
//! project's engine, as the app declares them.

use balise_core::error_codes::DB0002;
use balise_core::json::Value;

use crate::args::Parsed;
use crate::commands::routes::as_text;
use crate::style::Painter;
use crate::value::{array, get};
use crate::{Command, Context, Failure, Report, app, project};

pub const COMMAND: Command = Command {
    name: "schema",
    summary: "Show the database schema the models declare: each table, with the SQL type of each column for the project's engine.",
    arguments: "",
    options: &[],
    for_agents: true,
    tool: Some(&[]),
    exclusive: &[],
    writes: false,
    run,
};

fn run(_: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let root = project::require(&context.cwd, "schema")?;
    if !project::has_orm(&root) {
        return Err(Failure::problem(DB0002, &[("command", "schema")], &[]));
    }
    let answer = app::ask(context, &root, "schema", &["schema"])?;
    let value = answer.json("schema")?;
    let mut lines = render(&value, Painter(context.color));
    if let Some(note) = answer.note {
        lines.push(format!("note: {note}"));
    }
    Ok(Report {
        text: lines.join("\n"),
        data: value,
        exit: 0,
    })
}

/// Each table, its model and owner, then one line per column.
fn render(value: &Value, p: Painter) -> Vec<String> {
    let text = |value: &Value, key| {
        get(value, key)
            .and_then(as_text)
            .unwrap_or_default()
            .to_string()
    };
    let tables = array(value, "tables");
    let mut lines = Vec::new();
    for table in tables {
        // The size it declares, when it does: `1M rows expected`.
        let rows = match get(table, "expected_rows") {
            Some(Value::Number(balise_core::json::Number::Unsigned(rows))) => Some(*rows),
            Some(Value::Number(balise_core::json::Number::Integer(rows))) => {
                u64::try_from(*rows).ok()
            }
            _ => None,
        }
        .map(|rows| {
            format!(
                " · {} rows expected",
                crate::check::queries::rows_text(rows)
            )
        })
        .unwrap_or_default();
        lines.push(format!(
            "{}  {}",
            p.bold(&text(table, "name")),
            p.dim(&format!(
                "{} · ids `{}_…` · {}{rows} · {}",
                text(table, "model"),
                text(table, "prefix"),
                text(table, "owner"),
                text(table, "location")
            ))
        ));
        let columns = array(table, "columns");
        let width = columns
            .iter()
            .map(|c| text(c, "name").chars().count())
            .max()
            .unwrap_or(0);
        for column in columns {
            let mut sql = text(column, "type");
            if matches!(get(column, "nullable"), Some(Value::Bool(true))) {
                sql.push_str(" NULL");
            }
            if let Some(references) = get(column, "references").and_then(as_text) {
                sql.push_str(&format!(" → {references}"));
            }
            if let Some(check) = get(column, "check").and_then(as_text) {
                sql.push_str(&format!("  CHECK ({check})"));
            }
            lines.push(format!("  {:<width$}  {sql}", text(column, "name")));
        }
        lines.push(String::new());
    }
    let engine = text(value, "engine");
    lines.push(match tables.len() {
        0 => format!("No models ({engine}): a model is a struct with `#[derive(Model)]`, in a module declared in `main.rs`."),
        1 => format!("1 table · {engine}"),
        n => format!("{n} tables · {engine}"),
    });
    lines
}
