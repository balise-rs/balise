//! `.json::<Option<T>>()` against a faked service that answers an empty body. In a test binary
//! of its own: a test app takes the network away from the other tests of its process.

use balise::prelude::*;
use balise::test::*;
use balise_core::config::load::{Files, Migration};
use balise_orm::diff::diff;
use balise_orm::snapshot::Snapshot;
use balise_orm::{Engine, sql, tables};

#[derive(Input)]
struct Building {
    id: String,
}

const RISKS: &str = "https://risks.example/search";
const FEED: &str = "https://risks.example/events";

#[derive(Output)]
struct Found {
    id: Option<String>,
}

#[get("/optional")]
async fn optional(http: Http) -> Result<Found> {
    let building: Option<Building> = http.get(RISKS).json().await?;
    Ok(Found {
        id: building.map(|b| b.id),
    })
}

#[get("/required")]
async fn required(http: Http) -> Result<Found> {
    let building: Building = http.get(RISKS).json().await?;
    Ok(Found {
        id: Some(building.id),
    })
}

#[get("/sent")]
async fn sent(http: Http) -> Result<Found> {
    let building: Option<Building> = http.get(RISKS).send().await?.json()?;
    Ok(Found {
        id: building.map(|b| b.id),
    })
}

#[get("/event")]
async fn event(http: Http) -> Result<Found> {
    let mut events = http.get(FEED).events().await?;
    let building: Option<Building> = match events.next().await? {
        Some(event) => event.json()?,
        None => None,
    };
    Ok(Found {
        id: building.map(|b| b.id),
    })
}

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
        crate_name: "empty_answers",
        root: env!("CARGO_MANIFEST_DIR"),
        version: "0.1.0",
        commit: None,
        migrations: vec![migration].leak(),
        assets: &[],
    }
}

#[test]
fn a_fake_that_answers_empty_is_none_for_an_option() {
    balise::testing::run_with(files(), "empty_answers", true, |mut context| async move {
        let app = context.app();
        for status in [200, 204] {
            app.fake_http(RISKS).status(status).empty();
            for path in ["/optional", "/sent"] {
                let response = app.get(path).send().await;
                response.assert_status(200);
                assert_eq!(response.json::<JsonValue>()["id"], JsonValue::Null);
            }
            let error = app.get("/required").send().await;
            error.assert_status(502);
            assert_eq!(error.error().code(), "UPS0004");
        }
        app.fake_http(RISKS).status(503).empty();
        for path in ["/optional", "/sent"] {
            let error = app.get(path).send().await;
            assert_eq!(error.error().code(), "UPS0002", "{path}");
        }
        app.fake_http(FEED)
            .events()
            .event(FakeEvent::text(""))
            .end();
        let response = app.get("/event").send().await;
        response.assert_status(200);
        assert_eq!(response.json::<JsonValue>()["id"], JsonValue::Null);
    });
}
