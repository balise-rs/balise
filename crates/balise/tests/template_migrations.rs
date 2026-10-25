//! The draft migration the template ships with its example resource: what `balise migrate`
//! writes for its model, on each engine. Not frozen: a new project has deployed nothing, and
//! removing the example rewrites the draft. After a change of the model or of the SQL Balise
//! writes: `BALISE_UPDATE_TEMPLATE_MIGRATIONS=1 cargo test -p balise --test
//! template_migrations`. In a test binary of its own: the models of a binary are its tables.

#[allow(dead_code)]
#[path = "../../balise-cli/template/src/orders/model.rs"]
mod model;

use std::path::Path;

use balise_orm::snapshot::Snapshot;
use balise_orm::{Engine, diff, migration, sql, tables};

#[test]
fn the_template_migrations_follow_the_model() {
    let update = std::env::var_os("BALISE_UPDATE_TEMPLATE_MIGRATIONS").is_some();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../balise-cli/template/migrations");
    for engine in [Engine::Postgres, Engine::Sqlite] {
        let empty = Snapshot::empty(engine);
        // The tables of the modules these tests enable, `balise_sessions`, are not the
        // template's.
        let tables: Vec<_> = tables(engine)
            .unwrap()
            .into_iter()
            .filter(|table| !table.name.starts_with("balise_"))
            .collect();
        let models = Snapshot::of(engine, &tables);
        let changes = diff::diff(&empty, &models, &[]).unwrap().changes;
        let [_] = changes.as_slice() else {
            panic!("the example creates one table: {changes:?}");
        };
        // As `balise migrate` writes it.
        let steps = sql::steps(&changes, &empty, &models);
        let up = migration::render(
            migration::DRAFT_HEADER,
            &[],
            false,
            &steps,
            &Default::default(),
        );
        let dir = root.join(engine.name()).join("draft");
        for (file, text) in [("up.sql", up), ("schema.json", models.to_json())] {
            let path = dir.join(file);
            if update {
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(&path, &text).unwrap();
            }
            let shipped = std::fs::read_to_string(&path).unwrap_or_default();
            assert!(
                shipped == text,
                "{} is out of date: BALISE_UPDATE_TEMPLATE_MIGRATIONS=1 cargo test -p balise --test template_migrations",
                path.display()
            );
        }
    }
}
