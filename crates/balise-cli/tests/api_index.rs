//! The index of `balise search` and `balise explain api` is generated from the facade's
//! source: every public name of `balise` and the public methods of its types, with their
//! signature and doc. It is kept in the repository, embedded in the CLI of each version, and
//! must follow the source, like `llms.txt` at the root of the repository, rendered from it:
//! `UPDATE_API_INDEX=1 cargo test -p balise-cli`.

use std::path::{Path, PathBuf};

use balise_core::json::{Value, write_value};
use proc_macro2::LineColumn;
use syn::spanned::Spanned;
use syn::{Attribute, Expr, ImplItem, Item, Lit, Meta, TraitItem, Type, UseTree, Visibility};

const INDEX: &str = "src/api.json";
const LLMS: &str = "../../llms.txt";

/// A public name of `balise`.
struct Entry {
    name: String,
    path: String,
    kind: &'static str,
    prelude: bool,
    /// As the source declares it: `pub async fn store(mut self, folder: &str) -> …`.
    signature: String,
    doc: String,
    /// For a module, what it holds: `log::info`.
    members: Vec<String>,
    /// Words people use for it, from `#[doc(alias = "upload")]`.
    aliases: Vec<String>,
    /// Its section of `balise explain api`, from the `// Section: <name>.` line above it in
    /// the facade.
    section: String,
}

/// What a name of the facade is, where it is defined.
struct Found {
    kind: &'static str,
    signature: String,
    doc: String,
    aliases: Vec<String>,
    /// The crate's source, and the name it is defined under: its methods are there.
    src: PathBuf,
    ident: String,
}

/// Every name has its section of `balise explain api`, declared in the facade: a name
/// added under no `// Section: <name>.` line, or under an unknown one, fails here.
#[test]
fn every_name_has_a_section() {
    let known: Vec<&str> = balise_cli::API_SECTIONS
        .iter()
        .map(|(name, _)| *name)
        .collect();
    for entry in entries() {
        assert!(
            known.contains(&entry.section.as_str()),
            "`{}` is in no section of `balise explain api` ({:?}): put it under a `// Section: <name>.` line of crates/balise/src/lib.rs, one of {known:?}",
            entry.path,
            entry.section
        );
    }
}

/// What a derive or an attribute says it writes exists in the macros' source: a method
/// renamed or removed there fails here until its doc follows. (A method added there with no
/// doc is not detected: names built from fields, `with_<field>`, make that unreliable.)
#[test]
fn the_methods_derives_write_exist_in_the_macros() {
    let mut source = String::new();
    for file in rust_files(&crates().join("balise-macros/src")) {
        source.push_str(&std::fs::read_to_string(file).unwrap());
    }
    let methods: Vec<&Entry> = entries().iter().filter(|e| e.kind == "method").collect();
    let mut checked = 0;
    for entry in methods.iter().filter(|e| {
        e.signature.starts_with("pub fn ")
            && ["Input::", "Model::", "NewModel::", "User::"]
                .iter()
                .any(|owner| e.name.starts_with(owner))
    }) {
        let method = entry.name.split_once("::").unwrap().1;
        // `with_field` stands for `with_<field>`, written from the field's name.
        let written = method == "with_field" && source.contains("pub fn #with(");
        assert!(
            written
                || source.contains(&format!("fn {method}("))
                || source.contains(&format!("fn {method}<")),
            "`{}` is documented as written by a macro, which has no `fn {method}`",
            entry.name
        );
        checked += 1;
    }
    assert!(checked >= 8, "only {checked} generated methods found");
}

/// The options a derive accepts are the source of `balise search`'s entries for them: one
/// `field::<option>` or `input::<option>` per option of the lists the macros give in their
/// errors, and none for an option the macros no longer have. A new option fails here until it
/// has its bullet under `Options it reads:` in the doc of its derive.
#[test]
fn every_option_of_the_derives_has_an_entry() {
    let entries = entries();
    let sources = [
        (
            "balise-macros/src/model.rs",
            "field",
            vec!["FIELD_ATTRIBUTES"],
        ),
        (
            "balise-macros/src/model.rs",
            "model",
            vec!["MODEL_ATTRIBUTES"],
        ),
        (
            "balise-macros/src/model.rs",
            "relation",
            vec!["RELATION_ATTRIBUTES"],
        ),
        (
            "balise-macros/src/input.rs",
            "input",
            vec!["FIELD_ATTRIBUTES", "STRUCT_ATTRIBUTES"],
        ),
    ];
    let mut checked = 0;
    for (file, attribute, constants) in sources {
        let source = std::fs::read_to_string(crates().join(file)).unwrap();
        let mut declared: Vec<String> = Vec::new();
        for constant in constants {
            // The constant, whether rustfmt put its text on the same line or the next.
            let start = source
                .find(&format!("const {constant}: &str ="))
                .unwrap_or_else(|| panic!("`const {constant}` is not in {file}"));
            let line = source[start..].split(";\n").next().unwrap_or_default();
            // Each option is code in the list: `min`, `length(min = …, max = …)`, `one_of(…)`.
            declared.extend(line.split('`').skip(1).step_by(2).map(|code| {
                code.chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect::<String>()
            }));
        }
        for option in &declared {
            let name = format!("{attribute}::{option}");
            let entry = entries
                .iter()
                .find(|e| e.kind == "option" && e.name == name);
            assert!(
                entry.is_some_and(|e| !e.doc.is_empty()),
                "`#[{attribute}({option})]` is accepted by {file} and has no entry: add a bullet under `Options it reads:` in the doc of its derive in crates/balise-macros/src/lib.rs"
            );
            checked += 1;
        }
        for entry in entries.iter().filter(|e| e.kind == "option") {
            let Some(option) = entry.name.strip_prefix(&format!("{attribute}::")) else {
                continue;
            };
            assert!(
                declared.iter().any(|d| d == option),
                "`{}` is documented, and {file} does not accept `{option}`",
                entry.name
            );
        }
    }
    assert!(checked >= 30, "only {checked} options found");
    let mut names: Vec<&str> = entries
        .iter()
        .filter(|e| e.kind == "option")
        .map(|e| e.name.as_str())
        .collect();
    names.sort_unstable();
    let before = names.len();
    names.dedup();
    assert_eq!(before, names.len(), "two options have the same name");
}

#[test]
fn a_derive_and_its_trait_are_one_entry_without_balises_own_methods() {
    let named: Vec<&str> = entries()
        .iter()
        .filter(|e| e.name == "Input" || e.name.starts_with("Input::"))
        .map(|e| e.name.as_str())
        .collect();
    assert_eq!(named.iter().filter(|name| **name == "Input").count(), 1);
    for own in ["Input::from_fields", "Input::links", "Input::FILES"] {
        assert!(!named.contains(&own), "{own} is Balise's own");
    }
}

#[test]
fn the_api_index_and_llms_txt_follow_the_source() {
    let index = render(entries());
    let llms = balise_cli::llms_txt(&index);
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (file, expected) in [(INDEX, &index), (LLMS, &llms)] {
        let path = root.join(file);
        if std::env::var_os("UPDATE_API_INDEX").is_some() {
            std::fs::write(&path, expected).unwrap();
        }
        let actual = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            actual == *expected,
            "{file} is out of date: UPDATE_API_INDEX=1 cargo test -p balise-cli"
        );
    }
}

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// Read once: the tests of this file share it, and parsing every crate's source is what they cost.
fn entries() -> &'static [Entry] {
    static ENTRIES: std::sync::OnceLock<Vec<Entry>> = std::sync::OnceLock::new();
    ENTRIES.get_or_init(read_entries)
}

fn read_entries() -> Vec<Entry> {
    let (text, facade) = parse(&crates().join("balise/src/lib.rs"));
    // The section of each line of the facade: the last `// Section: <name>.` above it.
    let mut sections = Vec::new();
    let mut current = String::new();
    for line in text.lines() {
        if let Some(rest) = line.trim_start().strip_prefix("// Section: ") {
            current = rest.split('.').next().unwrap_or_default().to_string();
        }
        sections.push(current.clone());
    }
    let prelude: Vec<String> = facade
        .items
        .iter()
        .find_map(|item| match item {
            Item::Mod(module) if module.ident == "prelude" => module.content.as_ref(),
            _ => None,
        })
        .map(|(_, items)| items.iter().flat_map(used_names).collect())
        .unwrap_or_default();
    let mut entries: Vec<Entry> = Vec::new();
    for item in &facade.items {
        let before = entries.len();
        let line = item.span().start().line;
        let section = sections
            .get(line.saturating_sub(1))
            .cloned()
            .unwrap_or_default();
        add(item, &facade, &prelude, &sections, &mut entries);
        // A `// Section:` line inside a module gave the names below it their own.
        for entry in &mut entries[before..] {
            if entry.section.is_empty() {
                entry.section = section.clone();
            }
        }
    }
    entries
}

/// The entries of one item of the facade, its methods and members with it.
fn add(
    item: &Item,
    facade: &syn::File,
    prelude: &[String],
    sections: &[String],
    entries: &mut Vec<Entry>,
) {
    {
        match item {
            Item::Use(item) if is_pub(&item.vis) => {
                for (name, target) in uses(&item.tree, Vec::new()) {
                    let found = resolve(&target, &name);
                    // The trait a derive implements, exported under its name (`Input`), has no
                    // entry of its own: the derive's doc says what it is for.
                    if found.kind == "trait" && derives(&target, facade, &name) {
                        continue;
                    }
                    // The options have their own entries: the derive says which, once.
                    let options = options(&found.doc);
                    entries.push(Entry {
                        prelude: prelude.contains(&name),
                        path: format!("balise::{name}"),
                        name: name.clone(),
                        kind: found.kind,
                        // A name the facade gives another (`Value as JsonValue`) is signed by it.
                        signature: match name == found.ident {
                            true => found.signature,
                            false => found.signature.replacen(&found.ident, &name, 1),
                        },
                        doc: without_options(&found.doc, &options),
                        members: Vec::new(),
                        aliases: found.aliases,
                        section: String::new(),
                    });
                    if matches!(found.kind, "struct" | "enum" | "type" | "trait") {
                        entries.extend(methods(&found.src, &found.ident, &name));
                    }
                    if matches!(found.kind, "derive" | "attribute") {
                        entries.extend(options);
                        entries.extend(generated(&found.doc));
                    }
                }
            }
            Item::Macro(item) if exported(&item.attrs) => {
                let name = item.ident.as_ref().unwrap().to_string();
                entries.push(Entry {
                    path: format!("balise::{name}!"),
                    name,
                    kind: "macro",
                    prelude: false,
                    signature: String::new(),
                    doc: doc(&item.attrs),
                    members: Vec::new(),
                    aliases: aliases(&item.attrs),
                    section: String::new(),
                });
            }
            Item::Mod(module) if is_pub(&module.vis) && !hidden(&module.attrs) => {
                let name = module.ident.to_string();
                let module_doc = doc(&module.attrs);
                if name == "prelude" {
                    entries.push(Entry {
                        path: "balise::prelude".into(),
                        name,
                        kind: "module",
                        prelude: false,
                        signature: String::new(),
                        doc: module_doc,
                        members: Vec::new(),
                        aliases: aliases(&module.attrs),
                        section: String::new(),
                    });
                    return;
                }
                // `log`: one entry with the module's doc, which covers what it re-exports
                // (`log::info!`…), hidden items themselves.
                let items = module.content.as_ref().map(|(_, items)| items.as_slice());
                // A macro of the facade is written with its `!`: `log::info!`.
                let macros: Vec<String> = facade
                    .items
                    .iter()
                    .filter_map(|item| match item {
                        Item::Macro(item) => item.ident.as_ref().map(ToString::to_string),
                        _ => None,
                    })
                    .collect();
                // Each name with the section of its line, which a `// Section:` line inside
                // the module changes for the names below it.
                let module_section = &sections[module.span().start().line.saturating_sub(1)];
                let used: Vec<(String, Vec<String>, String)> = items
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|item| match item {
                        Item::Use(item) => {
                            let line = item.span().start().line.saturating_sub(1);
                            let section = match sections.get(line) {
                                Some(section) if section != module_section => section.clone(),
                                _ => String::new(),
                            };
                            Some(
                                uses(&item.tree, Vec::new())
                                    .into_iter()
                                    .map(move |(name, target)| (name, target, section.clone())),
                            )
                        }
                        _ => None,
                    })
                    .flatten()
                    .collect();
                let mut module_methods = Vec::new();
                let members = used
                    .iter()
                    .map(|(inner, target, section)| {
                        let is_macro = target.last().is_some_and(|t| macros.contains(t));
                        if is_macro {
                            return format!("{name}::{inner}!");
                        }
                        // `query::Query`: its methods are found as `query::Query::filter`.
                        let found = resolve(target, inner);
                        if matches!(found.kind, "derive" | "attribute") {
                            // `#[auth::user]`: the methods it writes.
                            let mut generated = options(&found.doc);
                            generated.extend(self::generated(&found.doc));
                            for method in generated.iter_mut().filter(|e| e.kind != "option") {
                                method.section = section.clone();
                            }
                            module_methods.extend(generated);
                        }
                        if matches!(found.kind, "struct" | "enum" | "trait") {
                            let mut methods =
                                methods(&found.src, &found.ident, &format!("{name}::{inner}"));
                            for method in &mut methods {
                                method.section = section.clone();
                            }
                            module_methods.extend(methods);
                        }
                        format!("{name}::{inner}")
                    })
                    .collect();
                entries.push(Entry {
                    path: format!("balise::{name}"),
                    name,
                    kind: "module",
                    prelude: false,
                    signature: String::new(),
                    doc: module_doc,
                    members,
                    aliases: aliases(&module.attrs),
                    section: String::new(),
                });
                entries.extend(module_methods);
            }
            _ => {}
        }
    }
}

/// Whether the facade also exports, from another path than `target`, the derive `name`.
fn derives(target: &[String], facade: &syn::File, name: &str) -> bool {
    facade.items.iter().any(|item| match item {
        Item::Use(item) if is_pub(&item.vis) => {
            uses(&item.tree, Vec::new()).iter().any(|(used, other)| {
                used == name && other != target && resolve(other, name).kind == "derive"
            })
        }
        _ => false,
    })
}

/// The methods a derive or an attribute writes on the user's type, which no `impl` of the
/// facade shows: the bullets that follow `Methods it writes:` in its doc, each
/// ``- `Type::name(args) -> Return`: what it does``, continued on indented lines.
fn generated(doc: &str) -> Vec<Entry> {
    let mut found: Vec<(String, String)> = Vec::new();
    let mut lines = doc.lines().skip_while(|line| *line != "Methods it writes:");
    lines.next();
    for line in lines {
        match line.strip_prefix("- `") {
            Some(bullet) => {
                let (code, text) = bullet.split_once("`: ").unwrap_or((bullet, ""));
                found.push((code.to_string(), text.to_string()));
            }
            None if line.starts_with("  ") => {
                if let Some((_, text)) = found.last_mut() {
                    text.push(' ');
                    text.push_str(line.trim());
                }
            }
            None => {}
        }
    }
    found
        .into_iter()
        .map(|(code, doc)| {
            let name = code.split('(').next().unwrap_or_default().to_string();
            let (_, method) = name.split_once("::").expect("`Type::method` in a bullet");
            Entry {
                path: format!("balise::{name}"),
                signature: format!("pub fn {method}{}", &code[name.len()..]),
                name,
                kind: "method",
                prelude: false,
                doc,
                members: Vec::new(),
                aliases: Vec::new(),
                section: String::new(),
            }
        })
        .collect()
}

/// The options a derive reads on the user's type, which no item of the facade shows: the
/// bullets between `Options it reads:` and `Methods it writes:` (or the end) of its doc, each
/// ``- `#[field(check = "…")]`: what it does``, continued on indented lines. A line
/// `Search words: a, b.` in a bullet gives its aliases and is not part of its doc. The name
/// is the attribute and the option: `field::check`.
fn options(doc: &str) -> Vec<Entry> {
    let mut found: Vec<(String, String, Vec<String>)> = Vec::new();
    let mut lines = doc.lines().skip_while(|line| *line != "Options it reads:");
    lines.next();
    for line in lines.take_while(|line| *line != "Methods it writes:") {
        match line.strip_prefix("- `") {
            Some(bullet) => {
                let (code, text) = bullet.split_once("`: ").unwrap_or((bullet, ""));
                found.push((code.to_string(), text.to_string(), Vec::new()));
            }
            None if line.starts_with("  ") => {
                let Some((_, text, aliases)) = found.last_mut() else {
                    continue;
                };
                match line.trim().strip_prefix("Search words: ") {
                    Some(words) => aliases.extend(
                        words
                            .trim_end_matches('.')
                            .split(", ")
                            .map(|word| word.trim().to_string()),
                    ),
                    None => {
                        text.push(' ');
                        text.push_str(line.trim());
                    }
                }
            }
            None => {}
        }
    }
    found
        .into_iter()
        .map(|(code, doc, aliases)| {
            // `#[field(check = "…")]`: `field`, then the first word after the parenthesis;
            // for `#[unique(a, b)]` and `#[index(a, b)]` it is a field, so the option is `columns`.
            let attribute = code
                .strip_prefix("#[")
                .and_then(|rest| rest.split_once('('))
                .expect("`#[attribute(option …)]` in a bullet");
            let option: String = attribute
                .1
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            let option = match attribute.0 {
                "unique" | "index" => "columns".to_string(),
                _ => option,
            };
            let name = format!("{}::{option}", attribute.0);
            Entry {
                path: format!("balise::{name}"),
                name,
                kind: "option",
                prelude: false,
                signature: code,
                doc,
                members: Vec::new(),
                aliases,
                section: "rules".into(),
            }
        })
        .collect()
}

/// A derive's doc without the bullets of its options, which are entries of their own: one
/// line names them, so that the doc and the entries are not read twice.
fn without_options(doc: &str, options: &[Entry]) -> String {
    if options.is_empty() {
        return doc.to_string();
    }
    let names: Vec<String> = options
        .iter()
        .map(|option| {
            let (attribute, name) = option.name.split_once("::").unwrap_or_default();
            format!("`#[{attribute}({name})]`")
        })
        .collect();
    let mut out: Vec<String> = Vec::new();
    let mut lines = doc.lines();
    for line in lines.by_ref() {
        if line == "Options it reads:" {
            break;
        }
        out.push(line.to_string());
    }
    out.push(format!(
        "Options it reads, each with its own entry (`balise search <option>`): {}.",
        names.join(", ")
    ));
    // Whatever follows the bullets: the methods it writes.
    let rest: Vec<&str> = lines
        .skip_while(|line| *line != "Methods it writes:")
        .collect();
    if !rest.is_empty() {
        out.push(String::new());
        out.extend(rest.into_iter().map(str::to_string));
    }
    out.join("\n")
}

/// The names a `use` brings, with the path each one comes from.
fn uses(tree: &UseTree, prefix: Vec<String>) -> Vec<(String, Vec<String>)> {
    match tree {
        UseTree::Path(path) => {
            let mut prefix = prefix;
            prefix.push(path.ident.to_string());
            uses(&path.tree, prefix)
        }
        UseTree::Name(name) => {
            let mut target = prefix;
            target.push(name.ident.to_string());
            vec![(name.ident.to_string(), target)]
        }
        UseTree::Rename(rename) => {
            let mut target = prefix;
            target.push(rename.ident.to_string());
            vec![(rename.rename.to_string(), target)]
        }
        UseTree::Group(group) => group
            .items
            .iter()
            .flat_map(|tree| uses(tree, prefix.clone()))
            .collect(),
        UseTree::Glob(_) => Vec::new(),
    }
}

fn used_names(item: &Item) -> Vec<String> {
    match item {
        Item::Use(item) => uses(&item.tree, Vec::new())
            .into_iter()
            .map(|(name, _)| name)
            .collect(),
        _ => Vec::new(),
    }
}

/// What `target` names (`balise_core::extract::Body`), following the re-exports of its
/// crate.
fn resolve(target: &[String], name: &str) -> Found {
    let (krate, rest) = target.split_first().unwrap();
    // `crate::testing::TestApp`: the facade's own.
    let krate = match krate.as_str() {
        "crate" => "balise",
        other => other,
    };
    let src = crates().join(krate.replace('_', "-")).join("src");
    let (item, modules) = rest.split_last().unwrap();
    find(&src, modules, item).unwrap_or_else(|| {
        panic!(
            "`{}` (for `balise::{name}`) is not found",
            target.join("::")
        )
    })
}

/// Looks for `name` in the module `modules` of the crate whose source is `src`.
fn find(src: &Path, modules: &[String], name: &str) -> Option<Found> {
    let mut file = src.join("lib.rs");
    for (i, module) in modules.iter().enumerate() {
        let dir = src.join(modules[..i].join("/"));
        file = match dir.join(format!("{module}.rs")) {
            path if path.is_file() => path,
            _ => dir.join(module).join("mod.rs"),
        };
    }
    let (text, parsed) = parse(&file);
    // `pub struct Body<T>`: from the keyword to the end of the generics.
    let header = |keyword: proc_macro2::Span, ident: &syn::Ident, generics: &syn::Generics| {
        let end = match &generics.gt_token {
            Some(gt) => gt.span().end(),
            None => ident.span().end(),
        };
        format!("pub {}", source(&text, keyword.start(), end))
    };
    for item in &parsed.items {
        let found = match item {
            Item::Struct(item) if item.ident == name => Some((
                "struct",
                &item.attrs,
                header(item.struct_token.span, &item.ident, &item.generics),
            )),
            Item::Enum(item) if item.ident == name => Some((
                "enum",
                &item.attrs,
                header(item.enum_token.span, &item.ident, &item.generics),
            )),
            Item::Trait(item) if item.ident == name => Some((
                "trait",
                &item.attrs,
                header(item.trait_token.span, &item.ident, &item.generics),
            )),
            Item::Type(item) if item.ident == name => Some((
                "type",
                &item.attrs,
                format!(
                    "pub {}",
                    source(&text, item.type_token.span.start(), item.ty.span().end())
                ),
            )),
            Item::Fn(item) => {
                macro_kind(&item.attrs, &item.sig.ident.to_string(), name).map(|kind| {
                    let signature = match kind {
                        "function" => format!(
                            "pub {}",
                            source(&text, item.sig.span().start(), item.sig.span().end())
                        ),
                        _ => String::new(),
                    };
                    (kind, &item.attrs, signature)
                })
            }
            _ => None,
        };
        if let Some((kind, attrs, signature)) = found {
            return Some(Found {
                kind,
                signature,
                doc: doc(attrs),
                aliases: aliases(attrs),
                src: src.to_path_buf(),
                ident: name.to_string(),
            });
        }
        if let Item::Use(item) = item {
            for (used, target) in uses(&item.tree, Vec::new()) {
                if used != name {
                    continue;
                }
                let (first, rest) = target.split_first().unwrap();
                let (inner, path) = rest.split_last().map_or((first, &[][..]), |(i, p)| (i, p));
                let mut modules: Vec<String> = match first.as_str() {
                    "crate" => Vec::new(),
                    "self" => modules.to_vec(),
                    _ => [modules, std::slice::from_ref(first)].concat(),
                };
                if rest.is_empty() {
                    modules.pop();
                }
                modules.extend(path.iter().cloned());
                return find(src, &modules, inner);
            }
        }
    }
    None
}

/// A function's kind: `function`, or the macro it declares (`#[proc_macro_derive(Input)]`
/// on `derive_input` declares `Input`); `None` when it does not declare `name`.
fn macro_kind(attrs: &[Attribute], ident: &str, name: &str) -> Option<&'static str> {
    for attr in attrs {
        let path = attr.path();
        if path.is_ident("proc_macro_attribute") && ident == name {
            return Some("attribute");
        }
        if path.is_ident("proc_macro") && ident == name {
            return Some("macro");
        }
        if path.is_ident("proc_macro_derive")
            && let Meta::List(list) = &attr.meta
            && list.tokens.to_string().split(',').next().map(str::trim) == Some(name)
        {
            return Some("derive");
        }
    }
    (ident == name).then_some("function")
}

fn doc(attrs: &[Attribute]) -> String {
    let lines: Vec<String> = attrs
        .iter()
        .filter(|attr| attr.path().is_ident("doc"))
        .filter_map(|attr| match &attr.meta {
            Meta::NameValue(value) => match &value.value {
                Expr::Lit(lit) => match &lit.lit {
                    Lit::Str(text) => Some(text.value()),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        })
        .map(|line| line.strip_prefix(' ').unwrap_or(&line).to_string())
        .collect();
    clean(&lines.join("\n"))
}

/// The doc as a reader sees it: links as plain names, code blocks without their hidden
/// lines and test markers.
fn clean(doc: &str) -> String {
    let mut out = Vec::new();
    let mut in_code = false;
    for line in doc.lines() {
        if line.starts_with("```") {
            in_code = !in_code;
            out.push("```".to_string());
            continue;
        }
        if in_code {
            if line != "#" && !line.starts_with("# ") {
                out.push(line.to_string());
            }
            continue;
        }
        out.push(line.replace("[`", "`").replace("`]", "`"));
    }
    out.join("\n").trim().to_string()
}

/// The words of `#[doc(alias = "upload")]` and `#[doc(alias("a", "b"))]`.
fn aliases(attrs: &[Attribute]) -> Vec<String> {
    let mut found = Vec::new();
    for attr in attrs.iter().filter(|attr| attr.path().is_ident("doc")) {
        let _ = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("alias") {
                if meta.input.peek(syn::Token![=]) {
                    found.push(meta.value()?.parse::<syn::LitStr>()?.value());
                } else {
                    let content;
                    syn::parenthesized!(content in meta.input);
                    let words = content.parse_terminated(
                        |input: syn::parse::ParseStream| input.parse::<syn::LitStr>(),
                        syn::Token![,],
                    )?;
                    found.extend(words.iter().map(syn::LitStr::value));
                }
            }
            Ok(())
        });
    }
    found
}

fn exported(attrs: &[Attribute]) -> bool {
    attrs
        .iter()
        .any(|attr| attr.path().is_ident("macro_export"))
        && !hidden(attrs)
}

fn hidden(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("doc")
            && matches!(&attr.meta, Meta::List(list) if list.tokens.to_string() == "hidden")
    })
}

fn is_pub(vis: &Visibility) -> bool {
    matches!(vis, Visibility::Public(_))
}

/// The public methods of the type `ident`, from every inherent `impl` of its crate, under the
/// name the facade gives it.
fn methods(src: &Path, ident: &str, name: &str) -> Vec<Entry> {
    let mut found = Vec::new();
    for file in rust_files(src) {
        let (text, parsed) = parse(&file);
        let mut items: Vec<&Item> = parsed.items.iter().collect();
        while let Some(item) = items.pop() {
            match item {
                // `mod io { impl File { … } }`
                Item::Mod(module) => {
                    if let Some((_, inner)) = &module.content {
                        items.extend(inner);
                    }
                }
                // `trait Read { fn get(…) {…} }`: what every model reads its rows with.
                Item::Trait(definition) if definition.ident == ident => {
                    for item in &definition.items {
                        let TraitItem::Fn(method) = item else {
                            continue;
                        };
                        if hidden(&method.attrs) {
                            continue;
                        }
                        let span = method.sig.span();
                        let method_name = method.sig.ident.to_string();
                        found.push((
                            file.clone(),
                            span.start().line,
                            Entry {
                                name: format!("{name}::{method_name}"),
                                path: format!("balise::{name}::{method_name}"),
                                kind: "method",
                                prelude: false,
                                signature: source(&text, span.start(), span.end()),
                                doc: doc(&method.attrs),
                                members: Vec::new(),
                                aliases: aliases(&method.attrs),
                                section: String::new(),
                            },
                        ));
                    }
                }
                Item::Impl(block) if block.trait_.is_none() && self_is(&block.self_ty, ident) => {
                    for item in &block.items {
                        let ImplItem::Fn(method) = item else { continue };
                        if !is_pub(&method.vis) || hidden(&method.attrs) {
                            continue;
                        }
                        let span = method.sig.span();
                        let method_name = method.sig.ident.to_string();
                        found.push((
                            file.clone(),
                            span.start().line,
                            Entry {
                                name: format!("{name}::{method_name}"),
                                path: format!("balise::{name}::{method_name}"),
                                kind: "method",
                                prelude: false,
                                signature: format!(
                                    "pub {}",
                                    source(&text, span.start(), span.end())
                                ),
                                doc: doc(&method.attrs),
                                members: Vec::new(),
                                aliases: aliases(&method.attrs),
                                section: String::new(),
                            },
                        ));
                    }
                }
                _ => {}
            }
        }
    }
    // In the order of the source.
    found.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
    found.into_iter().map(|(_, _, entry)| entry).collect()
}

/// Whether `ty` is the type `ident`, whatever its generics: `Shared<T>`.
fn self_is(ty: &Type, ident: &str) -> bool {
    matches!(ty, Type::Path(path) if path.path.segments.last().is_some_and(|s| s.ident == ident))
}

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            files.extend(rust_files(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
    files
}

/// The source between two positions, on one line.
fn source(text: &str, start: LineColumn, end: LineColumn) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = String::new();
    for line in start.line..=end.line {
        let chars: Vec<char> = lines[line - 1].chars().collect();
        let from = if line == start.line { start.column } else { 0 };
        let to = if line == end.line {
            end.column
        } else {
            chars.len()
        };
        out.push_str(&chars[from..to].iter().collect::<String>());
        out.push(' ');
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    // A parameter list or a `where` clause written over several lines ends with a comma.
    let out = out
        .replace("( ", "(")
        .replace(", )", ")")
        .replace(",)", ")");
    out.trim_end_matches(',').to_string()
}

fn parse(file: &Path) -> (String, syn::File) {
    let text =
        std::fs::read_to_string(file).unwrap_or_else(|error| panic!("{}: {error}", file.display()));
    let parsed =
        syn::parse_file(&text).unwrap_or_else(|error| panic!("{}: {error}", file.display()));
    (text, parsed)
}

/// One entry per line, so that a change of the API is a readable diff.
fn render(entries: &[Entry]) -> String {
    let lines: Vec<String> = entries
        .iter()
        .map(|entry| {
            let value = Value::Object(vec![
                ("name".into(), Value::Text(entry.name.clone())),
                ("path".into(), Value::Text(entry.path.clone())),
                ("kind".into(), Value::Text(entry.kind.into())),
                ("prelude".into(), Value::Bool(entry.prelude)),
                ("signature".into(), Value::Text(entry.signature.clone())),
                ("doc".into(), Value::Text(entry.doc.clone())),
                (
                    "members".into(),
                    Value::Array(entry.members.iter().cloned().map(Value::Text).collect()),
                ),
                (
                    "aliases".into(),
                    Value::Array(entry.aliases.iter().cloned().map(Value::Text).collect()),
                ),
                ("section".into(), Value::Text(entry.section.clone())),
            ]);
            let mut out = String::new();
            write_value(&mut out, &value);
            format!("  {out}")
        })
        .collect();
    format!("[\n{}\n]\n", lines.join(",\n"))
}

/// `#[unique(a, b)]` and `#[index(a, b)]` take a list of fields, which no constant lists: their
/// entries exist, the macros still read both attributes, and `Model` declares no attribute
/// without an entry.
#[test]
fn the_attributes_of_model_have_an_entry() {
    let entries = entries();
    for name in ["unique::columns", "index::columns"] {
        assert!(
            entries.iter().any(|e| e.kind == "option" && e.name == name),
            "`{name}` has no entry: add its bullet under `Options it reads:` of `Model` in crates/balise-macros/src/lib.rs"
        );
    }
    // A key that holds for some rows only is found by what an agent would ask.
    for name in ["unique::columns", "index::columns"] {
        let entry = entries.iter().find(|e| e.name == name).unwrap();
        assert!(
            entry.doc.contains("when("),
            "`{name}` does not say `when(…)`"
        );
    }
    let unique = entries
        .iter()
        .find(|e| e.name == "unique::columns")
        .unwrap();
    assert!(
        unique.aliases.iter().any(|a| a == "only one")
            && unique.aliases.iter().any(|a| a == "soft delete"),
        "`unique::columns` lacks the search words of a partial key"
    );
    let model = std::fs::read_to_string(crates().join("balise-macros/src/model.rs")).unwrap();
    for attribute in ["unique", "index"] {
        assert!(
            model.contains(&format!("is_ident(\"{attribute}\")")),
            "model.rs no longer reads `#[{attribute}(…)]`: remove its entry"
        );
    }
    let lib = std::fs::read_to_string(crates().join("balise-macros/src/lib.rs")).unwrap();
    let declared = lib
        .split("#[proc_macro_derive(Model, attributes(")
        .nth(1)
        .and_then(|rest| rest.split("))]").next())
        .expect("the attributes of `derive(Model)`");
    for attribute in declared.split(',').map(str::trim) {
        let covered = entries
            .iter()
            .any(|e| e.kind == "option" && e.name.starts_with(&format!("{attribute}::")));
        assert!(
            covered,
            "`#[{attribute}(…)]` is an attribute of `derive(Model)` and has no entry: add a bullet under `Options it reads:` in crates/balise-macros/src/lib.rs"
        );
    }
}
