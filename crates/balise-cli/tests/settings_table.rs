//! The table of settings of `docs/environments.md` is where a key of `balise.toml` is looked
//! up: it has one row for each setting Balise declares, the core's and the modules', with its
//! variables. Its defaults are prose, and are not checked.

use std::collections::{BTreeMap, BTreeSet};

use balise_core::config::load::variable_name;
use balise_core::config::settings;
// Linked for the settings they register.
use balise_orm as _;
use balise_settings as _;

const DOC: &str = "../../docs/environments.md";
const HEADER: &str = "| Setting | Default | Variable |";

/// The texts between backticks.
fn quoted(cell: &str) -> impl Iterator<Item = &str> {
    cell.split('`').skip(1).step_by(2)
}

#[test]
fn the_table_of_settings_has_every_setting_and_its_variables() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(DOC);
    let doc = std::fs::read_to_string(path).unwrap();
    let (_, table) = doc.split_once(HEADER).expect("the table of settings");

    let mut wrong = Vec::new();
    let mut rows = BTreeMap::new();
    // After the header's line, the separator's, then the rows.
    for row in table.lines().skip(2).take_while(|l| l.starts_with('|')) {
        let cells: Vec<&str> = row.trim_matches('|').split('|').collect();
        let [setting, _, variables] = cells[..] else {
            panic!("not a row of three cells: {row}");
        };
        let key = quoted(setting).next().expect("a key between backticks");
        let variables: BTreeSet<String> = quoted(variables).map(String::from).collect();
        if rows.insert(key, variables).is_some() {
            wrong.push(format!("`{key}` has two rows"));
        }
    }

    for setting in settings() {
        let mut declared = BTreeSet::from([variable_name(setting.key)]);
        declared.extend(setting.also.iter().map(|name| name.to_string()));
        match rows.remove(setting.key) {
            None => wrong.push(format!("`{}` has no row", setting.key)),
            Some(listed) if listed != declared => wrong.push(format!(
                "`{}` lists the variables {listed:?}, declared {declared:?}",
                setting.key
            )),
            Some(_) => {}
        }
    }
    wrong.extend(rows.keys().map(|key| format!("`{key}` is not a setting")));

    assert!(
        wrong.is_empty(),
        "the table of settings of docs/environments.md:\n{}",
        wrong.join("\n")
    );
}
