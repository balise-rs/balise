//! The baseline of a project that had findings before it used Balise: `balise check
//! --baseline`, run by the user in a terminal, records the `PERF` warnings of `balise check`
//! and of `balise audit` in `perf-baseline.toml`. They are known: counted on the last line
//! instead of shown, and the end-of-task hook does not block on them. A finding fixed leaves
//! the file; nothing else ever adds one.
//!
//! A finding is known by its code, its function or handler, and its file, never its line:
//! code that moves stays known.

use std::path::Path;

/// The file, at the project's root, versioned with the code.
pub const FILE: &str = "perf-baseline.toml";

/// Which command finds a known finding, and prunes it once it is fixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Check,
    Audit,
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Source::Check => "check",
            Source::Audit => "audit",
        }
    }
}

/// A known finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    /// `PERF0007 orders::search src/orders/mod.rs`.
    pub key: String,
    pub source: Source,
}

/// The key of a finding: its code, where it is in the code, and its file without the line.
pub fn key(code: &str, function: &str, location: &str) -> String {
    let file = location.split(':').next().unwrap_or(location);
    format!("{code} {function} {file}")
}

/// The known findings; none without the file.
pub fn read(root: &Path) -> Option<Vec<Known>> {
    let text = std::fs::read_to_string(root.join(FILE)).ok()?;
    let mut known = Vec::new();
    let mut key: Option<String> = None;
    for line in text.lines().map(str::trim) {
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"').to_string();
        match name.trim() {
            "key" => key = Some(value),
            "source" => {
                if let Some(key) = key.take() {
                    let source = match value.as_str() {
                        "audit" => Source::Audit,
                        _ => Source::Check,
                    };
                    known.push(Known { key, source });
                }
            }
            _ => {}
        }
    }
    Some(known)
}

/// Writes the known findings.
pub fn write(root: &Path, known: &[Known]) -> std::io::Result<()> {
    let mut text = String::from(
        "# Findings known before the project used Balise, recorded by `balise check --baseline`.\n\
         # `balise check` and `balise audit` count them instead of showing them; a finding\n\
         # fixed leaves this file, and nothing else adds one. Never edited by hand.\n",
    );
    for finding in known {
        text.push_str(&format!(
            "\n[[finding]]\nkey = \"{}\"\nsource = \"{}\"\n",
            finding.key.replace('"', "'"),
            finding.source.name()
        ));
    }
    std::fs::write(root.join(FILE), text)
}

/// Splits what `source` found, `keys`, into what is new and how many are known; the known
/// findings of `source` not found any more leave the file. `complete`: whether the run found
/// everything it could, so that a finding missing is a finding fixed.
pub fn known(root: &Path, source: Source, keys: &[String], complete: bool) -> Vec<bool> {
    let Some(mut baseline) = read(root) else {
        return vec![false; keys.len()];
    };
    let found: Vec<bool> = keys
        .iter()
        .map(|key| {
            baseline
                .iter()
                .any(|known| known.source == source && known.key == *key)
        })
        .collect();
    if complete {
        let before = baseline.len();
        baseline.retain(|known| known.source != source || keys.contains(&known.key));
        if baseline.len() != before {
            let _ = write(root, &baseline);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_findings_leave_the_file_once_fixed() {
        let root = std::env::temp_dir().join("balise-baseline");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let a = key("PERF0007", "orders::search", "src/orders/mod.rs:12");
        assert_eq!(a, "PERF0007 orders::search src/orders/mod.rs");
        let b = key("PERF0001", "orders::list", "src/orders/mod.rs:40");
        // Without a baseline, everything is new.
        assert_eq!(
            known(&root, Source::Check, std::slice::from_ref(&a), true),
            [false]
        );
        write(
            &root,
            &[
                Known {
                    key: a.clone(),
                    source: Source::Check,
                },
                Known {
                    key: b.clone(),
                    source: Source::Audit,
                },
            ],
        )
        .unwrap();
        let c = key("PERF0008", "orders::list", "src/orders/mod.rs:9");
        assert_eq!(
            known(&root, Source::Check, &[a.clone(), c.clone()], true),
            [true, false]
        );
        // A run that could not see everything removes nothing.
        assert_eq!(known(&root, Source::Check, &[], false), Vec::<bool>::new());
        assert_eq!(read(&root).unwrap().len(), 2);
        // Fixed: it leaves; the audit's stays.
        known(&root, Source::Check, &[c], true);
        assert_eq!(
            read(&root).unwrap(),
            [Known {
                key: b,
                source: Source::Audit
            }]
        );
    }
}
