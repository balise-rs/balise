//! The SQL written by hand in the draft migration, its data steps and its `--sql` part, run
//! by the app against a database of the frozen migrations, without rows: what it names is
//! checked as the engine reads it, before it reaches the dev database. Only when the draft
//! has such SQL, and once per version of it.

use std::path::Path;

use balise_core::error_codes::DB0014;
use balise_orm::migration;

use super::diagnostic::{Diagnostic, Severity};
use crate::app::Answer;
use crate::value::get;
use crate::{Context, Failure, app, migrations, project};

/// Why the draft was not run, said under the diagnostics.
pub const NOT_RUN: &str = "The SQL written in the draft migration is run against a database once `balise dev` runs: PostgreSQL is there";

/// What `balise check` adds about the draft: its diagnostics, or a note when the database it
/// needs is not running.
pub fn check(
    root: &Path,
    context: &mut Context,
) -> Result<(Vec<Diagnostic>, Option<&'static str>), Failure> {
    let Some(draft) = written(root) else {
        return Ok((Vec::new(), None));
    };
    let marker = project::target_dir(root)
        .join("check")
        .join("draft-checked");
    // With the project's folder: the members of a workspace share `target/`.
    let fingerprint = fingerprint(&format!("{}\n{draft}", root.display()));
    if std::fs::read_to_string(&marker).is_ok_and(|seen| seen == fingerprint) {
        return Ok((Vec::new(), None));
    }
    let postgres = project::uses_postgres(root);
    let answer = if !postgres || std::env::var_os("DATABASE_URL").is_some() {
        app::ask_here(root, "check", &["check-draft"])?
    } else {
        let running = project::builds_in_a_container(root).is_ok()
            && context.machine.installed("docker")
            && crate::dev::docker::Compose::new(root, context.machine, false)
                .and_then(|compose| compose.running(context.machine))
                .unwrap_or(false);
        if !running {
            return Ok((Vec::new(), Some(NOT_RUN)));
        }
        app::ask_in_container(context, root, "check", &["check-draft"], false)?
    };
    let found = diagnostics(&answer)?;
    if found.is_empty() {
        let _ = std::fs::create_dir_all(marker.parent().expect("a folder"));
        let _ = std::fs::write(&marker, fingerprint);
    }
    Ok((found, None))
}

/// The draft, when it has SQL written by hand and nothing left to write.
fn written(root: &Path) -> Option<String> {
    let draft = migrations::read(root).ok()?.draft?.text;
    let parsed = migration::parse(&draft);
    let by_hand = !parsed.data.is_empty() || parsed.sql.is_some();
    (by_hand && migration::unwritten(&draft).is_empty()).then_some(draft)
}

/// What the app answered: nothing, or the part that failed, at its line.
fn diagnostics(answer: &Answer) -> Result<Vec<Diagnostic>, Failure> {
    let last = answer.stdout.trim().lines().last().unwrap_or_default();
    let value = balise_core::json::parse(last.as_bytes()).map_err(|_| {
        Failure::problem(
            balise_core::error_codes::DEV0010,
            &[("command", "check"), ("cause", last)],
            &[],
        )
    })?;
    let Some(error) = get(&value, "error") else {
        return Ok(Vec::new());
    };
    let text = |key| {
        get(error, key)
            .and_then(crate::commands::routes::as_text)
            .map(str::to_string)
    };
    if text("code").as_deref() != Some(DB0014.code()) {
        // What stops the app before the draft runs is the app's own problem, said as it is.
        return Err(Failure::from_json(&value).expect("an error"));
    }
    let mut diagnostic = Diagnostic::coded(Severity::Error, DB0014, &[], &[]);
    diagnostic.message = text("message").unwrap_or_default();
    diagnostic.fix = text("fix");
    if let Some((file, line)) = text("location").as_deref().and_then(|l| l.rsplit_once(':')) {
        diagnostic.file = Some(file.to_string());
        diagnostic.line = line.parse().unwrap_or(1);
        diagnostic.column = 1;
    }
    Ok(vec![diagnostic])
}

/// The draft's text, as the marker of a check that passed records it.
fn fingerprint(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}
