//! The commands an app declares, `#[balise::command]`, run by a test with
//! `app.command(…)`, on SQLite.

use balise::__private::orm::Engine;
use balise::prelude::*;
use balise::test::TestApp;
use balise::{Console, command};
use balise_core::config::Migration;
use balise_core::config::load::Files;

#[derive(Model)]
#[model(public)]
pub struct Price {
    pub id: PriceId,
    #[field(unique)]
    pub sku: String,
    pub cents: i64,
}

#[derive(Enum)]
pub enum Currency {
    Eur,
    Usd,
}

#[derive(CommandArgs)]
struct Nothing;

#[derive(CommandArgs)]
struct ImportPrices {
    /// The CSV file to read.
    file: String,
    /// Stop after this many rows.
    limit: Option<u32>,
    /// Check the file, write nothing.
    dry_run: bool,
    /// Kept before each sku.
    prefix: Vec<String>,
    currency: Option<Currency>,
}

/// Imports the prices of a CSV file.
///
/// One `sku,cents` per line.
#[command]
async fn import_prices(args: ImportPrices, db: Db, console: Console) -> Result<()> {
    let text = balise::blocking(move || std::fs::read_to_string(args.file)).await?;
    let limit = args.limit.map_or(usize::MAX, |limit| limit as usize);
    let prefix = args.prefix.concat();
    let currency = match args.currency {
        Some(Currency::Usd) => " in dollars",
        _ => "",
    };
    let mut count = 0;
    for line in text.lines().take(limit) {
        let Some((sku, cents)) = line.split_once(',') else {
            continue;
        };
        if !args.dry_run {
            let sku = format!("{prefix}{sku}");
            let cents = cents.parse()?;
            Price::create(db, NewPrice { sku, cents }).await?;
        }
        count += 1;
    }
    console.line(format!("{count} prices imported{currency}"));
    Ok(())
}

async fn add(db: Db, sku: &str) -> Result<()> {
    let sku = sku.to_string();
    Price::create(db, NewPrice { sku, cents: 1 }).await?;
    Ok(())
}

/// Writes, then fails.
#[command]
async fn fails(_: Nothing, db: Db) -> Result<()> {
    add(db, "failed").await?;
    let _: u32 = "x".parse()?;
    Ok(())
}

/// Writes, then panics.
#[command]
async fn panics(_: Nothing, db: Db) -> Result<()> {
    add(db, "panicked").await?;
    panic!("a bug")
}

#[derive(CommandArgs)]
struct Purge {
    /// Do not ask.
    yes: bool,
}

/// Deletes every price.
#[command]
async fn purge(args: Purge, db: Db, console: Console) -> Result<()> {
    let count = Price::query().count(db).await?;
    if !args.yes && !console.confirm(format!("Delete {count} prices?")).await? {
        console.line("Nothing deleted");
        return Ok(());
    }
    Price::query().unbounded("purge").delete(db).await?;
    console.line(format!("{count} deleted"));
    Ok(())
}

/// Adds the price it asks for.
#[command]
async fn add_price(_: Nothing, db: Db, console: Console) -> Result<()> {
    let sku = console.ask("Sku:").await?;
    add(db, &sku).await
}

#[derive(CommandArgs)]
struct Batches {
    /// Commit before the question.
    commit: bool,
}

/// Asks after it has written.
#[command]
async fn batches(args: Batches, db: Db, console: Console) -> Result<()> {
    add(db, "first").await?;
    if args.commit {
        db.commit().await?;
    }
    console.confirm("Go on?").await?;
    add(db, "second").await
}

/// Leaves work to a task and to a job.
#[command]
async fn later(_: Nothing, jobs: Jobs, console: Console) -> Result<()> {
    balise::spawn(async move |db: Db| add(db, "spawned").await);
    jobs.enqueue(AddPrice {
        sku: "queued".to_string(),
    })
    .await?;
    console.line("left");
    Ok(())
}

/// Asks two questions.
#[command]
async fn ask_twice(_: Nothing, console: Console) -> Result<()> {
    console.ask("City:").await?;
    console.confirm("Go on?").await?;
    Ok(())
}

#[derive(JobArgs)]
struct AddPrice {
    sku: String,
}

#[balise::job]
async fn add_queued(args: AddPrice, db: Db) -> Result<()> {
    add(db, &args.sku).await
}

fn files() -> Files {
    use balise_orm::{diff, migration, snapshot::Snapshot, sql, tables};

    let engine = Engine::Sqlite;
    let empty = Snapshot::empty(engine);
    let models = Snapshot::of(engine, &tables(engine).unwrap());
    let changes = diff::diff(&empty, &models, &[]).unwrap().changes;
    let steps = sql::steps(&changes, &empty, &models);
    let sql = migration::render(
        &["The models of the command tests."],
        &[],
        false,
        &steps,
        &migration::Parsed::default(),
    );
    let migration = Migration {
        name: "0001_create",
        sql: Box::leak(sql.into_boxed_str()),
        schema: Box::leak(models.to_json().into_boxed_str()),
    };
    Files {
        config: "[database]\nengine = \"sqlite\"\n",
        budgets: "",
        crate_name: "commands_test_app",
        version: "0.1.0",
        commit: None,
        root: env!("CARGO_MANIFEST_DIR"),
        migrations: Box::leak(Box::new([migration])),
        assets: &[],
    }
}

/// Runs `body` as a `#[balise::test]` with `app: TestApp` and `db: Db` does.
fn test<F: Future<Output = ()>>(name: &'static str, body: impl FnOnce(TestApp, Db) -> F) {
    balise::__private::test::run_with(files(), name, true, |mut context| async move {
        let app = context.app();
        body(app, context.db()).await;
    });
}

async fn skus(db: Db) -> Vec<String> {
    let prices = Price::query()
        .order_by(|p| p.sku.asc())
        .unbounded("the tests read them all")
        .all(db)
        .await
        .unwrap();
    prices.into_iter().map(|price| price.sku.clone()).collect()
}

/// A CSV file of this process.
fn csv(name: &str) -> String {
    let path = std::env::temp_dir().join(format!("balise-{name}-{}.csv", std::process::id()));
    std::fs::write(&path, "a,100\nb,200\nc,300\n").unwrap();
    path.display().to_string()
}

#[test]
fn a_test_runs_a_command() {
    test("a_test_runs_a_command", |app, db| async move {
        let file = csv("import");
        let run = app
            .command(&[
                "import-prices",
                &file,
                "--limit=2",
                "--prefix",
                "x-",
                "--prefix",
                "y-",
                "--currency",
                "usd",
            ])
            .run()
            .await;
        run.assert_code(0);
        assert_eq!(run.stdout(), "2 prices imported in dollars\n");
        assert_eq!(run.stderr(), "");
        assert_eq!(skus(db).await, ["x-y-a", "x-y-b"]);
        let run = app
            .command(&["import-prices", "--dry-run", &file])
            .run()
            .await;
        assert_eq!(run.stdout(), "3 prices imported\n");
        assert_eq!(skus(db).await.len(), 2);
        std::fs::remove_file(file).unwrap();
    });
}

#[test]
fn a_wrong_argument_shows_the_usage() {
    test("a_wrong_argument_shows_the_usage", |app, db| async move {
        let usage = "./app import-prices <file> [--limit <integer>] [--dry-run] \
                     [--prefix <text>]… [--currency <eur|usd>]\n\n\
                     Imports the prices of a CSV file.\n\nOne `sku,cents` per line.\n";
        for (words, problem) in [
            (&["import-prices"][..], "`<file>` is missing"),
            (
                &["import-prices", "f", "g"],
                "there is an argument too many",
            ),
            (
                &["import-prices", "f", "--limit", "s3cret"],
                "`--limit` must be",
            ),
            (
                &["import-prices", "f", "--currency=s3cret"],
                "`--currency` must be one of",
            ),
            (&["import-prices", "f", "--nope"], "unknown option `--nope`"),
        ] {
            let run = app.command(words).run().await;
            run.assert_code(2);
            let stderr = run.stderr();
            assert!(
                stderr.contains("CFG0019") && stderr.contains(problem),
                "{stderr}"
            );
            assert!(stderr.contains(usage), "{stderr}");
            assert!(!stderr.contains("s3cret"), "{stderr}");
            assert_eq!(run.stdout(), "");
        }
        let help = app.command(&["import-prices", "--help"]).run().await;
        help.assert_code(0);
        assert!(help.stdout().starts_with(usage), "{}", help.stdout());
        assert!(help.stdout().contains("The CSV file to read."));
        let unknown = app.command(&["nope"]).run().await;
        unknown.assert_code(2);
        assert!(unknown.stderr().contains("CFG0008"), "{}", unknown.stderr());
        assert!(skus(db).await.is_empty());
    });
}

#[test]
fn a_failing_command_writes_nothing() {
    test("a_failing_command_writes_nothing", |app, db| async move {
        let failed = app.command(&["fails"]).run().await;
        failed.assert_code(1);
        let panicked = app.command(&["panics"]).run().await;
        panicked.assert_code(1);
        let stderr = panicked.stderr();
        assert!(stderr.contains("The command `panics`"), "{stderr}");
        assert!(skus(db).await.is_empty());
    });
}

#[test]
fn a_command_asks_at_its_terminal() {
    test("a_command_asks_at_its_terminal", |app, db| async move {
        let added = app.command(&["add-price"]).answer("asked").run().await;
        added.assert_code(0);
        assert_eq!(added.stderr(), "Sku: \n");
        assert_eq!(skus(db).await, ["asked"]);

        let refused = app
            .command(&["purge"])
            .answer("maybe")
            .answer("")
            .run()
            .await;
        refused.assert_code(0);
        assert_eq!(refused.stderr(), "Delete 1 prices? [y/N] \n".repeat(2));
        assert_eq!(refused.stdout(), "Nothing deleted\n");

        let script = app.command(&["purge"]).run().await;
        script.assert_code(1);
        assert!(script.stderr().contains("CFG0020"), "{}", script.stderr());
        assert_eq!(skus(db).await, ["asked"]);

        let purged = app.command(&["purge"]).answer("Yes").run().await;
        purged.assert_code(0);
        assert_eq!(purged.stdout(), "1 deleted\n");
        assert!(skus(db).await.is_empty());
        app.command(&["purge", "--yes"]).run().await.assert_code(0);
    });
}

#[test]
fn a_command_asks_nothing_while_it_holds_a_write() {
    test(
        "a_command_asks_nothing_while_it_holds_a_write",
        |app, db| async move {
            let held = app.command(&["batches"]).answer("y").run().await;
            held.assert_code(1);
            let stderr = held.stderr();
            assert!(
                stderr.contains("CFG0021") && !stderr.contains("Go on?"),
                "{stderr}"
            );
            assert!(skus(db).await.is_empty());

            let committed = app
                .command(&["batches", "--commit"])
                .answer("y")
                .run()
                .await;
            committed.assert_code(0);
            assert_eq!(skus(db).await, ["first", "second"]);
        },
    );
}

#[test]
#[should_panic(expected = "the command asked `Go on? [y/N]`, and no `.answer(…)` is left")]
fn a_question_without_an_answer_fails_the_test() {
    test(
        "a_question_without_an_answer_fails_the_test",
        |app, _| async move {
            // One answer for two questions.
            app.command(&["add-price"]).answer("a").run().await;
            app.command(&["ask-twice"]).answer("Paris").run().await;
        },
    );
}

#[test]
fn what_a_command_leaves_to_do_is_done() {
    test(
        "what_a_command_leaves_to_do_is_done",
        |app, db| async move {
            let run = app.command(&["later"]).run().await;
            run.assert_code(0);
            assert_eq!(skus(db).await, ["queued", "spawned"]);
        },
    );
}

/// `RESERVED`, the names a command of the app cannot take, is exactly what the binary of a
/// build with every module answers itself: the binary looks only for those, and this checks
/// that each is answered.
#[test]
fn the_reserved_names_are_the_commands_the_binary_accepts() {
    assert!(balise::__private::auth::USER_MODELS.is_empty());
    let after: &[(&str, &[&str])] = &[
        ("config", &["check"]),
        ("user", &["create"]),
        ("why", &["GET", "/orders"]),
        ("seed", &["dev"]),
    ];
    for name in balise_core::command::RESERVED {
        let mut words = vec![*name];
        words.extend(
            after
                .iter()
                .find(|(n, _)| n == name)
                .iter()
                .flat_map(|a| a.1),
        );
        assert!(balise_engine::balise_command(&words), "{words:?}");
    }
    let registered = balise_core::registry::binary_commands()
        .iter()
        .map(|command| command.name.split(' ').next().unwrap_or(command.name))
        .chain(balise_core::registry::app_commands().iter().map(|c| c.name));
    for name in registered {
        assert!(balise_core::command::RESERVED.contains(&name), "{name}");
    }
    assert!(!balise_engine::balise_command(&["import-prices"]));
}
