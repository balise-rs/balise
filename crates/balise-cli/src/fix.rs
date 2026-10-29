//! The safe fixes of findings, which `balise fix` applies: what changes no behavior and has
//! one right answer. An index a query needs (`PERF0005`, `PERF0007`), added to its model;
//! a total counted on a large table (`PERF0008`), estimated instead.

use std::path::Path;

use balise_core::json::Value;

use crate::value::{array, text};

/// A change of the code that fixes a finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// `#[index(fields)]` on the model declared at `location`.
    Index {
        model: String,
        /// `src/orders/model.rs:7`.
        location: String,
        fields: Vec<String>,
    },
    /// The call `from` written `to` on the line of `location`.
    Rename {
        location: String,
        from: String,
        to: String,
    },
}

impl Edit {
    pub fn to_value(&self) -> Value {
        let text = |text: &str| Value::String(text.to_string());
        match self {
            Edit::Index {
                model,
                location,
                fields,
            } => Value::Object(vec![
                ("kind".into(), text("index")),
                ("model".into(), text(model)),
                ("location".into(), text(location)),
                (
                    "fields".into(),
                    Value::Array(fields.iter().map(|f| text(f)).collect()),
                ),
            ]),
            Edit::Rename { location, from, to } => Value::Object(vec![
                ("kind".into(), text("rename")),
                ("location".into(), text(location)),
                ("from".into(), text(from)),
                ("to".into(), text(to)),
            ]),
        }
    }

    pub fn from_value(value: &Value) -> Option<Edit> {
        let field = |key: &str| text(value, key).map(str::to_string);
        match text(value, "kind") {
            Some("rename") => Some(Edit::Rename {
                location: field("location")?,
                from: field("from")?,
                to: field("to")?,
            }),
            // The instrumentation's `index` field says no kind.
            Some("index") | None => Some(Edit::Index {
                model: field("model")?,
                location: field("location")?,
                fields: array(value, "fields")
                    .iter()
                    .filter_map(crate::commands::routes::as_text)
                    .map(str::to_string)
                    .collect(),
            }),
            _ => None,
        }
    }

    /// What it does, in a sentence.
    pub fn describe(&self) -> String {
        match self {
            Edit::Index {
                model,
                location,
                fields,
            } => format!(
                "`#[index({})]` added to `{model}` ({location})",
                fields.join(", ")
            ),
            Edit::Rename { location, from, to } => {
                format!("`.{from}()` written `.{to}()` at {location}")
            }
        }
    }

    /// Changes the project at `root`: whether it changed it, `false` when the change was
    /// there already.
    pub fn apply(&self, root: &Path) -> Result<bool, String> {
        let (file, line) = split(self.location())?;
        let path = root.join(file);
        let content = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
        let mut lines: Vec<String> = content.lines().map(str::to_string).collect();
        let changed = match self {
            Edit::Index { model, fields, .. } => {
                // The struct the location points to, or the first one after it.
                let at = (line.saturating_sub(1)..lines.len())
                    .find(|i| lines[*i].contains(&format!("struct {model}")))
                    .ok_or_else(|| format!("no `struct {model}` at {file}:{line}"))?;
                let attribute = format!("#[index({})]", fields.join(", "));
                let above = lines[..at]
                    .iter()
                    .rev()
                    .take_while(|l| {
                        let l = l.trim();
                        l.starts_with("#[") || l.starts_with("///") || l.starts_with("//")
                    })
                    .any(|l| l.trim() == attribute);
                if above {
                    false
                } else {
                    let indent: String = lines[at]
                        .chars()
                        .take_while(|c| c.is_whitespace())
                        .collect();
                    lines.insert(at, format!("{indent}{attribute}"));
                    true
                }
            }
            Edit::Rename { from, to, .. } => {
                let index = line.saturating_sub(1);
                let text = lines
                    .get_mut(index)
                    .ok_or_else(|| format!("{file} has no line {line}"))?;
                let call = format!(".{from}()");
                match text.contains(&call) {
                    true => {
                        *text = text.replacen(&call, &format!(".{to}()"), 1);
                        true
                    }
                    false => false,
                }
            }
        };
        if changed {
            let mut written = lines.join("\n");
            if content.ends_with('\n') {
                written.push('\n');
            }
            std::fs::write(&path, written).map_err(|error| error.to_string())?;
        }
        Ok(changed)
    }

    fn location(&self) -> &str {
        match self {
            Edit::Index { location, .. } | Edit::Rename { location, .. } => location,
        }
    }

    /// Whether it adds an index: the draft migration is written again after it.
    pub fn is_index(&self) -> bool {
        matches!(self, Edit::Index { .. })
    }
}

/// `src/orders/model.rs:7` as its file and line.
fn split(location: &str) -> Result<(&str, usize), String> {
    location
        .rsplit_once(':')
        .and_then(|(file, line)| Some((file, line.parse().ok()?)))
        .ok_or_else(|| format!("`{location}` is not a file and a line"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_index_goes_above_the_struct_once() {
        let root = std::env::temp_dir().join("balise-fix");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src/orders")).unwrap();
        let model = "use balise::prelude::*;\n\n/// An order.\n#[derive(Model)]\n#[model(public)]\npub struct Order {\n    pub id: OrderId,\n}\n";
        std::fs::write(root.join("src/orders/model.rs"), model).unwrap();
        let edit = Edit::Index {
            model: "Order".into(),
            location: "src/orders/model.rs:4".into(),
            fields: vec!["created_at".into(), "id".into()],
        };
        assert_eq!(Edit::from_value(&edit.to_value()), Some(edit.clone()));
        assert_eq!(edit.apply(&root), Ok(true));
        assert_eq!(edit.apply(&root), Ok(false));
        let written = std::fs::read_to_string(root.join("src/orders/model.rs")).unwrap();
        assert_eq!(
            written,
            "use balise::prelude::*;\n\n/// An order.\n#[derive(Model)]\n#[model(public)]\n#[index(created_at, id)]\npub struct Order {\n    pub id: OrderId,\n}\n"
        );
    }

    #[test]
    fn a_counted_total_is_estimated() {
        let root = std::env::temp_dir().join("balise-fix-total");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("src/main.rs"),
            "fn f() {\n    q.page(db, page)\n        .with_total()\n        .await\n}\n",
        )
        .unwrap();
        let edit = Edit::Rename {
            location: "src/main.rs:3".into(),
            from: "with_total".into(),
            to: "with_estimated_total".into(),
        };
        assert_eq!(edit.apply(&root), Ok(true));
        let written = std::fs::read_to_string(root.join("src/main.rs")).unwrap();
        assert!(
            written.contains("        .with_estimated_total()\n"),
            "{written}"
        );
        assert_eq!(edit.apply(&root), Ok(false));
    }
}
