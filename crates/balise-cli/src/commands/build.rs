//! `balise build`: what goes to production, built with Docker from the project's
//! `Dockerfile`, as `build.output` says: the image (its last stage, `prod`), or the binary
//! alone (its stage `binary`), written to `target/balise/`. The binary is static, with the
//! front end's build inside.
//!
//! What would only fail in the middle of the build is refused first: errors that `balise
//! check` finds, and a draft migration, which a release build never embeds.

use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};

use balise_core::config::BuildOutput;
use balise_core::error_codes::{CLI0023, CLI0024, CMP0031};
use balise_core::json::{Number, Value};

use crate::commands::check;
use crate::style::Painter;
use crate::tools::DOCKER;
use crate::value::array;
use crate::{Command, Context, Failure, Report, app, project};

pub const COMMAND: Command = Command {
    name: "build",
    summary: "Build for production with Docker, as `build.output` says: the image (by default), the binary alone, static, with the front end inside, run by a user without rights; or that binary only, written to `target/balise/`. Refuses a project with errors or a draft migration.",
    arguments: "",
    options: &[],
    for_agents: true,
    tool: Some(&[]),
    exclusive: &[],
    writes: true,
    run,
};

/// Where the binary is written, in the project.
const OUT: &str = "target/balise";

fn run(_: &crate::args::Parsed, context: &mut Context) -> Result<Report, Failure> {
    let root = project::require(&context.cwd, "build")?;
    let name = project::package_name(&root).unwrap_or_else(|| "app".to_string());
    let variables: Vec<(String, String)> = std::env::vars().collect();
    let config = project::loaded(&root, &variables)
        .map_err(|mut events| Failure::from_event(events.remove(0)))?;
    if !context.machine.installed(DOCKER.program) {
        return Err(Failure::problem(
            CLI0023,
            &[("cause", "is not installed")],
            &[],
        ));
    }
    if !context.machine.docker_running() {
        return Err(Failure::problem(
            CLI0023,
            &[("cause", "does not answer")],
            &[],
        ));
    }
    if root.join("migrations/draft/up.sql").is_file() {
        return Err(Failure::problem(CMP0031, &[], &[]));
    }
    let p = Painter(context.color);
    let (checked, _) = check::checked(&root, false, context)?;
    if checked.errors() > 0 {
        return Ok(Report {
            text: p.error(
                "✗ The project has errors: fix them first, with `balise check`, then build again.",
            ),
            data: Value::Object(vec![("built".into(), Value::Bool(false))]),
            exit: 1,
        });
    }
    let secrets = secrets(context, &root)?;
    let output = config.build_output;
    if context.interactive {
        let _ = writeln!(
            context.output,
            "{}",
            p.dim(&format!(
                "Building the production {}, with Docker…",
                output.name()
            ))
        );
    }
    let commit = commit(&root);
    let tags = match output {
        BuildOutput::Image => tags(&name, commit.as_deref()),
        BuildOutput::Binary => Vec::new(),
    };
    let checkout = checkout(&root).map(|path| {
        let sources = sources(&path);
        (path, sources)
    });
    let checkout = checkout
        .as_ref()
        .map(|(path, sources)| (path.as_path(), sources.as_str()));
    let args = build_args(output, &tags, commit.as_deref(), checkout);
    let mut docker = Process::new("docker");
    docker.args(&args).current_dir(&root).stdin(Stdio::null());
    // A person watches the build go; an agent reads the errors only.
    let failed = match context.interactive {
        true => docker
            .status()
            .map_err(|error| error.to_string())
            .and_then(|status| match status.success() {
                true => Ok(()),
                false => Err(format!("`docker build` failed ({status})")),
            }),
        false => docker
            .output()
            .map_err(|error| error.to_string())
            .and_then(|output| match output.status.success() {
                true => Ok(()),
                false => Err(errors(&String::from_utf8_lossy(&output.stderr))),
            }),
    };
    if let Err(errors) = failed {
        return Err(Failure::problem(CLI0024, &[("errors", &errors)], &[]));
    }
    let made = match output {
        BuildOutput::Image => Made::Image {
            size: image_size(&root, &tags[0]),
            tags,
            storage: format!("{name}-storage"),
        },
        BuildOutput::Binary => {
            let binary = format!("{OUT}/{name}");
            Made::Binary {
                size: std::fs::metadata(root.join(&binary))
                    .ok()
                    .map(|file| file.len()),
                binary,
            }
        }
    };
    let built = Built {
        made,
        port: config.port,
        secrets,
        required: required(&root),
        migrate_apart: config.module(balise_orm::MIGRATIONS) == Some("separate"),
    };
    crate::prod::built(&root);
    let mut text = built.render(p);
    if let Some(reminder) = crate::prod::remind(&root, crate::prod::Moment::Build, &[]) {
        text.push_str(&format!("\n\n{reminder}"));
    }
    Ok(Report::new(text, built.to_value()))
}

/// The commit the project is at, when it is a repository: `3f2a1c9`.
fn commit(root: &Path) -> Option<String> {
    Process::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(root)
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .filter(|commit| !commit.is_empty())
}

/// The image's names: `shop:latest`, and the commit's, `shop:3f2a1c9`, when there is one.
fn tags(name: &str, commit: Option<&str>) -> Vec<String> {
    let mut tags = vec![format!("{name}:latest")];
    if let Some(commit) = commit {
        tags.push(format!("{name}:{commit}"));
    }
    tags
}

/// The arguments of `docker build`: the stage `prod`, tagged, or the stage `binary`, written
/// to `target/balise/`; the commit, which the binary embeds; and the local checkout of Balise
/// as the context `balise` when the project depends on one, with the digest of its sources.
fn build_args(
    output: BuildOutput,
    tags: &[String],
    commit: Option<&str>,
    checkout: Option<(&Path, &str)>,
) -> Vec<String> {
    let mut args = vec!["build".to_string(), "--target".into()];
    match output {
        BuildOutput::Image => {
            args.push("prod".into());
            for tag in tags {
                args.extend(["--tag".to_string(), tag.clone()]);
            }
        }
        BuildOutput::Binary => {
            args.extend(["binary".to_string(), "--output".into()]);
            args.push(format!("type=local,dest={OUT}"));
        }
    }
    if let Some(commit) = commit {
        args.extend(["--build-arg".to_string(), format!("BALISE_COMMIT={commit}")]);
    }
    if let Some((checkout, sources)) = checkout {
        args.extend([
            "--build-arg".to_string(),
            format!("BALISE_SOURCES={sources}"),
            "--build-context".to_string(),
            format!("balise={}", checkout.display()),
        ]);
    }
    args.push(".".into());
    args
}

/// The local checkout of Balise the project depends on: `balise = { path = "…/crates/balise" }`.
fn checkout(root: &Path) -> Option<PathBuf> {
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).ok()?;
    let line = manifest
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("balise") && line[6..].trim_start().starts_with('='))?;
    let path = line.split("path").nth(1)?.split('"').nth(1)?;
    Some(Path::new(path).parent()?.parent()?.to_path_buf())
}

/// The digest of what the build copies from the local checkout, the paths and contents of its
/// files, as its `.dockerignore` leaves them. A checkout back to sources built before gets the
/// layer Docker kept of them, with their old dates: cargo, whose cache of compiled crates has
/// seen newer ones since, would keep what it compiled last. The build touches the sources when
/// this digest is not the one it built last.
fn sources(checkout: &Path) -> String {
    fn add(digest: &mut u64, bytes: &[u8]) {
        // FNV-1a, 64 bits: whether the sources changed, not a protection.
        for byte in bytes {
            *digest = (*digest ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    fn walk(dir: &Path, files: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() && entry.file_name() != "node_modules" => {
                    walk(&path, files)
                }
                Ok(kind) if kind.is_file() => files.push(path),
                _ => {}
            }
        }
    }
    let mut files = vec![checkout.join("Cargo.toml"), checkout.join("Cargo.lock")];
    for dir in ["crates", "bench", "tools"] {
        walk(&checkout.join(dir), &mut files);
    }
    files.sort();
    let mut digest = 0xcbf2_9ce4_8422_2325;
    for file in files {
        let relative = file.strip_prefix(checkout).unwrap_or(&file);
        add(&mut digest, relative.to_string_lossy().as_bytes());
        add(&mut digest, &[0]);
        add(&mut digest, &std::fs::read(&file).unwrap_or_default());
        add(&mut digest, &[0]);
    }
    format!("{digest:016x}")
}

/// The errors of the build's output, or its last lines.
fn errors(stderr: &str) -> String {
    let found: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| {
            let line = line.to_ascii_lowercase();
            line.contains("error") && !line.contains("could not compile")
        })
        .take(5)
        .collect();
    match found.is_empty() {
        true => {
            let lines: Vec<&str> = stderr.lines().map(str::trim).collect();
            lines[lines.len().saturating_sub(3)..].join("; ")
        }
        false => found.join("; "),
    }
}

/// The size of the image, in bytes, when Docker says it.
fn image_size(root: &Path, image: &str) -> Option<u64> {
    let output = Process::new("docker")
        .args(["image", "inspect", "--format", "{{.Size}}", image])
        .current_dir(root)
        .output()
        .ok()?;
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

/// The secrets the app reads from its environment in production: those of its modules and
/// its own `#[derive(Settings)]` secrets, asked of the dev binary `check` just built.
fn secrets(context: &mut Context, root: &Path) -> Result<Vec<String>, Failure> {
    let answer = app::ask(context, root, "build", &["describe"])?;
    Ok(secrets_from(&answer.json("build")?))
}

/// The secrets listed in the app's `describe` answer.
fn secrets_from(description: &Value) -> Vec<String> {
    array(description, "secrets")
        .iter()
        .filter_map(|value| match value {
            Value::String(name) => Some(name.clone()),
            _ => None,
        })
        .collect()
}

/// The settings of `balise.toml` the app refuses to start without in production, by the
/// modules it has: the ones a secret's variable does not give.
fn required(root: &Path) -> Vec<&'static str> {
    let mut required = Vec::new();
    if project::has_feature(root, "mail") {
        required.extend(balise_settings::mail::REQUIRED);
    }
    required
}

/// What was built, and how to run it.
struct Built {
    made: Made,
    port: u16,
    secrets: Vec<String>,
    /// Settings with no default in production, to write in `balise.toml`: `mail.from`.
    required: Vec<&'static str>,
    /// `database.migrations = "separate"`: a step of the deploy runs `migrate` first.
    migrate_apart: bool,
}

enum Made {
    Image {
        tags: Vec<String>,
        size: Option<u64>,
        /// The volume of `docker run`, for `storage/`.
        storage: String,
    },
    Binary {
        /// `target/balise/shop`.
        binary: String,
        size: Option<u64>,
    },
}

impl Built {
    fn render(&self, p: Painter) -> String {
        let size = |size: &Option<u64>| {
            size.map(|size| format!(", {}", megabytes(size)))
                .unwrap_or_default()
        };
        let secrets: String = self
            .secrets
            .iter()
            .map(|secret| format!(" -e {secret}"))
            .collect();
        let (mut lines, migrate) = match &self.made {
            Made::Image {
                tags,
                size: bytes,
                storage,
            } => {
                let names = tags
                    .iter()
                    .map(|tag| format!("`{tag}`"))
                    .collect::<Vec<_>>()
                    .join(" and ");
                let lines = vec![
                    p.success(&format!(
                        "✓ Built {names}{}: the binary alone, static, run by a user without rights.",
                        size(bytes)
                    )),
                    format!(
                        "  Run it: docker run --rm -p {port}:{port}{secrets} -v {storage}:/app/storage {image}",
                        port = self.port,
                        image = tags[0],
                    ),
                ];
                (
                    lines,
                    format!("docker run --rm{secrets} {} migrate", tags[0]),
                )
            }
            Made::Binary {
                binary,
                size: bytes,
            } => (
                vec![
                    p.success(&format!(
                        "✓ Built `{binary}`{}: static, for Linux on {}.",
                        size(bytes),
                        std::env::consts::ARCH
                    )),
                    format!(
                        "  Run it: ./{binary}, on port {}. It keeps its files in `storage/` of the folder it runs from, or where `BALISE_STORAGE_DIR` says.",
                        self.port
                    ),
                ],
                format!("./{binary} migrate"),
            ),
        };
        if self.migrate_apart {
            lines.push(format!("  Migrate first, at each deploy: {migrate}"));
        }
        if !self.secrets.is_empty() {
            lines.push(format!(
                "  Secrets, from the environment: {}.",
                self.secrets.join(", ")
            ));
        }
        if !self.required.is_empty() {
            lines.push(format!(
                "  Settings with no default, to set in balise.toml: {}.",
                self.required.join(", ")
            ));
        }
        lines.join("\n")
    }

    fn to_value(&self) -> Value {
        let text = |text: &str| Value::String(text.to_string());
        let mut fields = vec![("built".to_string(), Value::Bool(true))];
        let size = match &self.made {
            Made::Image { tags, size, .. } => {
                fields.push(("output".to_string(), text("image")));
                fields.push((
                    "images".to_string(),
                    Value::Array(tags.iter().map(|tag| text(tag)).collect()),
                ));
                size
            }
            Made::Binary { binary, size } => {
                fields.push(("output".to_string(), text("binary")));
                fields.push(("binary".to_string(), text(binary)));
                size
            }
        };
        fields.push((
            "port".to_string(),
            Value::Number(Number::Unsigned(u64::from(self.port))),
        ));
        fields.push((
            "secrets".to_string(),
            Value::Array(self.secrets.iter().map(|secret| text(secret)).collect()),
        ));
        fields.push((
            "required_settings".to_string(),
            Value::Array(self.required.iter().map(|key| text(key)).collect()),
        ));
        if let Some(size) = size {
            fields.push(("size".to_string(), Value::Number(Number::Unsigned(*size))));
        }
        Value::Object(fields)
    }
}

/// `61.5 MB`.
fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_build_takes_the_local_checkout_as_a_context() {
        let root = std::env::temp_dir().join("balise-build-checkout");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"shop\"\n\n[dependencies]\nbalise = { path = \"/src/balise/crates/balise\", features = [\"sqlite\"] }\n",
        )
        .unwrap();
        let checkout = checkout(&root);
        assert_eq!(checkout.as_deref(), Some(Path::new("/src/balise")));
        let tags = vec!["shop:latest".to_string(), "shop:3f2a1c9".to_string()];
        assert_eq!(
            build_args(
                BuildOutput::Image,
                &tags,
                Some("3f2a1c9"),
                checkout.as_deref().map(|path| (path, "0123abcd"))
            )
            .join(" "),
            "build --target prod --tag shop:latest --tag shop:3f2a1c9 --build-arg BALISE_COMMIT=3f2a1c9 --build-arg BALISE_SOURCES=0123abcd --build-context balise=/src/balise ."
        );
        assert_eq!(tags, super::tags("shop", Some("3f2a1c9")));
        assert_eq!(
            build_args(BuildOutput::Binary, &[], None, None).join(" "),
            "build --target binary --output type=local,dest=target/balise ."
        );
        std::fs::write(
            root.join("Cargo.toml"),
            "[dependencies]\nbalise = { version = \"=0.1.0\", features = [\"sqlite\"] }\n",
        )
        .unwrap();
        assert_eq!(super::checkout(&root), None);
    }

    #[test]
    fn what_was_built_says_how_to_run_it() {
        let image = Built {
            made: Made::Image {
                tags: vec!["shop:latest".into(), "shop:3f2a1c9".into()],
                size: Some(11_530_000),
                storage: "shop-storage".into(),
            },
            port: 3000,
            secrets: vec![
                "DATABASE_URL".into(),
                "SMTP_URL".into(),
                "BALISE_CRON_TOKEN".into(),
            ],
            required: vec!["mail.from"],
            migrate_apart: true,
        };
        assert_eq!(
            image.render(Painter(false)),
            "✓ Built `shop:latest` and `shop:3f2a1c9`, 11.5 MB: the binary alone, static, run by a user without rights.\n  \
             Run it: docker run --rm -p 3000:3000 -e DATABASE_URL -e SMTP_URL -e BALISE_CRON_TOKEN -v shop-storage:/app/storage shop:latest\n  \
             Migrate first, at each deploy: docker run --rm -e DATABASE_URL -e SMTP_URL -e BALISE_CRON_TOKEN shop:latest migrate\n  \
             Secrets, from the environment: DATABASE_URL, SMTP_URL, BALISE_CRON_TOKEN.\n  \
             Settings with no default, to set in balise.toml: mail.from."
        );
        let mut image_json = String::new();
        balise_core::json::write_value(&mut image_json, &image.to_value());
        assert!(
            image_json.contains(r#""secrets":["DATABASE_URL","SMTP_URL","BALISE_CRON_TOKEN"]"#),
            "{image_json}"
        );
        let binary = Built {
            made: Made::Binary {
                binary: "target/balise/shop".into(),
                size: Some(7_700_000),
            },
            port: 3000,
            secrets: Vec::new(),
            required: Vec::new(),
            migrate_apart: false,
        };
        assert_eq!(
            binary.render(Painter(false)),
            format!(
                "✓ Built `target/balise/shop`, 7.7 MB: static, for Linux on {}.\n  \
                 Run it: ./target/balise/shop, on port 3000. It keeps its files in `storage/` of the folder it runs from, or where `BALISE_STORAGE_DIR` says.",
                std::env::consts::ARCH
            )
        );
        let mut json = String::new();
        balise_core::json::write_value(&mut json, &binary.to_value());
        assert!(json.contains(r#""output":"binary""#), "{json}");
    }

    #[test]
    fn secrets_are_read_from_the_apps_description() {
        let empty = Value::Object(vec![]);
        assert!(secrets_from(&empty).is_empty());

        let none = Value::Object(vec![("secrets".into(), Value::Array(Vec::new()))]);
        assert!(secrets_from(&none).is_empty());

        let modules = Value::Object(vec![(
            "secrets".into(),
            Value::Array(vec![
                Value::String("DATABASE_URL".into()),
                Value::String("SMTP_URL".into()),
            ]),
        )]);
        assert_eq!(secrets_from(&modules), vec!["DATABASE_URL", "SMTP_URL"]);

        let with_app = Value::Object(vec![(
            "secrets".into(),
            Value::Array(vec![
                Value::String("DATABASE_URL".into()),
                Value::String("BALISE_CRON_TOKEN".into()),
            ]),
        )]);
        assert_eq!(
            secrets_from(&with_app),
            vec!["DATABASE_URL", "BALISE_CRON_TOKEN"]
        );
    }

    #[test]
    fn a_failed_build_says_its_errors() {
        let stderr = "#12 [build 6/7] RUN cargo build\n#12 1.2 error[E0425]: cannot find value `x`\n#12 1.3 error: could not compile `shop`\nERROR: failed to solve: process did not complete successfully\n";
        assert_eq!(
            errors(stderr),
            "#12 1.2 error[E0425]: cannot find value `x`; ERROR: failed to solve: process did not complete successfully"
        );
    }
}
