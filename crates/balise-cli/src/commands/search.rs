//! `balise search <name>`: a name in Balise's API, or what to write instead of a name from
//! another framework. Answers from the index of this version, embedded in the CLI: generated
//! from the facade's source, it holds every public name with its doc.

use balise_core::error_codes;
use balise_core::json::{self, Value};
use balise_core::text::closest;

use crate::args::{Arg, Parsed};
use crate::style::Painter;
use crate::value::text;
use crate::{Command, Context, Failure, Report, missing, traps};

pub const COMMAND: Command = Command {
    name: "search",
    summary: "Find a name in Balise's API, with its doc, or what to write instead of a name from another framework: `balise search Json`.",
    arguments: "<name>",
    options: &[],
    for_agents: true,
    tool: Some(&[Arg::required(
        "name",
        "a name of Balise or of another framework (`Body`, `Json`, `spawn`), or a word of what to do (`page`, `file`)",
    )]),
    exclusive: &[],
    run,
};

/// The index: one entry per public name of `balise`.
const INDEX: &str = include_str!("../api.json");

/// At most this many related names.
const SHOWN: usize = 5;

struct Item {
    name: String,
    path: String,
    kind: String,
    prelude: bool,
    doc: String,
}

impl Item {
    /// As code writes it: `#[get]`, `#[derive(Input)]`, `run!`, `Body`.
    fn written(&self) -> String {
        match self.kind.as_str() {
            "attribute" => format!("#[{}]", self.name),
            "derive" => format!("#[derive({})]", self.name),
            "macro" => format!("{}!", self.name),
            _ => self.name.clone(),
        }
    }

    /// How it is reached from a module of the project.
    fn reached(&self) -> String {
        match (self.prelude, self.kind.as_str()) {
            (true, _) => "in the prelude".to_string(),
            (false, "module") => format!("`use {}::*;`", self.path),
            (false, "macro") => format!("`{}`", self.path),
            (false, _) => format!("`use {};`", self.path),
        }
    }

    /// The first paragraph of its doc, on one line.
    fn summary(&self) -> String {
        let first = self.doc.split("\n\n").next().unwrap_or_default();
        first.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn to_value(&self) -> Value {
        Value::Object(vec![
            ("doc".into(), Value::String(self.doc.clone())),
            ("kind".into(), Value::String(self.kind.clone())),
            ("name".into(), Value::String(self.name.clone())),
            ("path".into(), Value::String(self.path.clone())),
            ("prelude".into(), Value::Bool(self.prelude)),
        ])
    }
}

fn index() -> Vec<Item> {
    let Ok(Value::Array(entries)) = json::parse(INDEX.as_bytes()) else {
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
                prelude: matches!(crate::value::get(entry, "prelude"), Some(Value::Bool(true))),
                doc: field("doc"),
            }
        })
        .collect()
}

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let Some(query) = parsed.positionals.first() else {
        return Err(missing("search", "a name", "balise search Json"));
    };
    let p = Painter(context.color);
    let items = index();
    let name = bare(query);
    let version = env!("CARGO_PKG_VERSION");

    // The name itself: its whole doc.
    let exact: Vec<&Item> = {
        let same = |item: &&Item, eq: fn(&str, &str) -> bool| {
            eq(&item.name, &name) || eq(item.name.rsplit("::").next().unwrap_or_default(), &name)
        };
        let found: Vec<&Item> = items.iter().filter(|item| same(item, str::eq)).collect();
        match found.is_empty() {
            true => items
                .iter()
                .filter(|item| same(item, str::eq_ignore_ascii_case))
                .collect(),
            false => found,
        }
    };
    if !exact.is_empty() {
        let text = exact
            .iter()
            .map(|item| {
                format!(
                    "{} · {} · {}\n\n{}",
                    p.bold(&item.written()),
                    item.kind,
                    item.reached(),
                    item.doc
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        return Ok(answer(query, "found", text, &exact, None));
    }

    let related = related(&items, &name);
    // A name from another framework: what to write instead.
    if let Some((trap, origin, instead)) = traps::find_any_case(&name.replace('.', "::")) {
        let mut text = format!(
            "Balise has no `{trap}`: it comes from {origin}.\n\n{}",
            instead
        );
        if !related.is_empty() {
            text.push_str(&format!("\n\nRelated:\n{}", list(&related, p)));
        }
        let trap = Value::Object(vec![
            ("instead".into(), Value::String(instead.into())),
            ("name".into(), Value::String(trap.into())),
            ("origin".into(), Value::String(origin.into())),
        ]);
        return Ok(answer(query, "trap", text, &related, Some(trap)));
    }

    if !related.is_empty() {
        let count = match related.len() {
            1 => "1 result".to_string(),
            n => format!("{n} results"),
        };
        let text = format!(
            "{count} for \"{query}\" in Balise {version}:\n\n{}\n\nThe whole doc of one: `balise search <name>`.",
            list(&related, p)
        );
        return Ok(answer(query, "related", text, &related, None));
    }

    // An error code's title says what went wrong: `balise explain` says more.
    let codes = codes(&name);
    let settings = settings(&name);
    let mut text = format!("Nothing named \"{query}\" in Balise {version}.");
    if !settings.is_empty() {
        text.push_str("\n\nSettings of `balise.toml` about it:\n");
        for (key, expected) in &settings {
            text.push_str(&format!("  {key}  {expected}\n"));
        }
        text.push_str("more: `balise explain config`");
    }
    if !codes.is_empty() {
        text.push_str("\n\nError codes about it:\n");
        for (code, title) in &codes {
            text.push_str(&format!("  {code}  {title}\n"));
        }
        text.push_str("more: `balise explain <CODE>`");
    }
    let names: Vec<&str> = items.iter().map(|item| item.name.as_str()).collect();
    if let Some(close) = closest(&name, &names) {
        text.push_str(&format!(
            "\n\nDid you mean `{close}`? `balise search {close}`"
        ));
    }
    text.push_str(
        "\n\nSearch one name (`Body`, `spawn`), or one word of what to do (`page`, `file`, `state`, `log`).",
    );
    let mut report = answer(query, "none", text, &[], None);
    if let Value::Object(fields) = &mut report.data {
        let pairs = |pairs: &[(&str, &str)], key: &str, value: &str| {
            let items = pairs.iter().map(|(a, b)| {
                Value::Object(vec![
                    (key.to_string(), Value::String(a.to_string())),
                    (value.to_string(), Value::String(b.to_string())),
                ])
            });
            Value::Array(items.collect())
        };
        fields.push(("codes".into(), pairs(&codes, "code", "title")));
        fields.push(("settings".into(), pairs(&settings, "key", "expected")));
    }
    Ok(report)
}

/// The name without what surrounds it in code: `#[derive(Input)]` is `Input`,
/// `balise::spawn()` is `spawn`.
fn bare(query: &str) -> String {
    let mut name = query.trim();
    for prefix in ["#[", "derive(", "balise::"] {
        name = name.strip_prefix(prefix).unwrap_or(name);
    }
    name.trim_end_matches([']', ')', '(', '!', ';'])
        .trim()
        .to_string()
}

/// Whether two words start alike, as `paginate` and `page`: the shorter one, but its last
/// letter, and at most four letters. Words of three letters are too short to tell.
fn alike(word: &str, query: &str) -> bool {
    let shorter = word.len().min(query.len());
    let common = word
        .bytes()
        .zip(query.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    shorter >= 4 && common >= (shorter - 1).min(4)
}

/// The words of a text, in lower case.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
}

/// The names whose name or doc speaks of `query`, best first: a part of their name, then a
/// word of their doc that starts like it (`paginate` finds `page`).
fn related<'a>(items: &'a [Item], query: &str) -> Vec<&'a Item> {
    let query = query.to_ascii_lowercase();
    let mut scored: Vec<(usize, &Item)> = items
        .iter()
        .filter_map(|item| {
            let name = item.name.to_ascii_lowercase();
            let score = if query.len() >= 3 && name.contains(&query)
                || name.len() >= 3 && query.contains(&name)
            {
                3
            } else if words(&name).any(|word| alike(&word, &query)) {
                2
            } else if words(&item.doc).any(|word| alike(&word, &query)) {
                1
            } else {
                return None;
            };
            Some((score, item))
        })
        .collect();
    scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    scored
        .into_iter()
        .take(SHOWN)
        .map(|(_, item)| item)
        .collect()
}

/// Error codes whose title has a word that starts like `query`.
fn codes(query: &str) -> Vec<(&'static str, &'static str)> {
    let query = query.to_ascii_lowercase();
    error_codes::all()
        .filter(|code| words(code.title()).any(|word| alike(&word, &query)))
        .take(SHOWN)
        .map(|code| (code.code(), code.title()))
        .collect()
}

/// Settings whose key has a word that starts like `query`: `timeout` finds
/// `limits.timeout`.
fn settings(query: &str) -> Vec<(&'static str, &'static str)> {
    let query = query.to_ascii_lowercase();
    balise_core::config::SETTINGS
        .iter()
        .filter(|setting| words(setting.key).any(|word| alike(&word, &query)))
        .map(|setting| (setting.key, setting.expected))
        .collect()
}

fn list(items: &[&Item], p: Painter) -> String {
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            format!(
                "{}. {} · {}\n   {}",
                i + 1,
                p.bold(&item.written()),
                item.reached(),
                item.summary()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn answer(query: &str, result: &str, text: String, items: &[&Item], trap: Option<Value>) -> Report {
    let mut data = vec![
        ("query".into(), Value::String(query.into())),
        ("result".into(), Value::String(result.into())),
        (
            "items".into(),
            Value::Array(items.iter().map(|item| item.to_value()).collect()),
        ),
    ];
    if let Some(trap) = trap {
        data.push(("trap".into(), trap));
    }
    Report::new(text, Value::Object(data))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(query: &str) -> (String, String) {
        let parsed = Parsed {
            positionals: vec![query.to_string()],
            ..Parsed::default()
        };
        let mut input: &[u8] = b"";
        let mut output = Vec::new();
        let mut context = Context {
            cwd: std::env::temp_dir(),
            interactive: false,
            input: &mut input,
            output: &mut output,
            color: false,
            machine: &crate::System,
        };
        let report = run(&parsed, &mut context).unwrap();
        let result = text(&report.data, "result").unwrap().to_string();
        (result, report.text)
    }

    #[test]
    fn names_are_found_as_code_writes_them() {
        for query in ["Body", "body", "balise::Body", "Body<T>"] {
            let (result, text) = search(query.trim_end_matches("<T>"));
            assert_eq!(result, "found", "{query}");
            assert!(
                text.starts_with("Body · struct · in the prelude\n\n"),
                "{text}"
            );
        }
        let (_, text) = search("#[derive(Input)]");
        assert!(
            text.starts_with("#[derive(Input)] · derive · in the prelude"),
            "{text}"
        );
        let (_, text) = search("spawn()");
        assert!(
            text.starts_with("spawn · function · `use balise::spawn;`"),
            "{text}"
        );
        let (_, text) = search("info!");
        assert!(
            text.starts_with("log::info! · macro · `balise::log::info!`"),
            "{text}"
        );
    }

    #[test]
    fn a_name_from_another_framework_says_what_to_write() {
        let (result, text) = search("axum::Router");
        assert_eq!(result, "trap");
        assert!(
            text.starts_with("Balise has no `Router`: it comes from Axum."),
            "{text}"
        );
        let (_, text) = search("json");
        assert!(
            text.contains("\n\nRelated:\n1. Body · in the prelude"),
            "{text}"
        );
    }

    #[test]
    fn a_word_finds_what_speaks_of_it() {
        let (result, text) = search("paginate");
        assert_eq!(result, "related");
        assert!(
            text.contains("\n1. PageParams · in the prelude\n"),
            "{text}"
        );
        let (result, text) = search("timeout");
        assert_eq!(result, "none");
        assert!(text.contains("\n  limits.timeout  "), "{text}");
        assert!(text.contains("\n  HTTP0013  Handler timed out\n"), "{text}");
        let (_, text) = search("Bdy");
        assert!(text.contains("Did you mean `Body`?"), "{text}");
    }

    #[test]
    fn words_start_alike_from_four_letters() {
        assert!(alike("page", "paginate"));
        assert!(alike("timeout", "timeouts"));
        assert!(!alike("the", "then"));
        assert!(!alike("order", "other"));
    }
}
