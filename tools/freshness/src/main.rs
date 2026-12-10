//! The versions the repository pins, checked once a month: Rust, crates, npm packages, Node,
//! pnpm, images and tools. `dependencies-checked.toml` holds the date of the last pass; past
//! a month, this fails, in `just check` and in CI, and lists each version with the latest
//! one, so that the pass is done.
//!
//! Usage, from the root of the repository:
//! - `freshness`: fails once the last pass is older than a month, with the list;
//! - `freshness report`: the list, whatever the date;
//! - `freshness done`: the pass is done, today.
//!
//! The latest versions need `curl` and the network; without them, the list says so.

use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

use balise_core::json::{self, Value};

/// Where the date of the last pass is kept.
const CHECKED: &str = "dependencies-checked.toml";

/// Versions the lockfiles hold on purpose, older than the latest: `cargo update` raises them,
/// and the pass pins them again. What each one costs, and why it is held, is in
/// docs/alternatives.md.
const HELD_BACK: &[(&str, &str, &str)] = &[(
    "idna_adapter",
    "1.1.0",
    "1.2 and later use the ICU4X crates: 28 more to compile, about 3 s of a cold build, for the domain names of `lettre`",
)];

/// How long a pass holds.
const MAX_AGE_DAYS: i64 = 30;

/// What a version is compared with.
#[derive(Clone, Copy)]
enum Source {
    /// The latest stable Rust.
    Rust,
    /// The latest version of a crate on crates.io.
    Crate,
    /// The latest version of a package on npm.
    Npm,
    /// The major of the latest Node LTS.
    NodeLts,
    /// The highest numeric tag of an image on Docker Hub: `library/postgres`.
    Image(&'static str),
    /// The numeric tag of an image that its `stable` tag points to: the stable channel of a
    /// repository that also tags its betas.
    StableImage(&'static str),
    /// The PostGIS version of the highest tag `<postgres>-<postgis>` of `postgis/postgis`:
    /// `19-3.7` is `3.7`.
    PostgisImage,
    /// The latest release of a GitHub repository: `taiki-e/cargo-hack`.
    GitHub(&'static str),
}

/// How a pinned version reads the latest one.
#[derive(Clone, Copy, PartialEq)]
enum Pin {
    /// Exactly this version: `1.100.1`, `19.3.1`.
    Exact,
    /// A Cargo requirement, `1.11` or `0.4.34`: newer versions of the same major (or minor,
    /// before 1.0) are taken by `cargo update`.
    Caret,
    /// A major only: `node:22`, `postgres:18`.
    Major,
}

/// One version the repository pins.
struct Pinned {
    what: String,
    file: &'static str,
    version: String,
    pin: Pin,
    source: Source,
    name: String,
}

fn main() -> ExitCode {
    let mode = std::env::args().nth(1).unwrap_or_default();
    let today = today();
    match mode.as_str() {
        "done" => {
            let text = format!(
                "# The last pass over every version the repository pins: `just freshness done` after the next.\nchecked = \"{}\"\n",
                date_of(today)
            );
            if let Err(error) = std::fs::write(CHECKED, text) {
                eprintln!("freshness: cannot write {CHECKED}: {error}");
                return ExitCode::FAILURE;
            }
            println!("freshness: the pass is done, {}", date_of(today));
            ExitCode::SUCCESS
        }
        "report" => {
            report(&pinned());
            ExitCode::SUCCESS
        }
        "" => {
            let Some(checked) = last_checked() else {
                eprintln!("freshness: {CHECKED} has no date `checked = \"YYYY-MM-DD\"`");
                return ExitCode::FAILURE;
            };
            let age = today - checked;
            if age <= MAX_AGE_DAYS {
                println!(
                    "freshness: versions checked {} ({age} days ago), next pass by {}",
                    date_of(checked),
                    date_of(checked + MAX_AGE_DAYS)
                );
                return ExitCode::SUCCESS;
            }
            println!(
                "freshness: the versions were last checked {} ({age} days ago, more than {MAX_AGE_DAYS}). Check each one below:\n",
                date_of(checked)
            );
            report(&pinned());
            ExitCode::FAILURE
        }
        other => {
            eprintln!("freshness: unknown mode `{other}`: none, `report` or `done`");
            ExitCode::FAILURE
        }
    }
}

/// Every version to check, read from the files that pin it.
fn pinned() -> Vec<Pinned> {
    let mut all = Vec::new();
    let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
    let mut add =
        |what: &str, file: &'static str, version: Option<String>, pin, source, name: &str| {
            all.push(Pinned {
                what: what.to_string(),
                file,
                version: version.unwrap_or_else(|| "?".to_string()),
                pin,
                source,
                name: name.to_string(),
            })
        };

    // Rust: the repository's, and the one a new project gets.
    for (what, file) in [
        ("Rust", "rust-toolchain.toml"),
        (
            "Rust of a new project",
            "crates/balise-cli/template/rust-toolchain.toml",
        ),
    ] {
        let version = quoted_after(&read(file), "channel = ");
        add(what, file, version, Pin::Exact, Source::Rust, "rust");
    }

    // The crates the workspace depends on, but its own.
    let manifest = read("Cargo.toml");
    for (name, version) in workspace_dependencies(&manifest) {
        add(
            &format!("crate {name}"),
            "Cargo.toml",
            Some(version),
            Pin::Caret,
            Source::Crate,
            &name,
        );
    }

    // npm: the front end of a new project, and the packages of the hooks' tests.
    for (file, prefix) in [
        (
            "crates/balise-cli/template/frontend/react/package.json.tpl",
            "npm",
        ),
        ("crates/balise-ts/tests/package.json", "npm (tests)"),
    ] {
        for (name, version) in npm_dependencies(&read(file)) {
            add(
                &format!("{prefix} {name}"),
                file,
                Some(version),
                Pin::Exact,
                Source::Npm,
                &name,
            );
        }
    }

    // Node and pnpm of a new project's dev image, the Node of CI.
    let template = read("crates/balise-cli/src/template.rs");
    add(
        "Node of a new project",
        "crates/balise-cli/src/template.rs",
        quoted_after(&template, "const NODE: &str = "),
        Pin::Major,
        Source::NodeLts,
        "node",
    );
    add(
        "pnpm of a new project",
        "crates/balise-cli/src/template.rs",
        quoted_after(&template, "const PNPM: &str = "),
        Pin::Exact,
        Source::Npm,
        "pnpm",
    );
    add(
        "pnpm of the hooks' tests",
        "crates/balise-ts/tests/package.json",
        between(
            &read("crates/balise-ts/tests/package.json"),
            "\"pnpm@",
            "\"",
        ),
        Pin::Exact,
        Source::Npm,
        "pnpm",
    );
    let ci = read(".forgejo/workflows/ci.yml");
    add(
        "Node of CI",
        ".forgejo/workflows/ci.yml",
        between(&ci, "image: node:", "-"),
        Pin::Major,
        Source::NodeLts,
        "node",
    );
    add(
        "cargo-hack of CI",
        ".forgejo/workflows/ci.yml",
        between(&ci, "CARGO_HACK_VERSION: ", "\n"),
        Pin::Exact,
        Source::GitHub("taiki-e/cargo-hack"),
        "cargo-hack",
    );

    // Images: the database of a new project, with or without PostGIS, the headless browser.
    let compose = read("crates/balise-cli/template/compose.yaml.tpl");
    add(
        "PostgreSQL of a new project",
        "crates/balise-cli/template/compose.yaml.tpl",
        image_tag(&compose, "image: postgres:"),
        Pin::Major,
        Source::Image("library/postgres"),
        "postgres",
    );
    // The PostGIS image of `--db postgis`, which `just test-postgres` reads too, is tagged
    // `<postgres>-<postgis>`: `19-3.7`.
    let tests = image_tag(&compose, "image: postgis/postgis:").unwrap_or_default();
    let (postgres, postgis) = tests.split_once('-').unwrap_or(("", ""));
    add(
        "PostgreSQL of PostGIS",
        "crates/balise-cli/template/compose.yaml.tpl",
        Some(postgres.to_string()).filter(|v| !v.is_empty()),
        Pin::Major,
        Source::Image("library/postgres"),
        "postgres",
    );
    add(
        "PostGIS of a new project",
        "crates/balise-cli/template/compose.yaml.tpl",
        Some(postgis.to_string()).filter(|v| !v.is_empty()),
        Pin::Exact,
        Source::PostgisImage,
        "postgis",
    );
    for (what, file) in [
        (
            "PostgreSQL of the compile benchmark",
            "bench/compile-bench/src/commands.rs",
        ),
        (
            "PostgreSQL of the runtime benchmark",
            "bench/runtime-bench/src/setup.rs",
        ),
    ] {
        add(
            what,
            file,
            between(&read(file), "\"postgres:", "\""),
            Pin::Major,
            Source::Image("library/postgres"),
            "postgres",
        );
    }
    add(
        "headless browser of `balise page`",
        "crates/balise-cli/template/compose.yaml.tpl",
        between(&compose, "image: chromedp/headless-shell:", "@"),
        Pin::Exact,
        Source::StableImage("chromedp/headless-shell"),
        "chromedp/headless-shell",
    );
    all
}

/// The list, each version with the latest one, then what else the pass covers.
fn report(pinned: &[Pinned]) {
    let width = pinned.iter().map(|p| p.what.len()).max().unwrap_or(0);
    let mut newer = 0;
    let mut unknown = 0;
    for p in pinned {
        let latest = latest(p.source, &p.name);
        let state = match &latest {
            None => {
                unknown += 1;
                "latest unknown".to_string()
            }
            Some(latest) if holds(&p.version, latest, p.pin) => "up to date".to_string(),
            Some(latest) => {
                newer += 1;
                format!("→ {latest}")
            }
        };
        println!(
            "  {:width$}  {:<14} {state:<16}  {}",
            p.what, p.version, p.file
        );
    }
    println!();
    println!(
        "{newer} newer · {unknown} unknown · {} pinned",
        pinned.len()
    );
    println!("Also in the pass:");
    println!(
        "  - the versions the lockfiles hold: `cargo update --dry-run`, and the lockfile of a new project, crates/balise-cli/template/Cargo.lock.tpl"
    );
    println!(
        "  - the base images of crates/balise-cli/template/Dockerfile.tpl, which follow Rust and Node"
    );
    println!("Held back on purpose, pinned again after `cargo update`:");
    for (name, version, why) in HELD_BACK {
        println!("  - {name} {version}: {why}: `cargo update -p {name} --precise {version}`");
    }
    println!(
        "Raise to versions at least 7 days old (`cargo run -p release-age -- Cargo.lock`), regenerate what follows them (`TRYBUILD=overwrite cargo test -p balise --test ui` for Rust, the client and lockfile of the template), run every check, then `just freshness done`."
    );
}

/// Whether the pinned version takes in the latest one.
fn holds(pinned: &str, latest: &str, pin: Pin) -> bool {
    let p = numbers(pinned);
    let l = numbers(latest);
    match pin {
        Pin::Exact => p == l,
        Pin::Major => p.first() == l.first(),
        // `1.11` takes `1.12.3`, `0.4` takes `0.4.9` and not `0.5.0`.
        Pin::Caret => {
            let significant = p
                .iter()
                .position(|&n| n != 0)
                .unwrap_or(p.len().saturating_sub(1));
            p.len() > significant
                && l.len() > significant
                && p[..=significant] == l[..=significant]
                && l >= p
        }
    }
}

/// The numbers of a version: `1.100.1` is `[1, 100, 1]`; what follows a `-` or `+` is left out.
fn numbers(version: &str) -> Vec<u64> {
    version
        .trim_start_matches('v')
        .split(['-', '+'])
        .next()
        .unwrap_or_default()
        .split('.')
        .map_while(|n| n.parse().ok())
        .collect()
}

/// The latest version from `source`, `None` without the network or an answer.
fn latest(source: Source, name: &str) -> Option<String> {
    match source {
        Source::Rust => {
            let text = fetch("https://static.rust-lang.org/dist/channel-rust-stable.toml")?;
            let rustc = &text[text.find("[pkg.rustc]")?..];
            let version = quoted_after(rustc, "version = ")?;
            version.split(' ').next().map(str::to_string)
        }
        Source::Crate => {
            let value = fetch_json(&format!("https://crates.io/api/v1/crates/{name}"))?;
            string(field(&value, "crate")?, "max_stable_version")
        }
        Source::Npm => {
            let value = fetch_json(&format!("https://registry.npmjs.org/{name}/latest"))?;
            string(&value, "version")
        }
        Source::NodeLts => {
            let Value::Array(releases) = fetch_json("https://nodejs.org/dist/index.json")? else {
                return None;
            };
            let lts = releases.iter().find(|release| {
                !matches!(field(release, "lts"), Some(Value::Bool(false)) | None)
            })?;
            let version = string(lts, "version")?;
            numbers(&version).first().map(u64::to_string)
        }
        Source::Image(repository) => {
            let value = fetch_json(&format!(
                "https://hub.docker.com/v2/repositories/{repository}/tags?page_size=100&ordering=last_updated"
            ))?;
            let Value::Array(tags) = field(&value, "results")? else {
                return None;
            };
            tags.iter()
                .filter_map(|tag| string(tag, "name"))
                .filter(|name| {
                    !name.is_empty() && name.chars().all(|c| c.is_ascii_digit() || c == '.')
                })
                .max_by_key(|name| numbers(name))
        }
        Source::PostgisImage => {
            let value = fetch_json(
                "https://hub.docker.com/v2/repositories/postgis/postgis/tags?page_size=100&ordering=last_updated",
            )?;
            let Value::Array(tags) = field(&value, "results")? else {
                return None;
            };
            tags.iter()
                .filter_map(|tag| string(tag, "name"))
                .filter_map(|name| {
                    let (postgres, postgis) = name.split_once('-')?;
                    let plain = |text: &str| {
                        !text.is_empty() && text.chars().all(|c| c.is_ascii_digit() || c == '.')
                    };
                    (plain(postgres) && plain(postgis) && postgis.contains('.'))
                        .then(|| (numbers(postgres), numbers(postgis), postgis.to_string()))
                })
                .max_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)))
                .map(|(_, _, postgis)| postgis)
        }
        Source::StableImage(repository) => {
            let value = fetch_json(&format!(
                "https://hub.docker.com/v2/repositories/{repository}/tags?page_size=100&ordering=last_updated"
            ))?;
            let Value::Array(tags) = field(&value, "results")? else {
                return None;
            };
            let digest = |tag: &Value| string(tag, "digest");
            let stable = tags
                .iter()
                .find(|tag| string(tag, "name").as_deref() == Some("stable"))
                .and_then(digest)?;
            tags.iter()
                .filter(|tag| digest(tag).as_deref() == Some(stable.as_str()))
                .filter_map(|tag| string(tag, "name"))
                .find(|name| name.starts_with(|c: char| c.is_ascii_digit()))
        }
        Source::GitHub(repository) => {
            let value = fetch_json(&format!(
                "https://api.github.com/repos/{repository}/releases/latest"
            ))?;
            string(&value, "tag_name").map(|tag| tag.trim_start_matches('v').to_string())
        }
    }
}

fn fetch(url: &str) -> Option<String> {
    let output = Command::new("curl")
        .args(["-sfL", "--max-time", "20", "-A", "balise-freshness", url])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn fetch_json(url: &str) -> Option<Value> {
    json::parse(fetch(url)?.as_bytes()).ok()
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

fn string(value: &Value, key: &str) -> Option<String> {
    match field(value, key)? {
        Value::String(text) => Some(text.clone()),
        _ => None,
    }
}

/// The crates of `[workspace.dependencies]` with a version from crates.io: the workspace's
/// own, by path, are left out.
fn workspace_dependencies(manifest: &str) -> Vec<(String, String)> {
    let mut in_section = false;
    let mut found = Vec::new();
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_section = line == "[workspace.dependencies]";
            continue;
        }
        if !in_section || line.starts_with('#') || line.contains("path = ") {
            continue;
        }
        let Some((name, rest)) = line.split_once('=') else {
            continue;
        };
        let rest = rest.trim();
        let version = match rest.starts_with('"') {
            true => rest.trim_matches('"').to_string(),
            false => match quoted_after(rest, "version = ") {
                Some(version) => version,
                None => continue,
            },
        };
        found.push((name.trim().to_string(), version));
    }
    found
}

/// The packages of `dependencies` and `devDependencies` in a `package.json`.
fn npm_dependencies(text: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut in_section = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("\"dependencies\"") || line.starts_with("\"devDependencies\"") {
            in_section = true;
            continue;
        }
        if line.starts_with('}') {
            in_section = false;
            continue;
        }
        if !in_section {
            continue;
        }
        let mut parts = line
            .split('"')
            .filter(|p| !p.trim().is_empty() && p.trim() != ":" && p.trim() != ",");
        if let (Some(name), Some(version)) = (parts.next(), parts.next()) {
            found.push((name.to_string(), version.to_string()));
        }
    }
    found
}

/// The text between quotes after `marker`: `"1.100.1"` after `channel = `.
fn quoted_after(text: &str, marker: &str) -> Option<String> {
    let start = text.find(marker)? + marker.len();
    let rest = text[start..].strip_prefix('"')?;
    Some(rest[..rest.find('"')?].to_string())
}

/// The text between `start` and the next `end`, trimmed.
/// The tag after `prefix` in a line of an image, without its digest: `19-3.7` of
/// `image: postgis/postgis:19-3.7@sha256:…`.
fn image_tag(text: &str, prefix: &str) -> Option<String> {
    let line = between(text, prefix, "\n")?;
    Some(line.split('@').next().unwrap_or("").to_string())
}

fn between(text: &str, start: &str, end: &str) -> Option<String> {
    let from = text.find(start)? + start.len();
    let rest = &text[from..];
    let to = rest.find(end).unwrap_or(rest.len());
    Some(rest[..to].trim().to_string())
}

fn last_checked() -> Option<i64> {
    let text = std::fs::read_to_string(CHECKED).ok()?;
    days_of(&quoted_after(&text, "checked = ")?)
}

fn today() -> i64 {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    (seconds / 86_400) as i64
}

/// Days since 1970-01-01 of `2026-12-02`.
fn days_of(date: &str) -> Option<i64> {
    let mut parts = date.get(..10)?.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
    // Howard Hinnant's days_from_civil.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// `2026-12-02` from days since 1970-01-01: Howard Hinnant's civil_from_days.
fn date_of(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_go_both_ways() {
        assert_eq!(days_of("1970-01-01"), Some(0));
        for date in ["2026-12-02", "2024-02-29", "2000-03-01", "1999-12-31"] {
            assert_eq!(date_of(days_of(date).unwrap()), date);
        }
        assert_eq!(
            days_of("2027-01-01").unwrap() - days_of("2026-12-02").unwrap(),
            30
        );
    }

    #[test]
    fn a_pin_holds_what_it_takes_in() {
        assert!(holds("1.100.1", "1.100.1", Pin::Exact));
        assert!(!holds("1.99.0", "1.100.1", Pin::Exact));
        assert!(holds("1.11", "1.12.3", Pin::Caret));
        assert!(!holds("1.11", "2.0.0", Pin::Caret));
        assert!(holds("0.4.34", "0.4.40", Pin::Caret));
        assert!(!holds("0.4.34", "0.5.0", Pin::Caret));
        assert!(!holds("0.0.3", "0.0.4", Pin::Caret));
        assert!(holds("22", "22", Pin::Major));
        assert!(!holds("22", "24", Pin::Major));
    }

    #[test]
    fn pinned_versions_are_read_from_their_files() {
        let manifest = "[workspace.dependencies]\nbalise-core = { path = \"crates/balise-core\", version = \"=0.1.0\" }\nlog = \"0.4.34\"\nhyper = { version = \"1.11\", features = [\"server\"] }\n\n[profile.release]\nlto = \"fat\"\n";
        assert_eq!(
            workspace_dependencies(manifest),
            [
                ("log".to_string(), "0.4.34".to_string()),
                ("hyper".to_string(), "1.11".to_string())
            ]
        );
        let package = "{\n  \"name\": \"x\",\n  \"dependencies\": {\n    \"react\": \"19.3.1\"\n  },\n  \"devDependencies\": {\n    \"vite\": \"8.3.4\"\n  }\n}\n";
        assert_eq!(
            npm_dependencies(package),
            [
                ("react".to_string(), "19.3.1".to_string()),
                ("vite".to_string(), "8.3.4".to_string())
            ]
        );
        assert_eq!(
            between("image: node:22-bookworm\n", "image: node:", "-").as_deref(),
            Some("22")
        );
        assert_eq!(
            quoted_after("channel = \"1.100.1\"", "channel = ").as_deref(),
            Some("1.100.1")
        );
    }

    /// What is held back on purpose is held back in the repository's lockfile and in the
    /// template's, which a new project starts from: a `cargo update` that raised it fails here.
    #[test]
    fn what_is_held_back_stays_held_back() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        for lock in ["Cargo.lock", "crates/balise-cli/template/Cargo.lock.tpl"] {
            let text = std::fs::read_to_string(format!("{root}/{lock}")).unwrap();
            for (name, version, _) in HELD_BACK {
                assert!(
                    text.contains(&format!("name = \"{name}\"\nversion = \"{version}\"\n")),
                    "{lock} must hold {name} {version}: `cargo update -p {name} --precise {version}`, then BALISE_UPDATE_TEMPLATE_LOCK=1 cargo test -p balise-cli"
                );
            }
        }
    }

    /// Every file the pass reads holds the version it looks for.
    #[test]
    fn every_pinned_version_is_found() {
        std::env::set_current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).unwrap();
        let pinned = pinned();
        for p in &pinned {
            assert!(
                !numbers(&p.version).is_empty(),
                "{} in {}: `{}`",
                p.what,
                p.file,
                p.version
            );
        }
        assert!(
            pinned
                .iter()
                .filter(|p| p.what.starts_with("crate "))
                .count()
                > 10
        );
        assert!(pinned.iter().filter(|p| p.what.starts_with("npm ")).count() > 5);
    }
}
