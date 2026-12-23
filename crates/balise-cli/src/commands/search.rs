//! `balise search <name>`: a name in Balise's API, or what to write instead of a name from
//! another framework. Answers from the index of this version, embedded in the CLI: generated
//! from the facade's source, it holds every public name with its doc.

use balise_core::error_codes;
use balise_core::json::Value;
use balise_core::text::closest;

use crate::api::{self, Item};
use crate::args::{Arg, Parsed};
use crate::style::Painter;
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
    writes: false,
    run,
};

/// At most this many related names.
const SHOWN: usize = 5;

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let Some(query) = parsed.positionals.first() else {
        return Err(missing("search", "a name", "balise search Json"));
    };
    let p = Painter(context.color);
    let items = api::items(api::INDEX);
    let name = bare(query);
    let version = env!("CARGO_PKG_VERSION");

    // The name itself: its whole doc.
    let exact: Vec<&Item> = {
        // The name, or what a module holds: `info` is in `log`.
        let same = |item: &&Item, eq: fn(&str, &str) -> bool| {
            let names = std::iter::once(item.name.as_str())
                .chain(item.members.iter().map(|m| m.trim_end_matches('!')));
            // `#[unique(a, b)]` is `unique::columns`: the attribute names it as much as its option.
            let attribute = item
                .name
                .strip_suffix("::columns")
                .filter(|_| item.kind == "option");
            names
                .flat_map(|full| [full, full.rsplit("::").next().unwrap_or_default()])
                .chain(attribute)
                .any(|candidate| eq(candidate, &name))
        };
        // Whatever its case: a type first, `Body` before `.body()`, then as written.
        let mut found: Vec<&Item> = items
            .iter()
            .filter(|item| same(item, str::eq_ignore_ascii_case))
            .collect();
        found.sort_by_key(|item| {
            (
                matches!(item.kind.as_str(), "method" | "module"),
                !same(item, str::eq),
            )
        });
        found
    };
    if !exact.is_empty() {
        let text = exact
            .iter()
            .map(|item| {
                let mut text = format!(
                    "{} · {} · {}",
                    p.bold(&item.written()),
                    item.kind,
                    item.reached()
                );
                if !item.signature.is_empty() {
                    text.push_str(&format!("\n{}", item.signature));
                }
                if !item.doc.is_empty() {
                    text.push_str(&format!("\n\n{}", item.doc));
                }
                text
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        // Another framework's name that Balise has too: what each means.
        let text = match traps::find_any_case(&name) {
            Some(trap) => format!(
                "{text}\n\nNot the `{}` of {}: {}",
                trap.written(),
                trap.origin,
                trap.instead
            ),
            None => text,
        };
        // The same word may mean something else too: `min`, a query's and a field's rule.
        let also: Vec<&Item> = related(&items, &name)
            .into_iter()
            .filter(|item| !exact.iter().any(|e| std::ptr::eq(*e, *item)))
            .take(3)
            .collect();
        let text = match also.is_empty() {
            true => text,
            false => format!("{text}\n\nAlso about \"{query}\":\n{}", list(&also, p)),
        };
        // `timeout` is a method, and a setting and an error too.
        let text = format!("{text}{}", about(&name));
        return Ok(answer(query, "found", text, &exact, None));
    }

    let related = related(&items, &name);
    // A name from another framework: what to write instead.
    if let Some(trap) = traps::find_any_case(&name.replace('.', "::")) {
        // `axum::Json`: Balise has a `Json`, which is not this one.
        let mut text = match crate::api::exists(trap.name) {
            true => format!(
                "`{query}` comes from {}, not Balise.\n\n{}",
                trap.origin, trap.instead
            ),
            false => format!(
                "Balise has no `{}`: it comes from {}.\n\n{}",
                trap.written(),
                trap.origin,
                trap.instead
            ),
        };
        if !related.is_empty() {
            text.push_str(&format!("\n\nRelated:\n{}", list(&related, p)));
        }
        return Ok(answer(query, "trap", text, &related, Some(trap.to_value())));
    }

    // Settings and error codes about it, for the structured answer too.
    let codes = codes(&name);
    let settings = settings(&name);
    let about = about(&name);
    let (result, text) = match related.is_empty() {
        false => {
            let count = match related.len() {
                1 => "1 result".to_string(),
                n => format!("{n} results"),
            };
            let text = format!(
                "{count} for \"{query}\" in Balise {version}:\n\n{}\n\nThe whole doc of one: `balise search <name>`.{about}",
                list(&related, p)
            );
            ("related", text)
        }
        true => {
            let mut text = format!("Nothing named \"{query}\" in Balise {version}.{about}");
            let names: Vec<&str> = items.iter().map(|item| item.name.as_str()).collect();
            if let Some(close) = closest(&name, &names) {
                text.push_str(&format!(
                    "\n\nDid you mean `{close}`? `balise search {close}`"
                ));
            }
            text.push_str(
                "\n\nSearch one name (`Body`, `spawn`), or one word of what to do (`page`, `file`, `state`, `log`).",
            );
            ("none", text)
        }
    };
    let mut report = answer(query, result, text, &related, None);
    if let Value::Object(fields) = &mut report.data {
        let pairs = |pairs: &[(&str, &str)], key: &str, value: &str| {
            let items = pairs.iter().map(|(a, b)| {
                Value::Object(vec![
                    (key.to_string(), Value::Text(a.to_string())),
                    (value.to_string(), Value::Text(b.to_string())),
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
/// `balise::spawn()` is `spawn`, `#[field(check = "…")]` is `check`, `#[model(public)]` is `public`.
fn bare(query: &str) -> String {
    let mut name = query.trim();
    for prefix in [
        "#[",
        "derive(",
        "balise::",
        "field(",
        "input(",
        "model(",
        "relation(",
    ] {
        name = name.strip_prefix(prefix).unwrap_or(name);
    }
    // An option as written in code, `check = "…"` or `length(min = 1)`: its name.
    if let Some((option, _)) = name.split_once(['=', '(']) {
        name = option;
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

/// The names a text gives, `_` included: `min`, `one_of`.
fn names(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
}

/// A name with its words apart: `PageParams` is `Page Params`.
fn camel_spaced(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.char_indices() {
        if c.is_ascii_uppercase() && i > 0 {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// The settings and error codes that speak of `name`: `balise explain` says more.
fn about(name: &str) -> String {
    let codes = codes(name);
    let settings = settings(name);
    let mut about = String::new();
    if !settings.is_empty() {
        about.push_str("\n\nSettings of `balise.toml` about it:\n");
        for (key, expected) in &settings {
            about.push_str(&format!("  {key}  {expected}\n"));
        }
        about.push_str("more: `balise explain config`");
    }
    if !codes.is_empty() {
        about.push_str("\n\nError codes about it:\n");
        for (code, title) in &codes {
            about.push_str(&format!("  {code}  {title}\n"));
        }
        about.push_str("more: `balise explain <CODE>`");
    }
    about
}

/// The names whose name or doc speaks of `query`, best first: a part of their name, then a
/// word of their doc that starts like it (`paginate` finds `page`).
fn related<'a>(items: &'a [Item], query: &str) -> Vec<&'a Item> {
    let query = query.to_ascii_lowercase();
    // An alias of words, `optimistic_locking`, as an agent types it: `optimistic locking`.
    let joined = query.replace([' ', '-'], "_");
    let mut scored: Vec<(usize, &Item)> = items
        .iter()
        .filter_map(|item| {
            let name = item.name.to_ascii_lowercase();
            let score = if item.aliases.iter().any(|alias| {
                let alias = alias.to_ascii_lowercase().replace([' ', '-'], "_");
                // A phrase of a longer question: `min length of a list` has `min length`.
                // One word is not enough, `list` is `Page`'s and every question has some.
                alias == joined
                    || alias.contains('_') && format!("_{joined}_").contains(&format!("_{alias}_"))
            }) {
                4
            } else if query.len() >= 3 && name.contains(&query)
                || name.len() >= 3 && query.contains(&name)
            {
                3
            } else if words(&camel_spaced(&item.name)).any(|word| alike(&word, &query))
                // The exact name in its doc: `one_of` in the rules of `Input`.
                || query.len() >= 3 && names(&item.doc).any(|word| word == query)
            {
                2
            } else if words(&item.doc).any(|word| alike(&word, &query)) {
                1
            } else {
                return None;
            };
            Some((score, item))
        })
        .collect();
    // A type or a function before a method, at the same score.
    scored.sort_by_key(|(score, item)| (std::cmp::Reverse(*score), item.kind == "method"));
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
    balise_core::config::settings()
        .into_iter()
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
        ("query".into(), Value::Text(query.into())),
        ("result".into(), Value::Text(result.into())),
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
    use crate::value::text;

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
            passthrough: false,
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
                text.starts_with("Body · struct · in the prelude\npub struct Body<T>\n\n"),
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
        let (_, text) = search("store");
        assert!(
            text.starts_with("File::store · method · method of `File`\npub async fn store(mut self, folder: &str)"),
            "{text}"
        );
        let (_, text) = search("info!");
        assert!(
            text.starts_with("log · module · `balise::log::debug!`, `balise::log::error!`, `balise::log::info!`, `balise::log::warn!`"),
            "{text}"
        );
    }

    /// The options of `#[field(…)]` and `#[input(…)]` are found by the word an agent has.
    #[test]
    fn an_option_of_a_rule_is_found_by_its_name_or_what_it_does() {
        // The first entry: the first line of an answer, or the first of a list of results.
        let first = |query: &str| {
            let (_, text) = search(query);
            let line = match text.contains(" for \"") {
                true => text.lines().nth(2),
                false => text.lines().next(),
            };
            line.unwrap_or_default().to_string()
        };
        for query in [
            "check",
            "check=",
            "#[field(check = \"x > 0\")]",
            "regex",
            "custom rule",
        ] {
            let line = first(query);
            let line = line.trim_start_matches("1. ");
            assert!(
                line.starts_with("#[field(check = \"…\")] · option"),
                "{query}: {line}"
            );
        }
        // `message` is a method's name too: the option follows it.
        let (_, text) = search("message");
        assert!(
            text.contains("Also about \"message\":")
                && text.contains("#[field(check = \"…\")] · option"),
            "{text}"
        );
        // Both derives have it: the input's first, the model's with it.
        let (_, text) = search("length");
        assert!(
            text.starts_with(
                "#[input(length(min = …, max = …))] · option · option of `#[derive(Input)]`"
            ),
            "{text}"
        );
        assert!(
            text.contains("#[field(length(min = …, max = …))] · option"),
            "{text}"
        );
        let line = first("min length of a list");
        assert!(
            line.trim_start_matches("1. ")
                .starts_with("#[input(length(min = …, max = …))] · option"),
            "{line}"
        );
        // The options, then the methods that share their name.
        let (_, text) = search("fake");
        let option = text.find("#[field(fake = …)] · option").expect(&text);
        let input_option = text.find("#[input(fake = …)] · option").expect(&text);
        assert!(
            option < text.find("Model::fake · method").expect(&text)
                && input_option < text.find("Model::fake · method").expect(&text),
            "{text}"
        );
        assert!(
            text.contains("example.com") && text.contains("#[input(fake = …)]"),
            "{text}"
        );
        for (query, expected) in [
            ("email", "#[input(email)] · option"),
            ("one_of", "#[input(one_of(\"a\", \"b\"))] · option"),
            ("secret", "#[input(secret)] · option"),
            ("max_size", "#[input(max_size = \"2MB\")] · option"),
            ("max_count", "#[input(max_count = …)] · option"),
            (
                "types",
                "#[input(types(\"image/png\", \"image/jpeg\"))] · option",
            ),
            (
                "allow_unknown_fields",
                "#[input(allow_unknown_fields)] · option",
            ),
            (
                "on_delete",
                "#[field(on_delete = restrict | cascade | set_null)] · option",
            ),
            ("sql_type", "#[field(sql_type = \"…\")] · option"),
            ("constraint", "#[field(constraint = \"…\")] · option"),
            ("column", "#[field(column = \"…\")] · option"),
        ] {
            let (_, text) = search(query);
            let line = first(query);
            assert!(
                line.trim_start_matches("1. ").starts_with(expected),
                "{query}: {text}"
            );
        }
        // One word of an alias stays an alias of its own item: `list` is the page's.
        let (_, text) = search("list");
        assert!(!text.contains("option of"), "{text}");
    }

    #[test]
    fn a_name_from_another_framework_says_what_to_write() {
        let (result, text) = search("axum::Router");
        assert_eq!(result, "trap");
        assert!(
            text.starts_with("Balise has no `Router`: it comes from Axum."),
            "{text}"
        );
        // A name Balise has too: Balise's first, then the other framework's.
        let (result, text) = search("json");
        assert_eq!(result, "found");
        assert!(text.starts_with("Json · struct · in the prelude"), "{text}");
        assert!(
            text.contains(
                "\n\nNot the `Json` of Axum and Actix Web: Take a request's body as `Body<T>`"
            ),
            "{text}"
        );
        let (result, text) = search("axum::Json");
        assert_eq!(result, "trap");
        assert!(
            text.starts_with("`axum::Json` comes from Axum and Actix Web, not Balise."),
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
        assert!(
            text.contains("\n2. query::Query::page · method of `query::Query`\n"),
            "{text}"
        );
        let (_, text) = search("timeout");
        assert!(text.contains("\n  limits.timeout  "), "{text}");
        assert!(text.contains("\n  HTTP0013  Handler timed out\n"), "{text}");
        let (_, text) = search("Bdy");
        assert!(text.contains("Did you mean `Body`?"), "{text}");
    }

    /// The rules of a field are in the doc of `Input`: a search for one finds it.
    /// An alias of several words is found as an agent types it, with spaces or hyphens.
    #[test]
    fn an_alias_of_words_is_found_with_spaces() {
        for query in ["optimistic locking", "lost-update", "concurrent edit"] {
            let (result, text) = search(query);
            assert_eq!(result, "related", "{query}");
            assert!(
                text.contains("\n1. query::Locked::unchanged_since · method of `query::Locked`\n"),
                "{query}: {text}"
            );
        }
    }

    /// Calling another service is found by what agents bring from elsewhere.
    #[test]
    fn a_call_to_another_service_is_found_by_its_other_names() {
        for query in ["http client", "http-client", "fetch", "api key", "upstream"] {
            let (result, text) = search(query);
            assert_eq!(result, "related", "{query}");
            assert!(
                text.contains("\n1. Http · in the prelude\n"),
                "{query}: {text}"
            );
        }
        let (result, text) = search("reqwest");
        assert_eq!(result, "trap");
        assert!(text.contains("Call another service with `Http`"), "{text}");
        let (_, text) = search("parse json");
        assert!(text.contains("#[derive(Input)] · in the prelude"), "{text}");
    }

    /// The methods derives write are found by name, with their doc, and the words agents try.
    #[test]
    fn the_methods_derives_write_are_found() {
        let (result, text) = search("apply_to");
        assert_eq!(result, "found");
        assert!(
            text.starts_with("Input::apply_to · method · method of `Input`\npub fn apply_to(&self, row: &mut Model)\n\n"),
            "{text}"
        );
        let (result, text) = search("fake");
        assert_eq!(result, "found");
        assert!(text.contains("Input::fake · method"), "{text}");
        assert!(text.contains("Model::fake · method"), "{text}");
        let (_, text) = search("from_json_text");
        assert!(text.starts_with("Input::from_json_text · method"), "{text}");
        for name in ["authenticate", "redeem", "link"] {
            let (result, text) = search(name);
            assert_eq!(result, "found", "{name}");
            assert!(
                text.contains(&format!("User::{name} · method")),
                "{name}: {text}"
            );
        }
    }

    #[test]
    fn a_token_is_a_bearer_or_a_link_of_a_mail() {
        let (result, text) = search("token");
        assert_eq!(result, "related");
        assert!(text.contains("HttpRequest::bearer"), "{text}");
        assert!(text.contains(" auth · "), "{text}");
        let (_, text) = search("Bearer");
        // Sending a token and reading one: both methods are `bearer`.
        assert!(text.contains("HttpRequest::bearer · method"), "{text}");
        assert!(text.contains("Headers::bearer · method"), "{text}");
        for query in ["api key", "http client"] {
            let (_, text) = search(query);
            assert!(text.contains("\n1. Http · "), "{query}: {text}");
        }
    }

    #[test]
    fn each_option_of_model_relation_unique_and_index_has_its_entry_first() {
        let words = [
            ("owned_by", "#[model(owned_by = User)]"),
            ("owned_through", "#[model(owned_through = order)]"),
            ("table", "#[model(table = \"…\")]"),
            ("prefix", "#[model(prefix = \"…\")]"),
            ("public", "#[model(public)]"),
            ("expected_rows", "#[model(expected_rows = \"250k\")]"),
            ("by", "#[relation(by = field)]"),
            ("unique", "#[unique(a, b)]"),
            ("index", "#[index(a, b)]"),
        ];
        for (query, entry) in words {
            let (result, text) = search(query);
            assert_eq!(result, "found", "{query}");
            let options: Vec<&str> = text
                .lines()
                .filter(|line| line.contains(" · option"))
                .collect();
            // `unique` keeps `#[field(unique)]` beside `#[unique(a, b)]`.
            let wanted = format!("{entry} · option");
            let found = match query {
                "unique" => options.iter().any(|line| line.starts_with(&wanted)),
                _ => options
                    .first()
                    .is_some_and(|line| line.starts_with(&wanted)),
            };
            assert!(found, "{query}: {text}");
        }
        // As written in code.
        for query in [
            "#[model(table = \"x\")]",
            "#[relation(by = shop)]",
            "#[unique(a, b)]",
        ] {
            let (result, _) = search(query);
            assert_eq!(result, "found", "{query}");
        }
    }

    #[test]
    fn a_rule_finds_its_option_and_the_derive_that_reads_it() {
        for rule in ["length", "one_of", "max_size"] {
            let (result, text) = search(rule);
            assert_eq!(result, "found", "{rule}");
            assert!(
                text.contains(" · option · option of `#[derive("),
                "{rule}: {text}"
            );
        }
        // A query's `min` too: the options come before the method.
        let (result, text) = search("min");
        assert_eq!(result, "found");
        assert!(text.starts_with("#[input(min = …)] · option"), "{text}");
        assert!(text.contains("query::Query::min · method"), "{text}");
        // The derive keeps its name, with the options it reads.
        let (_, text) = search("Input");
        assert!(text.contains("`balise search <option>`"), "{text}");
    }

    #[test]
    fn dates_document_parsing_formatting_and_days_from_now() {
        let (result, text) = search("Date");
        assert_eq!(result, "found");
        assert!(text.contains(".parse::<Date>()"), "{text}");
        assert!(text.contains("to_string()"), "{text}");

        let (result, text) = search("DateTime");
        assert_eq!(result, "found");
        assert!(text.contains(".parse::<DateTime>()"), "{text}");
        assert!(text.contains("days_from_now"), "{text}");

        let (result, text) = search("days_from_now");
        assert_eq!(result, "found");
        assert!(
            text.starts_with("DateTime::days_from_now · method"),
            "{text}"
        );

        for query in ["parse", "format", "to_string", "ISO 8601"] {
            let (_, text) = search(query);
            assert!(text.contains("Date ·"), "{query}: {text}");
            assert!(text.contains("DateTime ·"), "{query}: {text}");
            assert!(text.contains("Time ·"), "{query}: {text}");
        }
    }

    #[test]
    fn words_start_alike_from_four_letters() {
        assert!(alike("page", "paginate"));
        assert!(alike("timeout", "timeouts"));
        assert!(!alike("the", "then"));
        assert!(!alike("order", "other"));
    }
}
