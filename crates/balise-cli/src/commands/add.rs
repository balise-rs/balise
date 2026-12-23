//! `balise add npm zod`, `balise add crate serde`: adds a dependency once it is checked. Its
//! name is compared with the most used packages', the version is the newest published 7
//! days ago at least, it runs no script when installed, and has no known advisory. It is
//! installed in the dev container, then what came with it is checked too: advisories, and
//! for crates, versions too recent, pinned to older ones, and code run at compile time.

use std::path::{Path, PathBuf};

use balise_core::error_codes::{
    CLI0002, CLI0003, CLI0004, DEP0001, DEP0005, DEP0006, DEP0007, DEP0008, DEP0009, DEP0011,
    DEP0012, DEP0013,
};
use balise_core::json::{Number, Value};

use crate::args::{Arg, Opt, Parsed};
use crate::dev::docker::Compose;
use crate::registry::{self, Ecosystem, NotPicked, Release};
use crate::style::Painter;
use crate::{Command, Context, Failure, Report, pnpm, project};

pub const COMMAND: Command = Command {
    name: "add",
    summary: "Add a dependency once it is checked, `balise add npm zod` or `balise add crate serde`: a name not made to look like a popular one, the newest version 7 days old, no install script, no known advisory. The only way to add one. `balise add module mail` turns on an optional module (`mail`, `http`, `jobs` or `auth`): its feature, its settings, its allowed commands, its tables and its blocks of `AGENTS.md`. `balise add postgis` switches the dev database of a PostgreSQL project to the PostGIS image that geographic data (`Point`, `Polygon`, geo) needs, checks it, and puts everything back when a step fails.",
    arguments: "npm|crate <package>[@version] | module <name> | postgis",
    options: &[
        Opt::flag(
            "--dev",
            "a dependency of development only: tests, build tools",
        ),
        Opt::flag(
            "--exact-name",
            "the name is the one wanted, though close to a popular package's: checked on its page",
        ),
        Opt::flag(
            "--native",
            "install with this machine's pnpm or cargo, not in the dev container",
        ),
        Opt::value(
            "--from",
            "sender",
            &[],
            "the sender of mails (`Shop <no-reply@example.com>`), with `balise add module mail`",
        ),
    ],
    for_agents: true,
    tool: Some(&[
        Arg::one_of(
            "kind",
            &["npm", "crate", "module", "postgis"],
            true,
            "an npm package, a Rust crate, an optional module (`mail`, `http`, `jobs`, `auth`), or `postgis`: the dev database of a PostgreSQL project switched to PostGIS",
        ),
        Arg::optional(
            "package",
            "its name (and a version if needed: `chart.js@4`), or the module's name (`mail`); not for `postgis`",
        ),
    ]),
    exclusive: &[],
    writes: true,
    run,
};

const EXAMPLE: &str = "balise add npm zod";

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    if parsed.positionals.first().map(String::as_str) == Some("module") {
        return super::add_module::run(parsed, context);
    }
    if parsed.given("--from") {
        return Err(Failure::usage(
            CLI0002,
            &[
                ("option", "--from"),
                ("command", "add"),
                ("suggestion", "; it goes with `balise add module mail`"),
            ],
            &[("command", "add")],
        ));
    }
    if parsed.positionals.first().map(String::as_str) == Some("postgis") {
        if let Some(extra) = parsed.positionals.get(1) {
            return Err(Failure::usage(
                CLI0004,
                &[
                    ("value", extra),
                    ("option", "balise add postgis"),
                    ("expected", "no package: `balise add postgis` takes none"),
                ],
                &[],
            ));
        }
        let root = project::require(&context.cwd, "add")?;
        return crate::postgis::run(context, &root);
    }
    let (ecosystem, package) = match parsed.positionals.as_slice() {
        [ecosystem, package] => (ecosystem_of(ecosystem)?, package.as_str()),
        [ecosystem] => {
            ecosystem_of(ecosystem)?;
            return Err(missing("the package"));
        }
        [] => return Err(missing("`npm`, `crate`, `module` or `postgis`")),
        [_, _, extra, ..] => {
            return Err(Failure::usage(
                CLI0004,
                &[
                    ("value", extra),
                    ("option", "balise add"),
                    ("expected", "one package"),
                ],
                &[],
            ));
        }
    };
    let root = project::require(&context.cwd, "add")?;
    if ecosystem == Ecosystem::Npm && !root.join("frontend/package.json").is_file() {
        return Err(Failure::usage(
            CLI0004,
            &[
                ("value", "npm"),
                ("option", "balise add"),
                (
                    "expected",
                    "`crate`: the project has no front end, `frontend/package.json`",
                ),
            ],
            &[],
        ));
    }
    let (name, asked) = registry::wanted(package);
    let installer = Installer::of(context, &root, ecosystem, parsed.has("--native"))?;
    let machine = context.machine;
    let eco = ecosystem.name();

    // The name, before anything is asked of its registry.
    let close = registry::close_to(ecosystem, name);
    if let Some(popular) = close
        && !parsed.has("--exact-name")
    {
        return Err(Failure::problem(
            DEP0007,
            &[
                ("name", name),
                ("popular", popular),
                ("kind", ecosystem.kind()),
            ],
            &[("name", name), ("popular", popular), ("ecosystem", eco)],
        ));
    }
    let not_found = |shown: &str| {
        Failure::problem(
            DEP0005,
            &[("name", shown), ("registry", ecosystem.registry())],
            &[("site", &ecosystem.page(name))],
        )
    };
    let Some(releases) = registry::releases(machine, &root, ecosystem, name)? else {
        return Err(not_found(name));
    };
    let now = registry::now();
    let release = match registry::pick(&releases, asked, now) {
        Ok(release) => release,
        Err(NotPicked::NoSuch) => {
            return Err(not_found(
                &asked.map_or(name.to_string(), |a| format!("{name}@{a}")),
            ));
        }
        Err(NotPicked::TooRecent(newest)) => {
            let asked = asked.map_or(String::new(), |a| format!(" matching `@{a}`"));
            return Err(Failure::problem(
                DEP0006,
                &[("name", name), ("asked", &asked)],
                &[
                    ("newest", &format!("`{}`", newest.version)),
                    ("age", &registry::age(newest.published, now)),
                    ("ecosystem", eco),
                    ("name", name),
                ],
            ));
        }
    };
    let version = release.version.as_str();
    if !release.scripts.is_empty() {
        let settings = std::fs::read_to_string(root.join(pnpm::WORKSPACE)).unwrap_or_default();
        if !pnpm::allows_build(&settings, name) {
            return Err(Failure::problem(
                DEP0009,
                &[
                    ("name", name),
                    ("version", version),
                    ("scripts", &release.scripts.join(", ")),
                ],
                &[("name", name)],
            ));
        }
    }
    let direct = [(name.to_string(), version.to_string())];
    let advised = registry::advisories(machine, &root, ecosystem, &direct)?;
    if let Some(advisories) = advised.first().filter(|a| !a.is_empty()) {
        return Err(Failure::problem(
            DEP0008,
            &[
                ("name", name),
                ("version", version),
                ("advisories", &advisories.join("; ")),
            ],
            &[("ecosystem", eco), ("name", name)],
        ));
    }

    // Installed, then what came with it.
    let added = match ecosystem {
        Ecosystem::Npm => add_npm(
            context,
            &root,
            &installer,
            name,
            version,
            parsed.has("--dev"),
        )?,
        Ecosystem::Crate => add_crate(
            context,
            &root,
            &installer,
            name,
            version,
            parsed.has("--dev"),
        )?,
    };
    let came: Vec<(String, String)> = added
        .came
        .iter()
        .filter(|(n, _)| n != name)
        .cloned()
        .collect();
    let advised: Vec<(String, Vec<String>)> =
        registry::advisories(machine, &root, ecosystem, &came)?
            .into_iter()
            .zip(&came)
            .filter(|(advisories, _)| !advisories.is_empty())
            .map(|(advisories, (n, v))| (format!("{n}@{v}"), advisories))
            .collect();

    Ok(report(
        ecosystem,
        name,
        release,
        now,
        close.filter(|_| parsed.has("--exact-name")),
        &came,
        &advised,
        &added,
        crate::decisions::who(&root, "dependency"),
        crate::decisions::approvals(&root),
        Painter(context.color),
    ))
}

fn ecosystem_of(text: &str) -> Result<Ecosystem, Failure> {
    match text {
        "npm" => Ok(Ecosystem::Npm),
        "crate" => Ok(Ecosystem::Crate),
        other => Err(Failure::usage(
            CLI0004,
            &[
                ("value", other),
                ("option", "balise add"),
                (
                    "expected",
                    "`npm` for the front end, `crate` for the Rust code, `module` for an optional module, or `postgis`",
                ),
            ],
            &[],
        )),
    }
}

fn missing(what: &str) -> Failure {
    Failure::usage(
        CLI0003,
        &[("command", "add"), ("missing", what)],
        &[("example", EXAMPLE)],
    )
}

/// Where pnpm and cargo run: in the dev container when Docker is installed, else on this
/// machine.
enum Installer {
    Here,
    Container(Box<Compose>, bool),
}

impl Installer {
    fn of(
        context: &Context,
        root: &Path,
        ecosystem: Ecosystem,
        native: bool,
    ) -> Result<Installer, Failure> {
        let machine = context.machine;
        if !native && machine.installed("docker") {
            let compose = Compose::new(root, machine, context.color)?;
            let running = compose.running(machine)?;
            return Ok(Installer::Container(Box::new(compose), running));
        }
        let (tool, url) = match ecosystem {
            Ecosystem::Npm => ("pnpm", "https://pnpm.io/installation"),
            Ecosystem::Crate => ("cargo", "https://rustup.rs"),
        };
        if machine.installed(tool) {
            return Ok(Installer::Here);
        }
        Err(Failure::problem(
            DEP0011,
            &[("ecosystem", ecosystem.name()), ("tool", tool)],
            &[("tool", tool), ("url", url)],
        ))
    }

    /// Runs `program` with `args` in `dir`, relative to the project: what it wrote, or why
    /// it failed.
    fn run(
        &self,
        context: &Context,
        root: &Path,
        dir: &str,
        program: &str,
        args: &[&str],
    ) -> Result<Result<String, String>, Failure> {
        match self {
            Installer::Here => Ok(context.machine.output(program, args, &root.join(dir), &[])),
            Installer::Container(compose, running) => {
                let script = format!("cd ./{dir} && exec {program} \"$@\"");
                compose.output_in(*running, &script, args)
            }
        }
    }
}

/// Runs cargo with its arguments: what it wrote, or why it failed.
type Cargo<'a> = dyn Fn(&[&str]) -> Result<Result<String, String>, Failure> + 'a;

/// What adding changed: the packages the lockfile has now that it did not, the crates too
/// recent pinned to older versions, and those that run code at compile time.
struct Added {
    file: &'static str,
    came: Vec<(String, String)>,
    pinned: Vec<String>,
    compile_time: Vec<String>,
    not_pinned: Vec<String>,
}

/// The files adding changes, kept to be put back when it fails.
struct Kept(Vec<(PathBuf, Option<Vec<u8>>)>);

impl Kept {
    fn of(root: &Path, files: &[&Path]) -> Kept {
        Kept(
            files
                .iter()
                .map(|file| {
                    let path = root.join(file);
                    let content = std::fs::read(&path).ok();
                    (path, content)
                })
                .collect(),
        )
    }

    fn put_back(&self) {
        for (path, content) in &self.0 {
            let _ = match content {
                Some(content) => std::fs::write(path, content),
                None => std::fs::remove_file(path),
            };
        }
    }
}

fn add_npm(
    context: &Context,
    root: &Path,
    installer: &Installer,
    name: &str,
    version: &str,
    dev: bool,
) -> Result<Added, Failure> {
    const LOCK: &str = "frontend/pnpm-lock.yaml";
    let kept = Kept::of(root, &[Path::new("frontend/package.json"), Path::new(LOCK)]);
    let before = npm_locked(root);
    let spec = format!("{name}@{version}");
    let mut args = vec!["add", "--save-exact"];
    if dev {
        args.push("--save-dev");
    }
    args.push(&spec);
    if let Err(said) = installer.run(context, root, "frontend", "pnpm", &args)? {
        kept.put_back();
        return Err(match pnpm::refusal(&said) {
            // Too recent, but not the package asked for: one that came with it.
            Some(refusal) if refusal.code == DEP0001 && !refusal.names.contains(&spec) => {
                Failure::problem(
                    DEP0013,
                    &[
                        ("packages", &refusal.packages),
                        ("name", name),
                        ("version", version),
                    ],
                    &[("name", name), ("version", version)],
                )
            }
            Some(refusal) => {
                Failure::problem(refusal.code, &[("packages", &refusal.packages)], &[])
            }
            None => failed(&format!("pnpm add {spec}"), &said),
        });
    }
    let came = npm_locked(root)
        .into_iter()
        .filter(|entry| !before.contains(entry))
        .collect();
    Ok(Added {
        file: "frontend/package.json",
        came,
        pinned: Vec::new(),
        compile_time: Vec::new(),
        not_pinned: Vec::new(),
    })
}

fn add_crate(
    context: &Context,
    root: &Path,
    installer: &Installer,
    name: &str,
    version: &str,
    dev: bool,
) -> Result<Added, Failure> {
    // In a workspace, the lockfile is at its root.
    let lock = crate::project::workspace_root(root).join("Cargo.lock");
    let kept = Kept::of(root, &[Path::new("Cargo.toml"), &lock]);
    let before = cargo_locked(root);
    let spec = format!("{name}@{version}");
    let mut args = vec!["add", spec.as_str()];
    if dev {
        args.push("--dev");
    }
    let cargo = |args: &[&str]| installer.run(context, root, ".", "cargo", args);
    if let Err(said) = cargo(&args)? {
        kept.put_back();
        return Err(failed(&format!("cargo add {spec}"), &said));
    }
    // Cargo takes the newest version the requirement accepts: the one checked instead.
    let locked: Vec<String> = cargo_locked(root)
        .into_iter()
        .filter(|(n, _)| n == name)
        .map(|(_, v)| v)
        .collect();
    if let [other] = locked.as_slice()
        && other != version
    {
        let package = format!("{name}@{other}");
        if let Err(said) = cargo(&["update", "-p", &package, "--precise", version])? {
            kept.put_back();
            return Err(failed(
                &format!("cargo update -p {package} --precise {version}"),
                &said,
            ));
        }
    }
    // What came with it, too recent, goes back to the newest version old enough.
    let now = registry::now();
    let mut pinned = Vec::new();
    let mut not_pinned = Vec::new();
    for (dependency, locked) in cargo_locked(root)
        .into_iter()
        .filter(|entry| !before.contains(entry) && entry.0 != name)
    {
        let Some(releases) =
            registry::releases(context.machine, root, Ecosystem::Crate, &dependency)?
        else {
            continue;
        };
        let Some(release) = releases.iter().find(|r| r.version == locked) else {
            continue;
        };
        if now - release.published >= registry::RELEASE_AGE {
            continue;
        }
        let major = major_of(&locked);
        let package = format!("{dependency}@{locked}");
        match registry::pick(&releases, Some(&major), now) {
            Ok(older) => match cargo(&["update", "-p", &package, "--precise", &older.version])? {
                Ok(_) => pinned.push(format!("`{dependency}` {locked} → {}", older.version)),
                Err(_) => not_pinned.push(format!("`{package}`")),
            },
            Err(_) => not_pinned.push(format!("`{package}`")),
        }
    }
    let came = cargo_locked(root)
        .into_iter()
        .filter(|entry| !before.contains(entry))
        .collect::<Vec<_>>();
    let compile_time = compile_time(&cargo, &came)?;
    Ok(Added {
        file: "Cargo.toml",
        came,
        pinned,
        compile_time,
        not_pinned,
    })
}

/// `1` for `1.2.3`, `0.4` for `0.4.1`: the versions Cargo takes as compatible.
fn major_of(version: &str) -> String {
    let parts: Vec<&str> = version.split('.').collect();
    match parts.as_slice() {
        ["0", minor, ..] => format!("0.{minor}"),
        [major, ..] => major.to_string(),
        [] => version.to_string(),
    }
}

/// The crates of `came` that run code when the project compiles: a build script, or a
/// procedural macro.
fn compile_time(cargo: &Cargo, came: &[(String, String)]) -> Result<Vec<String>, Failure> {
    if came.is_empty() {
        return Ok(Vec::new());
    }
    let Ok(metadata) = cargo(&["metadata", "--format-version", "1", "--offline"])? else {
        return Ok(Vec::new());
    };
    let Ok(metadata) = balise_core::json::parse(metadata.as_bytes()) else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for package in crate::value::array(&metadata, "packages") {
        let name = crate::value::text(package, "name").unwrap_or_default();
        let version = crate::value::text(package, "version").unwrap_or_default();
        if !came.iter().any(|(n, v)| n == name && v == version) {
            continue;
        }
        let kinds: Vec<&str> = crate::value::array(package, "targets")
            .iter()
            .flat_map(|target| crate::value::array(target, "kind"))
            .filter_map(crate::commands::routes::as_text)
            .collect();
        if kinds.contains(&"proc-macro") {
            found.push(format!("`{name}` (procedural macro)"));
        } else if kinds.contains(&"custom-build") {
            found.push(format!("`{name}` (build script)"));
        }
    }
    Ok(found)
}

/// `(name, version)` of each package of `frontend/pnpm-lock.yaml`.
fn npm_locked(root: &Path) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(root.join("frontend/pnpm-lock.yaml")) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        if !line.starts_with(' ') && !line.is_empty() {
            inside = line == "packages:";
            continue;
        }
        let Some(key) = line.strip_prefix("  ").and_then(|l| l.strip_suffix(':')) else {
            continue;
        };
        if !inside || key.starts_with(' ') {
            continue;
        }
        let key = key.trim_matches('\'');
        if let Some(at) = key.rfind('@').filter(|at| *at > 0) {
            found.push((key[..at].to_string(), key[at + 1..].to_string()));
        }
    }
    found
}

/// `(name, version)` of each crate of `Cargo.lock` from a registry.
fn cargo_locked(root: &Path) -> Vec<(String, String)> {
    let lock = crate::project::workspace_root(root).join("Cargo.lock");
    let Ok(text) = std::fs::read_to_string(lock) else {
        return Vec::new();
    };
    let field = |block: &str, key: &str| {
        let prefix = format!("{key} = \"");
        let line = block.lines().find(|line| line.starts_with(&prefix))?;
        Some(line[prefix.len()..].trim_end_matches('"').to_string())
    };
    text.split("[[package]]")
        .filter(|block| block.contains("source = \"registry+"))
        .filter_map(|block| Some((field(block, "name")?, field(block, "version")?)))
        .collect()
}

fn failed(command: &str, said: &str) -> Failure {
    let cause: Vec<&str> = said
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(6)
        .collect();
    Failure::problem(
        DEP0012,
        &[("command", command), ("cause", &cause.join(" "))],
        &[],
    )
}

#[allow(clippy::too_many_arguments)]
fn report(
    ecosystem: Ecosystem,
    name: &str,
    release: &Release,
    now: i64,
    confirmed_close: Option<&str>,
    came: &[(String, String)],
    advised: &[(String, Vec<String>)],
    added: &Added,
    decided_by: &str,
    approvals: Vec<crate::decisions::Approval>,
    p: Painter,
) -> Report {
    let ok = |line: String| format!("  {} {line}", p.success("✓"));
    let warn = |line: String| format!("  {} {line}", p.warn("!"));
    let mut lines = vec![format!(
        "Added `{name}@{}` to {}:",
        release.version, added.file
    )];
    lines.push(ok(format!(
        "published {} (7 days at least)",
        registry::age(release.published, now)
    )));
    lines.push(match confirmed_close {
        Some(popular) => warn(format!(
            "its name is close to `{popular}`'s: confirmed with `--exact-name`"
        )),
        None => ok("its name is not made to look like a popular package's".into()),
    });
    if ecosystem == Ecosystem::Npm {
        lines.push(match release.scripts.is_empty() {
            true => ok("no install script".into()),
            false => warn(format!(
                "runs a script when installed ({}), allowed by `allowBuilds`",
                release.scripts.join(", ")
            )),
        });
    }
    lines.push(ok("no known advisory".into()));
    let count = match came.len() {
        1 => "1 package came with it".to_string(),
        n => format!("{n} packages came with it"),
    };
    if !came.is_empty() {
        match advised.is_empty() {
            true => lines.push(ok(format!("{count}, none with a known advisory"))),
            false => {
                lines.push(warn(format!("{count}; some have known advisories:")));
                for (package, advisories) in advised {
                    lines.push(format!("      `{package}`: {}", advisories.join("; ")));
                }
            }
        }
    }
    if !added.pinned.is_empty() {
        lines.push(ok(format!(
            "pinned to versions 7 days old: {}",
            added.pinned.join(", ")
        )));
    }
    if !added.not_pinned.is_empty() {
        lines.push(warn(format!(
            "too recent, with no older version they accept: {}",
            added.not_pinned.join(", ")
        )));
    }
    if !added.compile_time.is_empty() {
        lines.push(format!(
            "  · runs code when the project compiles: {}",
            added.compile_time.join(", ")
        ));
    }
    lines.push(String::new());
    // A sensitive decision, pending until it is approved, as `.balise/policy.toml` says.
    let id = format!("dependency.{}.{name}", ecosystem.name());
    let approved = approvals.iter().find(|approval| approval.id == id);
    lines.push(match (approved, decided_by) {
        (Some(approval), _) => format!(
            "note: `{id}` is already approved ({}, {})",
            approval.author, approval.date
        ),
        (None, "agent") => format!(
            "note: a new dependency is a sensitive decision, pending: decide it with `balise approve {id} --reason \"…\"`, saying why it is worth trusting."
        ),
        (None, _) => format!(
            "note: a new dependency is a sensitive decision, pending until the user approves `{id}` with `balise approve` in their terminal: tell them what you added, and why."
        ),
    });
    let text = |text: &str| Value::Text(text.to_string());
    let list = |items: &[String]| Value::Array(items.iter().map(|i| text(i)).collect());
    let data = Value::Object(vec![
        ("ecosystem".into(), text(ecosystem.name())),
        ("name".into(), text(name)),
        ("version".into(), text(&release.version)),
        (
            "age_days".into(),
            Value::Number(Number::Integer(
                (now - release.published).div_euclid(86_400),
            )),
        ),
        ("file".into(), text(added.file)),
        (
            "came_with".into(),
            Value::Array(
                came.iter()
                    .map(|(n, v)| text(&format!("{n}@{v}")))
                    .collect(),
            ),
        ),
        (
            "advisories".into(),
            Value::Object(
                advised
                    .iter()
                    .map(|(package, advisories)| (package.clone(), list(advisories)))
                    .collect(),
            ),
        ),
        ("pinned".into(), list(&added.pinned)),
        ("not_pinned".into(), list(&added.not_pinned)),
        ("compile_time".into(), list(&added.compile_time)),
    ]);
    Report::new(lines.join("\n"), data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compatible_versions_are_those_of_one_major() {
        assert_eq!(major_of("1.2.3"), "1");
        assert_eq!(major_of("0.4.1"), "0.4");
    }

    #[test]
    fn the_packages_of_a_pnpm_lockfile_are_read() {
        let dir = std::env::temp_dir().join("balise-add-lock");
        std::fs::create_dir_all(dir.join("frontend")).unwrap();
        std::fs::write(
            dir.join("frontend/pnpm-lock.yaml"),
            "lockfileVersion: '9.0'\n\nimporters:\n\n  .:\n    dependencies:\n      react:\n        specifier: 19.3.1\n\npackages:\n\n  '@types/react@19.3.0':\n    resolution: {integrity: sha512-x}\n\n  react@19.3.1:\n    resolution: {integrity: sha512-y}\n\nsnapshots:\n\n  react@19.3.1: {}\n",
        )
        .unwrap();
        assert_eq!(
            npm_locked(&dir),
            [
                ("@types/react".to_string(), "19.3.0".to_string()),
                ("react".to_string(), "19.3.1".to_string()),
            ]
        );
    }
}
