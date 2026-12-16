//! The optional modules a project turns on, and what turning one off touches: the feature of
//! the manifest, the tables of `balise.toml`, the commands allowed in `.claude/settings.json`,
//! the blocks of the generated `AGENTS.md`, its tables, and the code that uses its API.
//!
//! This is the CLI's own knowledge (rule 5): the core never names a module.

use std::path::Path;

/// A module `balise remove module` turns off.
pub struct Module {
    /// The name, the feature of `balise`: `mail`.
    pub name: &'static str,
    /// The tables of `balise.toml` it owns: `[mail]`, `[env.prod.mail]`, `mail.from = …`.
    pub settings: &'static str,
    /// Its tables in the database, with the `orm` module.
    pub tables: &'static [&'static str],
    /// What marks code that uses it, as words or paths (see [`uses_in`]).
    pub api: &'static [&'static str],
    /// The commands it allows in `.claude/settings.json`.
    pub allowed: &'static [&'static str],
    /// Words that name it in prose, to list what is left of it in `AGENTS.md`.
    pub words: &'static [&'static str],
    /// The start of the paragraph that says how to add it, which stays true without it.
    pub recipe: Option<&'static str>,
}

pub const MODULES: &[Module] = &[
    Module {
        name: "mail",
        settings: "mail",
        tables: &["balise_outbox"],
        api: &["Mailer", "Mail", ".mails(", "balise::mail", "mail::"],
        allowed: &["Bash(balise mails)", "Bash(balise mails:*)"],
        words: &["mail", "mails", "Mailer", "Mail"],
        recipe: Some("- Mails, with the `\"mail\"` feature"),
    },
    Module {
        name: "http",
        settings: "http",
        tables: &[],
        api: &[
            "Http",
            ".fake_http(",
            ".http_calls(",
            "balise::http",
            "http::",
        ],
        allowed: &[],
        words: &["Http", "http"],
        recipe: None,
    },
    Module {
        name: "jobs",
        settings: "jobs",
        tables: &["balise_jobs", "balise_job_schedules"],
        api: &[
            "Jobs",
            "JobArgs",
            "balise::job",
            "balise::jobs",
            ".jobs(",
            "jobs::",
        ],
        allowed: &["Bash(balise jobs)", "Bash(balise jobs:*)"],
        words: &["job", "jobs", "Jobs", "JobArgs"],
        recipe: None,
    },
    Module {
        name: "auth",
        settings: "auth",
        tables: &[
            "balise_sessions",
            "balise_auth_tokens",
            "balise_sign_in_failures",
            "balise_devices",
        ],
        api: &["CurrentUser", "balise::auth", "auth::", ".sign_in_as("],
        allowed: &[],
        words: &["auth", "CurrentUser", "useCurrentUser"],
        recipe: None,
    },
];

/// The module called `name`.
pub fn find(name: &str) -> Option<&'static Module> {
    MODULES.iter().find(|module| module.name == name)
}

/// Why a feature of the database cannot be removed, or the modules of `root` that stand on it.
pub fn base(name: &str) -> Option<&'static str> {
    match name {
        "orm" | "postgres" | "sqlite" => Some(
            "it is the database layer of every model, migration and query of the project, not a module on top of it",
        ),
        "realtime" => Some("the realtime channels are part of Balise, with no feature to turn off"),
        _ => None,
    }
}

/// The enabled modules that stand on the database.
pub fn needing_orm(root: &Path) -> Vec<&'static str> {
    ["auth", "jobs"]
        .into_iter()
        .filter(|name| crate::project::has_feature(root, name))
        .collect()
}

/// The modules `root` has, `balise` features that `remove module` knows, in order.
pub fn enabled(root: &Path) -> Vec<&'static str> {
    MODULES
        .iter()
        .map(|module| module.name)
        .filter(|name| crate::project::has_feature(root, name))
        .collect()
}

/// `manifest` without `feature` among the `features` of `balise` in `[dependencies]`, in both
/// layouts, or why it cannot be edited. Everything else stays byte for byte.
pub fn without_feature(manifest: &str, feature: &str) -> Result<String, String> {
    let quoted = format!("\"{feature}\"");
    let mut section = String::new();
    let mut out = String::new();
    let mut done = false;
    for line in manifest.split_inclusive('\n') {
        let trimmed = line.trim();
        let mut edited = None;
        if trimmed.starts_with('[') {
            section = trimmed.to_string();
        } else if !done {
            let own = section == "[dependencies.balise]" && trimmed.starts_with("features");
            let inline = section == "[dependencies]"
                && trimmed.starts_with("balise")
                && trimmed[6..].trim_start().starts_with('=');
            if own || inline {
                let at = line
                    .find("features")
                    .ok_or("the `features` of `balise` are not on the line of the dependency")?;
                let open = line[at..]
                    .find('[')
                    .map(|i| at + i)
                    .ok_or("the `features` of `balise` are not an array on one line")?;
                let close = line[open..]
                    .find(']')
                    .map(|i| open + i)
                    .ok_or("the `features` of `balise` run over several lines")?;
                let items: Vec<&str> = line[open + 1..close]
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .collect();
                if !items.contains(&quoted.as_str()) {
                    return Err(format!("the `features` of `balise` do not list {quoted}"));
                }
                let kept: Vec<&str> = items.into_iter().filter(|i| *i != quoted).collect();
                edited = Some(format!(
                    "{}{}{}",
                    &line[..open + 1],
                    kept.join(", "),
                    &line[close..]
                ));
                done = true;
            }
        }
        out.push_str(edited.as_deref().unwrap_or(line));
    }
    match done {
        true => Ok(out),
        false => Err("`balise` has no `features` in `[dependencies]`".to_string()),
    }
}

/// `text` of `balise.toml` without the settings of `module`: its table, the `[env.…]` tables
/// of its own, and its dotted keys in the top and `[env.…]` tables, with the comment lines
/// above a table. Returns what it removed, as the lines of the file it was in.
pub fn without_settings(text: &str, module: &str) -> (String, Vec<(usize, String)>) {
    let mut out: Vec<&str> = Vec::new();
    let mut removed = Vec::new();
    // Where the section being read is: `None` is the top; `skipping` when it is the module's.
    let mut section: Option<String> = None;
    let mut skipping = false;
    for (number, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            let name = trimmed
                .trim_start_matches('[')
                .split(']')
                .next()
                .unwrap_or_default()
                .trim()
                .to_string();
            skipping = owns(&name, module);
            if skipping {
                // The comments just above the table, after a blank line, are its own.
                let mut above = out.len();
                while above > 0 && out[above - 1].trim().starts_with('#') {
                    above -= 1;
                }
                if above < out.len() && (above == 0 || out[above - 1].trim().is_empty()) {
                    out.truncate(above);
                }
                removed.push((number + 1, trimmed.to_string()));
                section = Some(name);
                continue;
            }
            section = Some(name);
        } else if skipping {
            continue;
        } else if dotted(trimmed, module)
            && section
                .as_deref()
                .is_none_or(|name| name == "env" || name.starts_with("env."))
        {
            removed.push((number + 1, trimmed.to_string()));
            continue;
        }
        out.push(line);
    }
    // A table removed at the end leaves the blank line before it.
    while !removed.is_empty() && out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    let mut kept = out.join("\n");
    if !kept.is_empty() {
        kept.push('\n');
    }
    match removed.is_empty() {
        true => (text.to_string(), removed),
        false => (kept, removed),
    }
}

/// Whether the table `name` is `module`'s: `mail`, `mail.x`, `env.prod.mail`.
fn owns(name: &str, module: &str) -> bool {
    let parts: Vec<&str> = name.split('.').map(str::trim).collect();
    match parts.as_slice() {
        [first, ..] if *first == module => true,
        ["env", _, third, ..] => *third == module,
        _ => false,
    }
}

/// Whether the line is a key of `module`: `mail.from = "…"`, `mail = { … }`.
fn dotted(line: &str, module: &str) -> bool {
    let Some(rest) = line.strip_prefix(module) else {
        return false;
    };
    rest.starts_with('.') || rest.trim_start().starts_with('=')
}

/// `settings` of `.claude/settings.json` without the `allowed` lines, and how many went.
pub fn without_allowed(text: &str, allowed: &[&str]) -> (String, usize) {
    let mut removed = 0;
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines() {
        let entry = line.trim().trim_end_matches(',').trim_matches('"');
        if allowed.contains(&entry) {
            removed += 1;
        } else {
            lines.push(line);
        }
    }
    if removed == 0 {
        return (text.to_string(), 0);
    }
    // The last entry of an array has no comma: the one before it loses its own.
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    for i in 1..out.len() {
        if out[i].trim_start().starts_with(']') {
            let before = out[i - 1].trim_end().trim_end_matches(',').to_string();
            let indent = out[i - 1].len() - out[i - 1].trim_start().len();
            out[i - 1] = format!("{}{}", &out[i - 1][..indent], before.trim_start());
        }
    }
    let mut result = out.join("\n");
    result.push('\n');
    (result, removed)
}

fn open(module: &str) -> String {
    format!("<!-- balise:module {module} -->")
}

fn close(module: &str) -> String {
    format!("<!-- /balise:module {module} -->")
}

/// Whether the marks of `module` in `text` pair up.
pub fn balanced(text: &str, module: &str) -> bool {
    let (open, close) = (open(module), close(module));
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if line == open {
            if inside {
                return false;
            }
            inside = true;
        } else if line == close {
            if !inside {
                return false;
            }
            inside = false;
        }
    }
    !inside
}

/// `text` of `AGENTS.md` without the blocks between the marks of `module`, and how many.
/// The marks are lines alone: `<!-- balise:module mail -->` … `<!-- /balise:module mail -->`.
pub fn without_blocks(text: &str, module: &str) -> (String, usize) {
    let (open, close) = (open(module), close(module));
    let mut kept = String::new();
    let mut inside = false;
    let mut blocks = 0;
    for line in text.split_inclusive('\n') {
        let mark = line.trim();
        if !inside && mark == open {
            inside = true;
            blocks += 1;
        } else if inside && mark == close {
            inside = false;
        } else if !inside {
            kept.push_str(line);
        }
    }
    // Two blank lines left where a section went become one.
    while kept.contains("\n\n\n") {
        kept = kept.replace("\n\n\n", "\n\n");
    }
    match blocks {
        0 => (text.to_string(), 0),
        _ => (kept, blocks),
    }
}

/// The lines of `text` that name `module`, as `(line, text)`, but those of the paragraph
/// that says how to add it.
pub fn named_in(text: &str, module: &Module) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    let mut recipe = false;
    for (i, line) in text.lines().enumerate() {
        if line.starts_with("- ") || line.is_empty() || !line.starts_with(' ') {
            recipe = module.recipe.is_some_and(|start| line.starts_with(start));
        }
        // The sentence that says how to remove a module names all of them.
        if recipe || line.trim().starts_with("<!--") || line.contains("balise remove module") {
            continue;
        }
        let names = line
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .any(|word| module.words.contains(&word));
        if names {
            found.push((i + 1, line.trim().to_string()));
        }
    }
    found
}

/// Where the code of `text` uses the API of `module`, as line numbers; comments are not code.
pub fn uses_in(text: &str, module: &Module) -> Vec<usize> {
    text.lines()
        .enumerate()
        .filter(|(_, line)| {
            let code = line.split("//").next().unwrap_or_default();
            module.api.iter().any(|api| mentions(code, api))
        })
        .map(|(i, _)| i + 1)
        .collect()
}

/// Whether `code` holds `pattern` as a word, or a path that starts at a word: `Mail` is not
/// `MailBody`, `auth::` is not `crate::auth::`.
fn mentions(code: &str, pattern: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let first = pattern.chars().next().is_some_and(word);
    let last = pattern.chars().last().is_some_and(word);
    code.match_indices(pattern).any(|(at, _)| {
        let before = code[..at].chars().next_back();
        let after = code[at + pattern.len()..].chars().next();
        let starts = !first || before.is_none_or(|c| !word(c) && c != ':');
        let ends = !last || after.is_none_or(|c| !word(c));
        starts && ends
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_feature_leaves_the_manifest_and_nothing_else() {
        let inline = "[package]\nname = \"a\"\n\n[dependencies]\nbalise = { version = \"=0.1.0\", features = [\"sqlite\", \"mail\", \"http\"] } # modules\nserde = \"1\"\n\n[dev-dependencies]\nbalise = { version = \"=0.1.0\", features = [\"test\"] }\n";
        assert_eq!(
            without_feature(inline, "mail").unwrap(),
            inline.replace("\"sqlite\", \"mail\", \"http\"", "\"sqlite\", \"http\"")
        );
        let table = "[dependencies.balise]\nversion = \"=0.1.0\"\nfeatures = [\"mail\"]\n";
        assert_eq!(
            without_feature(table, "mail").unwrap(),
            "[dependencies.balise]\nversion = \"=0.1.0\"\nfeatures = []\n"
        );
        assert!(without_feature(inline, "jobs").is_err());
        assert!(
            without_feature("[dependencies]\nbalise = \"1\"\n", "mail").is_err(),
            "no features"
        );
        let several = "[dependencies.balise]\nfeatures = [\n  \"mail\",\n]\n";
        assert!(without_feature(several, "mail").is_err());
    }

    #[test]
    fn the_settings_of_a_module_leave_balise_toml() {
        let text = "# Config.\n\n[env.dev]\nlog.level = \"debug\"\nmail.poll = \"1s\"\n\n[database]\nengine = \"sqlite\"\n\n[env.prod.mail]\nfrom = \"a\"\n\n# The sender of the app's mails.\n[mail]\n# comment\nfrom = \"b\"\n";
        let (kept, removed) = without_settings(text, "mail");
        assert_eq!(
            kept,
            "# Config.\n\n[env.dev]\nlog.level = \"debug\"\n\n[database]\nengine = \"sqlite\"\n"
        );
        let names: Vec<_> = removed.iter().map(|(_, line)| line.as_str()).collect();
        assert_eq!(names, ["mail.poll = \"1s\"", "[env.prod.mail]", "[mail]"]);
        assert_eq!(removed[2].0, 14);
        let (same, none) = without_settings(text, "http");
        assert_eq!((same.as_str(), none.len()), (text, 0));
        // A table of another name that starts alike stays.
        let (kept, removed) = without_settings("[mailbox]\na = 1\n", "mail");
        assert_eq!((kept.as_str(), removed.len()), ("[mailbox]\na = 1\n", 0));
    }

    #[test]
    fn the_allowed_commands_leave_the_settings() {
        let text = "{\n  \"allow\": [\n    \"Bash(balise logs)\",\n    \"Bash(balise mails)\",\n    \"Bash(balise mails:*)\"\n  ]\n}\n";
        let (kept, n) = without_allowed(text, &["Bash(balise mails)", "Bash(balise mails:*)"]);
        assert_eq!(n, 2);
        assert_eq!(
            kept,
            "{\n  \"allow\": [\n    \"Bash(balise logs)\"\n  ]\n}\n"
        );
    }

    #[test]
    fn the_blocks_of_a_module_leave_agents_md() {
        let text = "a\n\n<!-- balise:module mail -->\n- one\n<!-- /balise:module mail -->\n\nb\n<!-- balise:module http -->\n- two\n<!-- /balise:module http -->\n";
        assert!(balanced(text, "mail"));
        assert_eq!(
            without_blocks(text, "mail"),
            (
                "a\n\nb\n<!-- balise:module http -->\n- two\n<!-- /balise:module http -->\n"
                    .to_string(),
                1
            )
        );
        assert!(!balanced("<!-- balise:module mail -->\nx\n", "mail"));
        assert_eq!(
            without_blocks("plain\n", "mail"),
            ("plain\n".to_string(), 0)
        );
    }

    #[test]
    fn the_prose_that_names_a_module_is_listed() {
        let mail = find("mail").unwrap();
        let text = "- Mails, with the `\"mail\"` feature of `balise`,\n  `[mail]` in the file;\n- `balise mails`: the last\n- an email address\n";
        assert_eq!(
            named_in(text, mail),
            vec![(3, "- `balise mails`: the last".to_string())]
        );
    }

    #[test]
    fn the_api_of_a_module_is_told_from_the_code_of_the_app() {
        let mail = find("mail").unwrap();
        let code = "use crate::auth::Mail2;\nasync fn a(mailer: Mailer) {} // Mail\nlet m = Mail { to };\nlet x = app.mails().await;\nstruct MailBody;\n";
        assert_eq!(uses_in(code, mail), vec![2, 3, 4]);
        let auth = find("auth").unwrap();
        assert_eq!(
            uses_in(
                "use crate::auth::x;\nauth::Purpose::Reset\nuse balise::auth;\n",
                auth
            ),
            vec![2, 3]
        );
    }
}
