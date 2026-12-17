//! What the ORM adds to the description of the app: its engine, and each model with its
//! table, its owner and its fields, with their columns and rules. Dev builds only.

// In a dev command only: the size of an `Event` costs nothing there.
#![allow(clippy::result_large_err)]

use balise_core::config::Config;
use balise_core::config::load::Files;
use balise_core::event::Event;
use balise_core::json::Value;
use balise_core::shape::{Shape, Stored};

use crate::model::{ModelInfo, models};
use crate::schema::{Engine, check, owner};

pub fn describe(config: &Config, _: &Files) -> Result<Value, Event> {
    check()?;
    let engine = Engine::of(config)?;
    let mut models: Vec<&ModelInfo> = models().to_vec();
    models.sort_by_key(|model| model.name);
    Ok(Value::Object(vec![
        ("engine".into(), text(engine.name())),
        (
            "models".into(),
            Value::Array(models.into_iter().map(model).collect()),
        ),
    ]))
}

fn model(model: &ModelInfo) -> Value {
    let unique = |column: &str| {
        model
            .indexes
            .iter()
            .any(|index| index.unique && index.when.is_empty() && index.columns == [column])
    };
    let fields = (model.fields)()
        .into_iter()
        .map(|field| {
            let mut fields = vec![
                ("name".to_string(), text(field.name)),
                ("column".into(), text(field.column)),
                ("type".into(), text(&rust(&field.shape, model))),
            ];
            if !field.rules.is_empty() {
                fields.push(("rules".into(), balise_core::describe::rules(field.rules)));
            }
            if let Some(default) = field.default {
                fields.push(("default".into(), text(&shown(default()))));
            }
            if unique(field.column) {
                fields.push(("unique".into(), Value::Bool(true)));
            }
            if let Some(on_delete) = field.on_delete {
                fields.push(("on_delete".into(), text(on_delete)));
            }
            Value::Object(fields)
        })
        .collect();
    Value::Object(vec![
        ("name".into(), text(model.name)),
        ("table".into(), text(model.table)),
        ("prefix".into(), text(model.prefix)),
        ("owner".into(), owner(model.ownership)),
        (
            "location".into(),
            text(&format!("{}:{}", model.file, model.line)),
        ),
        ("fields".into(), Value::Array(fields)),
    ])
}

/// The type of a field as Rust writes it, with the models it names: `Id<Order>`,
/// `BelongsTo<Shop>`, an enum by its values.
fn rust(shape: &Shape, model: &ModelInfo) -> String {
    match shape {
        Shape::Id { .. } => format!("Id<{}>", model.name),
        Shape::Reference { table, .. } => {
            let parent = models().iter().find(|m| m.table == *table);
            format!("BelongsTo<{}>", parent.map_or(*table, |m| m.name))
        }
        Shape::OneOf(values) => values.join(" | "),
        Shape::Optional(inner) => format!("Option<{}>", rust(inner, model)),
        Shape::List(inner) => format!("Vec<{}>", rust(inner, model)),
        Shape::Json => "Json".into(),
        shape => shape.rust(),
    }
}

/// A default as a value: `pending`, `1`.
fn shown(value: Stored) -> String {
    match value {
        Stored::Null => "null".into(),
        Stored::Bool(value) => value.to_string(),
        Stored::Integer(value) => value.to_string(),
        Stored::Float(value) => value.to_string(),
        Stored::Text(value) => value,
        Stored::DateTime(value) => value.to_string(),
        Stored::Date(value) => value.to_string(),
        Stored::Time(value) => value.to_string(),
        other => other.kind().into(),
    }
}

fn text(text: &str) -> Value {
    Value::String(text.to_string())
}
