//! The project template, embedded at build time, and how it is rendered.
//!
//! Files ending in `.tpl` are rendered: `{{name}}` takes a value, `{{#if flag}}…{{/if}}` keeps
//! its content when the flag is set. Other files are copied as they are. Names that would
//! change how the template is packaged are written differently: `gitignore` is `.gitignore`,
//! `dockerignore` is `.dockerignore`, `mcp.json` is `.mcp.json`, `claude/` is `.claude/`, and
//! `Cargo.toml.tpl` and `Cargo.lock.tpl` are not a package of their own.
//!
//! `Cargo.lock.tpl` pins every third-party crate as Balise is tested; a test keeps it equal
//! to the workspace's lockfile.

use balise_core::json;
use balise_orm::snapshot::Snapshot;
use balise_orm::{Engine, diff, migration, sql};

mod files {
    include!(concat!(env!("OUT_DIR"), "/template.rs"));
}

/// The choices that change what is written.
pub struct Choices<'a> {
    pub name: &'a str,
    /// What `[dependencies]` says for `balise`: `"=0.1.0"` or `{ path = "…" }`.
    pub dependency: &'a str,
    /// What `[dev-dependencies]` says for `balise`: the same, with its test tooling.
    pub test_dependency: &'a str,
    /// The local checkout of Balise (`--balise-path`): the dev container mounts it and
    /// builds its CLI from it, instead of installing a published one.
    pub checkout: Option<&'a str>,
    pub example: bool,
    /// The database, `postgres` or `sqlite`, with the `orm` module; none without it.
    pub database: Option<&'a str>,
    /// With `postgres`: the dev database is the PostGIS image (`--db postgis`), for `Point`
    /// and `Polygon`. Nothing else changes.
    pub postgis: bool,
    /// The front end's framework, `react`: its files are those of `frontend/react/`, and the
    /// client is generated for it. None for an API alone.
    pub front: Option<&'a str>,
    /// With the `auth` module, what users sign in with: `email` or `username`. Its files are
    /// those of `src/users/` and `src/auth/`, and of their `<email|username>/` subfolder.
    pub auth: Option<&'a str>,
    /// With the `mail` module.
    pub mail: bool,
}

/// The ways users sign in.
pub const SIGN_INS: &[&str] = &["email", "username"];

/// The versions of Node and pnpm the dev image installs, for a project with a front end;
/// `package.json` pins the same pnpm.
const NODE: &str = "26";
const PNPM: &str = "12.23.0";

/// POSIX shell preamble shared by `.mcp.json` and the `Stop` hook in `.claude/settings.json`.
/// Appends Cargo's `bin` directory (`$CARGO_HOME/bin`, else `$HOME/.cargo/bin`) after `$PATH`
/// so sessions started without sourcing a shell profile still find `balise` and
/// `cargo`/`rustc`/`rustfmt`, while keeping existing `PATH` entries first and avoiding a
/// leading `:` when `PATH` is empty. Uses no `${…}` braces so MCP clients that expand
/// variables in `args` leave it untouched.
const CARGO_PATH_PREAMBLE: &str = r#"b="$HOME/.cargo/bin"; [ -n "$CARGO_HOME" ] && b="$CARGO_HOME/bin"; [ -n "$PATH" ] && PATH="$PATH:$b" || PATH="$b"; export PATH"#;

/// Every file of the project, with its path and content.
pub fn render(choices: &Choices) -> Vec<(String, Vec<u8>)> {
    let rust = rust_version();
    let cargo_path = CARGO_PATH_PREAMBLE
        .replace('\\', r"\\")
        .replace('"', r#"\""#);
    let values = [
        ("name", choices.name),
        ("balise_dependency", choices.dependency),
        ("balise_test_dependency", choices.test_dependency),
        ("balise_path", choices.checkout.unwrap_or_default()),
        ("rust", rust),
        ("node", NODE),
        ("pnpm", PNPM),
        ("cargo_path", cargo_path.as_str()),
    ];
    let flags = [
        ("example", choices.example),
        ("local", choices.checkout.is_some()),
        ("published", choices.checkout.is_none()),
        ("orm", choices.database.is_some()),
        ("postgres", choices.database == Some("postgres")),
        (
            "postgis",
            choices.database == Some("postgres") && choices.postgis,
        ),
        (
            "plain_postgres",
            choices.database == Some("postgres") && !choices.postgis,
        ),
        ("sqlite", choices.database == Some("sqlite")),
        ("front", choices.front.is_some()),
        ("auth", choices.auth.is_some()),
        ("email", choices.auth == Some("email")),
        ("username", choices.auth == Some("username")),
        (
            "auth_front",
            choices.auth.is_some() && choices.front.is_some(),
        ),
        (
            "orm_front",
            choices.database.is_some() && choices.front.is_some(),
        ),
        ("owned_orders", choices.example && choices.auth.is_some()),
        ("public_orders", choices.example && choices.auth.is_none()),
        ("mail", choices.mail),
        ("mail_front", choices.mail && choices.front.is_some()),
    ];
    let mut files: Vec<(String, Vec<u8>)> = files::FILES
        .iter()
        .filter(|(path, _)| choices.example || !path.starts_with("src/orders/"))
        // The client of each variant, written below.
        .filter(|(path, _)| !path.starts_with("client/"))
        // The users and their routes, with the files of their way to sign in; the orders,
        // owned with them.
        .filter_map(|(path, content)| variant_path(path, choices).map(|path| (path, *content)))
        // The front end of the framework chosen, without the example's pages unless chosen.
        .filter_map(|(path, content)| match path.strip_prefix("frontend/") {
            None => Some((path, content)),
            Some(rest) => {
                let (framework, rest) = rest.split_once('/')?;
                let kept = choices.front == Some(framework)
                    && (choices.example || !rest.starts_with("src/pages/orders/"));
                kept.then(|| (format!("frontend/{rest}"), content))
            }
        })
        // Datasets are written with the factories of the models.
        .filter(|(path, _)| choices.database.is_some() || !path.starts_with("src/seeds/"))
        // The build script makes cargo notice a new migration.
        .filter(|(path, _)| choices.database.is_some() || path != "build.rs")
        // The tables of the draft migration, assembled below.
        .filter(|(path, _)| !path.starts_with("migrations/"))
        .map(|(path, content)| {
            let (path, content) = match path.strip_suffix(".tpl") {
                Some(path) => {
                    let text = String::from_utf8_lossy(content);
                    (path, fill(&text, &values, &flags).into_bytes())
                }
                None => (path.as_str(), content.to_vec()),
            };
            let path = match path {
                "gitignore" => ".gitignore",
                "dockerignore" => ".dockerignore",
                "mcp.json" => ".mcp.json",
                "claude/settings.json" => ".claude/settings.json",
                path => path,
            };
            (path.to_string(), content)
        })
        .collect();
    files.extend(draft(choices));
    files.extend(client(choices));
    files
}

/// The client a project with a front end starts with, in `frontend/src/balise/`: the files
/// generated for the API of its variant, kept in `client/<variant>/`, which a test keeps
/// equal to what `balise check` generates, then the runtime.
fn client(choices: &Choices) -> Vec<(String, Vec<u8>)> {
    let framework = match choices.front {
        None => return Vec::new(),
        Some("react") => Some(balise_ts::Framework::React),
        Some(_) => None,
    };
    let auth = choices.auth.unwrap_or("bare");
    let variant = match (choices.auth, choices.example) {
        (None, true) => "example".to_string(),
        (_, true) => format!("{auth}-example"),
        (_, false) => auth.to_string(),
    };
    let folder = format!("client/{variant}/");
    let mut files: Vec<(String, Vec<u8>)> = files::FILES
        .iter()
        .filter_map(|(path, content)| {
            let name = path.strip_prefix(&folder)?;
            Some((format!("{}/{name}", balise_ts::DIR), content.to_vec()))
        })
        .collect();
    files.extend(balise_ts::runtime(framework).into_iter().map(|file| {
        (
            format!("{}/{}", balise_ts::DIR, file.name),
            file.text.into_bytes(),
        )
    }));
    files
}

/// The ways the example's orders are kept: by their owner with the `auth` module, as
/// everyone's otherwise.
const ORDERS: &[&str] = &["owned", "public"];

/// Where `path` goes, if it goes: in a folder with a subfolder per variant (a way to sign
/// in, the orders owned or not), the files of the variant chosen move up and the others go.
/// The folders of the `auth` module go without it.
fn variant_path(path: &str, choices: &Choices) -> Option<String> {
    let orders = match choices.auth {
        Some(_) => "owned",
        None => "public",
    };
    let folders: [(&str, &[&str], Option<&str>); 4] = [
        ("src/users/", SIGN_INS, choices.auth),
        ("src/auth/", SIGN_INS, choices.auth),
        ("frontend/react/src/pages/auth/", SIGN_INS, choices.auth),
        ("src/orders/", ORDERS, Some(orders)),
    ];
    let Some((folder, variants, chosen, rest)) =
        folders.iter().find_map(|(folder, variants, chosen)| {
            Some((folder, variants, chosen, path.strip_prefix(folder)?))
        })
    else {
        return Some(path.to_string());
    };
    let chosen = (*chosen)?;
    match rest.split_once('/') {
        Some((dir, rest)) if variants.contains(&dir) => {
            (dir == chosen).then(|| format!("{folder}{rest}"))
        }
        _ => Some(path.to_string()),
    }
}

/// The draft migration that creates the tables of the choices, the example's, the users' and
/// the modules', in the SQL of the engine, as `balise migrate` writes it. A draft, not a
/// frozen migration: a new project has deployed nothing, and removing the example rewrites
/// it. Each part's tables are kept in `migrations/<engine>/<part>.json`, which a test of the
/// facade keeps equal to the models.
fn draft(choices: &Choices) -> Vec<(String, Vec<u8>)> {
    let Some(name) = choices.database else {
        return Vec::new();
    };
    let engine = match name {
        "sqlite" => Engine::Sqlite,
        _ => Engine::Postgres,
    };
    let users = choices.auth.map(|way| format!("users-{way}"));
    let orders = match choices.auth {
        Some(_) => "orders-owned",
        None => "orders",
    };
    let parts = [
        choices.example.then_some(orders),
        users.as_deref(),
        choices.auth.map(|_| "auth"),
        choices.mail.then_some("mail"),
        // Durable jobs: with any database.
        Some("jobs"),
    ];
    let mut models = Snapshot::empty(engine);
    for part in parts.into_iter().flatten() {
        let path = format!("migrations/{name}/{part}.json");
        let (_, content) = files::FILES
            .iter()
            .find(|(p, _)| *p == path)
            .unwrap_or_else(|| panic!("the template has `{path}`"));
        let tables = json::parse(content)
            .and_then(|value| Snapshot::from_value(&value))
            .unwrap_or_else(|error| panic!("`{path}` is a schema: {error}"));
        models.tables.extend(tables.tables);
    }
    if models.tables.is_empty() {
        return Vec::new();
    }
    models.tables.sort_by(|a, b| a.name.cmp(&b.name));
    let empty = Snapshot::empty(engine);
    let changes = diff::diff(&empty, &models, &[])
        .unwrap_or_else(|_| panic!("new tables need no decision"))
        .changes;
    let steps = sql::steps(&changes, &empty, &models);
    let up = migration::render(
        migration::DRAFT_HEADER,
        &[],
        false,
        &steps,
        &Default::default(),
    );
    let schema = crate::migrations::draft_schema(&models, None, &up);
    vec![
        ("migrations/draft/up.sql".to_string(), up.into_bytes()),
        (
            "migrations/draft/schema.json".to_string(),
            schema.into_bytes(),
        ),
    ]
}

/// A skeleton of the generators, `resource/orm/mod.rs`, as it is.
pub(crate) fn skeleton(path: &str) -> &'static str {
    let (_, content) = files::GENERATE
        .iter()
        .find(|(p, _)| *p == path)
        .unwrap_or_else(|| panic!("the generators have a skeleton `{path}`"));
    std::str::from_utf8(content).expect("skeletons are UTF-8")
}

/// The tables of an optional module (`mail`, `jobs`, `auth`) for `engine`, read from the
/// embedded template snapshots that tests keep equal to the real module schemas.
pub(crate) fn module_tables(engine: Engine, module: &str) -> Snapshot {
    let name = match engine {
        Engine::Sqlite => "sqlite",
        Engine::Postgres => "postgres",
    };
    let path = format!("migrations/{name}/{module}.json");
    let Some((_, content)) = files::FILES.iter().find(|(p, _)| *p == path) else {
        return Snapshot::empty(engine);
    };
    json::parse(content)
        .and_then(|value| Snapshot::from_value(&value))
        .unwrap_or_else(|error| panic!("`{path}` is a schema: {error}"))
}

/// The `<!-- balise:module <module> -->` blocks of `AGENTS.md.tpl`, rendered for a project
/// with these `orm` and `front` flags (without scaffolding auth routes or pages).
pub(crate) fn module_guide_blocks(
    module: &str,
    orm: bool,
    front: bool,
) -> Vec<crate::modules::GuideBlock> {
    use crate::modules::{BlockAnchor, GuideBlock};

    let (_, content) = files::FILES
        .iter()
        .find(|(p, _)| *p == "AGENTS.md.tpl")
        .expect("the template has `AGENTS.md.tpl`");
    let tpl = std::str::from_utf8(content).expect("AGENTS.md.tpl is UTF-8");
    let flags = [
        ("orm", orm),
        ("front", front),
        ("mail", module == "mail"),
        ("mail_front", module == "mail" && front),
        ("auth", module == "auth"),
    ];
    let rendered = fill(tpl, &[], &flags);
    let open = format!("<!-- balise:module {module} -->");
    let close = format!("<!-- /balise:module {module} -->");
    let mut blocks = Vec::new();
    let mut section = String::new();
    let mut inside = false;
    let mut buf = String::new();
    for line in rendered.split_inclusive('\n') {
        let trimmed = line.trim();
        if !inside && trimmed.starts_with("## ") {
            section = trimmed.to_string();
        }
        if !inside && trimmed == open {
            inside = true;
            buf.clear();
            buf.push_str(line);
        } else if inside {
            buf.push_str(line);
            if trimmed == close {
                inside = false;
                let starts_section = buf
                    .lines()
                    .nth(1)
                    .is_some_and(|second| second.starts_with("## "));
                let anchor = if starts_section {
                    BlockAnchor::Before(&["## Front end", "## Tests"])
                } else {
                    BlockAnchor::EndOfSection(section.clone())
                };
                blocks.push(GuideBlock {
                    anchor,
                    content: buf.clone(),
                });
            }
        }
    }
    blocks
}

/// The packages of the front end's template, which a new project starts with: none is a
/// decision of the project.
pub(crate) fn front_packages() -> Vec<String> {
    let mut names = Vec::new();
    for (path, content) in files::FILES {
        if !path.ends_with("package.json.tpl") {
            continue;
        }
        let text = std::str::from_utf8(content).expect("package.json is UTF-8");
        if let Ok(value) = balise_core::json::parse(text.as_bytes()) {
            names.extend(crate::decisions::packages(&value));
        }
    }
    names
}

/// The Rust version `rust-toolchain.toml` pins, which the dev image starts from.
fn rust_version() -> &'static str {
    let (_, content) = files::FILES
        .iter()
        .find(|(path, _)| *path == "rust-toolchain.toml")
        .expect("the template pins a toolchain");
    let text = std::str::from_utf8(content).expect("rust-toolchain.toml is UTF-8");
    text.lines()
        .find_map(|line| line.trim().strip_prefix("channel = "))
        .map(|value| value.trim_matches('"'))
        .expect("rust-toolchain.toml has a channel")
}

/// Fills `{{value}}` and keeps or removes `{{#if flag}}…{{/if}}`.
pub(crate) fn fill(text: &str, values: &[(&str, &str)], flags: &[(&str, bool)]) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{#if ") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 6..];
        let Some(close) = after.find("}}") else { break };
        let flag = after[..close].trim();
        let body_start = &after[close + 2..];
        let Some(end) = body_start.find("{{/if}}") else {
            break;
        };
        if flags.iter().any(|(name, on)| *name == flag && *on) {
            out.push_str(&body_start[..end]);
        }
        rest = &body_start[end + 7..];
    }
    out.push_str(rest);
    for (name, value) in values {
        out = out.replace(&format!("{{{{{name}}}}}"), value);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_and_conditions_are_filled() {
        let text = "a {{name}}\n{{#if example}}mod orders;\n{{/if}}end";
        assert_eq!(
            fill(text, &[("name", "shop")], &[("example", true)]),
            "a shop\nmod orders;\nend"
        );
        assert_eq!(
            fill(text, &[("name", "shop")], &[("example", false)]),
            "a shop\nend"
        );
    }

    #[test]
    fn the_database_brings_its_files() {
        let files = |database| {
            let choices = Choices {
                name: "shop",
                dependency: "\"=0.1.0\"",
                test_dependency: "{ version = \"=0.1.0\", features = [\"test\"] }",
                checkout: None,
                example: false,
                database,
                postgis: false,
                front: None,
                auth: None,
                mail: false,
            };
            render(&choices)
        };
        let file = |files: &[(String, Vec<u8>)], name: &str| {
            files
                .iter()
                .find(|(path, _)| path == name)
                .map(|(_, content)| String::from_utf8_lossy(content).into_owned())
        };
        let postgres = files(Some("postgres"));
        assert!(file(&postgres, "build.rs").is_some());
        let config = file(&postgres, "balise.toml").unwrap();
        assert!(config.contains("[database]\n"), "{config}");
        assert!(config.contains("\nengine = \"postgres\"\n"), "{config}");
        let compose = file(&postgres, "compose.yaml").unwrap();
        assert!(compose.contains("  db:\n    image: postgres:"), "{compose}");
        assert!(compose.contains("DATABASE_URL=postgres://"), "{compose}");

        assert!(
            compose.contains("    image: postgres:19@sha256:"),
            "{compose}"
        );
        assert!(!compose.contains("postgis"), "{compose}");

        // `--db postgis`: the same project, but for the image of the database.
        let postgis = {
            let choices = Choices {
                name: "shop",
                dependency: "\"=0.1.0\"",
                test_dependency: "{ version = \"=0.1.0\", features = [\"test\"] }",
                checkout: None,
                example: false,
                database: Some("postgres"),
                postgis: true,
                front: None,
                auth: None,
                mail: false,
            };
            render(&choices)
        };
        let geo = file(&postgis, "compose.yaml").unwrap();
        assert!(geo.contains("  db:\n    image: postgis/postgis:"), "{geo}");
        assert!(
            geo.contains("    image: postgis/postgis:19-3.7@sha256:"),
            "{geo}"
        );
        let image = |text: &str| {
            text.lines()
                .filter(|line| {
                    !line.contains("image: postgis") && !line.contains("image: postgres")
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert_eq!(image(&geo), image(&compose));
        assert_eq!(
            file(&postgis, "balise.toml"),
            file(&postgres, "balise.toml")
        );
        assert_eq!(file(&postgis, "Cargo.toml"), file(&postgres, "Cargo.toml"));

        let sqlite = files(Some("sqlite"));
        assert!(
            file(&sqlite, "balise.toml")
                .unwrap()
                .contains("engine = \"sqlite\"")
        );
        assert!(
            !file(&sqlite, "compose.yaml")
                .unwrap()
                .contains("image: postgres")
        );

        let none = files(None);
        assert!(file(&none, "build.rs").is_none());
        assert!(!file(&none, "balise.toml").unwrap().contains("database"));
        assert!(!file(&none, "AGENTS.md").unwrap().contains("## Data"));
    }

    #[test]
    fn the_example_can_be_left_out() {
        let choices = |example| Choices {
            name: "shop",
            dependency: "\"=0.1.0\"",
            test_dependency: "{ version = \"=0.1.0\", features = [\"test\"] }",
            checkout: None,
            example,
            database: Some("postgres"),
            postgis: false,
            front: None,
            auth: None,
            mail: false,
        };
        let with: Vec<String> = render(&choices(true)).into_iter().map(|(p, _)| p).collect();
        assert!(with.contains(&"src/orders/mod.rs".to_string()));
        assert!(with.contains(&".gitignore".to_string()));
        assert!(with.contains(&"Cargo.toml".to_string()));
        let without: Vec<String> = render(&choices(false))
            .into_iter()
            .map(|(p, _)| p)
            .collect();
        assert!(!without.iter().any(|p| p.starts_with("src/orders")));
    }

    #[test]
    fn the_dev_container_follows_the_choices() {
        let file = |checkout, name: &str| {
            let choices = Choices {
                name: "shop",
                dependency: "\"=0.1.0\"",
                test_dependency: "{ version = \"=0.1.0\", features = [\"test\"] }",
                checkout,
                example: false,
                database: Some("postgres"),
                postgis: false,
                front: None,
                auth: None,
                mail: false,
            };
            let (_, content) = render(&choices)
                .into_iter()
                .find(|(path, _)| path == name)
                .unwrap();
            String::from_utf8(content).unwrap()
        };
        let image = file(None, "Dockerfile");
        assert!(image.contains(&format!("FROM rust:{}-slim AS dev", rust_version())));
        assert!(image.contains("cargo install balise-cli --version \"=${BALISE_VERSION}\""));
        assert!(file(None, "compose.yaml").contains("BALISE_VERSION: ${BALISE_VERSION"));
        // The production image, last: the binary alone, without Node for an API alone.
        let prod = &image[image.find("AS prod").unwrap()..];
        assert!(prod.contains("ENTRYPOINT [\"/app/shop\"]"), "{prod}");
        assert!(prod.contains("USER 65532:65532"));
        assert!(!image.contains("--from=balise"));
        assert!(!image.contains("BALISE_SOURCES"));
        assert!(!image.contains("node"));
        let ignored = file(None, ".dockerignore");
        assert!(ignored.lines().any(|line| line == ".env"), "{ignored}");
        assert!(ignored.lines().any(|line| line == "/target/"), "{ignored}");

        let image = file(Some("/src/balise"), "Dockerfile");
        assert!(!image.contains("BALISE_VERSION"));
        assert!(image.contains("--path /src/balise/crates/balise-cli"));
        assert!(image.contains("COPY --from=balise crates /src/balise/crates"));
        assert!(image.contains("find /src/balise -type f -exec touch {} +"));
        assert!(image.contains("echo \"$BALISE_SOURCES\" > target/balise-sources"));
        let compose = file(Some("/src/balise"), "compose.yaml");
        assert!(compose.contains("- /src/balise:/src/balise:ro"));
        assert!(!compose.contains("BALISE_VERSION"));
    }

    #[test]
    fn the_users_and_the_draft_follow_the_modules() {
        let files = |auth, mail| {
            let choices = Choices {
                name: "shop",
                dependency: "\"=0.1.0\"",
                test_dependency: "{ version = \"=0.1.0\", features = [\"test\"] }",
                checkout: None,
                example: false,
                database: Some("sqlite"),
                postgis: false,
                front: None,
                auth,
                mail,
            };
            render(&choices)
        };
        let file = |files: &[(String, Vec<u8>)], name: &str| {
            files
                .iter()
                .find(|(path, _)| path == name)
                .map(|(_, content)| String::from_utf8_lossy(content).into_owned())
        };
        let by_email = files(Some("email"), true);
        let model = file(&by_email, "src/users/model.rs").unwrap();
        assert!(
            model.contains("pub confirmed_at: Option<DateTime>"),
            "{model}"
        );
        assert!(file(&by_email, "src/users/tests.rs").is_some());
        assert!(
            file(&by_email, "src/main.rs")
                .unwrap()
                .contains("mod users;")
        );
        assert!(!by_email.iter().any(|(path, _)| path.contains("username")));
        let draft = file(&by_email, "migrations/draft/up.sql").unwrap();
        for table in [
            "users",
            "balise_sessions",
            "balise_sign_in_failures",
            "balise_outbox",
        ] {
            assert!(
                draft.contains(&format!("CREATE TABLE {table} (")),
                "{table}: {draft}"
            );
        }
        assert!(draft.starts_with("-- Draft migration"), "{draft}");
        let schema = file(&by_email, "migrations/draft/schema.json").unwrap();
        assert!(schema.contains(r#""engine": "sqlite""#), "{schema}");

        let by_name = files(Some("username"), false);
        let model = file(&by_name, "src/users/model.rs").unwrap();
        assert!(model.contains("pub username: String"), "{model}");
        let draft = file(&by_name, "migrations/draft/up.sql").unwrap();
        assert!(!draft.contains("balise_outbox"), "{draft}");

        let none = files(None, false);
        assert!(!none.iter().any(|(path, _)| path.starts_with("src/users/")));
        // A database brings the tables of the jobs, and nothing else.
        let draft = file(&none, "migrations/draft/up.sql").unwrap();
        assert!(draft.contains("CREATE TABLE balise_jobs ("), "{draft}");
        assert!(
            draft.contains("CREATE TABLE balise_job_schedules ("),
            "{draft}"
        );
        assert!(draft.contains("CREATE TABLE balise_job_rates ("), "{draft}");
        assert_eq!(draft.matches("CREATE TABLE").count(), 3, "{draft}");
        assert!(!file(&none, "src/main.rs").unwrap().contains("mod users;"));
    }

    /// The front-end tests' runner is for development only: the production image keeps the
    /// binary alone.
    #[test]
    fn the_front_end_has_a_test_runner_for_development() {
        let files = render(&Choices {
            name: "shop",
            dependency: "\"=0.1.0\"",
            test_dependency: "\"=0.1.0\"",
            checkout: None,
            example: false,
            database: None,
            postgis: false,
            front: Some("react"),
            auth: None,
            mail: false,
        });
        let (_, content) = files
            .iter()
            .find(|(path, _)| path == "frontend/package.json")
            .expect("a React project has its package.json");
        let package = balise_core::json::parse(content).unwrap();
        let get = |list: &str, name: &str| {
            crate::value::get(&package, list).and_then(|l| crate::value::text(l, name))
        };
        assert_eq!(get("scripts", "test"), Some("vitest run --passWithNoTests"));
        assert!(get("devDependencies", "vitest").is_some());
        assert_eq!(get("dependencies", "vitest"), None);
    }

    #[test]
    fn the_front_end_follows_its_framework() {
        let files = |front, example| {
            let choices = Choices {
                name: "shop",
                dependency: "\"=0.1.0\"",
                test_dependency: "{ version = \"=0.1.0\", features = [\"test\"] }",
                checkout: None,
                example,
                database: Some("postgres"),
                postgis: false,
                front,
                auth: None,
                mail: false,
            };
            render(&choices)
        };
        let file = |files: &[(String, Vec<u8>)], name: &str| {
            files
                .iter()
                .find(|(path, _)| path == name)
                .map(|(_, content)| String::from_utf8_lossy(content).into_owned())
        };

        let react = files(Some("react"), true);
        for path in [
            "frontend/package.json",
            "frontend/pnpm-lock.yaml",
            "frontend/pnpm-workspace.yaml",
            "frontend/vite.config.ts",
            "frontend/src/main.tsx",
            "frontend/src/pages/orders/OrderList.tsx",
        ] {
            assert!(file(&react, path).is_some(), "{path}");
        }
        assert!(
            !react
                .iter()
                .any(|(path, _)| path.starts_with("frontend/react") || path.starts_with("client/"))
        );
        // The client of its API, from the start: its variant's files, then the runtime.
        let client: Vec<&str> = react
            .iter()
            .filter_map(|(path, _)| path.strip_prefix("frontend/src/balise/"))
            .collect();
        assert_eq!(
            client,
            [
                "index.ts",
                "routes.ts",
                "rules.ts",
                "shapes.ts",
                "types.ts",
                "client.ts",
                "react.ts"
            ]
        );
        let routes = file(&react, "frontend/src/balise/routes.ts").unwrap();
        assert!(routes.contains("export const orders = {"), "{routes}");
        let bare = files(Some("react"), false);
        let routes = file(&bare, "frontend/src/balise/routes.ts").unwrap();
        assert!(!routes.contains("export const orders = {"), "{routes}");
        assert!(
            !files(None, true)
                .iter()
                .any(|(path, _)| path.starts_with("frontend/"))
        );
        let package = file(&react, "frontend/package.json").unwrap();
        assert!(package.contains("\"name\": \"shop-frontend\""), "{package}");
        assert!(package.contains(&format!("\"packageManager\": \"pnpm@{PNPM}\"")));
        let app = file(&react, "frontend/src/App.tsx").unwrap();
        assert!(
            app.contains("<Route path=\"/orders\" element={<OrderList />} />"),
            "{app}"
        );
        assert!(
            !app.contains("Outlet")
                && !app.contains("RequireUser")
                && !app.contains("{/* balise:generate guarded routes */}"),
            "{app}"
        );

        let with_auth = |example| {
            let choices = Choices {
                name: "shop",
                dependency: "\"=0.1.0\"",
                test_dependency: "{ version = \"=0.1.0\", features = [\"test\"] }",
                checkout: None,
                example,
                database: Some("sqlite"),
                postgis: false,
                front: Some("react"),
                auth: Some("username"),
                mail: false,
            };
            render(&choices)
        };
        let auth_app = file(&with_auth(true), "frontend/src/App.tsx").unwrap();
        assert!(
            auth_app.contains(
                r#"import { BrowserRouter, Outlet, Route, Routes } from "react-router";"#
            ),
            "{auth_app}"
        );
        assert!(
            auth_app.contains(r#"import { RequireUser } from "./pages/auth/RequireUser";"#),
            "{auth_app}"
        );
        assert!(
            !auth_app.contains("// balise:orders\nimport { RequireUser }"),
            "{auth_app}"
        );
        let guard = "<Route element={<RequireUser><Outlet /></RequireUser>}>";
        let guard_pos = auth_app.find(guard).expect("guarded layout route");
        let orders_pos = auth_app
            .find("<Route path=\"/orders\" element={<OrderList />} />")
            .expect("plain OrderList route");
        let guarded_anchor_pos = auth_app
            .find("{/* balise:generate guarded routes */}")
            .expect("guarded routes anchor");
        assert!(
            guard_pos < orders_pos && orders_pos < guarded_anchor_pos,
            "{auth_app}"
        );
        assert!(
            !auth_app.contains("<RequireUser><OrderList />"),
            "{auth_app}"
        );

        let auth_bare = file(&with_auth(false), "frontend/src/App.tsx").unwrap();
        assert!(
            auth_bare.contains("Outlet")
                && auth_bare.contains("RequireUser")
                && auth_bare.contains(guard)
                && auth_bare.contains("{/* balise:generate guarded routes */}")
                && !auth_bare.contains("OrderList"),
            "{auth_bare}"
        );
        let image = file(&react, "Dockerfile").unwrap();
        assert!(
            image.contains(&format!("COPY --from=node:{NODE}-slim")),
            "{image}"
        );
        // Built in a stage of its own, then embedded in the binary.
        assert!(image.contains(&format!("FROM node:{NODE}-slim AS front")));
        assert!(image.contains("COPY --from=front /app/frontend/dist frontend/dist"));
        assert!(
            image.contains(&format!("--ignore-scripts pnpm@{PNPM}")),
            "{image}"
        );
        assert!(
            file(&react, ".gitignore")
                .unwrap()
                .contains("/frontend/node_modules/")
        );

        let alone = files(Some("react"), false);
        assert!(!alone.iter().any(|(path, _)| path.contains("pages/orders")));
        let app = file(&alone, "frontend/src/App.tsx").unwrap();
        assert!(!app.contains("orders"), "{app}");
        assert!(
            !file(&alone, "frontend/src/pages/Home.tsx")
                .unwrap()
                .contains("orders")
        );

        let none = files(None, true);
        assert!(!none.iter().any(|(path, _)| path.starts_with("frontend")));
        assert!(!file(&none, "Dockerfile").unwrap().contains("node"));
        assert!(!file(&none, ".gitignore").unwrap().contains("frontend"));
    }

    fn agents(example: bool) -> String {
        let choices = Choices {
            name: "shop",
            dependency: "\"=0.1.0\"",
            test_dependency: "{ version = \"=0.1.0\", features = [\"test\"] }",
            checkout: None,
            example,
            database: Some("postgres"),
            postgis: false,
            // With the example, every part: the front end's and the modules' too.
            front: example.then_some("react"),
            auth: example.then_some("email"),
            mail: example,
        };
        let (_, content) = render(&choices)
            .into_iter()
            .find(|(path, _)| path == "AGENTS.md")
            .unwrap();
        String::from_utf8(content).unwrap()
    }

    /// The commands a text names: `balise check`, `balise dev status`…
    fn commands_named(text: &str) -> Vec<String> {
        text.split("`balise ")
            .skip(1)
            .map(|rest| {
                rest.chars()
                    .take_while(|c| c.is_ascii_lowercase())
                    .collect::<String>()
            })
            .collect()
    }

    /// `AGENTS.md` names only commands that exist, and every command for agents: a new
    /// command cannot be forgotten there.
    #[test]
    fn agents_md_follows_the_commands() {
        for example in [true, false] {
            let text = agents(example);
            let named = commands_named(&text);
            for name in &named {
                assert!(
                    crate::COMMANDS.iter().any(|command| command.name == name),
                    "AGENTS.md names `balise {name}`, which does not exist"
                );
            }
            // `page` needs a front end, and its Debugging entry comes with it.
            for command in crate::COMMANDS.iter().filter(|c| c.for_agents) {
                assert!(
                    named.iter().any(|name| name == command.name)
                        || (!example && command.name == "page"),
                    "AGENTS.md does not say when to use `balise {}`",
                    command.name
                );
            }
        }
    }

    /// The names of Balise that "API in brief" gives exist in the API of this version.
    #[test]
    fn agents_md_names_only_balise_names_that_exist() {
        let text = agents(false);
        let start = text.find("## API in brief").unwrap();
        let end = start + text[start..].find("\n## Rules").unwrap();
        let (checked, unknown) = crate::api::names_in(&text[start..end]);
        assert!(
            unknown.is_empty(),
            "AGENTS.md names {unknown:?}, not in Balise's API"
        );
        assert!(checked > 10, "only {checked} names checked");
    }

    /// Every path `clippy.toml` disallows is a rule of `AGENTS.md`.
    #[test]
    fn agents_md_states_what_clippy_disallows() {
        let (_, clippy) = files::FILES
            .iter()
            .find(|(path, _)| *path == "clippy.toml")
            .unwrap();
        let clippy = std::str::from_utf8(clippy).unwrap();
        let text = agents(false);
        for path in clippy.split("path = \"").skip(1) {
            let path = path.split('"').next().unwrap();
            let name = path.rsplit("::").next().unwrap();
            assert!(text.contains(name), "AGENTS.md does not mention `{path}`");
        }
    }

    /// The example of a list view that counts a `HasMany` compiles and is tested in
    /// `crates/balise/tests/list_counts.rs`: the docs show it word for word, and
    /// `AGENTS.md` its closures.
    #[test]
    fn the_counting_view_of_the_docs_is_the_one_compiled() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let source =
            std::fs::read_to_string(root.join("crates/balise/tests/list_counts.rs")).unwrap();
        let excerpt = source
            .split("// docs: begin\n")
            .nth(1)
            .and_then(|rest| rest.split("// docs: end").next())
            .expect("the markers `// docs: begin` and `// docs: end`");
        let docs = std::fs::read_to_string(root.join("docs/application.md")).unwrap();
        assert!(
            docs.contains(excerpt),
            "docs/application.md does not hold the excerpt of list_counts.rs word for word"
        );
        let text = agents(false);
        for closure in [
            "#[output(from = |order| order.lines.loaded().len() as u64)]",
            "#[output(from = |_| 0)]",
        ] {
            assert!(source.contains(closure), "list_counts.rs lacks {closure}");
            assert!(text.contains(closure), "AGENTS.md lacks {closure}");
        }
    }

    /// The Claude Code settings allow only commands that exist, every command for agents
    /// that changes nothing among them, and its hook is `check`'s; with a front end, they
    /// forbid editing the generated client.
    #[test]
    fn claude_settings_name_real_commands() {
        let settings = |front: Option<&'static str>, mail: bool| {
            let choices = Choices {
                name: "shop",
                dependency: "\"=0.1.0\"",
                test_dependency: "{ version = \"=0.1.0\", features = [\"test\"] }",
                checkout: None,
                example: false,
                database: Some("postgres"),
                postgis: false,
                front,
                auth: None,
                mail,
            };
            let (_, content) = render(&choices)
                .into_iter()
                .find(|(path, _)| path == ".claude/settings.json")
                .unwrap();
            let text = String::from_utf8(content).unwrap();
            balise_core::json::parse(text.as_bytes()).unwrap();
            text
        };
        assert!(settings(Some("react"), false).contains("\"Edit(frontend/src/balise/**)\","));
        assert!(!settings(None, false).contains("frontend"));
        // Claude Code matches file rules under `Edit()`, never `Write()`: a `Write()` deny rule
        // matches nothing, so every protected file is denied through its `Edit()` rule only.
        for front in [Some("react"), None] {
            let text = settings(front, false);
            assert!(
                !text.contains("\"Write("),
                "a Write() rule never matches: {text}"
            );
            for protected in [
                ".balise/policy.toml",
                ".balise/approvals.toml",
                "perf-baseline.toml",
            ] {
                let rule = format!("\"Edit({protected})\"");
                assert!(text.contains(&rule), "the settings lack {rule}");
            }
        }
        let all = settings(Some("react"), true);
        for command in crate::COMMANDS
            .iter()
            .filter(|command| command.for_agents && !command.writes)
        {
            assert!(
                all.contains(&format!("\"Bash(balise {}", command.name)),
                "`balise {}` is for agents and changes nothing: the settings allow it",
                command.name
            );
        }
        let text = settings(None, false);
        for allowed in text.split("Bash(balise ").skip(1) {
            let name: String = allowed
                .chars()
                .take_while(|c| c.is_ascii_lowercase())
                .collect();
            assert!(
                crate::COMMANDS.iter().any(|command| command.name == name),
                "`balise {name}` is allowed, and does not exist"
            );
        }
        let audit = crate::COMMANDS.iter().find(|c| c.name == "audit").unwrap();
        let parsed = balise_core::json::parse(text.as_bytes()).unwrap();
        let stop_command = crate::value::get(&parsed, "hooks")
            .and_then(|hooks| crate::value::array(hooks, "Stop").first())
            .and_then(|entry| crate::value::array(entry, "hooks").first())
            .and_then(|hook| crate::value::text(hook, "command"))
            .expect("`.claude/settings.json` has a Stop hook command");
        assert_eq!(
            stop_command,
            format!("{CARGO_PATH_PREAMBLE}; exec balise audit --hook")
        );
        assert!(audit.options.iter().any(|option| option.name == "--hook"));
    }

    /// `.mcp.json` starts `balise mcp` through a portable `sh -c` PATH wrapper, the Stop
    /// hook in `.claude/settings.json` uses the identical PATH preamble, and Claude Code
    /// enables that server without asking.
    #[test]
    fn the_mcp_server_is_configured() {
        let choices = Choices {
            name: "shop",
            dependency: "\"=0.1.0\"",
            test_dependency: "{ version = \"=0.1.0\", features = [\"test\"] }",
            checkout: None,
            example: false,
            database: Some("postgres"),
            postgis: false,
            front: None,
            auth: None,
            mail: false,
        };
        let files = render(&choices);
        let file = |name: &str| {
            let (_, content) = files.iter().find(|(path, _)| path == name).unwrap();
            balise_core::json::parse(content).unwrap()
        };
        let mcp = file(".mcp.json");
        let server = crate::value::get(&mcp, "mcpServers")
            .and_then(|servers| crate::value::get(servers, "balise"))
            .unwrap();
        assert_eq!(crate::value::text(server, "command"), Some("sh"));
        let args = crate::value::array(server, "args");
        let [
            balise_core::json::Value::Text(flag),
            balise_core::json::Value::Text(script),
        ] = args
        else {
            panic!("`.mcp.json` runs `sh -c <script>`: {args:?}");
        };
        assert_eq!(flag, "-c");
        assert!(
            !script.contains("${"),
            "`.mcp.json` must not use `${{...}}`: {script}"
        );
        let (mcp_prefix, mcp_cmd) = script
            .rsplit_once("; exec balise ")
            .unwrap_or_else(|| panic!("`.mcp.json` ends with `exec balise <cmd>`: {script}"));
        assert!(
            crate::COMMANDS
                .iter()
                .any(|command| command.name == mcp_cmd)
        );

        let settings = file(".claude/settings.json");
        let stop_command = crate::value::get(&settings, "hooks")
            .and_then(|hooks| crate::value::array(hooks, "Stop").first())
            .and_then(|entry| crate::value::array(entry, "hooks").first())
            .and_then(|hook| crate::value::text(hook, "command"))
            .expect("`.claude/settings.json` has a Stop hook command");
        assert!(
            !stop_command.contains("${"),
            "Stop hook must not use `${{...}}`: {stop_command}"
        );
        let (hook_prefix, hook_cmd) = stop_command
            .rsplit_once("; exec balise ")
            .unwrap_or_else(|| panic!("Stop hook ends with `exec balise <cmd>`: {stop_command}"));
        assert_eq!(hook_cmd, "audit --hook");
        assert_eq!(mcp_prefix, hook_prefix);
        assert_eq!(mcp_prefix, CARGO_PATH_PREAMBLE);

        let enabled = crate::value::array(&settings, "enabledMcpjsonServers");
        assert_eq!(enabled, [balise_core::json::Value::Text("balise".into())]);
    }

    #[cfg(unix)]
    #[test]
    fn the_mcp_server_command_finds_balise_outside_path() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        struct TempDir(std::path::PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let choices = Choices {
            name: "shop",
            dependency: "\"=0.1.0\"",
            test_dependency: "{ version = \"=0.1.0\", features = [\"test\"] }",
            checkout: None,
            example: false,
            database: Some("postgres"),
            postgis: false,
            front: None,
            auth: None,
            mail: false,
        };
        let files = render(&choices);
        let parse = |name: &str| {
            let (_, content) = files.iter().find(|(path, _)| path == name).unwrap();
            balise_core::json::parse(content).unwrap()
        };
        let mcp = parse(".mcp.json");
        let server = crate::value::get(&mcp, "mcpServers")
            .and_then(|servers| crate::value::get(servers, "balise"))
            .unwrap();
        let command = crate::value::text(server, "command").unwrap();
        let args: Vec<&str> = crate::value::array(server, "args")
            .iter()
            .map(|value| match value {
                balise_core::json::Value::Text(text) => text.as_str(),
                other => panic!("non-text arg in `.mcp.json`: {other:?}"),
            })
            .collect();
        let settings = parse(".claude/settings.json");
        let stop_command = crate::value::get(&settings, "hooks")
            .and_then(|hooks| crate::value::array(hooks, "Stop").first())
            .and_then(|entry| crate::value::array(entry, "hooks").first())
            .and_then(|hook| crate::value::text(hook, "command"))
            .unwrap();

        let root = TempDir(
            std::env::temp_dir().join(format!("balise-mcp-path-test-{}", std::process::id())),
        );
        let _ = std::fs::remove_dir_all(&root.0);
        let write_stub = |dir: &std::path::Path, label: &str| {
            std::fs::create_dir_all(dir).unwrap();
            let bin = dir.join("balise");
            std::fs::write(
                &bin,
                format!("#!/bin/sh\nprintf '%s|%s|%s\\n' \"{label}\" \"$*\" \"$PATH\"\n"),
            )
            .unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        };

        let home = root.0.join("home");
        let home_bin = home.join(".cargo/bin");
        let custom_cargo = root.0.join("custom-cargo");
        let custom_bin = custom_cargo.join("bin");
        let override_bin = root.0.join("override");
        write_stub(&home_bin, "home");
        write_stub(&custom_bin, "custom");
        write_stub(&override_bin, "override");

        let run =
            |program: &str, cmd_args: &[&str], path: &str, cargo_home: Option<&std::path::Path>| {
                let mut cmd = Command::new(program);
                cmd.args(cmd_args)
                    .env_clear()
                    .env("PATH", path)
                    .env("HOME", &home);
                if let Some(cargo_home) = cargo_home {
                    cmd.env("CARGO_HOME", cargo_home);
                }
                let out = cmd.output().unwrap();
                assert!(
                    out.status.success(),
                    "command failed ({}): {}",
                    out.status,
                    String::from_utf8_lossy(&out.stderr)
                );
                String::from_utf8(out.stdout)
                    .unwrap()
                    .trim_end()
                    .to_string()
            };

        // 1. Minimal PATH without ~/.cargo/bin finds $HOME/.cargo/bin/balise and exports it.
        assert_eq!(
            run(command, &args, "/usr/bin:/bin", None),
            format!("home|mcp|/usr/bin:/bin:{}", home_bin.display())
        );
        assert_eq!(
            run("sh", &["-c", stop_command], "/usr/bin:/bin", None),
            format!("home|audit --hook|/usr/bin:/bin:{}", home_bin.display())
        );

        // 2. CARGO_HOME overrides $HOME/.cargo.
        assert_eq!(
            run(command, &args, "/usr/bin:/bin", Some(&custom_cargo)),
            format!("custom|mcp|/usr/bin:/bin:{}", custom_bin.display())
        );
        assert_eq!(
            run(
                "sh",
                &["-c", stop_command],
                "/usr/bin:/bin",
                Some(&custom_cargo)
            ),
            format!("custom|audit --hook|/usr/bin:/bin:{}", custom_bin.display())
        );

        // 3. A balise already in PATH wins over $HOME/.cargo/bin/balise.
        let with_override = format!("{}:/usr/bin:/bin", override_bin.display());
        assert_eq!(
            run(command, &args, &with_override, None),
            format!("override|mcp|{with_override}:{}", home_bin.display())
        );

        // 4. Empty PATH produces no leading `:`.
        let empty_out = run("/bin/sh", &args, "", None);
        assert_eq!(empty_out, format!("home|mcp|{}", home_bin.display()));
        assert!(!empty_out.ends_with(&format!(":{}", home_bin.display())));
    }

    /// A plain YAML value cannot hold `: `: the messages of `compose.yaml`'s variables, in
    /// both forms, must not.
    #[test]
    fn compose_values_stay_plain_yaml() {
        for checkout in [None, Some("/src/balise")] {
            let choices = Choices {
                name: "shop",
                dependency: "\"=0.1.0\"",
                test_dependency: "{ version = \"=0.1.0\", features = [\"test\"] }",
                checkout,
                example: false,
                database: Some("postgres"),
                postgis: false,
                front: None,
                auth: None,
                mail: false,
            };
            let (_, content) = render(&choices)
                .into_iter()
                .find(|(path, _)| path == "compose.yaml")
                .unwrap();
            let text = String::from_utf8(content).unwrap();
            for line in text
                .lines()
                .filter(|line| !line.trim_start().starts_with('#'))
            {
                let value = line.split_once(": ").map_or(line, |(_, value)| value);
                assert!(!value.contains(": "), "not plain YAML: {line}");
            }
        }
    }

    /// The engine reads no condition inside another: each is closed before the next opens,
    /// and every variant renders with no mark left.
    #[test]
    fn every_variant_renders_its_conditions() {
        for (path, content) in files::FILES
            .iter()
            .filter(|(path, _)| path.ends_with(".tpl"))
        {
            let text = std::str::from_utf8(content).unwrap();
            let mut open = false;
            for (at, _) in text.match_indices("{{") {
                let mark = &text[at..];
                if mark.starts_with("{{#if ") {
                    assert!(!open, "{path}: a condition inside another, at byte {at}");
                    open = true;
                } else if mark.starts_with("{{/if}}") {
                    assert!(open, "{path}: `{{{{/if}}}}` closes nothing, at byte {at}");
                    open = false;
                }
            }
            assert!(!open, "{path}: a condition is never closed");
        }
        for database in [None, Some("postgres"), Some("sqlite")] {
            for front in [None, Some("react")] {
                for auth in [None, Some("email"), Some("username")] {
                    for (example, mail) in [(false, false), (true, true)] {
                        if auth == Some("username") && mail {
                            continue; // `--auth username` leaves the mail module out
                        }
                        let choices = Choices {
                            name: "shop",
                            dependency: "\"=0.1.0\"",
                            test_dependency: "{ version = \"=0.1.0\", features = [\"test\"] }",
                            checkout: None,
                            example,
                            database,
                            postgis: false,
                            front,
                            auth,
                            mail,
                        };
                        for (path, content) in render(&choices) {
                            let text = String::from_utf8_lossy(&content);
                            assert!(
                                !text.contains("{{#if") && !text.contains("{{/if}}"),
                                "{path} keeps a condition ({database:?}, {front:?}, {auth:?})"
                            );
                            if path == "AGENTS.md" {
                                assert!(!text.contains("{{"), "AGENTS.md keeps a `{{{{` mark");
                            }
                        }
                    }
                }
            }
        }
    }
}
