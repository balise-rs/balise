//! `balise generate resource shops`: a resource to fill in, from the skeletons of
//! `generate/resource/`. Its folder, its `mod` line, and outside its folder, its lines
//! between `balise:shops` marks, above the lines the template left for them
//! (`// balise:generate rows`): in the dev dataset, and with a React front end, its pages,
//! routes and link. Nothing is written when one of these lines is gone.

use std::path::{Path, PathBuf};

use balise_core::error_codes::{CLI0003, CLI0004, CLI0016, CLI0017, CLI0018, CLI0019};
use balise_core::json::Value;
use balise_ts::{Framework, camel};

use crate::args::{Arg, Opt, Parsed};
use crate::commands::remove::{relative, resources, sources};
use crate::dev::docker::Compose;
use crate::style::Painter;
use crate::{Command, Context, Failure, Report, client, project, template};

pub const COMMAND: Command = Command {
    name: "generate",
    summary: "Generate a resource to fill in, `balise generate resource shops`: its routes, inputs and outputs, model and tests, its rows in the dev dataset, and its pages in the front end.",
    arguments: "resource <name>",
    options: &[
        Opt::value(
            "--model",
            "Name",
            &[],
            "its model, when the plural is not formed with `s`: `--model Person` for `people`",
        ),
        Opt::flag(
            "--owned",
            "in an app with users: the rows of each user, who reads and changes theirs only",
        ),
        Opt::flag(
            "--public",
            "in an app with users: rows everyone reads, that a signed-in user writes",
        ),
        Opt::flag(
            "--owner",
            "with `--public`: each row belongs to the user who wrote it, who alone changes it",
        ),
    ],
    for_agents: true,
    tool: Some(&[
        Arg::fixed(&["resource"]),
        Arg::required("name", "the resource, in the singular: `invoice`"),
    ]),
    exclusive: &[&["--owned", "--public"], &["--owned", "--owner"]],
    writes: true,
    run,
};

const EXAMPLE: &str = "balise generate resource shops";

/// Words Rust keeps, which no module can take.
const KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut",
    "pub", "ref", "return", "self", "static", "struct", "super", "trait", "true", "type", "unsafe",
    "use", "where", "while", "abstract", "become", "box", "do", "final", "macro", "override",
    "priv", "try", "typeof", "unsized", "virtual", "yield",
];

/// Names the project uses for something else: its datasets, and the generators' own lines.
const TAKEN: &[&str] = &["seeds", "generate"];

/// The lines generators write above, outside a resource's folder.
const ROWS: &str = "// balise:generate rows";
const IMPORTS: &str = "// balise:generate imports";
const ROUTES: &str = "{/* balise:generate routes */}";
const LINKS: &str = "// balise:generate links";

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    if let Some(kind) = parsed
        .positionals
        .first()
        .filter(|kind| *kind != "resource")
    {
        return Err(Failure::usage(
            CLI0004,
            &[
                ("value", kind),
                ("option", "balise generate"),
                ("expected", "`resource`, then its name"),
            ],
            &[],
        ));
    }
    let name = match parsed.positionals.as_slice() {
        [_, name] => name.as_str(),
        [] | [_] => {
            return Err(Failure::usage(
                CLI0003,
                &[
                    ("command", "generate"),
                    ("missing", "`resource` and the name of the resource"),
                ],
                &[("example", EXAMPLE)],
            ));
        }
        [_, _, extra, ..] => {
            return Err(Failure::usage(
                CLI0004,
                &[
                    ("value", extra),
                    ("option", "balise generate resource"),
                    ("expected", "one resource"),
                ],
                &[],
            ));
        }
    };
    check_name(name)?;
    let model = match parsed.value("--model") {
        Some(model) => check_model(name, model)?,
        None => model_of(name)?,
    };
    let root = project::require(&context.cwd, "generate")?;
    let names = Names::new(name, &model);
    check_taken(&root, &names)?;

    let orm = project::has_orm(&root);
    let react = client::framework(&root) == Some(Framework::React);
    let access = access(parsed, orm && project::has_feature(&root, "auth"), name)?;
    let plan = plan(&root, &names, orm, react, access)?;
    for (path, text) in &plan.files {
        write(path, text)?;
    }
    for (path, text) in &plan.edits {
        write(path, text)?;
    }
    let rust: Vec<&PathBuf> = plan
        .files
        .iter()
        .map(|(path, _)| path)
        .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
        .collect();
    let formatted = format_rust(context, &root, &rust);

    let p = Painter(context.color);
    let written: Vec<String> = plan
        .files
        .iter()
        .map(|(path, _)| relative(&root, path))
        .collect();
    let edited: Vec<String> = plan
        .edits
        .iter()
        .map(|(path, _)| relative(&root, path))
        .collect();
    let mut lines = vec![
        format!("Generated the resource `{name}`, its model `{model}`:"),
        format!("  {}", written.join(", ")),
        format!("  its lines in {}", edited.join(", ")),
    ];
    if let Some(note) = &formatted {
        lines.push(format!("note: {note}"));
    }
    if !react && root.join("frontend").is_dir() {
        lines.push(
            "note: no pages: the generator writes those of a React front end only".to_string(),
        );
    }
    let fill = match orm {
        true => format!(
            "its fields in src/{name}/model.rs, then in its inputs and output in src/{name}/api.rs"
        ),
        false => format!("its output in src/{name}/api.rs, then its routes in src/{name}/mod.rs"),
    };
    match orm {
        // Its table goes into the draft migration, which `check` compares with the models.
        true => lines.push(format!(
            "Next: {}, which writes its table into the draft migration, then {}; then fill in {fill}",
            p.command("balise migrate"),
            p.command("balise check")
        )),
        false => lines.push(format!(
            "Next: {}, then fill in {fill}",
            p.command("balise check")
        )),
    }
    let list = |items: Vec<String>| Value::Array(items.into_iter().map(Value::String).collect());
    Ok(Report::new(
        lines.join("\n"),
        Value::Object(vec![
            ("resource".into(), Value::String(name.to_string())),
            ("model".into(), Value::String(model)),
            ("written".into(), list(written)),
            ("edited".into(), list(edited)),
        ]),
    ))
}

/// Whose rows a resource of the ORM holds, and who writes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    /// The app has no users: everyone reads and writes.
    Open,
    /// Everyone reads, a signed-in user writes.
    Signed,
    /// Everyone reads, and the user who wrote a row alone changes it.
    Written,
    /// Each user's rows.
    Owned,
}

/// The access an app with users asks for, `--owned` or `--public`: never written open there.
fn access(parsed: &Parsed, users: bool, name: &str) -> Result<Access, Failure> {
    if users && parsed.has("--owner") && !parsed.has("--public") {
        return Err(Failure::usage(
            CLI0003,
            &[
                ("command", "generate resource"),
                (
                    "missing",
                    "`--public` with `--owner`: rows everyone reads, which the user who wrote each alone changes; `--owned` is for the rows each user alone reads",
                ),
            ],
            &[(
                "example",
                &format!("balise generate resource {name} --public --owner"),
            )],
        ));
    }
    match (users, parsed.has("--owned"), parsed.has("--public")) {
        (false, false, false) if !parsed.has("--owner") => Ok(Access::Open),
        (false, _, _) => Err(Failure::usage(
            CLI0004,
            &[
                (
                    "value",
                    if parsed.has("--owned") {
                        "--owned"
                    } else if parsed.has("--owner") {
                        "--owner"
                    } else {
                        "--public"
                    },
                ),
                ("option", "balise generate resource"),
                (
                    "expected",
                    "no access: the app has no users, its rows are everyone's",
                ),
            ],
            &[],
        )),
        (true, true, _) => Ok(Access::Owned),
        (true, _, true) if parsed.has("--owner") => Ok(Access::Written),
        (true, _, true) => Ok(Access::Signed),
        (true, false, false) => Err(Failure::usage(
            CLI0003,
            &[
                ("command", "generate resource"),
                (
                    "missing",
                    "whose rows they are, in an app with users: `--owned`, the rows of each user, or `--public`, rows everyone reads and a signed-in user writes",
                ),
            ],
            &[(
                "example",
                &format!("balise generate resource {name} --owned"),
            )],
        )),
    }
}

/// What the resource is called, in each place.
struct Names {
    /// `order_lines`: its folder, module, paths and table.
    resource: String,
    /// `OrderLine`.
    model: String,
    /// `order_line`, for variables.
    snake: String,
    /// `orderLines`: the group of its functions in the client.
    group: String,
    /// `orderLine`, for variables in TypeScript.
    model_camel: String,
}

impl Names {
    fn new(resource: &str, model: &str) -> Names {
        let snake = snake_case(model);
        Names {
            resource: resource.to_string(),
            model: model.to_string(),
            group: camel(resource),
            model_camel: camel(&snake),
            snake,
        }
    }

    fn values(&self) -> Vec<(&'static str, String)> {
        let words = self.resource.replace('_', " ");
        let mut title = words.clone();
        title[..1].make_ascii_uppercase();
        // Its table is the resource's name: said when the model's would be another.
        let table = match plural(&self.snake) == self.resource {
            true => String::new(),
            false => format!(", table = \"{}\"", self.resource),
        };
        vec![
            ("resource", self.resource.clone()),
            ("Model", self.model.clone()),
            ("model", self.snake.clone()),
            ("group", self.group.clone()),
            ("model_camel", self.model_camel.clone()),
            ("resource_words", words),
            ("Title", title),
            ("model_words", self.snake.replace('_', " ")),
            ("a", article(&self.snake).to_string()),
            ("table", table),
        ]
    }

    /// A skeleton, filled for `access`.
    fn fill(&self, path: &str, access: Access) -> String {
        let mut values = self.values();
        values.push((
            "public_attr",
            match access {
                Access::Written => "public, owned_by = User".to_string(),
                _ => "public".to_string(),
            },
        ));
        values.push((
            "public_words",
            match access {
                Access::Signed => ", written by signed-in users".to_string(),
                Access::Written => ", each changed by the user who wrote it".to_string(),
                _ => ": the app has no users; with users, `balise generate resource` asks whose rows they are".to_string(),
            },
        ));
        let values: Vec<(&str, &str)> = values.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let flags = [
            ("open", access == Access::Open),
            ("signed", access == Access::Signed),
            ("written", access == Access::Written),
            (
                "signed_or_written",
                matches!(access, Access::Signed | Access::Written),
            ),
            ("owned", access == Access::Owned),
            ("public", access != Access::Owned),
            ("users", access != Access::Open),
        ];
        template::fill(template::skeleton(path), &values, &flags)
    }
}

/// What to write: new files, and files with their lines added.
struct Plan {
    files: Vec<(PathBuf, String)>,
    edits: Vec<(PathBuf, String)>,
}

fn plan(
    root: &Path,
    names: &Names,
    orm: bool,
    react: bool,
    access: Access,
) -> Result<Plan, Failure> {
    let resource = &names.resource;
    let model = &names.model;
    let kind = if orm { "orm" } else { "plain" };
    let folder = root.join("src").join(resource);
    let mut files = Vec::new();
    for file in ["mod.rs", "api.rs", "model.rs", "tests.rs"] {
        let path = format!("resource/{kind}/{file}");
        if !orm && file == "model.rs" {
            continue;
        }
        files.push((folder.join(file), names.fill(&path, access)));
    }

    let mut edits = Vec::new();
    let main = root.join("src/main.rs");
    let text = std::fs::read_to_string(&main).unwrap_or_default();
    edits.push((main, with_declaration(&text, resource)));

    if orm {
        let seeds = root.join("src/seeds/dev.rs");
        let text = read(root, &seeds)?;
        let text = above(
            root,
            &seeds,
            &text,
            IMPORTS,
            &marked(
                resource,
                &[format!("use crate::{resource}::model::{model};")],
                false,
            ),
        )?;
        let text = above(
            root,
            &seeds,
            &text,
            ROWS,
            &marked(
                resource,
                &match access {
                    // The dev user's, so that signed in as them, the screens have rows.
                    Access::Owned | Access::Written => vec![
                        format!("{model}::fake()"),
                        "    .owned_by(Owner::trusted(ann.id, \"the user of the dev dataset\"))"
                            .to_string(),
                        "    .create_many(db, 20)".to_string(),
                        "    .await?;".to_string(),
                    ],
                    _ => vec![format!("{model}::fake().create_many(db, 20).await?;")],
                },
                false,
            ),
        )?;
        edits.push((seeds, text));
    }

    if react {
        let pages = root.join("frontend/src/pages").join(resource);
        let kept: &[&str] = match orm {
            true => &["List", "Detail", "Form"],
            false => &["List"],
        };
        for page in kept {
            files.push((
                pages.join(format!("{model}{page}.tsx")),
                names.fill(&format!("resource/react/{kind}/{page}.tsx"), access),
            ));
        }
        let mut sorted = kept.to_vec();
        sorted.sort();
        let imports: Vec<String> = sorted
            .iter()
            .map(|page| {
                format!("import {{ {model}{page} }} from \"./pages/{resource}/{model}{page}\";")
            })
            .collect();
        // A page whose routes need a user sends a signed-out visitor to sign in, as the
        // example's: every page of an owned resource, the form of one signed-in users write.
        let signed_in = |page: &str| match access {
            Access::Owned => true,
            Access::Signed | Access::Written => page == "Form",
            Access::Open => false,
        };
        let app = root.join("frontend/src/App.tsx");
        let text = read(root, &app)?;
        // Under a parent route that already needs a user, a page is not guarded twice.
        let guarded = guarded(&text, ROUTES);
        let signed_in = |page: &str| !guarded && signed_in(page);
        let element = |page: &str| match signed_in(page) {
            true => format!("<RequireUser><{model}{page} /></RequireUser>"),
            false => format!("<{model}{page} />"),
        };
        let mut routes = vec![format!(
            "<Route path=\"/{resource}\" element={{{}}} />",
            element("List")
        )];
        if orm {
            routes.push(format!(
                "<Route path=\"/{resource}/new\" element={{{}}} />",
                element("Form")
            ));
            routes.push(format!(
                "<Route path=\"/{resource}/:id\" element={{{}}} />",
                element("Detail")
            ));
        }
        // Outside the resource's marks: another resource may use it, and keeps it.
        let text = match kept.iter().any(|page| signed_in(page))
            && !text.contains("import { RequireUser }")
        {
            true => above(
                root,
                &app,
                &text,
                IMPORTS,
                &["import { RequireUser } from \"./pages/auth/RequireUser\";".to_string()],
            )?,
            false => text,
        };
        let text = above(
            root,
            &app,
            &text,
            IMPORTS,
            &marked(resource, &imports, false),
        )?;
        let text = above(root, &app, &text, ROUTES, &marked(resource, &routes, true))?;
        edits.push((app, text));

        // The home page may be gone, or have no anchor: the link is optional.
        let home = root.join("frontend/src/pages/Home.tsx");
        let text = std::fs::read_to_string(&home)
            .ok()
            .filter(|text| text.lines().any(|line| line.trim() == LINKS));
        if let Some(text) = text {
            let title = names
                .values()
                .into_iter()
                .find(|(key, _)| *key == "Title")
                .map(|(_, title)| title)
                .unwrap_or_default();
            let link = format!("{{ path: \"/{resource}\", title: \"{title}\" }},");
            let text = above(root, &home, &text, LINKS, &marked(resource, &[link], false))?;
            edits.push((home, text));
        }
    }
    Ok(Plan { files, edits })
}

/// Whether the line `anchor` of `text` sits inside a `<Route>` whose `element` has a
/// `RequireUser`. A textual scan, like the marks: a guard inside a layout component is not seen.
fn guarded(text: &str, anchor: &str) -> bool {
    let mut open: Vec<bool> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line == anchor {
            return open.iter().any(|guard| *guard);
        }
        if line.starts_with("//") || line.starts_with("{/*") {
            continue;
        }
        if line.starts_with("</Route>") {
            open.pop();
        } else if line.starts_with("<Route") && !line.ends_with("/>") {
            open.push(line.contains("element=") && line.contains("RequireUser"));
        }
    }
    false
}

/// `lines` between the marks of `resource`, in JSX with `jsx`.
fn marked(resource: &str, lines: &[String], jsx: bool) -> Vec<String> {
    let (open, close) = match jsx {
        true => (
            format!("{{/* balise:{resource} */}}"),
            format!("{{/* /balise:{resource} */}}"),
        ),
        false => (
            format!("// balise:{resource}"),
            format!("// /balise:{resource}"),
        ),
    };
    let mut block = vec![open];
    block.extend(lines.iter().cloned());
    block.push(close);
    block
}

/// `text` with `block` above its line `anchor`, at its indentation; `CLI0019` without it.
fn above(
    root: &Path,
    path: &Path,
    text: &str,
    anchor: &str,
    block: &[String],
) -> Result<String, Failure> {
    let mut out = String::new();
    let mut found = false;
    for line in text.split_inclusive('\n') {
        if !found && line.trim() == anchor {
            found = true;
            let indent = &line[..line.len() - line.trim_start().len()];
            for added in block {
                out.push_str(indent);
                out.push_str(added);
                out.push('\n');
            }
        }
        out.push_str(line);
    }
    match found {
        true => Ok(out),
        false => Err(missing_anchor(root, path, anchor)),
    }
}

fn missing_anchor(root: &Path, path: &Path, anchor: &str) -> Failure {
    let file = relative(root, path);
    Failure::problem(
        CLI0019,
        &[("file", &file), ("anchor", anchor)],
        &[("anchor", anchor)],
    )
}

/// A file that must be there to take the resource's lines.
fn read(root: &Path, path: &Path) -> Result<String, Failure> {
    std::fs::read_to_string(path).map_err(|_| {
        let anchor = match path.extension().is_some_and(|ext| ext == "rs") {
            true => ROWS,
            false => IMPORTS,
        };
        missing_anchor(root, path, anchor)
    })
}

/// `text`, a `main.rs`, declaring `mod <name>;` among the last modules declared on their
/// own, in the order `cargo fmt` keeps them, or first.
fn with_declaration(text: &str, name: &str) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let declared = |i: usize| {
        let line = lines[i].trim();
        let previous = i.checked_sub(1).map(|j| lines[j].trim());
        line.strip_prefix("mod ")
            .and_then(|rest| rest.strip_suffix(';'))
            .filter(|_| !previous.is_some_and(|p| p.starts_with("#[")))
    };
    let at = match (0..lines.len()).rev().find(|i| declared(*i).is_some()) {
        None => 0,
        Some(last) => {
            let mut first = last;
            while first > 0 && declared(first - 1).is_some() {
                first -= 1;
            }
            (first..=last)
                .find(|i| declared(*i).is_some_and(|other| name < other))
                .unwrap_or(last + 1)
        }
    };
    let mut out: String = lines[..at].concat();
    out.push_str(&format!("mod {name};\n"));
    out.push_str(&lines[at..].concat());
    out
}

fn write(path: &Path, text: &str) -> Result<(), Failure> {
    let written = match path.parent() {
        Some(parent) => std::fs::create_dir_all(parent),
        None => Ok(()),
    }
    .and_then(|()| std::fs::write(path, text));
    written.map_err(|error| crate::commands::remove::cannot_write(path, &error))
}

/// The resource's Rust files formatted as `cargo fmt` would, whatever the length of its
/// names: on this machine, or in the dev container. A note when neither can.
fn format_rust(context: &mut Context, root: &Path, files: &[&PathBuf]) -> Option<String> {
    let relative: Vec<String> = files.iter().map(|path| relative(root, path)).collect();
    let mut args = vec!["--edition", "2024"];
    args.extend(relative.iter().map(String::as_str));
    if context.machine.installed("cargo") {
        return context
            .machine
            .run("rustfmt", &args, root)
            .err()
            .map(|cause| format!("rustfmt failed ({cause}): run `cargo fmt`"));
    }
    if context.machine.installed("docker") {
        let formatted = (|| {
            let compose = Compose::new(root, context.machine, false)?;
            let running = compose.running(context.machine)?;
            let (_, output) = compose.run_in(running, "rustfmt \"$@\"", &args)?;
            Ok::<_, Failure>(output.status.success())
        })();
        return match formatted {
            Ok(true) => None,
            _ => Some("not formatted: run `cargo fmt` in the dev container".to_string()),
        };
    }
    Some("not formatted: neither Rust nor Docker is installed".to_string())
}

/// Lowercase letters and `_`, from a letter, in the plural: a module, a path, a prefix of
/// ids.
fn check_name(name: &str) -> Result<(), Failure> {
    let reason = if !name.starts_with(|c: char| c.is_ascii_lowercase()) {
        Some("it must start with a lowercase letter")
    } else if !name.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
        Some("it can only hold lowercase letters and `_`")
    } else if name.ends_with('_') || name.contains("__") {
        Some("each `_` must be between two words")
    } else if KEYWORDS.contains(&name) {
        Some("Rust keeps this word")
    } else if TAKEN.contains(&name) {
        Some("the project uses this name for something else")
    } else {
        None
    };
    match reason {
        Some(reason) => Err(Failure::usage(
            CLI0016,
            &[("name", name), ("reason", reason)],
            &[],
        )),
        None => Ok(()),
    }
}

/// The model `--model` gives: `UpperCamelCase`, letters only.
fn check_model(name: &str, model: &str) -> Result<String, Failure> {
    let valid = model.starts_with(|c: char| c.is_ascii_uppercase())
        && model.chars().all(|c| c.is_ascii_alphabetic());
    match valid {
        true => Ok(model.to_string()),
        false => Err(Failure::usage(
            CLI0018,
            &[
                ("name", name),
                (
                    "reason",
                    &format!("`{model}` is not a name in UpperCamelCase, letters only"),
                ),
            ],
            &[(
                "fix",
                "Give it in UpperCamelCase, letters only: `--model Person` for `people`.",
            )],
        )),
    }
}

/// The model of a resource: its name in the singular, `order_lines` gives `OrderLine`.
fn model_of(name: &str) -> Result<String, Failure> {
    match singular(name) {
        Some(singular) => Ok(upper_camel(&singular)),
        None => Err(Failure::usage(
            CLI0018,
            &[
                ("name", name),
                ("reason", "its last word does not end with `s`"),
            ],
            &[(
                "fix",
                &format!(
                    "If `{name}` names one item, name the resource in the plural, `{name}s`, whose model is `{}`. If it is a plural without `s`, give its model: `balise generate resource {name} --model …` (`--model Person` for `people`).",
                    upper_camel(name)
                ),
            )],
        )),
    }
}

/// The singular whose plural, as the ORM forms it, is `plural`: `categories` gives
/// `category`, `boxes` gives `box`, `shops` gives `shop`.
fn singular(plural: &str) -> Option<String> {
    let candidates = [
        plural.strip_suffix("ies").map(|stem| format!("{stem}y")),
        ["sses", "xes", "zes", "ches", "shes"]
            .iter()
            .find(|end| plural.ends_with(*end))
            .map(|_| plural[..plural.len() - 2].to_string()),
        plural
            .strip_suffix('s')
            .filter(|stem| !stem.ends_with('s'))
            .map(str::to_string),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|singular| !singular.is_empty() && self::plural(singular) == plural)
}

/// The plural the ORM gives a model's table: `order_line` gives `order_lines`, `category`
/// gives `categories`, `address` gives `addresses`.
fn plural(snake: &str) -> String {
    let consonant_y =
        snake.ends_with('y') && !snake[..snake.len() - 1].ends_with(['a', 'e', 'i', 'o', 'u']);
    if consonant_y {
        format!("{}ies", &snake[..snake.len() - 1])
    } else if ["s", "x", "z", "ch", "sh"]
        .iter()
        .any(|end| snake.ends_with(end))
    {
        format!("{snake}es")
    } else {
        format!("{snake}s")
    }
}

/// `an` before `order_line`, `a` before `shop`.
fn article(word: &str) -> &'static str {
    match word.starts_with(['a', 'e', 'i', 'o', 'u']) {
        true => "an",
        false => "a",
    }
}

/// `order_line` as `OrderLine`.
fn upper_camel(snake: &str) -> String {
    snake
        .split('_')
        .map(|word| {
            let mut word = word.to_string();
            if let Some(first) = word.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            word
        })
        .collect()
}

/// `OrderLine` as `order_line`.
fn snake_case(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

/// The folder and the types the resource writes, when something has them already.
fn check_taken(root: &Path, names: &Names) -> Result<(), Failure> {
    let resource = &names.resource;
    let taken = if resources(root).contains(resource) || root.join("src").join(resource).exists() {
        Some(format!("`src/{resource}/` is there"))
    } else {
        let model = &names.model;
        let types = [
            model.clone(),
            format!("{model}View"),
            format!("Create{model}"),
            format!("Update{model}"),
        ];
        sources(root).iter().find_map(|path| {
            let text = std::fs::read_to_string(path).ok()?;
            text.lines().enumerate().find_map(|(i, line)| {
                let words: Vec<&str> = line
                    .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .filter(|word| !word.is_empty())
                    .collect();
                let declared = words.windows(2).find_map(|pair| {
                    (matches!(pair[0], "struct" | "enum" | "type" | "trait")
                        && types.iter().any(|t| t == pair[1]))
                    .then_some(pair[1])
                })?;
                Some(format!(
                    "`{declared}` is declared at {}:{}",
                    relative(root, path),
                    i + 1
                ))
            })
        })
    };
    match taken {
        Some(taken) => Err(Failure::problem(
            CLI0017,
            &[("name", resource), ("taken", &taken)],
            &[],
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_route_under_a_guarded_parent_is_guarded() {
        let anchor = ROUTES;
        let app = |body: &str| format!("<Routes>\n{body}\n  {anchor}\n</Routes>");
        let guard = "<Route element={<RequireUser><Layout /></RequireUser>}>";
        assert!(guarded(&app(&format!("  {guard}")), anchor));
        assert!(!guarded(&app(&format!("  {guard}\n  </Route>")), anchor));
        assert!(!guarded(
            &app("  <Route path=\"/\" element={<RequireUser><A /></RequireUser>} />"),
            anchor
        ));
        assert!(!guarded(&app(&format!("  // {guard}")), anchor));
        assert!(!guarded(&app("  <Route element={<Layout />}>"), anchor));
    }

    #[test]
    fn a_model_is_the_singular_of_its_resource() {
        assert_eq!(model_of("shops").unwrap(), "Shop");
        assert_eq!(model_of("order_lines").unwrap(), "OrderLine");
        assert_eq!(model_of("categories").unwrap(), "Category");
        assert_eq!(model_of("boxes").unwrap(), "Box");
        assert_eq!(model_of("addresses").unwrap(), "Address");
        assert_eq!(model_of("matches").unwrap(), "Match");
        assert_eq!(model_of("houses").unwrap(), "House");
        assert_eq!(model_of("days").unwrap(), "Day");
        let failure = model_of("people").unwrap_err();
        assert_eq!(failure.code.code(), "CLI0018");
        assert!(
            failure.fix.contains(
                "`balise generate resource people --model …` (`--model Person` for `people`)"
            ),
            "{}",
            failure.fix
        );
        // A name in the singular is named in the plural, never given another model.
        let failure = model_of("product").unwrap_err();
        assert!(
            failure.fix.starts_with(
                "If `product` names one item, name the resource in the plural, `products`, whose model is `Product`."
            ),
            "{}",
            failure.fix
        );
        assert!(model_of("address").is_err());
    }

    #[test]
    fn names_are_checked() {
        for (name, reason) in [
            ("Shops", "it must start with a lowercase letter"),
            ("shop2s", "it can only hold lowercase letters and `_`"),
            ("order-lines", "it can only hold lowercase letters and `_`"),
            ("orders_", "each `_` must be between two words"),
            ("order__lines", "each `_` must be between two words"),
            ("types", ""),
            ("type", "Rust keeps this word"),
            ("seeds", "the project uses this name for something else"),
        ] {
            match check_name(name) {
                Ok(()) => assert_eq!(reason, "", "{name}"),
                Err(failure) => assert!(failure.message.ends_with(reason), "{name}"),
            }
        }
        assert!(check_model("people", "Person").is_ok());
        assert!(check_model("people", "person").is_err());
        assert!(check_model("people", "Per_son").is_err());
    }

    #[test]
    fn a_model_whose_plural_is_another_names_its_table() {
        let values = Names::new("people", "Person").values();
        let table = values.iter().find(|(k, _)| *k == "table").unwrap();
        assert_eq!(table.1, ", table = \"people\"");
        let values = Names::new("order_lines", "OrderLine").values();
        assert!(values.contains(&("table", String::new())));
        assert!(values.contains(&("group", "orderLines".to_string())));
        assert!(values.contains(&("model_camel", "orderLine".to_string())));
        assert!(values.contains(&("Title", "Order lines".to_string())));
    }

    #[test]
    fn the_module_is_declared_after_the_others() {
        let main = "mod orders;\n// The datasets\n#[cfg(any(test, feature = \"dev\"))]\nmod seeds;\n\nfn main() {}\n";
        assert_eq!(
            with_declaration(main, "shops"),
            "mod orders;\nmod shops;\n// The datasets\n#[cfg(any(test, feature = \"dev\"))]\nmod seeds;\n\nfn main() {}\n"
        );
        // In the order of `cargo fmt`.
        assert!(
            with_declaration(main, "order_lines").starts_with("mod order_lines;\nmod orders;\n")
        );
        let alone = "// The datasets\n#[cfg(test)]\nmod seeds;\n";
        assert_eq!(
            with_declaration(alone, "shops"),
            "mod shops;\n// The datasets\n#[cfg(test)]\nmod seeds;\n"
        );
    }

    #[test]
    fn lines_go_above_their_anchor_between_marks() {
        let app = "<Routes>\n        {/* balise:generate routes */}\n</Routes>\n";
        let block = marked("shops", &["<Route path=\"/shops\" />".to_string()], true);
        assert_eq!(
            above(
                Path::new("/p"),
                Path::new("/p/App.tsx"),
                app,
                ROUTES,
                &block
            )
            .unwrap(),
            "<Routes>\n        {/* balise:shops */}\n        <Route path=\"/shops\" />\n        {/* /balise:shops */}\n        {/* balise:generate routes */}\n</Routes>\n"
        );
        let failure =
            above(Path::new("/p"), Path::new("/p/App.tsx"), "", ROUTES, &block).unwrap_err();
        assert_eq!(
            failure.message,
            "`App.tsx` has no line `{/* balise:generate routes */}`, where `balise generate` writes"
        );
    }
}
