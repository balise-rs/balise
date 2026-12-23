//! `balise new`, as an agent and as a person run it; the project it creates compiles.

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

use balise_cli::{Context, Machine, run};

/// A machine whose tools the test chooses; programs it has run for real.
struct Fake {
    git: bool,
    docker: Option<bool>,
}

impl Machine for Fake {
    fn installed(&self, program: &str) -> bool {
        match program {
            "git" => self.git,
            "docker" => self.docker.is_some(),
            _ => true,
        }
    }

    fn docker_running(&self) -> bool {
        self.docker == Some(true)
    }

    fn os(&self) -> String {
        "Ubuntu 24.04".into()
    }

    fn run(&self, program: &str, args: &[&str], dir: &Path) -> Result<(), String> {
        let output = Command::new(program)
            .args(args)
            .current_dir(dir)
            .output()
            .map_err(|error| error.to_string())?;
        match output.status.success() {
            true => Ok(()),
            false => Err(String::from_utf8_lossy(&output.stderr).into_owned()),
        }
    }

    fn output(
        &self,
        _: &str,
        _: &[&str],
        _: &Path,
        _: &[(String, String)],
    ) -> Result<String, String> {
        Ok(String::new())
    }
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// A fresh folder to create projects in.
fn folder(name: &str) -> PathBuf {
    let dir = support::temp("balise-new-tests").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Runs `balise <args>` in `cwd`, answering `answers` to questions when `interactive`.
fn balise(
    cwd: &Path,
    args: &[&str],
    interactive: bool,
    answers: &str,
    machine: &Fake,
) -> (String, u8, String) {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let mut input = answers.as_bytes();
    let mut asked = Vec::new();
    let mut context = Context {
        cwd: cwd.to_path_buf(),
        interactive,
        input: &mut input,
        output: &mut asked,
        color: false,
        machine,
        passthrough: false,
    };
    let (out, code) = run(&args, &mut context);
    (out, code, String::from_utf8(asked).unwrap())
}

const EVERYTHING: Fake = Fake {
    git: true,
    docker: Some(true),
};

#[test]
fn an_agent_must_choose_the_front_end() {
    let cwd = folder("front");
    let (out, code, _) = balise(&cwd, &["new", "shop"], false, "", &EVERYTHING);
    assert_eq!(code, 2);
    assert!(
        out.starts_with("CLI0003: `balise new` needs a front end: `--front <framework>` or `--no-front`\n  fix: Run it again with what is missing: `balise new shop --no-front`."),
        "{out}"
    );
    let (out, code, _) = balise(
        &cwd,
        &["new", "shop", "--front", "vue"],
        false,
        "",
        &EVERYTHING,
    );
    assert_eq!(code, 2);
    assert!(
        out.starts_with("CLI0006: The `vue` front end is not available in Balise"),
        "{out}"
    );
    assert!(!cwd.join("shop").exists());
}

#[test]
fn names_and_folders_are_checked() {
    let cwd = folder("names");
    for name in ["Shop", "1shop", "my shop", "std", "balise"] {
        let (out, code, _) = balise(&cwd, &["new", name, "--no-front"], false, "", &EVERYTHING);
        assert_eq!(code, 2, "{name}");
        assert!(out.starts_with("CLI0007"), "{out}");
    }
    std::fs::create_dir_all(cwd.join("shop/src")).unwrap();
    let (out, code, _) = balise(&cwd, &["new", "shop", "--no-front"], false, "", &EVERYTHING);
    assert_eq!(code, 1);
    assert!(out.starts_with("CLI0008"), "{out}");
}

#[test]
fn an_agent_gets_defaults_and_a_strict_policy() {
    let cwd = folder("agent");
    let workspace = workspace();
    let args = [
        "new",
        "shop",
        "--no-front",
        "--balise-path",
        workspace.to_str().unwrap(),
    ];
    let machine = Fake {
        git: false,
        docker: None,
    };
    let (out, code, asked) = balise(&cwd, &args, false, "", &machine);
    assert_eq!(code, 0, "{out}");
    assert!(asked.is_empty(), "no question: {asked}");
    for expected in [
        "Created shop/",
        "Defaults applied:\n  modules   orm, auth, mail, jobs, http change it: --no-orm, --no-auth or --no-mail; remove http or jobs later: balise remove module http|jobs\n  database  postgres                    change it: --db sqlite or --db postgis (geographic data), or --no-orm\n  sign-in   email                       change it: --auth username\n  example   orders                      remove it later",
        "rm -r shop && balise new shop --no-front --db postgres",
        "Policy: strict",
        "balise policy preset autonomous",
        "git and Docker not installed",
        "shop/.balise/prompts/install-git.md",
    ] {
        assert!(out.contains(expected), "{expected}\n---\n{out}");
    }
    let root = cwd.join("shop");
    let policy = std::fs::read_to_string(root.join(".balise/policy.toml")).unwrap();
    assert!(policy.contains("budget = \"human\""));
    let prompt = std::fs::read_to_string(root.join(".balise/prompts/install-docker.md")).unwrap();
    assert!(prompt.starts_with("I am on Ubuntu 24.04 and I need Docker"));
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    assert!(manifest.contains("name = \"shop\""));
    assert!(
        manifest.contains(
            "balise = { features = [\"postgres\", \"auth\", \"mail\", \"jobs\", \"http\"], path = "
        ),
        "{manifest}"
    );
    assert!(root.join("build.rs").is_file());
}

#[test]
fn a_person_is_asked_and_gets_the_equivalent_command() {
    let cwd = folder("person");
    // Modules: all (default); database: SQLite; front end: none; sign-in: username;
    // example: no; policy: autonomous (default); confirm: yes.
    let (out, code, asked) = balise(
        &cwd,
        &["new", "shop"],
        true,
        "\n2\n2\n2\nn\n\n\n",
        &EVERYTHING,
    );
    assert_eq!(code, 0, "{out}");
    assert!(asked.contains("Modules?\n  1) all"), "{asked}");
    assert!(asked.contains("Database?"), "{asked}");
    assert!(asked.contains("How do users sign in?"), "{asked}");
    assert!(asked.contains("Add the example resource"), "{asked}");
    assert!(asked.contains("1) autonomous"), "{asked}");
    assert!(asked.contains("Front end?\n  1) react"), "{asked}");
    assert!(
        out.contains(
            "To create the same project again without the questions (in a script, or by an agent):\n  balise new shop --no-front --db sqlite --auth username --no-example"
        ),
        "{out}"
    );
    assert!(!out.contains("Defaults applied"), "{out}");
    assert!(
        out.starts_with("\n✔ Your project \"shop\" has been created in shop/ (Balise "),
        "{out}"
    );
    assert!(
        asked.contains("Create the project with these settings?"),
        "{asked}"
    );
    assert!(asked.contains("Modules   orm, auth, jobs, http"), "{asked}");
    let root = cwd.join("shop");
    assert!(!root.join("src/orders").exists());
    let model = std::fs::read_to_string(root.join("src/users/model.rs")).unwrap();
    assert!(model.contains("pub username: String"), "{model}");
    let draft = std::fs::read_to_string(root.join("migrations/draft/up.sql")).unwrap();
    assert!(draft.contains("CREATE TABLE users ("), "{draft}");
    assert!(!draft.contains("balise_outbox"), "{draft}");
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    assert!(!manifest.contains("\"mail\""), "{manifest}");
    let config = std::fs::read_to_string(root.join("balise.toml")).unwrap();
    assert!(!config.contains("[mail]"), "{config}");
    assert!(root.join(".git").exists());
    let commits = Command::new("git")
        .args(["rev-list", "--all", "--count"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&commits.stdout).trim(),
        "0",
        "nothing committed"
    );
    let policy = std::fs::read_to_string(root.join(".balise/policy.toml")).unwrap();
    assert!(policy.contains("Preset: autonomous"));
}

#[test]
fn by_username_leaves_the_mail_module_out() {
    let cwd = folder("username");
    let workspace = workspace();
    let args = [
        "new",
        "shop",
        "--no-front",
        "--auth",
        "username",
        "--balise-path",
        workspace.to_str().unwrap(),
    ];
    let (out, code, _) = balise(&cwd, &args, false, "", &EVERYTHING);
    assert_eq!(code, 0, "{out}");
    let root = cwd.join("shop");
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    assert!(
        manifest.contains("features = [\"postgres\", \"auth\", \"jobs\", \"http\"]"),
        "{manifest}"
    );
    let config = std::fs::read_to_string(root.join("balise.toml")).unwrap();
    assert!(!config.contains("[mail]"), "{config}");
    let settings = std::fs::read_to_string(root.join(".claude/settings.json")).unwrap();
    assert!(!settings.contains("balise mails"), "{settings}");
    let draft = std::fs::read_to_string(root.join("migrations/draft/up.sql")).unwrap();
    assert!(!draft.contains("balise_outbox"), "{draft}");
    assert!(!out.contains("--no-mail"), "{out}");
}

#[test]
fn json_gives_the_same_data() {
    let cwd = folder("json");
    let (out, code, _) = balise(&cwd, &["new", "--json", "shop"], false, "", &EVERYTHING);
    assert_eq!(code, 2);
    assert!(out.starts_with(r#"{"error":{"code":"CLI0003""#), "{out}");
}

/// The template's lockfile pins third-party crates as the workspace does. To update it after
/// a change of dependencies: `BALISE_UPDATE_TEMPLATE_LOCK=1 cargo test -p balise-cli`.
#[test]
fn the_template_lockfile_follows_the_workspace() {
    let lock = std::fs::read_to_string(workspace().join("Cargo.lock")).unwrap();
    let mut blocks = lock.split("\n[[package]]\n");
    let mut expected = blocks.next().unwrap().to_string();
    for block in blocks.filter(|block| block.contains("\nsource = ")) {
        expected.push_str("\n[[package]]\n");
        expected.push_str(block);
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("template/Cargo.lock.tpl");
    if std::env::var_os("BALISE_UPDATE_TEMPLATE_LOCK").is_some() {
        std::fs::write(&path, &expected).unwrap();
    }
    let actual = std::fs::read_to_string(&path).unwrap();
    assert!(
        actual == expected,
        "template/Cargo.lock.tpl is out of date: BALISE_UPDATE_TEMPLATE_LOCK=1 cargo test -p balise-cli"
    );
}

/// The generated project compiles and is formatted: with every module, without the example,
/// signing in by username without mail, and without any module.
#[test]
fn generated_projects_compile() {
    let cwd = folder("compile");
    let workspace = workspace();
    let path = workspace.to_str().unwrap();
    for (name, extra) in [
        ("full", &[][..]),
        ("bare", &["--no-example"][..]),
        ("names", &["--auth", "username", "--db", "sqlite"][..]),
        ("minimal", &["--minimal"][..]),
    ] {
        let mut args = vec!["new", name, "--no-front", "--balise-path", path];
        args.extend(extra);
        let (out, code, _) = balise(&cwd, &args, false, "", &EVERYTHING);
        assert_eq!(code, 0, "{out}");
        let root = cwd.join(name);
        for (command, args) in [
            ("cargo", vec!["check", "--quiet"]),
            ("cargo", vec!["fmt", "--check"]),
        ] {
            let status = Command::new(command)
                .args(&args)
                .current_dir(&root)
                .env("CARGO_TARGET_DIR", workspace.join("target/new-projects"))
                .status()
                .unwrap();
            assert!(status.success(), "{command} {args:?} in {name}");
        }
    }
}

#[test]
fn postgis_is_postgres_with_the_postgis_image() {
    let cwd = folder("postgis");
    let (out, code, _) = balise(
        &cwd,
        &["new", "geo", "--no-front", "--db", "postgis"],
        false,
        "",
        &EVERYTHING,
    );
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("--db postgis"), "{out}");
    assert!(!out.contains("--db postgres"), "{out}");
    let read = |file: &str| std::fs::read_to_string(cwd.join("geo").join(file)).unwrap();
    let manifest = read("Cargo.toml");
    assert!(manifest.contains("\"postgres\""), "{manifest}");
    assert!(!manifest.contains("postgis"), "{manifest}");
    assert!(read("balise.toml").contains("engine = \"postgres\""));
    let compose = read("compose.yaml");
    assert!(
        compose.contains("image: postgis/postgis:19-3.7"),
        "{compose}"
    );
    assert!(compose.contains("DATABASE_URL=postgres://"), "{compose}");
    assert!(compose.contains("stop_grace_period: 60s"), "{compose}");
    assert!(compose.contains("start_period: 120s"), "{compose}");

    let (out, code, _) = balise(
        &cwd,
        &["new", "none", "--no-front", "--db", "postgis", "--no-orm"],
        false,
        "",
        &EVERYTHING,
    );
    assert_ne!(code, 0, "{out}");
    assert!(out.contains("CLI0005"), "{out}");
}

#[test]
fn a_person_can_choose_postgis() {
    let cwd = folder("person_postgis");
    // Modules: all; database: the third, PostGIS; front end: none; sign-in: email.
    let (out, code, asked) = balise(
        &cwd,
        &["new", "geo"],
        true,
        "\n3\n2\n\n\n\n\n\n",
        &EVERYTHING,
    );
    assert_eq!(code, 0, "{out}\n{asked}");
    assert!(
        asked.contains(
            "postgis      PostgreSQL with PostGIS: required to store geographic data (`Point`, `Polygon`)"
        ),
        "{asked}"
    );
    assert!(out.contains("--db postgis"), "{out}");
}

#[test]
fn the_postgis_image_is_pinned_once() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let read = |path: &str| std::fs::read_to_string(root.join(path)).unwrap();
    let template = read("template/compose.yaml.tpl");
    let image = template
        .lines()
        .find_map(|line| line.trim().strip_prefix("image: postgis/postgis:"))
        .expect("the template has a PostGIS image");
    // Pinned by digest in the template; the documents name the tag.
    let image = format!("postgis/postgis:{}", image.split('@').next().unwrap());
    for (file, text) in [
        ("DB0051", read("../balise-core/src/error_codes/db.rs")),
        ("environments.md", read("../../docs/environments.md")),
        ("data.md", read("../../docs/data.md")),
    ] {
        assert!(text.contains(&image), "{file} does not name `{image}`");
    }
    assert!(!read("../../justfile").contains("postgis/postgis:"));
}

#[test]
fn compose_and_dockerignore_document_extra_services() {
    let cwd = folder("extra-services-template");
    let (out, code, _) = balise(&cwd, &["new", "shop", "--no-front"], false, "", &EVERYTHING);
    assert_eq!(code, 0, "{out}");
    let root = cwd.join("shop");
    let compose = std::fs::read_to_string(root.join("compose.yaml")).unwrap();
    for expected in [
        "Extra services:",
        "`balise build`",
        "`browser` is reserved for `balise page`",
        "# render:",
        "#   build: ./services/render",
    ] {
        assert!(compose.contains(expected), "{expected} not in:\n{compose}");
    }
    let dockerignore = std::fs::read_to_string(root.join(".dockerignore")).unwrap();
    assert!(
        dockerignore.lines().any(|line| line == "/services/"),
        "{dockerignore}"
    );
}

#[test]
fn the_react_dev_server_reads_a_file_once_its_rewrite_is_complete() {
    // A script that empties a file, then writes it, must not leave the empty version (#141).
    let cwd = folder("watch");
    let (out, code, _) = balise(
        &cwd,
        &["new", "shop", "--front", "react", "--db", "sqlite"],
        false,
        "",
        &EVERYTHING,
    );
    assert_eq!(code, 0, "{out}");
    let config = std::fs::read_to_string(cwd.join("shop/frontend/vite.config.ts")).unwrap();
    assert!(config.contains("awaitWriteFinish"), "{config}");
}
