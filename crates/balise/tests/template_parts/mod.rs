//! The tables the template's draft migration is assembled from, each part in
//! `migrations/<engine>/<part>.json`: what the models of a test binary declare. `balise new`
//! assembles those of its choices into the draft, as `balise migrate` writes it. After a
//! change of a model or of the SQL Balise writes:
//! `BALISE_UPDATE_TEMPLATE_MIGRATIONS=1 cargo test -p balise --test 'template_*'`.

use std::path::Path;

use balise_orm::snapshot::Snapshot;
use balise_orm::{Engine, tables};

/// A part, and which tables are its, by name.
pub type Part<'a> = (&'a str, &'a dyn Fn(&str) -> bool);

/// Checks `migrations/<engine>/<part>.json` for each part: the tables of this binary that
/// are its.
pub fn check(parts: &[Part]) {
    let update = std::env::var_os("BALISE_UPDATE_TEMPLATE_MIGRATIONS").is_some();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../balise-cli/template/migrations");
    for engine in [Engine::Postgres, Engine::Sqlite] {
        let all = Snapshot::of(engine, &tables(engine).unwrap());
        for (part, of) in parts {
            let mut snapshot = Snapshot::empty(engine);
            snapshot.tables = (all.tables.iter())
                .filter(|table| of(&table.name))
                .cloned()
                .collect();
            assert!(!snapshot.tables.is_empty(), "`{part}` has tables");
            let text = snapshot.to_json();
            let path = root.join(engine.name()).join(format!("{part}.json"));
            if update {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, &text).unwrap();
            }
            let shipped = std::fs::read_to_string(&path).unwrap_or_default();
            assert!(
                shipped == text,
                "{} is out of date: BALISE_UPDATE_TEMPLATE_MIGRATIONS=1 cargo test -p balise --test 'template_*'",
                path.display()
            );
        }
    }
}
