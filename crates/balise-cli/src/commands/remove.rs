//! `balise remove module mail` turns an optional module off (see [`super::remove_module`]).
//!
//! `balise remove resource orders`: removes a resource, its folder, its `mod` line, the
//! blocks marked `balise:orders` elsewhere (in the datasets, and in the front end with its
//! pages' folder), and its tables, by rewriting the draft migration. What another resource uses refuses the removal, with each use.

use std::path::{Path, PathBuf};

use balise_core::error_codes::{CLI0003, CLI0004, CLI0014, CLI0015, CLI0020};
use balise_core::json::Value;
use balise_orm::diff::Decision;

use crate::args::{Arg, Parsed};
use crate::commands::routes::as_text;
use crate::style::Painter;
use crate::value::{array, get};
use crate::{Command, Context, Failure, Report, app, migrations, project};

pub const COMMAND: Command = Command {
    name: "remove",
    summary: "Remove a resource, `balise remove resource orders`: its folder, its `mod` line, its blocks in the datasets and the front end, its pages, and its tables from the draft migration. Or a module, `balise remove module mail`: its feature, its settings, its tables and its blocks of `AGENTS.md`.",
    arguments: "resource <name> | module <name>",
    options: &[],
    for_agents: true,
    tool: Some(&[
        Arg::fixed(&["resource", "module"]),
        Arg::required("name", "the resource: `invoice`, or the module: `mail`"),
    ]),
    exclusive: &[],
    writes: true,
    run,
};

const EXAMPLE: &str = "balise remove resource orders";

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    match parsed.positionals.first().map(String::as_str) {
        Some("module") => return super::remove_module::run(parsed, context),
        Some(kind) if kind != "resource" => {
            return Err(Failure::usage(
                CLI0004,
                &[
                    ("value", kind),
                    ("option", "balise remove"),
                    ("expected", "`resource` or `module`, then its name"),
                ],
                &[],
            ));
        }
        _ => {}
    }
    let name = match parsed.positionals.as_slice() {
        [_, name] => name.as_str(),
        [] | [_] => {
            return Err(Failure::usage(
                CLI0003,
                &[
                    ("command", "remove"),
                    ("missing", "`resource` or `module`, and its name"),
                ],
                &[("example", EXAMPLE)],
            ));
        }
        [_, _, extra, ..] => {
            return Err(Failure::usage(
                CLI0004,
                &[
                    ("value", extra),
                    ("option", "balise remove resource"),
                    ("expected", "one resource"),
                ],
                &[],
            ));
        }
    };
    let root = project::require(&context.cwd, "remove")?;
    let resources = resources(&root);
    if !resources.iter().any(|r| r == name) {
        let known = match resources.is_empty() {
            true => "it has none".to_string(),
            false => format!(
                "it has {}",
                resources
                    .iter()
                    .map(|r| format!("`{r}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        };
        return Err(Failure::problem(
            CLI0014,
            &[("name", name), ("known", &known)],
            &[],
        ));
    }

    // Uses outside the resource refuse the removal: the code would no longer compile.
    let files = sources(&root);
    let uses: Vec<String> = files
        .iter()
        .filter(|path| !path.starts_with(root.join("src").join(name)))
        .flat_map(|path| uses_of(&root, path, name))
        .collect();
    if !uses.is_empty() {
        return Err(Failure::problem(
            CLI0015,
            &[("name", name), ("uses", &uses.join(", "))],
            &[("name", name)],
        ));
    }

    // A mark without its other half: where the lines end would be a guess.
    for path in files.iter().chain(&front_sources(&root)) {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        if let Some((line, what, missing)) = unbalanced(&text, name) {
            let file = relative(&root, path);
            return Err(Failure::problem(
                CLI0020,
                &[
                    ("file", &file),
                    ("line", &line.to_string()),
                    ("what", what),
                    ("name", name),
                    ("missing", missing),
                ],
                &[("name", name)],
            ));
        }
    }

    // Its tables, read from the app before its code goes.
    let mut tables = Vec::new();
    let mut recorded = Vec::new();
    if project::has_orm(&root) {
        let answer = app::ask(context, &root, "remove", &["schema"])?;
        let schema = answer.json("remove")?;
        let folder = format!("src/{name}/");
        let text = |value: &Value, key| get(value, key).and_then(as_text).map(str::to_string);
        tables = array(&schema, "tables")
            .iter()
            .filter(|t| text(t, "location").is_some_and(|l| l.starts_with(&folder)))
            .filter_map(|t| text(t, "name"))
            .collect();
        if !tables.is_empty() {
            let found = migrations::read(&root)?;
            let mut models = migrations::models(&schema)?;
            models.tables.retain(|t| !tables.contains(&t.name));
            // A table a frozen migration created is dropped, which removing it decides.
            let base = found.base(models.engine);
            let given: Vec<Decision> = tables
                .iter()
                .filter(|t| base.table(t).is_some())
                .map(|t| Decision::Drop(t.clone()))
                .collect();
            let rewrite = migrations::rewrite(&found, models, &given, false)?;
            migrations::write_draft(&root, &found, &rewrite)?;
            recorded = given;
        }
    }

    // Then its code.
    let mut removed = vec![format!("src/{name}/")];
    let folder = root.join("src").join(name);
    std::fs::remove_dir_all(&folder).map_err(|error| cannot_write(&folder, &error))?;
    // Its pages, in the front end.
    let pages = root.join("frontend/src/pages").join(name);
    if pages.is_dir() {
        std::fs::remove_dir_all(&pages).map_err(|error| cannot_write(&pages, &error))?;
        removed.push(format!("frontend/src/pages/{name}/"));
    }
    for path in files.iter().chain(&front_sources(&root)) {
        if path.starts_with(&folder) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let relative = relative(&root, path);
        let (mut edited, blocks) = without_blocks(&text, name);
        let mut what = Vec::new();
        if blocks > 0 {
            what.push(match blocks {
                1 => "its block".to_string(),
                n => format!("its {n} blocks"),
            });
        }
        if matches!(relative.as_str(), "src/main.rs" | "src/lib.rs") {
            let (without, declared) = without_declaration(&edited, name);
            if declared {
                edited = without;
                what.push(format!("`mod {name};`"));
            }
        }
        if !what.is_empty() {
            std::fs::write(path, edited).map_err(|error| cannot_write(path, &error))?;
            removed.push(format!("{} in {relative}", what.join(" and ")));
        }
    }

    let p = Painter(context.color);
    let mut lines = vec![format!(
        "Removed the resource `{name}`: {}",
        removed.join(", ")
    )];
    match (tables.is_empty(), recorded.is_empty()) {
        (true, _) => {}
        (false, true) => lines.push(format!(
            "Its tables leave the draft migration: {}",
            quoted(&tables)
        )),
        (false, false) => lines.push(format!(
            "Its tables are dropped by the draft migration: {}; freezing it is a breaking change",
            quoted(&tables)
        )),
    }
    lines.push(format!("Next: {}", p.command("balise check")));
    if resources.len() == 1 {
        lines.push(format!(
            "No resource is left: {} writes one to fill in",
            p.command("balise generate resource <name>")
        ));
    }
    let list = |items: Vec<String>| Value::Array(items.into_iter().map(Value::String).collect());
    Ok(Report::new(
        lines.join("\n"),
        Value::Object(vec![
            ("resource".into(), Value::String(name.to_string())),
            ("removed".into(), list(removed)),
            ("tables".into(), list(tables)),
            (
                "recorded".into(),
                list(recorded.iter().map(Decision::option).collect()),
            ),
        ]),
    ))
}

/// The resources of the project: the folders of `src/` with a `mod.rs`, but the datasets.
pub(crate) fn resources(root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root.join("src")) else {
        return Vec::new();
    };
    let mut found: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().join("mod.rs").is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name != "seeds")
        .collect();
    found.sort();
    found
}

/// Every Rust file of `src/`, in order.
pub(crate) fn sources(root: &Path) -> Vec<PathBuf> {
    fn collect(dir: &Path, files: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                collect(&path, files);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
    }
    let mut files = Vec::new();
    collect(&root.join("src"), &mut files);
    files.sort();
    files
}

/// The TypeScript files of the front end's `src/`, but the generated client.
fn front_sources(root: &Path) -> Vec<PathBuf> {
    fn collect(dir: &Path, files: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                collect(&path, files);
            } else if path
                .extension()
                .is_some_and(|ext| ext == "ts" || ext == "tsx")
            {
                files.push(path);
            }
        }
    }
    let src = root.join("frontend/src");
    let mut files = Vec::new();
    collect(&src, &mut files);
    files.retain(|path| !path.starts_with(src.join("balise")));
    files.sort();
    files
}

pub(crate) fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Where `path` uses the resource `name`, outside its marked blocks and its declaration:
/// `src/seeds/dev.rs:4`.
fn uses_of(root: &Path, path: &Path, name: &str) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let (text, _) = without_blocks(&text, name);
    let paths = [format!("crate::{name}::"), format!("crate::{name};")];
    text.lines()
        .enumerate()
        .filter(|(_, line)| {
            let code = line.split("//").next().unwrap_or_default();
            paths.iter().any(|path| code.contains(path.as_str()))
        })
        .map(|(i, _)| format!("{}:{}", relative(root, path), i + 1))
        .collect()
}

/// The first mark of `name` in `text` without its other half: its line, whether it opens or
/// closes, and what is missing.
fn unbalanced(text: &str, name: &str) -> Option<(usize, &'static str, &'static str)> {
    let open = [
        format!("// balise:{name}"),
        format!("{{/* balise:{name} */}}"),
    ];
    let close = [
        format!("// /balise:{name}"),
        format!("{{/* /balise:{name} */}}"),
    ];
    let mut opened = None;
    for (i, line) in text.lines().enumerate() {
        let marker = line.trim();
        if open.iter().any(|m| m == marker) {
            if let Some(at) = opened {
                return Some((at, "opens", "its closing mark"));
            }
            opened = Some(i + 1);
        } else if close.iter().any(|m| m == marker) {
            match opened.take() {
                Some(_) => {}
                None => return Some((i + 1, "closes", "its opening mark")),
            }
        }
    }
    opened.map(|at| (at, "opens", "its closing mark"))
}

/// `text` without its blocks marked `// balise:<name>` … `// /balise:<name>`, or in JSX
/// `{/* balise:<name> */}` … `{/* /balise:<name> */}`, and how many there were. A mark
/// alone is refused before, by [`unbalanced`].
fn without_blocks(text: &str, name: &str) -> (String, usize) {
    let open = [
        format!("// balise:{name}"),
        format!("{{/* balise:{name} */}}"),
    ];
    let close = [
        format!("// /balise:{name}"),
        format!("{{/* /balise:{name} */}}"),
    ];
    let mut kept = String::new();
    let mut inside = false;
    let mut blocks = 0;
    for line in text.split_inclusive('\n') {
        let marker = line.trim();
        if !inside && open.iter().any(|m| m == marker) {
            inside = true;
            blocks += 1;
        } else if inside && close.iter().any(|m| m == marker) {
            inside = false;
        } else if !inside {
            kept.push_str(line);
        }
    }
    (kept, blocks)
}

/// `text` without `mod <name>;`, and whether it was there.
fn without_declaration(text: &str, name: &str) -> (String, bool) {
    let declared = |line: &str| {
        let code = line.split("//").next().unwrap_or_default();
        let words: Vec<&str> = code.split_whitespace().collect();
        let declaration = format!("{name};");
        matches!(
            words.as_slice(),
            ["mod", d] | ["pub", "mod", d] | ["pub(crate)", "mod", d] if *d == declaration
        )
    };
    let mut found = false;
    let kept: String = text
        .split_inclusive('\n')
        .filter(|line| {
            let matched = declared(line);
            found |= matched;
            !matched
        })
        .collect();
    (kept, found)
}

pub(crate) fn quoted(names: &[String]) -> String {
    names
        .iter()
        .map(|n| format!("`{n}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn cannot_write(path: &Path, error: &std::io::Error) -> Failure {
    Failure::problem(
        balise_core::error_codes::CLI0012,
        &[
            ("path", &path.display().to_string()),
            ("cause", &error.to_string()),
        ],
        &[],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marked_blocks_and_the_declaration_go() {
        let seeds = "use a;\n// balise:orders\nuse crate::orders::model::Order;\n// /balise:orders\nfn dev() {\n    // balise:orders\n    Order::fake();\n    // /balise:orders\n    // balise:shops\n    Shop::fake();\n    // /balise:shops\n}\n";
        let (kept, blocks) = without_blocks(seeds, "orders");
        assert_eq!(unbalanced(seeds, "orders"), None);
        assert_eq!(
            unbalanced("a\n// balise:orders\nb\n", "orders"),
            Some((2, "opens", "its closing mark"))
        );
        assert_eq!(
            unbalanced("a\n  {/* /balise:orders */}\n", "orders"),
            Some((2, "closes", "its opening mark"))
        );
        assert_eq!(unbalanced("// balise:ordersx\n", "orders"), None);
        let app = "<Routes>\n  {/* balise:orders */}\n  <Route path=\"/orders\" />\n  {/* /balise:orders */}\n</Routes>\n";
        assert_eq!(
            without_blocks(app, "orders"),
            ("<Routes>\n</Routes>\n".to_string(), 1)
        );
        assert_eq!(blocks, 2);
        assert_eq!(
            kept,
            "use a;\nfn dev() {\n    // balise:shops\n    Shop::fake();\n    // /balise:shops\n}\n"
        );
        let main = "mod orders;\nmod ordersx;\n#[cfg(test)]\nmod seeds;\n";
        assert_eq!(
            without_declaration(main, "orders"),
            ("mod ordersx;\n#[cfg(test)]\nmod seeds;\n".to_string(), true)
        );
    }
}
