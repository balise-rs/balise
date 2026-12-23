//! `.during_call(url, …)`: a test pauses a request at a call to a service, writes with other
//! requests, then lets it go on. In a test binary of its own: the models of a binary are its
//! tables. The tests are run as `#[balise::test]` runs them, without the project it reads.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use balise::prelude::*;
use balise::test::*;
use balise_core::config::load::{Files, Migration};
use balise_orm::diff::diff;
use balise_orm::snapshot::Snapshot;
use balise_orm::{Engine, sql, tables};

const GEOCODER: &str = "https://geo.example/search";
const EVENTS: &str = "https://geo.example/events";

#[derive(Model, Debug)]
#[model(public)]
pub struct Property {
    pub id: PropertyId,
    pub address: String,
    pub source: Option<String>,
}

#[derive(Input)]
struct NewAddress {
    address: String,
}

#[derive(Input)]
struct Found {
    place: String,
}

#[derive(Output)]
struct Kept {
    kept: bool,
}

#[derive(Output)]
struct Said {
    text: String,
}

/// Asks the service where the property is, and keeps the answer unless it moved since.
async fn source(db: Db, http: &Http, id: Id<Property>) -> Result<bool> {
    let before = Property::get(db, id).await?.address;
    let found: Found = http.get(GEOCODER).query("q", &before).json().await?;
    keep(db, id, before, found.place).await
}

async fn keep(db: Db, id: Id<Property>, before: String, place: String) -> Result<bool> {
    db.transaction(async move |db| {
        let property = Property::get(db, id).for_update().await?;
        if property.address != before {
            return Ok(false);
        }
        property.update(db, |p| p.source = Some(place)).await?;
        Ok(true)
    })
    .await
}

#[put("/properties/{id}/address")]
async fn move_to(id: Path<Id<Property>>, body: Body<NewAddress>, db: Db) -> Result<NoContent> {
    let property = Property::get(db, id).for_update().await?;
    let address = body.address.clone();
    property.update(db, |p| p.address = address).await?;
    Ok(NoContent)
}

#[get("/properties/{id}/source")]
async fn read_source(id: Path<Id<Property>>, db: Db, http: Http) -> Result<Kept> {
    Ok(Kept {
        kept: source(db, &http, id).await?,
    })
}

#[get("/properties/{id}/source-later")]
async fn source_in_a_task(id: Path<Id<Property>>) -> Result<NoContent> {
    balise::spawn(async move |db: Db, http: Http| {
        source(db, &http, id).await?;
        Ok(())
    });
    Ok(NoContent)
}

#[derive(JobArgs)]
struct Locate {
    property: Id<Property>,
}

#[balise::job]
async fn locate(args: Locate, db: Db, http: Http) -> Result<()> {
    source(db, &http, args.property).await?;
    Ok(())
}

#[get("/properties/{id}/source-queued")]
async fn source_in_a_job(id: Path<Id<Property>>, jobs: Jobs) -> Result<NoContent> {
    jobs.enqueue(Locate { property: id }).await?;
    Ok(NoContent)
}

/// The place the service says, as it is.
#[get("/place")]
async fn place(http: Http) -> Result<Said> {
    let found: Found = http.get(GEOCODER).json().await?;
    Ok(Said { text: found.place })
}

/// The first event of the stream the service sends.
#[get("/first-event")]
async fn first_event(http: Http) -> Result<Said> {
    let mut events = http.get(EVENTS).events().await?;
    let event = events.next().await?.expect("an event");
    Ok(Said {
        text: event.data().to_string(),
    })
}

/// The files of a project whose one migration creates the tables of the models.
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
        crate_name: "during_call",
        root: env!("CARGO_MANIFEST_DIR"),
        version: "0.1.0",
        commit: None,
        migrations: vec![migration].leak(),
        assets: &[],
    }
}

/// Runs a test with the app and a database of its own.
fn run(name: &'static str, body: impl AsyncFnOnce(TestApp, Db)) {
    balise::testing::run_with(files(), name, true, |mut context| async move {
        let (app, db) = (context.app(), context.db());
        body(app, db).await;
    });
}

async fn property(db: Db) -> Result<Property> {
    Property::fake()
        .set(|p| {
            p.address = "1 Old Street".into();
            p.source = None;
        })
        .create(db)
        .await
}

fn geocoder(app: &TestApp) {
    app.fake_http(GEOCODER)
        .json(json!({ "place": "the old place" }));
}

async fn moved(app: &TestApp, id: &str) {
    app.put(&format!("/properties/{id}/address"))
        .body(json!({ "address": "2 New Street" }))
        .send()
        .await
        .assert_status(204);
}

#[test]
fn a_test_calls_a_function_with_the_http_of_its_app() {
    run(
        "a_test_calls_a_function_with_the_http_of_its_app",
        async |app, db| {
            geocoder(&app);
            let id = property(db).await.unwrap().id;
            assert!(source(db, &app.http(), id).await.unwrap());
            let property = Property::get(db, id).await.unwrap();
            assert_eq!(property.source.as_deref(), Some("the old place"));
            assert_eq!(app.http_calls().len(), 1);
        },
    );
}

#[test]
fn a_task_spawned_by_the_test_calls_the_fakes() {
    run(
        "a_task_spawned_by_the_test_calls_the_fakes",
        async |app, _db| {
            geocoder(&app);
            let (answered, answer) = tokio::sync::oneshot::channel();
            balise::spawn(async move |http: Http| {
                let found: Found = http.get(GEOCODER).json().await?;
                let _ = answered.send(found.place);
                Ok(())
            });
            assert_eq!(answer.await.unwrap(), "the old place");
            assert_eq!(app.http_calls().len(), 1);
        },
    );
}

/// The answer for the old address must not be kept once the property moved.
async fn pauses(app: TestApp, db: Db, path: &str, status: u16) -> Result<()> {
    geocoder(&app);
    let property = property(db).await?;
    let id = property.id.to_string();
    let mut ran = false;
    app.get(&format!("/properties/{id}/{path}"))
        .during_call(GEOCODER, async || {
            moved(&app, &id).await;
            ran = true;
        })
        .send()
        .await
        .assert_status(status);
    assert!(ran);
    assert_eq!(app.http_calls().len(), 1);
    let property = Property::get(db, property.id).await?;
    assert_eq!(property.address, "2 New Street");
    assert_eq!(property.source, None);
    Ok(())
}

#[test]
fn a_write_lands_between_the_read_and_the_lock() {
    run(
        "a_write_lands_between_the_read_and_the_lock",
        async |app, db| {
            pauses(app, db, "source", 200).await.unwrap();
        },
    );
}

#[test]
fn the_call_of_a_task_is_held() {
    run("the_call_of_a_task_is_held", async |app, db| {
        pauses(app, db, "source-later", 204).await.unwrap();
    });
}

#[test]
fn the_call_of_a_due_job_is_held() {
    run("the_call_of_a_due_job_is_held", async |app, db| {
        pauses(app, db, "source-queued", 204).await.unwrap();
    });
}

#[test]
fn the_requests_sent_meanwhile_are_not_held() {
    run(
        "the_requests_sent_meanwhile_are_not_held",
        async |app, _db| {
            app.fake_http(GEOCODER)
                .once()
                .json(json!({ "place": "first" }));
            app.fake_http(GEOCODER)
                .once()
                .json(json!({ "place": "second" }));
            let res = app
                .get("/place")
                .during_call(GEOCODER, async || {
                    let res = app.get("/place").send().await;
                    assert_eq!(res.json::<Said>().text, "second");
                })
                .send()
                .await;
            // The fakes go to the calls in the order they arrive.
            assert_eq!(res.json::<Said>().text, "first");
        },
    );
}

#[test]
fn an_event_stream_is_held_as_it_opens() {
    run("an_event_stream_is_held_as_it_opens", async |app, _db| {
        app.fake_http(EVENTS)
            .events()
            .event(FakeEvent::text("up"))
            .end();
        let ran = Arc::new(AtomicU32::new(0));
        let res = app
            .get("/first-event")
            .during_call(EVENTS, async || {
                assert_eq!(app.http_calls().len(), 1);
                ran.fetch_add(1, Ordering::Relaxed);
            })
            .send()
            .await;
        assert_eq!(res.json::<Said>().text, "up");
        assert_eq!(ran.load(Ordering::Relaxed), 1);
    });
}

#[test]
#[should_panic(expected = "UPS0016")]
fn a_url_never_called_fails_the_test() {
    run("a_url_never_called_fails_the_test", async |app, _db| {
        geocoder(&app);
        app.get("/place")
            .during_call(EVENTS, async || unreachable!("no call is held"))
            .send()
            .await;
    });
}

#[test]
#[should_panic(expected = "the meanwhile assertion")]
fn a_failure_meanwhile_fails_the_test() {
    run("a_failure_meanwhile_fails_the_test", async |app, _db| {
        geocoder(&app);
        app.get("/place")
            .during_call(GEOCODER, async || panic!("the meanwhile assertion"))
            .send()
            .await;
    });
}

#[test]
#[should_panic(expected = "the meanwhile assertion")]
fn a_failure_meanwhile_ends_the_call_of_a_task() {
    run(
        "a_failure_meanwhile_ends_the_call_of_a_task",
        async |app, db| {
            geocoder(&app);
            let id = property(db).await.unwrap().id;
            app.get(&format!("/properties/{id}/source-later"))
                .during_call(GEOCODER, async || panic!("the meanwhile assertion"))
                .send()
                .await;
        },
    );
}

#[test]
#[should_panic(expected = "without its query")]
fn a_url_with_a_query_is_refused() {
    run("a_url_with_a_query_is_refused", async |app, _db| {
        let _request = app
            .get("/place")
            .during_call("https://geo.example/search?q=1", async || {});
    });
}

#[test]
#[should_panic(expected = "takes one `.during_call(…)`")]
fn a_request_holds_one_call() {
    run("a_request_holds_one_call", async |app, _db| {
        let _request = app
            .get("/place")
            .during_call(GEOCODER, async || {})
            .during_call(EVENTS, async || {});
    });
}
