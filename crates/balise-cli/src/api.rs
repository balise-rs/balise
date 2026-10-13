//! Balise's API, as the index of this version holds it (`api.json`, generated from the
//! facade's source by a test): `balise search` looks a name up in it, `balise explain api`
//! prints all of it, and `llms.txt` at the root of the repository is rendered from it.

use balise_core::json::{self, Value};

use crate::value::{get, text};

/// The index of this version: one entry per public name of `balise` and per public method of
/// its types.
pub const INDEX: &str = include_str!("api.json");

pub struct Item {
    pub name: String,
    pub path: String,
    pub kind: String,
    pub prelude: bool,
    pub signature: String,
    pub doc: String,
    /// For a module, what it holds, as code writes it: `log::info!`.
    pub members: Vec<String>,
}

impl Item {
    /// As code writes it: `#[get]`, `#[derive(Input)]`, `run!`, `Body`.
    pub fn written(&self) -> String {
        match self.kind.as_str() {
            "attribute" => format!("#[{}]", self.name),
            "derive" => format!("#[derive({})]", self.name),
            "macro" => format!("{}!", self.name),
            _ => self.name.clone(),
        }
    }

    /// How it is reached from a module of the project.
    pub fn reached(&self) -> String {
        match (self.prelude, self.kind.as_str()) {
            (true, _) => "in the prelude".to_string(),
            (false, "module") if !self.members.is_empty() => self
                .members
                .iter()
                .map(|member| format!("`balise::{member}`"))
                .collect::<Vec<_>>()
                .join(", "),
            (false, "module") => format!("`use {}::*;`", self.path),
            (false, "macro") => format!("`{}`", self.path),
            (false, "method") => {
                let owner = self.name.rsplit_once("::").map_or("", |(owner, _)| owner);
                format!("method of `{owner}`")
            }
            (false, _) => format!("`use {};`", self.path),
        }
    }

    /// The first paragraph of its doc, on one line.
    pub fn summary(&self) -> String {
        let first = self.doc.split("\n\n").next().unwrap_or_default();
        first.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    pub fn to_value(&self) -> Value {
        Value::Object(vec![
            ("doc".into(), Value::String(self.doc.clone())),
            ("kind".into(), Value::String(self.kind.clone())),
            ("name".into(), Value::String(self.name.clone())),
            ("path".into(), Value::String(self.path.clone())),
            ("prelude".into(), Value::Bool(self.prelude)),
            ("signature".into(), Value::String(self.signature.clone())),
            (
                "members".into(),
                Value::Array(self.members.iter().cloned().map(Value::String).collect()),
            ),
        ])
    }
}

/// The entries of an index, in its order.
pub fn items(index: &str) -> Vec<Item> {
    let Ok(Value::Array(entries)) = json::parse(index.as_bytes()) else {
        return Vec::new();
    };
    entries
        .iter()
        .map(|entry| {
            let field = |key| text(entry, key).unwrap_or_default().to_string();
            Item {
                name: field("name"),
                path: field("path"),
                kind: field("kind"),
                prelude: matches!(get(entry, "prelude"), Some(Value::Bool(true))),
                signature: field("signature"),
                doc: field("doc"),
                members: crate::value::array(entry, "members")
                    .iter()
                    .filter_map(|member| match member {
                        Value::String(member) => Some(member.clone()),
                        _ => None,
                    })
                    .collect(),
            }
        })
        .collect()
}

/// The whole API in Markdown, headings at `level`: each name with how it is reached, its
/// signature and its doc, then the names agents bring from other frameworks.
pub fn reference(items: &[Item], level: usize) -> String {
    let heading = "#".repeat(level);
    let mut out = Vec::new();
    for item in items {
        let mut block = format!("{heading} {}\n\n", item.written());
        // The signature says the kind, when there is one.
        match item.signature.is_empty() {
            true => block.push_str(&format!("{}, {}\n", item.kind, item.reached())),
            false => block.push_str(&format!("`{}` · {}\n", item.signature, item.reached())),
        }
        if !item.doc.is_empty() {
            block.push_str(&format!("\n{}\n", item.doc));
        }
        out.push(block);
    }
    let mut traps = format!(
        "{heading} Names from other frameworks\n\nNone of these exists in Balise; write what follows instead.\n\n"
    );
    // Names with the same answer together: `axum` (Axum), `rocket` (Rocket): …
    let mut groups: Vec<(&str, Vec<String>)> = Vec::new();
    for (name, origin, instead) in crate::traps::TRAPS {
        let named = format!("`{name}` ({origin})");
        match groups.iter_mut().find(|(text, _)| text == instead) {
            Some((_, names)) => names.push(named),
            None => groups.push((instead, vec![named])),
        }
    }
    for (instead, names) in groups {
        traps.push_str(&format!("- {}: {instead}\n", names.join(", ")));
    }
    out.push(traps);
    out.join("\n")
}
