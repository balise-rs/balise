//! `compile-bench generate`: the reference project.
//!
//! Two variants, each built from a template resource copied once per resource and renamed:
//! - `full`, from the project `balise new` creates with every module: its `orders` resource
//!   is the template, and the rest (`users`, `auth`, seeds, configuration) is kept as is, so
//!   the reference project follows what users start from. The front end is left out: only
//!   Rust is measured.
//! - `web`, from `bench/web-template`, embedded here: routes, extractors, `Input`, `Output`,
//!   without a database. Its results are kept apart from the full variant's.

use std::fs;
use std::io::BufRead;
use std::path::{Path, PathBuf};

use crate::measure::{BODY_MARKER, FIELD_MARKER, MODEL_MARKER, collect_rust_files};

pub const USAGE: &str =
    "compile-bench generate <out> [--variant full|web] [--resources N] [--repository DIR]";

/// The web variant's files, relative to `src` (`../` for the project's root). The template
/// resource is `orders`.
const WEB_TEMPLATE: &[(&str, &str)] = &[
    ("main.rs", include_str!("../../web-template/src/main.rs")),
    (
        "../balise.toml",
        include_str!("../../web-template/balise.toml"),
    ),
    (
        "../budgets.toml",
        include_str!("../../web-template/budgets.toml"),
    ),
    (
        "orders/mod.rs",
        include_str!("../../web-template/src/orders/mod.rs"),
    ),
    (
        "orders/api.rs",
        include_str!("../../web-template/src/orders/api.rs"),
    ),
    (
        "orders/model.rs",
        include_str!("../../web-template/src/orders/model.rs"),
    ),
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Variant {
    Full,
    Web,
}

/// Default number of resources: with `auth`, about 50 routes.
const DEFAULT_RESOURCES: usize = 8;

/// The template resource, as named in the project `balise new` creates.
const TEMPLATE: Names = Names::new("order", "orders", "Order", "Orders", "ORD");

/// Resources of the reference project, the template first.
const RESOURCES: &[Names] = &[
    TEMPLATE,
    Names::new("invoice", "invoices", "Invoice", "Invoices", "INV"),
    Names::new("ticket", "tickets", "Ticket", "Tickets", "TIC"),
    Names::new("project", "projects", "Project", "Projects", "PRJ"),
    Names::new("task", "tasks", "Task", "Tasks", "TSK"),
    Names::new("document", "documents", "Document", "Documents", "DOC"),
    Names::new("payment", "payments", "Payment", "Payments", "PAY"),
    Names::new("shipment", "shipments", "Shipment", "Shipments", "SHP"),
    Names::new("booking", "bookings", "Booking", "Bookings", "BKG"),
    Names::new("review", "reviews", "Review", "Reviews", "REV"),
    Names::new("article", "articles", "Article", "Articles", "ART"),
    Names::new("contract", "contracts", "Contract", "Contracts", "CTR"),
];

/// Identifiers that contain the template's name but belong to Balise's API.
const KEEP: &[&str] = &["order_by"];

#[derive(Clone, Copy)]
struct Names {
    singular: &'static str,
    plural: &'static str,
    pascal: &'static str,
    pascal_plural: &'static str,
    code_prefix: &'static str,
}

impl Names {
    const fn new(
        singular: &'static str,
        plural: &'static str,
        pascal: &'static str,
        pascal_plural: &'static str,
        code_prefix: &'static str,
    ) -> Names {
        Names {
            singular,
            plural,
            pascal,
            pascal_plural,
            code_prefix,
        }
    }
}

pub fn main(mut args: impl Iterator<Item = String>) -> Result<(), String> {
    let mut out = None;
    let mut resources = DEFAULT_RESOURCES;
    let mut repository = PathBuf::from(".");
    let mut variant = Variant::Full;
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--variant" => {
                variant = match value()?.as_str() {
                    "full" => Variant::Full,
                    "web" => Variant::Web,
                    other => return Err(format!("unknown variant `{other}`: full or web")),
                }
            }
            "--resources" => {
                resources = value()?.parse().map_err(|_| "--resources needs a number")?
            }
            "--repository" => repository = value()?.into(),
            _ if out.is_none() => out = Some(PathBuf::from(arg)),
            _ => return Err(format!("unexpected argument `{arg}`")),
        }
    }
    let out = out.ok_or(format!("usage: {USAGE}"))?;
    match variant {
        Variant::Full => generate(&repository, &out, resources)?,
        Variant::Web => generate_web(&repository, &out, resources)?,
    }
    println!(
        "reference project ({variant:?}) with {resources} resources in {}",
        out.display()
    );
    Ok(())
}

/// The first `count` resources, after emptying `out`.
fn prepare(out: &Path, count: usize) -> Result<&'static [Names], String> {
    if count == 0 || count > RESOURCES.len() {
        return Err(format!(
            "--resources must be between 1 and {}",
            RESOURCES.len()
        ));
    }
    if out.exists() {
        fs::remove_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    }
    Ok(&RESOURCES[..count])
}

fn generate(repository: &Path, out: &Path, resources: usize) -> Result<(), String> {
    let resources = prepare(out, resources)?;
    new_project(repository, out)?;

    let manifest = out.join("Cargo.toml");
    write(&manifest, &(read(&manifest)? + "\n[workspace]\n"))?;
    let main = out.join("src/main.rs");
    write(&main, &with_resources(&read(&main)?, resources)?)?;
    let template = out.join("src").join(TEMPLATE.plural);
    for names in &resources[1..] {
        let dir = out.join("src").join(names.plural);
        copy_dir(&template, &dir, |text| rename(text, names))?;
    }
    insert_markers(&template)
}

/// The project `balise new` creates in `out`, with every module and no front end, Balise
/// taken from `repository`.
fn new_project(repository: &Path, out: &Path) -> Result<(), String> {
    let repository = fs::canonicalize(repository)
        .map_err(|e| format!("Balise's repository {}: {e}", repository.display()))?;
    // Next to `out`, so that the project is moved there, not copied.
    let mut staging = out.as_os_str().to_owned();
    staging.push(".new");
    let staging = PathBuf::from(staging);
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| format!("{}: {e}", staging.display()))?;
    let args = [
        "new",
        "reference",
        "--db",
        "postgres",
        "--auth",
        "email",
        "--no-front",
        "--no-input",
        "--balise-path",
        repository
            .to_str()
            .ok_or("the repository's path is not UTF-8")?,
    ];
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let mut input: &[u8] = b"";
    let mut output = Vec::new();
    let mut context = balise_cli::Context {
        cwd: staging.clone(),
        interactive: false,
        input: &mut input as &mut dyn BufRead,
        output: &mut output,
        color: false,
        machine: &CargoOnly,
    };
    let (said, code) = balise_cli::run(&args, &mut context);
    let moved = match code {
        0 => fs::rename(staging.join("reference"), out).map_err(|e| e.to_string()),
        _ => Err(format!("balise new failed: {said}")),
    };
    let _ = fs::remove_dir_all(&staging);
    moved
}

/// The machine of `balise new`: cargo completes the lockfile; neither git nor Docker is
/// needed by a project that is only compiled.
struct CargoOnly;

impl balise_cli::Machine for CargoOnly {
    fn installed(&self, program: &str) -> bool {
        program == "cargo" && balise_cli::System.installed(program)
    }
    fn docker_running(&self) -> bool {
        false
    }
    fn os(&self) -> String {
        std::env::consts::OS.into()
    }
    fn run(&self, program: &str, args: &[&str], dir: &Path) -> Result<(), String> {
        match program {
            "cargo" => balise_cli::System.run(program, args, dir),
            _ => Err(format!("{program} is not run by compile-bench")),
        }
    }
    fn output(
        &self,
        program: &str,
        _: &[&str],
        _: &Path,
        _: &[(String, String)],
    ) -> Result<String, String> {
        Err(format!("{program} is not run by compile-bench"))
    }
}

fn generate_web(repository: &Path, out: &Path, resources: usize) -> Result<(), String> {
    let resources = prepare(out, resources)?;
    let facade = fs::canonicalize(repository.join("crates/balise"))
        .map_err(|e| format!("Balise's facade in {}: {e}", repository.display()))?;
    write(
        &out.join("Cargo.toml"),
        &format!(
            "[package]\nname = \"reference-web\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n\
             [dependencies]\nbalise = {{ path = {:?} }}\n\n[workspace]\n",
            facade.display().to_string()
        ),
    )?;
    // The repository's lockfile: the same dependency versions as Balise's own build.
    copy(&repository.join("Cargo.lock"), &out.join("Cargo.lock"))?;

    for (file, text) in WEB_TEMPLATE {
        if let Some(root_file) = file.strip_prefix("../") {
            write(&out.join(root_file), text)?;
            continue;
        }
        if *file == "main.rs" {
            write(&out.join("src/main.rs"), &with_resources(text, resources)?)?;
            continue;
        }
        let relative = file
            .strip_prefix(&format!("{}/", TEMPLATE.plural))
            .ok_or(format!("{file} is outside the template resource"))?;
        for names in resources {
            let path = out.join("src").join(names.plural).join(relative);
            write(&path, &rename(text, names))?;
        }
    }
    insert_markers(&out.join("src").join(TEMPLATE.plural))
}

/// `main.rs` with one `mod` line per resource instead of the template's.
fn with_resources(text: &str, resources: &[Names]) -> Result<String, String> {
    let template_line = format!("mod {};", TEMPLATE.plural);
    if !text.lines().any(|line| line == template_line) {
        return Err(format!("no `{template_line}` in main.rs"));
    }
    let mods: Vec<String> = resources
        .iter()
        .map(|names| format!("mod {};", names.plural))
        .collect();
    Ok(text.replace(&template_line, &mods.join("\n")))
}

/// Renames every identifier and word derived from the template's name.
fn rename(text: &str, names: &Names) -> String {
    let mut result = String::with_capacity(text.len());
    let mut word = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            word.push(c);
        } else {
            result.push_str(&rename_word(&word, names));
            word.clear();
            result.push(c);
        }
    }
    result.push_str(&rename_word(&word, names));
    result
}

fn rename_word(word: &str, names: &Names) -> String {
    if word.is_empty() || KEEP.contains(&word) {
        return word.to_string();
    }
    // Error codes: `ORD0001` becomes `INV0001`.
    if let Some(digits) = word.strip_prefix(TEMPLATE.code_prefix)
        && !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
    {
        return format!("{}{digits}", names.code_prefix);
    }
    // snake_case: `orders`, `list_shows_only_own_orders`.
    if word.contains('_') || word.chars().all(|c| !c.is_ascii_uppercase()) {
        let segments: Vec<&str> = word
            .split('_')
            .map(|segment| match segment {
                s if s == TEMPLATE.singular => names.singular,
                s if s == TEMPLATE.plural => names.plural,
                s => s,
            })
            .collect();
        return segments.join("_");
    }
    // PascalCase: `Order`, `CreateOrder`, `OrderView`.
    humps(word)
        .into_iter()
        .map(|hump| match hump {
            h if h == TEMPLATE.pascal => names.pascal,
            h if h == TEMPLATE.pascal_plural => names.pascal_plural,
            h => h,
        })
        .collect()
}

/// Splits `CreateOrder` into `Create` and `Order`.
fn humps(word: &str) -> Vec<&str> {
    let mut humps = Vec::new();
    let mut start = 0;
    for (i, c) in word.char_indices().skip(1) {
        if c.is_ascii_uppercase() {
            humps.push(&word[start..i]);
            start = i;
        }
    }
    humps.push(&word[start..]);
    humps
}

/// Marks where `measure` edits: a handler body, an input and the model.
fn insert_markers(resource: &Path) -> Result<(), String> {
    let markers = [
        ("mod.rs", "async fn create(", BODY_MARKER),
        (
            "api.rs",
            &format!("pub struct Create{} {{", TEMPLATE.pascal) as &str,
            FIELD_MARKER,
        ),
        // After the id: a model's first field.
        ("model.rs", "pub id:", MODEL_MARKER),
    ];
    for (file, anchor, marker) in markers {
        let path = resource.join(file);
        let text = read(&path)?;
        let Some(line) = text
            .lines()
            .find(|line| line.trim_start().starts_with(anchor))
        else {
            return Err(format!(
                "no line starting with `{anchor}` in {}",
                path.display()
            ));
        };
        let inside = match line.ends_with('{') {
            true => 4,
            false => 0,
        };
        let indent = line.len() - line.trim_start().len() + inside;
        let marked = text.replacen(line, &format!("{line}\n{}{marker}", " ".repeat(indent)), 1);
        write(&path, &marked)?;
    }
    Ok(())
}

fn copy_dir(from: &Path, to: &Path, transform: impl Fn(&str) -> String) -> Result<(), String> {
    let mut files = Vec::new();
    collect_rust_files(from, &mut files)?;
    for file in files {
        let relative = file.strip_prefix(from).map_err(|e| e.to_string())?;
        write(&to.join(relative), &transform(&read(&file)?))?;
    }
    Ok(())
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    write(to, &read(from)?)
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn generated(name: &str) -> PathBuf {
        let out = std::env::temp_dir().join("compile-bench-tests").join(name);
        generate(&repository(), &out, DEFAULT_RESOURCES).unwrap();
        out
    }

    fn sources(project: &Path) -> Vec<(PathBuf, String)> {
        let mut files = Vec::new();
        collect_rust_files(&project.join("src"), &mut files).unwrap();
        files.sort();
        files
            .into_iter()
            .map(|file| {
                let text = fs::read_to_string(&file).unwrap();
                (file.strip_prefix(project).unwrap().to_path_buf(), text)
            })
            .collect()
    }

    #[test]
    fn renames_every_form_of_the_name() {
        let names = &RESOURCES[1];
        let text = "Order OrderId CreateOrder orders order list_own_orders ORD0001 order_by";
        assert_eq!(
            rename(text, names),
            "Invoice InvoiceId CreateInvoice invoices invoice list_own_invoices INV0001 order_by"
        );
    }

    #[test]
    fn generation_is_deterministic() {
        assert_eq!(sources(&generated("first")), sources(&generated("second")));
    }

    #[test]
    fn has_about_fifty_routes() {
        let project = generated("counts");
        let all: String = sources(&project)
            .into_iter()
            .map(|(_, text)| text)
            .collect();
        let routes = ["#[get(", "#[post(", "#[put(", "#[patch(", "#[delete("]
            .iter()
            .map(|attribute| all.matches(attribute).count())
            .sum::<usize>();
        let models = all.matches("#[derive(Model)]").count();
        assert!((45..=60).contains(&routes), "{routes} routes");
        assert_eq!(
            models,
            DEFAULT_RESOURCES + 1,
            "one model per resource, plus User"
        );
    }

    #[test]
    fn copies_keep_nothing_of_the_template() {
        let project = generated("residue");
        for (path, text) in sources(&project) {
            // The template's own copy, and the files that use it, keep its name.
            if path.starts_with(Path::new("src").join(TEMPLATE.plural))
                || path.starts_with("src/seeds")
                || path == Path::new("src/main.rs")
            {
                continue;
            }
            let renamed = rename(&text, &RESOURCES[1]);
            assert_eq!(
                text,
                renamed,
                "{} still mentions the template",
                path.display()
            );
        }
    }

    #[test]
    fn the_web_variant_has_seven_routes_per_resource_and_its_markers() {
        let project = std::env::temp_dir().join("compile-bench-tests/web");
        generate_web(&repository(), &project, DEFAULT_RESOURCES).unwrap();
        let files = sources(&project);
        let all: String = files.iter().map(|(_, text)| text.as_str()).collect();
        let routes = ["#[get(", "#[post(", "#[patch(", "#[delete("]
            .iter()
            .map(|attribute| all.matches(attribute).count())
            .sum::<usize>();
        assert_eq!(routes, 7 * DEFAULT_RESOURCES);
        for marker in [BODY_MARKER, FIELD_MARKER, MODEL_MARKER] {
            assert_eq!(
                all.matches(marker).count(),
                1,
                "`{marker}` must appear once"
            );
        }
        let main = &files
            .iter()
            .find(|(p, _)| p.ends_with("main.rs"))
            .unwrap()
            .1;
        assert!(main.contains("mod invoices;"), "{main}");
        assert!(project.join("Cargo.lock").exists());
    }

    #[test]
    fn markers_are_in_the_template_copy_only() {
        let project = generated("markers");
        for marker in [BODY_MARKER, FIELD_MARKER, MODEL_MARKER] {
            let count = sources(&project)
                .iter()
                .filter(|(_, text)| text.lines().any(|line| line.trim() == marker))
                .count();
            assert_eq!(count, 1, "`{marker}` must appear once");
        }
    }
}
