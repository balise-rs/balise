//! The first migration the template ships with its example resource: what `balise migrate
//! freeze` writes for its model, on each engine. After a change of the model or of the SQL
//! Balise writes: `BALISE_UPDATE_TEMPLATE_MIGRATIONS=1 cargo test -p balise --test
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
        let models = Snapshot::of(engine, &tables(engine).unwrap());
        let changes = diff::diff(&empty, &models, &[]).unwrap().changes;
        let [change] = changes.as_slice() else {
            panic!("the example creates one table: {changes:?}");
        };
        // As `balise migrate freeze` names and writes it.
        let name = format!("0001_{}", change.slug());
        let header = format!(
            "Migration {name}, frozen by `balise migrate freeze`: never edit it, databases have applied it."
        );
        let steps = sql::steps(&changes, &empty, &models);
        let up = migration::render(&[&header], &[], false, &steps, &Default::default());
        let dir = root.join(engine.name()).join(&name);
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
