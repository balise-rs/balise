//! The optional modules a project turns on, and what turning one off touches: the feature of
//! the manifest, the tables of `balise.toml`, the commands allowed in `.claude/settings.json`,
//! the blocks of the generated `AGENTS.md`, its tables, and the code that uses its API.
//!
//! This is the CLI's own knowledge (rule 5): the core never names a module.

use std::path::Path;

/// A module `balise add module` turns on and `balise remove module` turns off.
pub struct Module {
    /// The name, the feature of `balise`: `mail`.
    pub name: &'static str,
    /// Whether the module depends on `orm` (`jobs` and `auth`).
    pub requires_orm: bool,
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
        requires_orm: false,
        settings: "mail",
        tables: &["balise_outbox"],
        api: &["Mailer", "Mail", ".mails(", "balise::mail", "mail::"],
        allowed: &["Bash(balise mails)", "Bash(balise mails:*)"],
        words: &["mail", "mails", "Mailer", "Mail"],
        recipe: Some("- Mails, with the `\"mail\"` feature"),
    },
    Module {
        name: "http",
        requires_orm: false,
        settings: "http",
        tables: &[],
        api: &[
            "Http",
            "FakeEvent",
            "FakeEvents",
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
        requires_orm: true,
        settings: "jobs",
        tables: &["balise_jobs", "balise_job_schedules", "balise_job_rates"],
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
        requires_orm: true,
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

/// Why a feature of the base of the project cannot be removed.
pub fn base(name: &str) -> Option<&'static str> {
    match name {
        "orm" | "postgres" | "sqlite" => Some(
            "it is the database layer of every model, migration and query of the project, not a module on top of it",
        ),
        "realtime" => Some("the realtime channels are part of Balise, with no feature to turn off"),
        _ => None,
    }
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

/// `manifest` with `feature` added to the `features` of `balise` in `[dependencies]`, in
/// both layouts, or why it cannot be edited. Everything else stays byte for byte.
pub fn with_feature(manifest: &str, feature: &str) -> Result<String, String> {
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
                let mut items: Vec<&str> = line[open + 1..close]
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .collect();
                if items.contains(&quoted.as_str()) {
                    return Err(format!("the `features` of `balise` already list {quoted}"));
                }
                items.push(&quoted);
                edited = Some(format!(
                    "{}{}{}",
                    &line[..open + 1],
                    items.join(", "),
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

/// `text` of `balise.toml` with the `[mail]` table appended, matching `balise.toml.tpl`.
pub fn with_mail_settings(text: &str, project_name: &str, from: Option<&str>) -> String {
    let mut out = text.trim_end_matches('\n').to_string();
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(
        "[mail]\n# The sender of the app's mails, required in production; the mail server's URL is a secret,\n# from `SMTP_URL`. In dev, mails are captured: `balise mails`.\n",
    );
    match from {
        Some(sender) => {
            let escaped = sender.replace('\\', "\\\\").replace('"', "\\\"");
            out.push_str(&format!("from = \"{escaped}\"\n"));
        }
        None => {
            out.push_str(&format!(
                "# from = \"{project_name} <no-reply@example.com>\"\n"
            ));
        }
    }
    out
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

/// `text` of `.claude/settings.json` with each missing entry of `allowed` added to `"allow"`,
/// and how many were added. Returns `Err(missing)` when `"allow"` cannot be found or edited.
pub fn with_allowed<'a>(text: &str, allowed: &[&'a str]) -> Result<(String, usize), Vec<&'a str>> {
    if allowed.is_empty() {
        return Ok((text.to_string(), 0));
    }
    let Some(old_entries) = allow_entries(text) else {
        return Err(allowed.to_vec());
    };
    let missing: Vec<&'a str> = allowed
        .iter()
        .copied()
        .filter(|e| !old_entries.iter().any(|existing| existing == e))
        .collect();
    if missing.is_empty() {
        return Ok((text.to_string(), 0));
    }
    let mut out: Vec<String> = text.lines().map(str::to_string).collect();
    let Some(allow_line) = out
        .iter()
        .position(|line| line.trim_start().starts_with("\"allow\"") && line.contains('['))
    else {
        return Err(missing);
    };
    let line = &out[allow_line];
    let open_bracket = line.find('[').unwrap();
    let after_open = &line[open_bracket + 1..];
    if let Some((existing, close_rel)) = scan_inline_array(after_open) {
        // Single-line `"allow": []` or `"allow": ["a", "b"]`: expand in place without
        // touching any later array such as `"deny"`.
        let close_bracket = open_bracket + 1 + close_rel;
        let base_indent_len = line.len() - line.trim_start().len();
        let base_indent = &line[..base_indent_len];
        let item_indent = format!("{base_indent}  ");
        let prefix = line[..=open_bracket].to_string();
        let suffix = line[close_bracket..].trim_end().to_string();
        let mut all_items = existing;
        for entry in &missing {
            let mut encoded = String::new();
            balise_core::json::write_string(&mut encoded, entry);
            all_items.push(encoded);
        }
        let mut replacement = vec![prefix];
        let total = all_items.len();
        for (i, item) in all_items.into_iter().enumerate() {
            let comma = if i + 1 < total { "," } else { "" };
            replacement.push(format!("{item_indent}{item}{comma}"));
        }
        replacement.push(format!("{base_indent}{suffix}"));
        out.splice(allow_line..=allow_line, replacement);
    } else if after_open.trim().is_empty() {
        let Some(close_rel) = out[allow_line + 1..]
            .iter()
            .position(|line| line.trim_start().starts_with(']'))
        else {
            return Err(missing);
        };
        let close = allow_line + 1 + close_rel;
        // Refuse to edit if another JSON structure appears before the closing `]`.
        if out[allow_line + 1..close].iter().any(|l| {
            let t = l.trim();
            !t.is_empty() && !t.starts_with('"')
        }) {
            return Err(missing);
        }
        let indent = if close > allow_line + 1 {
            let prev = &out[close - 1];
            let indent_len = prev.len() - prev.trim_start().len();
            let indent = prev[..indent_len].to_string();
            if !prev.trim_end().ends_with(',') {
                out[close - 1] = format!("{},", prev.trim_end());
            }
            indent
        } else {
            let close_indent_len = out[close].len() - out[close].trim_start().len();
            format!("{}  ", &out[close][..close_indent_len])
        };
        let count = missing.len();
        let inserted: Vec<String> = missing
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                let comma = if i + 1 < count { "," } else { "" };
                let mut encoded = String::new();
                balise_core::json::write_string(&mut encoded, entry);
                format!("{indent}{encoded}{comma}")
            })
            .collect();
        out.splice(close..close, inserted);
    } else {
        return Err(missing);
    }
    let mut result = out.join("\n");
    result.push('\n');
    // Final guard: verify the edited JSON parses and `allow` holds the old entries and the new ones.
    let Some(new_entries) = allow_entries(&result) else {
        return Err(missing);
    };
    let expected_len = old_entries.len() + missing.len();
    if new_entries.len() != expected_len
        || new_entries[..old_entries.len()] != old_entries
        || !new_entries[old_entries.len()..]
            .iter()
            .zip(&missing)
            .all(|(actual, expected)| actual == expected)
    {
        return Err(missing);
    }
    Ok((result, missing.len()))
}

/// Parses `text` as JSON and returns the string entries of its `"allow"` array.
fn allow_entries(text: &str) -> Option<Vec<String>> {
    use balise_core::json::Value;

    fn find(value: &Value) -> Option<&[Value]> {
        match value {
            Value::Object(entries) => {
                for (key, val) in entries {
                    if key == "allow"
                        && let Value::Array(items) = val
                    {
                        return Some(items);
                    }
                }
                for (_, val) in entries {
                    if let Some(found) = find(val) {
                        return Some(found);
                    }
                }
                None
            }
            _ => None,
        }
    }

    let value = balise_core::json::parse(text.as_bytes()).ok()?;
    let items = find(&value)?;
    items
        .iter()
        .map(|item| match item {
            Value::Text(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}

/// Scans a single-line JSON string array starting just after `[`. Returns the raw string
/// literals and the byte offset of the closing `]` in `after_open`, respecting quotes and
/// backslash escapes.
fn scan_inline_array(after_open: &str) -> Option<(Vec<String>, usize)> {
    let bytes = after_open.as_bytes();
    let mut i = 0;
    let skip_ws = |i: &mut usize| {
        while *i < bytes.len() && bytes[*i].is_ascii_whitespace() {
            *i += 1;
        }
    };
    let mut items = Vec::new();
    skip_ws(&mut i);
    if i < bytes.len() && bytes[i] == b']' {
        return Some((items, i));
    }
    loop {
        if i >= bytes.len() || bytes[i] != b'"' {
            return None;
        }
        let start = i;
        i += 1;
        let mut escaped = false;
        while i < bytes.len() {
            let b = bytes[i];
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                break;
            }
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'"' {
            return None;
        }
        items.push(after_open[start..=i].to_string());
        i += 1;
        skip_ws(&mut i);
        if i >= bytes.len() {
            return None;
        }
        match bytes[i] {
            b',' => {
                i += 1;
                skip_ws(&mut i);
            }
            b']' => return Some((items, i)),
            _ => return None,
        }
    }
}

/// Whether `text` of `balise.toml` sets `mail.from` (uncommented, in `[mail]`, `[env.prod.mail]`,
/// or as a dotted key at the top level or in `[env.prod]`).
pub fn has_mail_from(text: &str) -> bool {
    let mut section: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') {
            let name = trimmed
                .trim_start_matches('[')
                .split(']')
                .next()
                .unwrap_or_default()
                .trim()
                .to_string();
            section = Some(name);
            continue;
        }
        let in_mail = matches!(section.as_deref(), Some("mail" | "env.prod.mail"));
        if in_mail
            && let Some(rest) = trimmed.strip_prefix("from")
            && rest.trim_start().starts_with('=')
        {
            return true;
        }
        let in_top_or_prod = matches!(section.as_deref(), None | Some("env.prod"));
        if in_top_or_prod
            && let Some(rest) = trimmed.strip_prefix("mail.from")
            && rest.trim_start().starts_with('=')
        {
            return true;
        }
    }
    false
}

/// Where a module's marked block goes in `AGENTS.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockAnchor {
    /// At the end of a `## ` section, right before the blank line before the next section.
    EndOfSection(String),
    /// As its own section, right before the first matching `## ` heading.
    Before(&'static [&'static str]),
}

/// A rendered `<!-- balise:module <name> -->` … `<!-- /balise:module <name> -->` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuideBlock {
    pub anchor: BlockAnchor,
    pub content: String,
}

/// `text` of `AGENTS.md` with `blocks` inserted at their anchors, and how many were inserted.
/// Skips if `text` already has marks of `module`.
pub fn with_blocks(text: &str, module: &str, blocks: &[GuideBlock]) -> (String, usize) {
    if blocks.is_empty() || text.contains(&open(module)) {
        return (text.to_string(), 0);
    }
    let mut result = text.to_string();
    let mut inserted = 0;
    for block in blocks {
        let mut content = block.content.clone();
        if !content.ends_with('\n') {
            content.push('\n');
        }
        let lines: Vec<&str> = result.split_inclusive('\n').collect();
        let pos = match &block.anchor {
            BlockAnchor::EndOfSection(heading) => lines
                .iter()
                .position(|l| l.trim() == heading.as_str())
                .map(|start| {
                    let next = lines[start + 1..]
                        .iter()
                        .position(|l| l.starts_with("## "))
                        .map(|rel| start + 1 + rel)
                        .unwrap_or(lines.len());
                    let mut at = next;
                    while at > start + 1 && lines[at - 1].trim().is_empty() {
                        at -= 1;
                    }
                    at
                }),
            BlockAnchor::Before(headings) => headings
                .iter()
                .find_map(|h| lines.iter().position(|l| l.trim() == *h)),
        };
        match pos {
            Some(at) => {
                let offset: usize = lines[..at].iter().map(|l| l.len()).sum();
                let mut insertion = content;
                if matches!(block.anchor, BlockAnchor::Before(_)) {
                    insertion.push('\n');
                }
                result.insert_str(offset, &insertion);
            }
            None => {
                if !result.ends_with('\n') {
                    result.push('\n');
                }
                if matches!(block.anchor, BlockAnchor::Before(_)) && !result.ends_with("\n\n") {
                    result.push('\n');
                }
                result.push_str(&content);
            }
        }
        inserted += 1;
    }
    (result, inserted)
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
        // The sentence that says how to add or remove a module names all of them.
        if recipe
            || line.trim().starts_with("<!--")
            || line.contains("balise remove module")
            || line.contains("balise add module")
        {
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

    #[test]
    fn with_and_without_feature_round_trip() {
        let inline = "[package]\nname = \"a\"\n\n[dependencies]\nbalise = { version = \"=0.1.0\", features = [\"sqlite\", \"http\"] } # modules\n";
        let added = with_feature(inline, "mail").unwrap();
        assert_eq!(
            added,
            inline.replace("\"sqlite\", \"http\"", "\"sqlite\", \"http\", \"mail\"")
        );
        assert_eq!(without_feature(&added, "mail").unwrap(), inline);
        assert!(with_feature(&added, "mail").is_err());

        let empty = "[dependencies.balise]\nversion = \"=0.1.0\"\nfeatures = []\n";
        let added = with_feature(empty, "mail").unwrap();
        assert_eq!(
            added,
            "[dependencies.balise]\nversion = \"=0.1.0\"\nfeatures = [\"mail\"]\n"
        );
        assert_eq!(without_feature(&added, "mail").unwrap(), empty);

        let several = "[dependencies.balise]\nfeatures = [\n  \"http\",\n]\n";
        assert!(with_feature(several, "mail").is_err());
    }

    #[test]
    fn with_and_without_mail_settings_round_trip() {
        let base = "[env.dev]\nlog.level = \"debug\"\n\n[database]\nengine = \"sqlite\"\n";
        let commented = with_mail_settings(base, "shop", None);
        assert!(commented.contains("[mail]\n"));
        assert!(commented.contains("# from = \"shop <no-reply@example.com>\"\n"));
        assert_eq!(without_settings(&commented, "mail").0, base);

        let explicit = with_mail_settings(base, "shop", Some("Shop <no-reply@shop.example>"));
        assert!(explicit.contains("from = \"Shop <no-reply@shop.example>\"\n"));
        assert_eq!(without_settings(&explicit, "mail").0, base);
    }

    #[test]
    fn with_and_without_allowed_round_trip() {
        let base = "{\n  \"allow\": [\n    \"Bash(balise logs)\"\n  ]\n}\n";
        let entries = &["Bash(balise mails)", "Bash(balise mails:*)"];
        let (added, n) = with_allowed(base, entries).unwrap();
        assert_eq!(n, 2);
        assert_eq!(
            added,
            "{\n  \"allow\": [\n    \"Bash(balise logs)\",\n    \"Bash(balise mails)\",\n    \"Bash(balise mails:*)\"\n  ]\n}\n"
        );
        // Idempotent when already present.
        assert_eq!(with_allowed(&added, entries), Ok((added.clone(), 0)));
        assert_eq!(without_allowed(&added, entries), (base.to_string(), 2));

        // Single-line empty `"allow": [],` followed by `"deny"` must never touch `"deny"`.
        let inline_empty =
            "{\n  \"allow\": [],\n  \"deny\": [\n    \"Bash(cargo add:*)\"\n  ]\n}\n";
        let (added, n) = with_allowed(inline_empty, entries).unwrap();
        assert_eq!(n, 2);
        assert_eq!(
            added,
            "{\n  \"allow\": [\n    \"Bash(balise mails)\",\n    \"Bash(balise mails:*)\"\n  ],\n  \"deny\": [\n    \"Bash(cargo add:*)\"\n  ]\n}\n"
        );
        let (removed, n) = without_allowed(&added, entries);
        assert_eq!(n, 2);
        assert!(removed.contains("\"deny\": [\n    \"Bash(cargo add:*)\"\n  ]"));
        assert!(!removed.contains("balise mails"));

        // Single-line non-empty `"allow": ["mcp__balise"],` followed by `"deny"`.
        let inline_one = "{\n  \"allow\": [\"mcp__balise\"],\n  \"deny\": [\n    \"Bash(cargo add:*)\"\n  ]\n}\n";
        let (added, n) = with_allowed(inline_one, entries).unwrap();
        assert_eq!(n, 2);
        assert_eq!(
            added,
            "{\n  \"allow\": [\n    \"mcp__balise\",\n    \"Bash(balise mails)\",\n    \"Bash(balise mails:*)\"\n  ],\n  \"deny\": [\n    \"Bash(cargo add:*)\"\n  ]\n}\n"
        );
        let (removed, n) = without_allowed(&added, entries);
        assert_eq!(n, 2);
        assert_eq!(
            removed,
            "{\n  \"allow\": [\n    \"mcp__balise\"\n  ],\n  \"deny\": [\n    \"Bash(cargo add:*)\"\n  ]\n}\n"
        );

        // Single-line entries containing `,`, `]`, escaped quotes, and an already-present entry.
        let tricky = "{\n  \"allow\": [\"Bash(ls {a,b})\", \"Bash(grep [ab] \\\"x\\\")\", \"Bash(balise mails)\"],\n  \"deny\": [\n    \"Bash(cargo add:*)\"\n  ]\n}\n";
        let (added, n) = with_allowed(tricky, entries).unwrap();
        assert_eq!(n, 1, "already-present entry must not be added again");
        assert_eq!(
            allow_entries(&added).unwrap(),
            vec![
                "Bash(ls {a,b})",
                "Bash(grep [ab] \"x\")",
                "Bash(balise mails)",
                "Bash(balise mails:*)",
            ]
        );
        assert!(added.contains("\"deny\": [\n    \"Bash(cargo add:*)\"\n  ]"));
        let (removed, n) = without_allowed(&added, entries);
        assert_eq!(n, 2);
        assert_eq!(
            allow_entries(&removed).unwrap(),
            vec!["Bash(ls {a,b})", "Bash(grep [ab] \"x\")"]
        );

        // Missing `"allow"` array or invalid JSON reports the entries that could not be placed.
        assert_eq!(
            with_allowed("{\n  \"deny\": []\n}\n", entries),
            Err(entries.to_vec())
        );
        assert_eq!(with_allowed("{ not json", entries), Err(entries.to_vec()));
        // Valid JSON where `"allow"` is on a line with other keys (cannot be safely spliced):
        // returns Err(missing) and leaves the file alone.
        assert_eq!(
            with_allowed("{\"allow\": [\"a\"], \"deny\": []}\n", entries),
            Err(entries.to_vec())
        );
    }

    #[test]
    fn mail_from_presence_is_detected() {
        assert!(!has_mail_from("[mail]\n# from = \"a@b.example\"\n"));
        assert!(has_mail_from("[mail]\nfrom = \"a@b.example\"\n"));
        assert!(has_mail_from("[env.prod.mail]\nfrom = \"a@b.example\"\n"));
        assert!(has_mail_from("mail.from = \"a@b.example\"\n"));
        assert!(!has_mail_from("mail.poll = \"2s\"\n"));
    }

    #[test]
    fn with_and_without_blocks_round_trip() {
        let base = "## API in brief\n\n- item\n\n## Data\n\n- data\n\n## Front end\n\n- ui\n\n## Debugging\n\n- `balise logs`\n";
        let mail_blocks = crate::template::module_guide_blocks("mail", true, true);
        let (with_mail, n) = with_blocks(base, "mail", &mail_blocks);
        assert_eq!(n, 1);
        assert!(with_mail.contains("<!-- balise:module mail -->"));
        assert_eq!(with_blocks(&with_mail, "mail", &mail_blocks).1, 0);
        assert_eq!(without_blocks(&with_mail, "mail"), (base.to_string(), 1));

        let http_blocks = crate::template::module_guide_blocks("http", true, true);
        let (with_http, n) = with_blocks(base, "http", &http_blocks);
        assert_eq!(n, 1);
        assert_eq!(without_blocks(&with_http, "http"), (base.to_string(), 1));

        let jobs_blocks = crate::template::module_guide_blocks("jobs", true, true);
        let (with_jobs, n) = with_blocks(base, "jobs", &jobs_blocks);
        assert_eq!(n, 2);
        assert_eq!(without_blocks(&with_jobs, "jobs"), (base.to_string(), 2));

        let auth_blocks = crate::template::module_guide_blocks("auth", true, true);
        let (with_auth, n) = with_blocks(base, "auth", &auth_blocks);
        assert_eq!(n, 1);
        assert!(with_auth.contains("<!-- balise:module auth -->\n## Users"));
        assert_eq!(without_blocks(&with_auth, "auth"), (base.to_string(), 1));
    }
}
