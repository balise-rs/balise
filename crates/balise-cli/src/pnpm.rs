//! What protects the front end from a compromised npm package, and what pnpm says when it
//! does: the settings of `frontend/pnpm-workspace.yaml` that lower a protection (`DEP0004`),
//! and pnpm's refusals, each as its own error (`DEP0001` to `DEP0003`).

use balise_core::error_codes::{DEP0001, DEP0002, DEP0003, ErrorCode};

/// The settings of pnpm, in the project.
pub const WORKSPACE: &str = "frontend/pnpm-workspace.yaml";

/// The release age `balise new` sets: 7 days, in minutes.
pub const RELEASE_AGE: u64 = 7 * 24 * 60;

/// What allows a lowered protection, with the reason, on its line or the line above.
pub const ALLOW: &str = "balise:allow DEP0004";

/// The packages named at most in an error: the rest are counted.
const SHOWN: usize = 5;

/// What pnpm refused, as Balise's code and the packages it names.
#[derive(Debug, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static ErrorCode,
    pub packages: String,
    /// The same packages, one by one, as `name@version`.
    pub names: Vec<String>,
}

/// The refusal of a policy in what `pnpm install` wrote, when it is one.
pub fn refusal(output: &str) -> Option<Refusal> {
    let (_, after) = output.split_once("ERR_PNPM_")?;
    let name: String = after
        .chars()
        .take_while(|c| c.is_ascii_uppercase() || *c == '_')
        .collect();
    let code = match name.as_str() {
        "MINIMUM_RELEASE_AGE_VIOLATION" | "NO_MATURE_MATCHING_VERSION" => DEP0001,
        "TRUST_DOWNGRADE" => DEP0002,
        "IGNORED_BUILDS" => DEP0003,
        _ => return None,
    };
    let mut packages: Vec<String> = Vec::new();
    for line in after.lines().skip(1) {
        let line = line.trim();
        // What pnpm suggests is not what it refused.
        if line.starts_with("help:") {
            break;
        }
        for word in line.split([' ', ',', ':']) {
            if is_package(word) && !packages.iter().any(|p| p == word) {
                packages.push(word.to_string());
            }
        }
    }
    let mut shown = packages
        .iter()
        .take(SHOWN)
        .map(|p| format!("`{p}`"))
        .collect::<Vec<_>>()
        .join(", ");
    if packages.len() > SHOWN {
        shown.push_str(&format!(" and {} more", packages.len() - SHOWN));
    }
    if shown.is_empty() {
        shown = "some packages".into();
    }
    Some(Refusal {
        code,
        packages: shown,
        names: packages,
    })
}

/// `react@19.3.1`, `@types/react@19.3.0`.
fn is_package(word: &str) -> bool {
    let Some((name, version)) = word.rsplit_once('@') else {
        return false;
    };
    let name = name.strip_prefix('@').unwrap_or(name);
    !name.is_empty()
        && !name.contains('@')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-._/".contains(c))
        && version.starts_with(|c: char| c.is_ascii_digit())
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-.+".contains(c))
}

/// A setting that lowers a protection: its line (from 1), what it does, and how to put it
/// back.
#[derive(Debug, PartialEq, Eq)]
pub struct Lowered {
    pub line: usize,
    pub what: String,
    pub restore: String,
}

/// The settings of `text`, `frontend/pnpm-workspace.yaml`, that lower a protection, but
/// those whose line says why they were decided. `None` for the file: it does not exist.
pub fn lowered(text: Option<&str>) -> Vec<Lowered> {
    let Some(text) = text else {
        return vec![Lowered {
            line: 1,
            what: "does not exist: pnpm installs versions a day old, and lets no one know of a trust downgrade".into(),
            restore: format!(
                "create it as `balise new` does, with `minimumReleaseAge: {RELEASE_AGE}`, `trustPolicy: no-downgrade` and `allowBuilds: {{}}`"
            ),
        }];
    };
    let lines: Vec<&str> = text.lines().collect();
    let settings = read(&lines);
    let setting = |key: &str| settings.iter().find(|s| s.key == key);
    let mut found = Vec::new();
    let mut add = |line: usize, what: String, restore: &str| {
        found.push(Lowered {
            line,
            what,
            restore: restore.to_string(),
        })
    };
    let age_back = format!("`minimumReleaseAge: {RELEASE_AGE}`");
    match setting("minimumReleaseAge") {
        None => add(
            1,
            "has no `minimumReleaseAge`: pnpm installs versions a day old".into(),
            &age_back,
        ),
        Some(s) => match s.value.parse::<u64>() {
            Ok(minutes) if minutes >= RELEASE_AGE => {}
            _ => add(
                s.line,
                format!(
                    "sets `minimumReleaseAge` to `{}`, under 7 days ({RELEASE_AGE} minutes)",
                    s.value
                ),
                &age_back,
            ),
        },
    }
    if let Some(s) = setting("minimumReleaseAgeStrict")
        && s.value == "false"
    {
        add(
            s.line,
            "lets pnpm exclude a version too recent from the release age by itself (`minimumReleaseAgeStrict: false`)".into(),
            "remove `minimumReleaseAgeStrict`",
        );
    }
    let trust_back = "`trustPolicy: no-downgrade`";
    match setting("trustPolicy") {
        None => add(
            1,
            "has no `trustPolicy: no-downgrade`: a version published with fewer guarantees is installed".into(),
            trust_back,
        ),
        Some(s) if s.value != "no-downgrade" => add(
            s.line,
            format!(
                "sets `trustPolicy` to `{}`: a version published with fewer guarantees is installed",
                s.value
            ),
            trust_back,
        ),
        Some(_) => {}
    }
    let excluded = [
        ("minimumReleaseAgeExclude", "the release age"),
        ("trustPolicyExclude", "the trust policy"),
    ];
    for (key, from) in excluded {
        for entry in setting(key).map_or(&[][..], |s| &s.entries) {
            add(
                entry.line,
                format!("excludes `{}` from {from} (`{key}`)", entry.name),
                &format!("remove it from `{key}`"),
            );
        }
    }
    for entry in setting("allowBuilds").map_or(&[][..], |s| &s.entries) {
        if entry.value != "false" {
            add(
                entry.line,
                format!(
                    "lets `{}` run a script when installed (`allowBuilds`)",
                    entry.name
                ),
                "set it to `false` under `allowBuilds`: installed without its script",
            );
        }
    }
    for entry in setting("permissions").map_or(&[][..], |s| &s.entries) {
        if entry.value.contains("build") {
            add(
                entry.line,
                format!(
                    "lets `{}` run a script when installed (`permissions`)",
                    entry.name
                ),
                "remove its `build` permission",
            );
        }
    }
    if let Some(s) = setting("dangerouslyAllowAllBuilds")
        && s.value == "true"
    {
        add(
            s.line,
            "lets every package run a script when installed (`dangerouslyAllowAllBuilds`)".into(),
            "remove `dangerouslyAllowAllBuilds`",
        );
    }
    found.retain(|lowered| !allowed(&lines, lowered.line));
    found.sort_by_key(|lowered| lowered.line);
    found
}

/// Whether `text`, `frontend/pnpm-workspace.yaml`, lets `name` run its install script.
pub fn allows_build(text: &str, name: &str) -> bool {
    let lines: Vec<&str> = text.lines().collect();
    read(&lines)
        .iter()
        .find(|s| s.key == "allowBuilds")
        .is_some_and(|s| {
            s.entries
                .iter()
                .any(|e| e.name == name && e.value == "true")
        })
}

/// Whether line `line` (from 1), or the line above, says why its setting was decided.
fn allowed(lines: &[&str], line: usize) -> bool {
    let above = line.checked_sub(2).and_then(|i| lines.get(i));
    [lines.get(line.wrapping_sub(1)), above]
        .into_iter()
        .flatten()
        .any(|text| {
            text.split_once(ALLOW)
                .is_some_and(|(_, reason)| !reason.trim().is_empty())
        })
}

/// A top-level setting: its value, or its entries, a map's or a list's.
#[derive(Debug)]
struct Setting {
    key: String,
    value: String,
    entries: Vec<Entry>,
    line: usize,
}

#[derive(Debug)]
struct Entry {
    name: String,
    value: String,
    line: usize,
}

/// The top-level settings of a YAML file as pnpm's are written: `key: value`, a map or a
/// list under it, indented, or in braces and brackets on its line.
fn read(lines: &[&str]) -> Vec<Setting> {
    let mut settings: Vec<Setting> = Vec::new();
    for (index, raw) in lines.iter().enumerate() {
        let line = index + 1;
        let text = without_comment(raw);
        if text.trim().is_empty() {
            continue;
        }
        let indented = text.starts_with(char::is_whitespace);
        if !indented {
            let (key, value) = text.split_once(':').unwrap_or((text, ""));
            let value = value.trim();
            let mut setting = Setting {
                key: unquote(key.trim()),
                value: unquote(value),
                entries: Vec::new(),
                line,
            };
            if let Some(inner) = value
                .strip_prefix('{')
                .and_then(|v| v.strip_suffix('}'))
                .or_else(|| value.strip_prefix('[').and_then(|v| v.strip_suffix(']')))
            {
                setting.value = String::new();
                for item in inner.split(',').filter(|i| !i.trim().is_empty()) {
                    setting.entries.push(entry(item, line));
                }
            }
            settings.push(setting);
        } else if let Some(setting) = settings.last_mut() {
            let item = text.trim();
            let item = item.strip_prefix("- ").unwrap_or(item);
            setting.entries.push(entry(item, line));
        }
    }
    settings
}

fn entry(item: &str, line: usize) -> Entry {
    let (name, value) = match split_key(item) {
        Some((name, value)) => (name, value),
        None => (item, ""),
    };
    Entry {
        name: unquote(name.trim()),
        value: unquote(value.trim()),
        line,
    }
}

/// `name: value`, the name possibly quoted, with its own `@` and `:`.
fn split_key(item: &str) -> Option<(&str, &str)> {
    let item = item.trim();
    if let Some(quote) = item.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let end = item[1..].find(quote)? + 2;
        let rest = item[end..].trim_start().strip_prefix(':')?;
        return Some((&item[..end], rest));
    }
    item.split_once(": ")
        .or_else(|| item.strip_suffix(':').map(|name| (name, "")))
}

fn without_comment(line: &str) -> &str {
    if line.trim_start().starts_with('#') {
        return "";
    }
    match line.find(" #") {
        Some(at) => &line[..at],
        None => line,
    }
}

fn unquote(text: &str) -> String {
    text.trim_matches(|c| c == '"' || c == '\'').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_age_refusal_names_its_packages() {
        let output = "✗ Lockfile failed supply-chain policy check\nError: ERR_PNPM_MINIMUM_RELEASE_AGE_VIOLATION\n\n  × installing dependencies\n  ╰─▶ 2 lockfile entries failed verification:\n        @oxc-project/types@0.155.0 was published at 2026-10-19T14:26:56.000Z,\n      within the minimumReleaseAge cutoff (2026-10-18T11:25:49.691Z)\n        rolldown@1.2.15 was published at 2026-10-21T13:08:47.000Z, within the\n  help: Run \"pnpm clean --lockfile\" and then \"pnpm install\" a@1.0.0\n";
        assert_eq!(
            refusal(output),
            Some(Refusal {
                code: DEP0001,
                packages: "`@oxc-project/types@0.155.0`, `rolldown@1.2.15`".into(),
                names: vec![
                    "@oxc-project/types@0.155.0".into(),
                    "rolldown@1.2.15".into()
                ],
            })
        );
        let direct = "Error: ERR_PNPM_NO_MATURE_MATCHING_VERSION\n  ╰─▶ 1 version does not meet the minimumReleaseAge constraint:\n        postcss@8.5.31 was published at 2026-10-18T19:39:43.015Z, within the\n";
        assert_eq!(refusal(direct).unwrap().packages, "`postcss@8.5.31`");
    }

    #[test]
    fn scripts_and_downgrades_are_refusals_of_their_own() {
        let builds = "Error: ERR_PNPM_IGNORED_BUILDS\n\n  × installing dependencies\n  ╰─▶ Ignored build scripts: esbuild@0.25.0, sharp@0.34.1\n  help: Run \"pnpm approve-builds\"\n";
        let found = refusal(builds).unwrap();
        assert_eq!(found.code, DEP0003);
        assert_eq!(found.packages, "`esbuild@0.25.0`, `sharp@0.34.1`");
        let downgrade = "Error: ERR_PNPM_TRUST_DOWNGRADE\n  ╰─▶ High-risk trust downgrade for \"left-pad@1.4.0\"\n";
        assert_eq!(refusal(downgrade).unwrap().code, DEP0002);
        assert_eq!(refusal("Error: ERR_PNPM_FETCH_404 x@1.0.0"), None);
        assert_eq!(refusal("all good"), None);
    }

    #[test]
    fn many_packages_are_counted() {
        let names: Vec<String> = (0..8).map(|i| format!("p{i}@1.0.{i}")).collect();
        let output = format!(
            "Error: ERR_PNPM_IGNORED_BUILDS\n  Ignored build scripts: {}\n",
            names.join(", ")
        );
        assert!(refusal(&output).unwrap().packages.ends_with(" and 3 more"));
    }

    #[test]
    fn the_template_lowers_nothing() {
        let template = include_str!("../template/frontend/react/pnpm-workspace.yaml");
        assert_eq!(lowered(Some(template)), []);
    }

    #[test]
    fn each_lowered_protection_is_found_on_its_line() {
        let text = "minimumReleaseAge: 1440\ntrustPolicy: off\nminimumReleaseAgeExclude:\n  - left-pad\n  - '@scope/pkg'\nallowBuilds:\n  esbuild: true\n  sharp: false\n  # balise:allow DEP0004 builds the image resizer\n  '@img/sharp': true\n  node-gyp: true # balise:allow DEP0004\ntrustPolicyExclude: [a, b]\ndangerouslyAllowAllBuilds: true\n";
        let found: Vec<(usize, String)> = lowered(Some(text))
            .into_iter()
            .map(|l| (l.line, l.what))
            .collect();
        let lines: Vec<usize> = found.iter().map(|(line, _)| *line).collect();
        assert_eq!(lines, [1, 2, 4, 5, 7, 11, 12, 12, 13], "{found:?}");
        assert!(found[0].1.starts_with("sets `minimumReleaseAge` to `1440`"));
        assert_eq!(
            found[3].1,
            "excludes `@scope/pkg` from the release age (`minimumReleaseAgeExclude`)"
        );
        assert_eq!(
            found[4].1,
            "lets `esbuild` run a script when installed (`allowBuilds`)"
        );
        assert_eq!(
            found[6].1,
            "excludes `a` from the trust policy (`trustPolicyExclude`)"
        );
    }

    #[test]
    fn missing_settings_are_said_at_the_top() {
        let found = lowered(Some("allowBuilds: {}\n"));
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|l| l.line == 1));
        assert_eq!(lowered(None).len(), 1);
    }
}
