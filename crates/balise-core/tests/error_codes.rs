//! Consistency of the error code registry.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use balise_core::error_codes::{self, AREAS};

#[test]
fn codes_are_their_area_prefix_and_four_digits() {
    for (prefix, codes) in AREAS {
        for code in *codes {
            let digits = code
                .code()
                .strip_prefix(prefix)
                .unwrap_or_else(|| panic!("{} is declared in the {prefix} area", code.code()));
            assert!(
                digits.len() == 4 && digits.bytes().all(|b| b.is_ascii_digit()),
                "{} must be {prefix} followed by four digits",
                code.code()
            );
        }
    }
}

#[test]
fn prefixes_have_the_expected_shape() {
    for (prefix, _) in AREAS {
        assert!(
            (2..=4).contains(&prefix.len()) && prefix.bytes().all(|b| b.is_ascii_uppercase()),
            "area prefix {prefix} must be 2 to 4 uppercase letters"
        );
    }
}

#[test]
fn codes_are_unique_and_sorted() {
    let mut seen = HashSet::new();
    for code in error_codes::all() {
        assert!(
            seen.insert(code.code()),
            "{} is declared twice",
            code.code()
        );
    }
    for (prefix, codes) in AREAS {
        assert!(
            codes.windows(2).all(|w| w[0].code() < w[1].code()),
            "codes in the {prefix} area must be sorted"
        );
    }
}

#[test]
fn titles_are_unique() {
    let mut first_with_title = HashMap::new();
    let mut shared = Vec::new();
    for code in error_codes::all() {
        match first_with_title.entry(code.title()) {
            Entry::Vacant(entry) => {
                entry.insert(code.code());
            }
            Entry::Occupied(entry) => {
                shared.push(format!(
                    "{} and {} share the title `{}`",
                    entry.get(),
                    code.code(),
                    code.title()
                ));
            }
        }
    }
    assert!(
        shared.is_empty(),
        "codes must have distinct titles, since `balise explain` and `balise search` show them:\n{}",
        shared.join("\n")
    );
}

#[test]
fn every_field_is_filled() {
    for code in error_codes::all() {
        for (field, value) in [
            ("title", code.title()),
            ("message", code.message()),
            ("fix", code.fix()),
            ("explanation", code.explanation()),
        ] {
            assert!(
                !value.trim().is_empty(),
                "{} has an empty {field}",
                code.code()
            );
        }
    }
}

#[test]
fn message_placeholders_are_well_formed() {
    for code in error_codes::all() {
        let mut rest = code.message();
        while let Some(start) = rest.find(['{', '}']) {
            let tail = &rest[start..];
            assert!(tail.starts_with('{'), "{}: unmatched `}}`", code.code());
            let end = tail
                .find('}')
                .unwrap_or_else(|| panic!("{}: unclosed `{{`", code.code()));
            let name = &tail[1..end];
            assert!(
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
                "{}: placeholder `{{{name}}}` must be snake_case",
                code.code()
            );
            rest = &tail[end + 1..];
        }
    }
}

#[test]
fn every_code_in_the_sources_is_registered() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    collect_rust_files(&crates, &mut files);
    assert!(!files.is_empty());

    let mut unregistered = Vec::new();
    for file in files {
        let source = fs::read_to_string(&file).unwrap();
        for (index, line) in source.lines().enumerate() {
            for word in line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
                if looks_like_a_code(word) && error_codes::find(word).is_none() {
                    let file = file.strip_prefix(&crates).unwrap_or(&file);
                    unregistered.push(format!("{}:{}: {word}", file.display(), index + 1));
                }
            }
        }
    }
    assert!(
        unregistered.is_empty(),
        "unregistered error codes:\n{}",
        unregistered.join("\n")
    );
}

/// Two to four uppercase letters followed by four digits, such as `EXT0001`.
/// A code of one of Balise's areas. Application codes (`ORD0001`) in examples and tests are
/// not Balise's, and neither are stand-ins for areas that do not exist yet.
fn looks_like_a_code(word: &str) -> bool {
    let letters = word.bytes().take_while(u8::is_ascii_uppercase).count();
    let (prefix, digits) = word.split_at(letters);
    AREAS.iter().any(|(area, _)| *area == prefix)
        && digits.len() == 4
        && digits.bytes().all(|b| b.is_ascii_digit())
}

fn collect_rust_files(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_rust_files(&path, files);
        } else if path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
}

/// The rule names of a field error are a contract with the clients: each is explained under
/// its code, and `VAL0006` lists them all.
#[test]
fn every_rule_is_explained_under_its_code_and_listed_by_val0006() {
    use balise_core::extract::RULES;
    let list = error_codes::find("VAL0006").unwrap().explanation();
    let names: HashSet<&str> = RULES.iter().map(|(name, _)| *name).collect();
    assert_eq!(names.len(), RULES.len(), "a rule is listed twice");
    for (rule, code) in RULES {
        let mentioned = |text: &str| {
            text.contains(&format!("`{rule}`"))
                || text.lines().any(|line| {
                    let line = line.trim_start();
                    line.strip_prefix(rule)
                        .or_else(|| line.strip_prefix(&format!("{rule}, ")))
                        .is_some_and(|rest| rest.starts_with(' ') || rest.starts_with(','))
                })
        };
        assert!(mentioned(list), "VAL0006 does not list the rule `{rule}`");
        let own = error_codes::find(code).unwrap_or_else(|| panic!("{code} of `{rule}`"));
        assert!(
            mentioned(own.explanation()),
            "{code} does not explain its rule `{rule}`"
        );
    }
}
