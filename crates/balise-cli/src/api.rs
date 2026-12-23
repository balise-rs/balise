//! Balise's API, as the index of this version holds it (`api.json`, generated from the
//! facade's source by a test): `balise search` looks a name up in it, `balise explain api`
//! prints all of it, and `llms.txt` at the root of the repository is rendered from it.

use balise_core::json::{self, Value};

use crate::value::{get, text};

/// The index of this version: one entry per public name of `balise` and per public method of
/// its types.
pub const INDEX: &str = include_str!("api.json");

#[derive(Clone)]
pub struct Item {
    pub name: String,
    pub path: String,
    pub kind: String,
    pub prelude: bool,
    pub signature: String,
    pub doc: String,
    /// For a module, what it holds, as code writes it: `log::info!`.
    pub members: Vec<String>,
    /// Words people use for it: `upload` for `File`.
    pub aliases: Vec<String>,
    /// Its section of `balise explain api`: `http`, `realtime`, `files`, `app`, `commands`, `calls`, `settings`, `tasks`, `data`, `rules`, `query`, `write`, `test`.
    pub section: String,
}

/// The sections of the API, each read whole with `balise explain api <section>`, as the
/// facade declares them with a `// Section: <name>.` line. `rules` is the exception: the
/// options of the derives are in it, whatever the section of their derive.
pub const SECTIONS: &[(&str, &str)] = &[
    (
        "http",
        "routes, what they read and answer, their errors, pages",
    ),
    (
        "realtime",
        "channels pages subscribe to, publishing on them, their sources",
    ),
    (
        "files",
        "files received by a route, stored and sent back: `File`, `StoredFile`",
    ),
    (
        "app",
        "around the routes: state, time, sessions, mails, logs",
    ),
    (
        "commands",
        "commands of the app, run by hand or a script: `Console`, their tests",
    ),
    (
        "calls",
        "calls to other services: `Http`, its answers and event streams",
    ),
    (
        "settings",
        "the app's own settings and secrets: `#[derive(Settings)]`, `Secret`",
    ),
    (
        "tasks",
        "background tasks, startup functions, blocking work",
    ),
    ("data", "models, the database, relations and owners"),
    (
        "rules",
        "the options of `#[input]` and `#[field]`: rules, files, defaults, constraints",
    ),
    (
        "query",
        "the queries of models: filters, sorts, pages, relations",
    ),
    (
        "geo",
        "the places of models: points and polygons, distance and area, spatial filters and sorts",
    ),
    (
        "write",
        "the writes of rows: create, upsert, update, delete, locked rows",
    ),
    (
        "test",
        "the tests: `#[balise::test]`, `TestApp`, factories, assertions",
    ),
    (
        "fakes",
        "fake services, mails and calls recorded in a test: `FakeHttp`, `TestMail`",
    ),
    (
        FRAMEWORKS,
        "names from other frameworks that Balise does not have, and what to write instead",
    ),
];

/// The section that holds no names of Balise: the names agents bring from other frameworks.
pub const FRAMEWORKS: &str = "frameworks";

impl Item {
    /// As code writes it: `#[get]`, `#[derive(Input)]`, `run!`, `Body`.
    pub fn written(&self) -> String {
        match self.kind.as_str() {
            "attribute" => format!("#[{}]", self.name),
            "derive" => format!("#[derive({})]", self.name),
            "macro" => format!("{}!", self.name),
            "option" => self.signature.clone(),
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
            (false, "option") => {
                let owner = match self.name.split_once("::") {
                    Some(("field" | "model" | "relation" | "unique" | "index", _)) => "Model",
                    _ => "Input",
                };
                format!("option of `#[derive({owner})]`")
            }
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
            ("doc".into(), Value::Text(self.doc.clone())),
            ("kind".into(), Value::Text(self.kind.clone())),
            ("name".into(), Value::Text(self.name.clone())),
            ("path".into(), Value::Text(self.path.clone())),
            ("prelude".into(), Value::Bool(self.prelude)),
            ("signature".into(), Value::Text(self.signature.clone())),
            (
                "members".into(),
                Value::Array(self.members.iter().cloned().map(Value::Text).collect()),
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
                members: strings(entry, "members"),
                aliases: strings(entry, "aliases"),
                section: field("section"),
            }
        })
        .collect()
}

fn strings(entry: &Value, key: &str) -> Vec<String> {
    crate::value::array(entry, key)
        .iter()
        .filter_map(|value| match value {
            Value::Text(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// The names agents bring from other frameworks, each with what to write instead: the
/// section `frameworks`, headings at `level`.
pub fn frameworks(level: usize) -> String {
    let heading = "#".repeat(level);
    let mut traps = format!(
        "{heading} Names from other frameworks\n\nNone of these exists in Balise; write what follows instead.\n\n"
    );
    // Names with the same answer together: `axum` (Axum), `rocket` (Rocket): …
    for (instead, names) in crate::traps::grouped() {
        traps.push_str(&format!("- {names}: {instead}\n"));
    }
    traps
}

/// The whole API in Markdown, headings at `level`: each name with how it is reached, its
/// Whether `name` is a type or a function of Balise's API: `Json`, `Body`.
pub fn exists(name: &str) -> bool {
    items(INDEX).iter().any(|item| item.name == name)
}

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
    out.push(frameworks(level));
    out.join("\n")
}

/// The names of Balise a text gives in its code (`PageParams`, `balise::spawn`): how many,
/// and those that are not in the API of this version. For tests: what Balise writes for
/// agents never names an API that does not exist.
#[cfg(test)]
pub fn names_in(text: &str) -> (usize, Vec<String>) {
    let items = items(INDEX);
    // Rust's own names, the `T` of the examples, the `Cron` of the settings example, and the models of the examples with what
    // `#[derive(Model)]` writes for them, their views and inputs.
    let known = [
        "Vec",
        "String",
        "Clone",
        "Debug",
        "Option",
        "Duration",
        "Duration::from_secs",
        "Duration::from_mins",
        "Duration::from_hours",
        "Ok",
        "Err",
        "Some",
        "T",
        // The payload of the example job.
        "ReadListing",
        // The arguments of the example command.
        "ImportPrices",
        "Cron",
        "Order",
        "OrderId",
        "NewOrder",
        "Shop",
        "ShopId",
        "NewShop",
        "ShopView",
        "CreateOrder",
        "OrderView",
        "LineView",
        // The view with `given` fields, and the function `#[derive(Output)]` writes for it.
        "OrderRow",
        "OrderRow::from",
    ];
    let mut checked = 0;
    let mut unknown = Vec::new();
    for code in text.split('`').skip(1).step_by(2) {
        // Without its string literals: `"/orders/{id}"`, `code = "ORD0001"`.
        let code: String = code.split('"').step_by(2).collect();
        let words = code.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != ':');
        for word in words {
            let path = word.strip_prefix("balise::");
            let word = path.unwrap_or(word).trim_matches(':');
            // A type (`PageParams`), or a path of Balise (`balise::spawn`); not a constant
            // or a variable (`BALISE_PORT`).
            let is_name = path.is_some()
                || word.starts_with(|c: char| c.is_ascii_uppercase())
                    && word.chars().any(|c| c.is_ascii_lowercase());
            if word.is_empty() || !is_name || known.contains(&word) {
                continue;
            }
            // What every model of the examples has: `Order::get`, `Order::create`, and its
            // factory, `Order::fake`, which inputs have too.
            if let Some((model, function)) = word.split_once("::")
                && known.contains(&model)
                && [
                    "get",
                    "get_many",
                    "query",
                    "owned_by",
                    "all_owners",
                    "through",
                    "create",
                    "create_many",
                    "upsert",
                    "fake",
                ]
                .contains(&function)
            {
                continue;
            }
            checked += 1;
            // An item, or a member of a module: `TestApp` of `balise::test`, and the
            // methods of its types, `TestFile::sample`.
            let exists = items.iter().any(|item| {
                item.name == word
                    || item.name.ends_with(&format!("::{word}"))
                    || item.members.iter().any(|m| {
                        let m = m.trim_end_matches('!');
                        m == word || m.rsplit("::").next() == Some(word)
                    })
            });
            if !exists {
                unknown.push(format!("{word} (in `{code}`)"));
            }
        }
    }
    (checked, unknown)
}
