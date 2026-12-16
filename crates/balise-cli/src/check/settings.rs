//! The unknown settings of `balise.toml`, as `balise config check` finds them: `balise dev`
//! refuses to start with one, so `balise check` says so too.
//!
//! The commonest cause is the table of a module the project turned off: its feature left the
//! manifest and its `[mail]` stayed. The fix then says which module, which the core never
//! names (rule 5).

use balise_core::error_codes::CFG0001;

use super::diagnostic::{Diagnostic, Severity};
use crate::app::Built;
use crate::{modules, project};
use std::path::Path;

/// Each `CFG0001` the app reports for the configuration of dev, with the line of `balise.toml`,
/// and the settings of the modules the project does not enable, which the app knows when any
/// module links them.
pub fn unknown(root: &Path, app: Option<&Built>) -> Vec<Diagnostic> {
    let mut found: Vec<Diagnostic> = Vec::new();
    if let Some(app) = app
        && let Ok(answer) = app.ask("check", &["config", "check"])
    {
        found.extend(
            answer
                .stdout
                .lines()
                .filter(|line| line.contains("CFG0001"))
                .filter_map(|line| diagnostic(root, line)),
        );
    }
    let text = std::fs::read_to_string(root.join("balise.toml")).unwrap_or_default();
    for module in modules::MODULES
        .iter()
        .filter(|module| !project::has_feature(root, module.name))
    {
        for (line, what) in modules::without_settings(&text, module.settings).1 {
            let key = what
                .trim_matches(['[', ']'])
                .split(['=', ' '])
                .next()
                .unwrap_or(&what);
            let at = format!("balise.toml:{line}");
            if !found.iter().any(|d| d.line == line) {
                let mut d = diagnostic(root, &format!("Unknown setting `{key}` ({at})"))
                    .expect("a message of an unknown setting");
                d.line = line;
                d.fix = Some(hint(module.name));
                found.push(d);
            }
        }
    }
    found
}

/// What to do with the settings of a module the project does not enable.
fn hint(module: &str) -> String {
    format!(
        "`{module}` is the setting of the `{module}` module, which this project does not enable: add the `\"{module}\"` feature to `balise` in `Cargo.toml`, or remove its settings with `balise remove module {module}`."
    )
}

/// The diagnostic of one line of the report: `… CFG0001 Unknown setting `mail.from`
/// (balise.toml:7)`.
fn diagnostic(root: &Path, line: &str) -> Option<Diagnostic> {
    let message = line[line.find("Unknown setting")?..].trim();
    let key = message.split('`').nth(1)?;
    let mut diagnostic = Diagnostic::coded(Severity::Error, CFG0001, &[], &[]);
    diagnostic.message = message.to_string();
    if let Some(at) = message.find("balise.toml:") {
        let number: String = message[at + 12..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        diagnostic.file = Some("balise.toml".to_string());
        diagnostic.line = number.parse().unwrap_or(1);
        diagnostic.column = 1;
    }
    let table = key.split('.').next().unwrap_or_default();
    if let Some(module) = modules::find(table)
        && !project::has_feature(root, module.name)
    {
        diagnostic.fix = Some(hint(module.name));
    }
    Some(diagnostic)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leftover_table_names_its_module() {
        let root = Path::new("/nonexistent");
        let line = "12:00:00 ERROR CFG0001 Unknown setting `mail.from` (balise.toml:7)";
        let found = diagnostic(root, line).unwrap();
        assert_eq!(
            (found.file.as_deref(), found.line),
            (Some("balise.toml"), 7)
        );
        assert!(found.fix.unwrap().contains("balise remove module mail"));
        let typo = diagnostic(root, "ERROR Unknown setting `prot` (balise.toml:2)").unwrap();
        assert!(!typo.fix.unwrap().contains("remove module"));
    }
}
