//! A generic helper of an app, bounded by the `Input` trait of the prelude. In a test binary
//! of its own: a test app takes the network away from the other tests of its process.

use balise::prelude::JsonValue;
use balise_core::config::load::{Files, Migration};
use balise_orm::diff::diff;
use balise_orm::snapshot::Snapshot;
use balise_orm::{Engine, sql, tables};

/// The app's code, as a project writes it: the prelude is its only import.
mod app {
    use balise::prelude::*;

    #[derive(Input)]
    struct Rates {
        base: String,
    }

    #[derive(Output)]
    struct Found {
        base: String,
    }

    async fn get<T: Input>(http: Http, url: &str) -> Result<T> {
        http.get(url).json::<T>().await
    }

    #[get("/rates")]
    async fn rates(http: Http) -> Result<Found> {
        let rates: Rates = get(http, "https://rates.example/latest").await?;
        Ok(Found { base: rates.base })
    }
}

const RATES: &str = "https://rates.example/latest";

/// The app of this binary, with the tables of the modules it is built with.
fn files() -> Files {
    let empty = Snapshot::empty(Engine::Sqlite);
    let models = Snapshot::of(Engine::Sqlite, &tables(Engine::Sqlite).unwrap());
    let changes = diff(&empty, &models, &[]).ok().unwrap().changes;
    let statements: Vec<String> = sql::steps(&changes, &empty, &models)
        .into_iter()
        .filter_map(|step| match step {
            sql::Step::Generated(generated) => Some(generated.join("\n")),
            _ => None,
        })
        .collect();
    let migration = Migration {
        name: "0001_tables",
        sql: statements.join("\n").leak(),
        schema: models.to_json().leak(),
    };
    Files {
        config: "[database]\nengine = \"sqlite\"\n",
        budgets: "",
        crate_name: "generic_input",
        root: env!("CARGO_MANIFEST_DIR"),
        version: "0.1.0",
        commit: None,
        migrations: vec![migration].leak(),
        assets: &[],
    }
}

#[test]
fn a_helper_bounded_by_input_reads_an_answer() {
    balise::testing::run_with(files(), "generic_input", true, |mut context| async move {
        let app = context.app();
        app.fake_http(RATES).text(r#"{"base": "EUR"}"#);
        let response = app.get("/rates").send().await;
        response.assert_status(200);
        assert_eq!(response.json::<JsonValue>()["base"].as_str(), Some("EUR"));
    });
}
