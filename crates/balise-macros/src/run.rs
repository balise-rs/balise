//! `balise::run!()`: embeds the project's files in the binary, then starts the app.
//!
//! The files are found next to `Cargo.toml` and checked here, so that a missing, misplaced or
//! malformed `balise.toml` or `budgets.toml` is a compile error rather than a surprise at
//! deployment. Both are required: cargo only notices a file that `include_str!` already
//! reads, so an optional file created later would be ignored until the next change of code.
//!
//! The migrations of `migrations/` are embedded too, except in dev builds, which read them
//! when the app starts: the draft that `balise dev` rewrites after a build needs no other
//! one. A new one is noticed through the project's `build.rs`, which names the folder,
//! required as soon as the folder exists.
//!
//! In a release build, the front end's production build, `frontend/dist/`, is embedded with
//! the variants compressed beside its files. A new build of the front end is noticed through
//! its `index.html`, which names the files of the build and changes with them.

use std::path::{Path, PathBuf};

use balise_core::error_codes::{CMP0013, CMP0014, CMP0019, CMP0030, CMP0031};
use proc_macro2::{Span, TokenStream};
use quote::quote;

use crate::error;

/// Names someone may give `balise.toml` by mistake.
const NEAR_NAMES: &[&str] = &[
    "Balise.toml",
    "BALISE.toml",
    ".balise.toml",
    "balise.yaml",
    "balise.yml",
    "balise.json",
    "balise.tml",
    "config.toml",
];

/// Names someone may give `budgets.toml` by mistake.
const NEAR_BUDGETS: &[&str] = &["Budgets.toml", "budget.toml", "budgets.tml", "budgets.yaml"];

/// Folders never searched for a misplaced `balise.toml`.
const SKIPPED: &[&str] = &["target", "node_modules", ".git"];

pub(crate) fn expand() -> syn::Result<TokenStream> {
    expand_in(&PathBuf::from(
        std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default(),
    ))
}

fn expand_in(root: &Path) -> syn::Result<TokenStream> {
    let (files, draft) = files_in(root)?;
    let draft = draft.then(|| {
        let refused = error(Span::call_site(), CMP0031, &[], &[]).to_string();
        quote! {
            #[cfg(not(debug_assertions))]
            ::core::compile_error!(#refused);
        }
    });
    let abort = error(Span::call_site(), CMP0019, &[], &[]).to_string();
    Ok(quote! {
        // A panic is caught in its request or task; aborting would stop the whole server.
        #[cfg(panic = "abort")]
        ::core::compile_error!(#abort);
        #draft
        ::balise::__private::start(#files)
    })
}

/// The project's files, embedded: what `balise::run!()` starts the app with, and what a
/// test with a database builds its schema from.
pub(crate) fn files() -> syn::Result<TokenStream> {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    files_in(&root).map(|(files, _)| files)
}

/// The `Files` of the project at `root`, and whether its migrations have a draft.
fn files_in(root: &Path) -> syn::Result<(TokenStream, bool)> {
    let config = root.join("balise.toml");
    if !config.is_file() {
        return Err(missing(root, "balise.toml", NEAR_NAMES));
    }
    check_syntax(&config, "balise.toml")?;
    let budgets = root.join("budgets.toml");
    if !budgets.is_file() {
        return Err(missing(root, "budgets.toml", NEAR_BUDGETS));
    }
    check_syntax(&budgets, "budgets.toml")?;
    let budgets = budgets.display().to_string();
    let (migrations, draft) = migrations(root)?;
    let assets = assets(&root.join("frontend").join("dist"));
    let path = config.display().to_string();
    let files = quote! {
        ::balise::__private::Files {
            config: ::core::include_str!(#path),
            budgets: ::core::include_str!(#budgets),
            crate_name: ::core::env!("CARGO_CRATE_NAME"),
            root: ::core::env!("CARGO_MANIFEST_DIR"),
            version: ::core::env!("CARGO_PKG_VERSION"),
            commit: ::core::option_env!("BALISE_COMMIT"),
            migrations: ::balise::__private::migrations!(
                ::core::env!("CARGO_MANIFEST_DIR"); #(#migrations),*
            ),
            assets: {
                // Dev and test builds serve the front end from its dev server.
                #[cfg(not(debug_assertions))]
                const ASSETS: &[::balise::__private::Asset] = &[#(#assets),*];
                #[cfg(debug_assertions)]
                const ASSETS: &[::balise::__private::Asset] = &[];
                ASSETS
            },
        }
    };
    Ok((files, draft))
}

/// The migrations of `migrations/`, frozen ones in order then the draft, and whether there
/// is a draft. Only complete ones: `balise migrate` reports a broken folder.
fn migrations(root: &Path) -> syn::Result<(Vec<TokenStream>, bool)> {
    let dir = root.join("migrations");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok((Vec::new(), false));
    };
    if !root.join("build.rs").is_file() {
        return Err(error(Span::call_site(), CMP0030, &[], &[]));
    }
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.'))
        .collect();
    // `draft` comes after the numbered ones.
    names.sort_by_key(|name| (name == "draft", name.clone()));
    let mut migrations = Vec::new();
    let mut draft = false;
    for name in names {
        let (sql, schema) = (
            dir.join(&name).join("up.sql"),
            dir.join(&name).join("schema.json"),
        );
        if !sql.is_file() || !schema.is_file() {
            continue;
        }
        draft |= name == "draft";
        let (sql, schema) = (sql.display().to_string(), schema.display().to_string());
        migrations.push(quote! {
            ::balise::__private::Migration {
                name: #name,
                sql: ::core::include_str!(#sql),
                schema: ::core::include_str!(#schema),
            }
        });
    }
    Ok((migrations, draft))
}

/// The files of the front end's production build at `dist`, by path; none without it. A
/// file's `.gz` and `.br` beside it are its variants, not files of their own.
fn assets(dist: &Path) -> Vec<TokenStream> {
    let mut files = Vec::new();
    collect(dist, &mut files);
    files.sort();
    let variant = |file: &Path, extension: &str| {
        let mut name = file.as_os_str().to_owned();
        name.push(format!(".{extension}"));
        let path = PathBuf::from(name);
        match path.is_file() {
            true => {
                let path = path.display().to_string();
                quote!(::core::option::Option::Some(::core::include_bytes!(#path)))
            }
            false => quote!(::core::option::Option::None),
        }
    };
    files
        .iter()
        .filter(|file| {
            let compressed = file
                .extension()
                .is_some_and(|extension| extension == "gz" || extension == "br");
            !(compressed && file.with_extension("").is_file())
        })
        .filter_map(|file| {
            let path = file.strip_prefix(dist).ok()?.to_str()?.replace('\\', "/");
            let (gzip, brotli) = (variant(file, "gz"), variant(file, "br"));
            let file = file.display().to_string();
            Some(quote! {
                ::balise::__private::Asset {
                    path: #path,
                    body: ::core::include_bytes!(#file),
                    gzip: #gzip,
                    brotli: #brotli,
                }
            })
        })
        .collect()
}

/// The files under `dir`, in its folders too.
fn collect(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for path in entries.filter_map(|entry| Some(entry.ok()?.path())) {
        match path.is_dir() {
            true => collect(&path, files),
            false => files.push(path),
        }
    }
}

/// Reads a file and checks that it is TOML.
fn check_syntax(path: &Path, file: &str) -> syn::Result<()> {
    let invalid = |reason: &str| {
        error(
            Span::call_site(),
            CMP0014,
            &[("file", file), ("reason", reason)],
            &[],
        )
    };
    let text = std::fs::read_to_string(path)
        .map_err(|cause| invalid(&format!("it cannot be read: {cause}")))?;
    if let Err(problem) = toml::de::DeTable::parse(&text) {
        let (line, column) = problem
            .span()
            .map_or((1, 1), |span| position(&text, span.start));
        return Err(invalid(&format!(
            "line {line}, column {column}: {}",
            problem.message().trim()
        )));
    }
    Ok(())
}

/// The error for a file found elsewhere, or under a close name.
fn misplaced(root: &Path, file: &str, found: &Path) -> syn::Error {
    let relative = found
        .strip_prefix(root)
        .unwrap_or(found)
        .display()
        .to_string();
    let reason =
        format!("found `{relative}` instead; move or rename it to `{file}`, next to `Cargo.toml`");
    error(
        Span::call_site(),
        CMP0013,
        &[("file", file), ("reason", &reason)],
        &[("file", file)],
    )
}

/// The error for a missing file, pointing to a misplaced or misnamed one if any.
fn missing(root: &Path, file: &str, near: &[&str]) -> syn::Error {
    let found = near
        .iter()
        .map(|name| root.join(name))
        .find(|path| path.is_file())
        .or_else(|| find_misplaced(root, root, file, 0));
    match found {
        Some(path) => misplaced(root, file, &path),
        None => error(
            Span::call_site(),
            CMP0013,
            &[
                ("file", file),
                ("reason", "there is none next to `Cargo.toml`"),
            ],
            &[("file", file)],
        ),
    }
}

/// A file with this name in a folder of the project, a few levels down at most.
fn find_misplaced(root: &Path, dir: &Path, file: &str, depth: usize) -> Option<PathBuf> {
    if depth > 3 {
        return None;
    }
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .collect();
    entries.sort();
    for path in &entries {
        if dir != root && path.file_name().is_some_and(|name| name == file) {
            return Some(path.clone());
        }
    }
    entries
        .into_iter()
        .filter(|path| path.is_dir())
        .find_map(|path| {
            let skipped = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| SKIPPED.contains(&name));
            match skipped {
                true => None,
                false => find_misplaced(root, &path, file, depth + 1),
            }
        })
}

/// Line and column, from 1, of a byte offset.
fn position(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..offset.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .chars()
        .count()
        + 1;
    (line, column)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project folder holding `files`, each `(path, content)`.
    fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join("balise-run-tests").join(name);
        let _ = std::fs::remove_dir_all(&root);
        for (path, content) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn message(root: &Path) -> String {
        expand_in(root).unwrap_err().to_string()
    }

    #[test]
    fn a_valid_file_is_embedded() {
        let root = project(
            "valid",
            &[("balise.toml", "port = 4000\n"), ("budgets.toml", "")],
        );
        let tokens = expand_in(&root).unwrap().to_string();
        assert!(tokens.contains("include_str"), "{tokens}");
        assert!(tokens.contains("panic = \"abort\""), "{tokens}");
        assert!(tokens.contains("CMP0019"), "{tokens}");
    }

    #[test]
    fn a_missing_file_points_to_a_misplaced_or_misnamed_one() {
        let none = project("none", &[]);
        assert!(message(&none).contains("there is none next to `Cargo.toml`"));

        let misplaced = project("misplaced", &[("src/balise.toml", "")]);
        assert!(message(&misplaced).contains("found `src/balise.toml` instead"));

        let misnamed = project("misnamed", &[("Balise.toml", "")]);
        assert!(message(&misnamed).contains("found `Balise.toml` instead"));

        let ignored = project("ignored", &[("target/balise.toml", "")]);
        assert!(message(&ignored).contains("there is none"));
    }

    #[test]
    fn budgets_are_required_and_checked() {
        let both = project("budgets", &[("balise.toml", ""), ("budgets.toml", "")]);
        assert!(
            expand_in(&both)
                .unwrap()
                .to_string()
                .contains("budgets.toml")
        );

        let none = project("no-budgets", &[("balise.toml", "")]);
        assert!(message(&none).starts_with(
            "CMP0013: `balise::run!()` cannot find budgets.toml: there is none next to `Cargo.toml`"
        ));

        let misplaced = project(
            "misplaced-budgets",
            &[("balise.toml", ""), ("src/budgets.toml", "")],
        );
        assert!(message(&misplaced).starts_with(
            "CMP0013: `balise::run!()` cannot find budgets.toml: found `src/budgets.toml` instead"
        ));

        let invalid = project(
            "invalid-budgets",
            &[("balise.toml", ""), ("budgets.toml", "[\"a::b\"\n")],
        );
        assert!(message(&invalid).starts_with("CMP0014: budgets.toml is not valid TOML: line 1"));
    }

    #[test]
    fn migrations_are_embedded_in_order_with_the_draft_last() {
        let files = [
            ("balise.toml", ""),
            ("budgets.toml", ""),
            ("migrations/draft/up.sql", ""),
            ("migrations/draft/schema.json", ""),
            ("migrations/0001_create_shops/up.sql", ""),
            ("migrations/0001_create_shops/schema.json", ""),
        ];
        let without = project("migrations-without-build", &files);
        assert!(message(&without).starts_with("CMP0030: "));

        let mut with = files.to_vec();
        with.push(("build.rs", "fn main() {}"));
        let root = project("migrations", &with);
        let tokens = expand_in(&root).unwrap().to_string();
        let first = tokens.find("0001_create_shops").unwrap();
        assert!(first < tokens.find("\"draft\"").unwrap(), "{tokens}");
        assert!(tokens.contains("CMP0031"), "{tokens}");
    }

    #[test]
    fn the_front_end_build_is_embedded_in_a_release_build() {
        let root = project(
            "assets",
            &[
                ("balise.toml", ""),
                ("budgets.toml", ""),
                ("frontend/dist/index.html", "<html>"),
                ("frontend/dist/assets/index-BXl3Hk2a.js", "let a;"),
                ("frontend/dist/assets/index-BXl3Hk2a.js.gz", ""),
                ("frontend/dist/archive.gz", ""),
            ],
        );
        let tokens = expand_in(&root).unwrap().to_string();
        for path in [
            "\"archive.gz\"",
            "\"assets/index-BXl3Hk2a.js\"",
            "\"index.html\"",
        ] {
            assert!(tokens.contains(&format!("path : {path}")), "{tokens}");
        }
        // The variant is the script's, not a file of its own.
        assert!(!tokens.contains("path : \"assets/index-BXl3Hk2a.js.gz\""));
        assert!(tokens.contains("index-BXl3Hk2a.js.gz\")"), "{tokens}");
        assert!(tokens.contains("cfg (not (debug_assertions))"), "{tokens}");
    }

    #[test]
    fn a_syntax_error_names_its_line_and_column() {
        let root = project(
            "syntax",
            &[
                ("balise.toml", "port = 4000\nlog.level = debug\n"),
                ("budgets.toml", ""),
            ],
        );
        let message = message(&root);
        assert!(
            message.starts_with("CMP0014: balise.toml is not valid TOML: line 2, column 13"),
            "{message}"
        );
    }
}
