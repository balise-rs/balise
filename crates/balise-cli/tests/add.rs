//! `balise add` over registries that a fake machine answers for, as curl would: what it
//! refuses before anything is installed, what it installs, and what it puts back when the
//! install fails. The real registries are asked in the front end's suite.

mod support;

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use balise_cli::{Context, Machine, run};

/// Answers curl from `pages` by URL (`404` for the others), and pnpm and cargo with `Ok`, or
/// `install` when it is an error; keeps what pnpm and cargo were asked.
struct Registries {
    pages: Vec<(&'static str, String)>,
    install: Result<(), String>,
    asked: RefCell<Vec<String>>,
}

impl Machine for Registries {
    fn installed(&self, program: &str) -> bool {
        matches!(program, "pnpm" | "cargo" | "curl")
    }
    fn docker_running(&self) -> bool {
        false
    }
    fn os(&self) -> String {
        "Linux".into()
    }
    fn run(&self, _: &str, _: &[&str], _: &Path) -> Result<(), String> {
        Ok(())
    }
    fn output(
        &self,
        program: &str,
        args: &[&str],
        _: &Path,
        _: &[(String, String)],
    ) -> Result<String, String> {
        if program == "curl" {
            let url = args.last().unwrap();
            let page = self
                .pages
                .iter()
                .find(|(prefix, _)| url.starts_with(prefix));
            return Ok(match page {
                Some((_, body)) => format!("{body}\n200"),
                None => "{}\n404".into(),
            });
        }
        self.asked
            .borrow_mut()
            .push(format!("{program} {}", args.join(" ")));
        self.install.clone().map(|_| String::new())
    }
}

fn project(test: &str) -> PathBuf {
    let root = support::temp("balise-add-tests").join(test);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("frontend")).unwrap();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"app\"\n").unwrap();
    std::fs::write(root.join("balise.toml"), "").unwrap();
    std::fs::write(
        root.join("frontend/package.json"),
        "{ \"name\": \"front\", \"private\": true }\n",
    )
    .unwrap();
    root
}

fn balise(root: &Path, args: &[&str], machine: &Registries) -> (String, u8) {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let mut input: &[u8] = b"";
    let mut said = Vec::new();
    let mut context = Context {
        cwd: root.to_path_buf(),
        interactive: false,
        input: &mut input,
        output: &mut said,
        color: false,
        machine,
        passthrough: false,
    };
    run(&args, &mut context)
}

/// An npm document: each version with its date and its scripts.
fn npm(versions: &[(&str, &str, &str)]) -> String {
    let manifests: Vec<String> = versions
        .iter()
        .map(|(version, _, scripts)| format!("\"{version}\":{{\"scripts\":{{{scripts}}}}}"))
        .collect();
    let times: Vec<String> = versions
        .iter()
        .map(|(version, date, _)| format!("\"{version}\":\"{date}\""))
        .collect();
    format!(
        "{{\"versions\":{{{}}},\"time\":{{{}}}}}",
        manifests.join(","),
        times.join(",")
    )
}

const NO_ADVISORY: (&str, &str) = ("https://api.osv.dev/", "{\"results\":[{}]}");

fn registries(pages: Vec<(&'static str, String)>) -> Registries {
    Registries {
        pages,
        install: Ok(()),
        asked: RefCell::new(Vec::new()),
    }
}

#[test]
fn a_package_checked_is_added_at_its_newest_version_old_enough() {
    let root = project("added");
    let machine = registries(vec![
        (
            "https://registry.npmjs.org/zod",
            npm(&[
                ("3.24.0", "2020-01-01T00:00:00Z", ""),
                ("3.25.0", "2020-02-01T00:00:00Z", ""),
                ("4.0.0-beta.1", "2020-03-01T00:00:00Z", ""),
                ("4.0.0", "2099-01-01T00:00:00Z", ""),
            ]),
        ),
        (NO_ADVISORY.0, NO_ADVISORY.1.into()),
    ]);
    let (out, code) = balise(&root, &["add", "npm", "zod", "--native"], &machine);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.starts_with("Added `zod@3.25.0` to frontend/package.json:\n  ✓ published "),
        "{out}"
    );
    assert!(
        out.contains("✓ its name is not made to look like a popular package's"),
        "{out}"
    );
    assert!(
        out.contains("✓ no install script\n  ✓ no known advisory"),
        "{out}"
    );
    assert!(
        out.ends_with(
            "note: a new dependency is a sensitive decision, pending until the user approves `dependency.npm.zod` with `balise approve` in their terminal: tell them what you added, and why."
        ),
        "{out}"
    );
    assert_eq!(
        machine.asked.borrow().as_slice(),
        ["pnpm add --save-exact zod@3.25.0"]
    );

    let (out, code) = balise(
        &root,
        &["add", "npm", "zod@4", "--dev", "--native"],
        &machine,
    );
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with("DEP0006: No version of `zod` matching `@4` is 7 days old yet\n  fix: Wait until one is (`4.0.0` was published today)"),
        "{out}"
    );
}

#[test]
fn what_is_refused_is_refused_before_anything_is_installed() {
    let root = project("refused");
    let machine = registries(vec![
        (
            "https://registry.npmjs.org/sharp-thing",
            npm(&[(
                "1.0.0",
                "2020-01-01T00:00:00Z",
                "\"postinstall\":\"node install.js\"",
            )]),
        ),
        (
            "https://registry.npmjs.org/old-thing",
            npm(&[("1.0.0", "2020-01-01T00:00:00Z", "")]),
        ),
        (
            "https://api.osv.dev/",
            "{\"results\":[{\"vulns\":[{\"id\":\"GHSA-1234\",\"summary\":\"Prototype pollution\"}]}]}"
                .into(),
        ),
    ]);
    let refused = |args: &[&str]| balise(&root, args, &machine);

    let (out, code) = refused(&["add", "npm", "loadsh", "--native"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with("DEP0007: `loadsh` is close to `lodash`, one of the most used npm packages\n  fix: If you meant `lodash`: `balise add npm lodash`. If `loadsh` is the one wanted, checked on its page: `balise add npm loadsh --exact-name`."),
        "{out}"
    );
    let (out, code) = refused(&["add", "npm", "no-such-thing-at-all", "--native"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with("DEP0005: `no-such-thing-at-all` is not a package of npm\n  fix: Check its name at https://www.npmjs.com/package/no-such-thing-at-all."),
        "{out}"
    );
    let (out, code) = refused(&["add", "npm", "sharp-thing", "--native"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with("DEP0009: `sharp-thing@1.0.0` runs a script when installed (postinstall)"),
        "{out}"
    );
    let (out, code) = refused(&["add", "npm", "old-thing", "--native"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with(
            "DEP0008: `old-thing@1.0.0` has known advisories: GHSA-1234: Prototype pollution"
        ),
        "{out}"
    );
    assert!(machine.asked.borrow().is_empty(), "nothing installed");

    // A script the user allowed.
    std::fs::write(
        root.join("frontend/pnpm-workspace.yaml"),
        "allowBuilds:\n  sharp-thing: true\n",
    )
    .unwrap();
    let (out, _) = refused(&["add", "npm", "sharp-thing", "--native"]);
    assert!(out.starts_with("DEP0008: `sharp-thing@1.0.0`"), "{out}");
}

#[test]
fn an_install_refused_puts_the_files_back() {
    let root = project("put-back");
    let package = std::fs::read_to_string(root.join("frontend/package.json")).unwrap();
    let mut machine = registries(vec![
        (
            "https://registry.npmjs.org/esbuildish",
            npm(&[("1.0.0", "2020-01-01T00:00:00Z", "")]),
        ),
        (NO_ADVISORY.0, NO_ADVISORY.1.into()),
    ]);
    machine.install =
        Err("Error: ERR_PNPM_IGNORED_BUILDS\n  ╰─▶ Ignored build scripts: esbuild@0.25.0\n".into());
    // pnpm wrote `package.json` before it failed.
    std::fs::write(root.join("frontend/package.json"), &package).unwrap();
    let (out, code) = balise(&root, &["add", "npm", "esbuildish", "--native"], &machine);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with(
            "DEP0003: pnpm refused to install: `esbuild@0.25.0` run a script when installed"
        ),
        "{out}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("frontend/package.json")).unwrap(),
        package
    );
    assert!(!root.join("frontend/pnpm-lock.yaml").exists());

    machine.install = Err("ERR_PNPM_PEER_DEP_ISSUES something else".into());
    let (out, code) = balise(&root, &["add", "npm", "esbuildish", "--native"], &machine);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with(
            "DEP0012: `pnpm add esbuildish@1.0.0` failed: ERR_PNPM_PEER_DEP_ISSUES something else"
        ),
        "{out}"
    );
}

#[test]
fn a_crate_is_added_with_cargo() {
    let root = project("crate");
    let machine = registries(vec![
        (
            "https://crates.io/api/v1/crates/itoa",
            "{\"versions\":[{\"num\":\"1.0.15\",\"created_at\":\"2099-01-01T00:00:00Z\",\"yanked\":false},{\"num\":\"1.0.14\",\"created_at\":\"2020-01-01T00:00:00Z\",\"yanked\":false},{\"num\":\"1.0.13\",\"created_at\":\"2019-01-01T00:00:00Z\",\"yanked\":true}]}".into(),
        ),
        (NO_ADVISORY.0, NO_ADVISORY.1.into()),
    ]);
    let (out, code) = balise(&root, &["add", "crate", "itoa", "--native"], &machine);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.starts_with("Added `itoa@1.0.14` to Cargo.toml:"),
        "{out}"
    );
    assert!(!out.contains("install script"), "{out}");
    assert_eq!(machine.asked.borrow().as_slice(), ["cargo add itoa@1.0.14"]);

    let (out, code) = balise(&root, &["add", "npm"], &machine);
    assert_eq!(code, 2, "{out}");
    assert!(out.starts_with("CLI0003: "), "{out}");
    let (out, code) = balise(&root, &["add", "pip", "x"], &machine);
    assert_eq!(code, 2, "{out}");
    assert!(out.starts_with("CLI0004: "), "{out}");
}

/// An RFC 3339 date `seconds` before now.
fn ago(seconds: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    balise_core::event::rfc3339(now - seconds * 1000)
}

#[test]
fn a_version_a_second_too_young_for_pnpm_is_not_picked() {
    let root = project("to-the-second");
    // 7 days less an hour old: the same UTC day count as 7 days, but pnpm refuses it.
    let young = ago(7 * 86_400 - 3_600);
    let machine = registries(vec![
        (
            "https://registry.npmjs.org/zod",
            npm(&[("3.0.0", "2020-01-01T00:00:00Z", ""), ("3.1.0", &young, "")]),
        ),
        (NO_ADVISORY.0, NO_ADVISORY.1.into()),
    ]);
    let (out, code) = balise(&root, &["add", "npm", "zod", "--native"], &machine);
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with("Added `zod@3.0.0`"), "{out}");
    let (out, code) = balise(&root, &["add", "npm", "zod@3.1.0", "--native"], &machine);
    assert_eq!(code, 1, "{out}");
    assert!(out.starts_with("DEP0006: "), "{out}");
}

#[test]
fn a_dependency_already_approved_is_not_called_pending() {
    let root = project("approved");
    std::fs::create_dir_all(root.join(".balise")).unwrap();
    std::fs::write(
        root.join(".balise/approvals.toml"),
        "[[approval]]\nid = \"dependency.npm.zod\"\ntype = \"dependency\"\nvalue = 0\nreason = \"validation\"\nauthor = \"human:arthur\"\ndate = \"2026-12-01\"\n",
    )
    .unwrap();
    let machine = registries(vec![
        (
            "https://registry.npmjs.org/zod",
            npm(&[("3.0.0", "2020-01-01T00:00:00Z", "")]),
        ),
        (NO_ADVISORY.0, NO_ADVISORY.1.into()),
    ]);
    let (out, code) = balise(&root, &["add", "npm", "zod", "--native"], &machine);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.ends_with("note: `dependency.npm.zod` is already approved (human:arthur, 2026-12-01)"),
        "{out}"
    );
    assert!(!out.contains("pending"), "{out}");
}

#[test]
fn a_package_that_came_with_it_too_recent_is_its_own_error() {
    let root = project("transitive");
    let mut machine = registries(vec![
        (
            "https://registry.npmjs.org/zod",
            npm(&[("3.0.0", "2020-01-01T00:00:00Z", "")]),
        ),
        (NO_ADVISORY.0, NO_ADVISORY.1.into()),
    ]);
    machine.install = Err(
        "Error: ERR_PNPM_NO_MATURE_MATCHING_VERSION\n  ╰─▶ 1 version does not meet the minimumReleaseAge constraint:\n        postcss@8.5.31 was published at 2026-10-18T19:39:43.015Z, within the\n".into(),
    );
    let (out, code) = balise(&root, &["add", "npm", "zod", "--native"], &machine);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with("DEP0013: pnpm refused `postcss@8.5.31`, which come with `zod@3.0.0`"),
        "{out}"
    );
    assert!(out.contains("balise add npm zod@<older version>"), "{out}");

    machine.install = Err(
        "Error: ERR_PNPM_NO_MATURE_MATCHING_VERSION\n  ╰─▶ 1 version does not meet the minimumReleaseAge constraint:\n        zod@3.0.0 was published at 2026-10-18T19:39:43.015Z, within the\n".into(),
    );
    let (out, _) = balise(&root, &["add", "npm", "zod", "--native"], &machine);
    assert!(out.starts_with("DEP0001: "), "{out}");
}
