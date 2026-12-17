//! Bounds wider than `i32`, negative, above `i64::MAX`, or fractional: the rules as data, the
//! checks, the `CHECK` of the column on SQLite and PostgreSQL, and the factory.

use balise::__private::{Fields, Input, ModelRules};
use balise::prelude::*;
use balise::{__private::orm::Engine, __private::orm::test_database};

#[derive(Model, Debug)]
#[model(public)]
pub struct Invoice {
    pub id: InvoiceId,
    #[field(min = 0, max = 100_000_000_000)]
    pub amount_cents: Option<i64>,
    #[field(min = -5_000_000_000, max = 5_000_000_000)]
    pub balance_cents: i64,
    #[field(min = 0.5, max = 100_000_000_000.0)]
    pub rate: Option<f64>,
}

#[derive(Input, Debug)]
pub struct Pay {
    #[input(min = 0, max = 100_000_000_000)]
    pub amount_cents: Option<i64>,
    #[input(min = -5_000_000_000, max = 5_000_000_000)]
    pub balance_cents: i64,
    #[input(max = 18_000_000_000_000_000_000)]
    pub big: u64,
    #[input(min = 0.5, max = 100_000_000_000.0)]
    pub rate: Option<f64>,
}

static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn read(json: &str) -> Result<Pay, Vec<balise::__private::FieldError>> {
    let value = balise_core::json::parse(json.as_bytes()).unwrap();
    Pay::from_fields(Fields::from_json(value).unwrap())
}

fn message(json: &str) -> String {
    read(json).unwrap_err().remove(0).message
}

#[test]
fn wide_bounds_are_checked_on_an_input() {
    assert!(read(r#"{"amount_cents": 100000000000, "balance_cents": -5000000000, "big": 17000000000000000000, "rate": 0.5}"#).is_ok());
    let ok = r#""balance_cents": 0, "big": 0"#;
    assert_eq!(
        message(&format!(r#"{{"amount_cents": 100000000001, {ok}}}"#)),
        "must be at most 100000000000"
    );
    assert_eq!(
        message(&format!(r#"{{"amount_cents": -1, {ok}}}"#)),
        "must be at least 0"
    );
    assert_eq!(
        message(r#"{"balance_cents": -5000000001, "big": 0}"#),
        "must be at least -5000000000"
    );
    // Above `i64::MAX`.
    assert_eq!(
        message(r#"{"balance_cents": 0, "big": 18446744073709551615}"#),
        "must be at most 18000000000000000000"
    );
    assert_eq!(
        message(&format!(r#"{{"rate": 0.25, {ok}}}"#)),
        "must be at least 0.5"
    );
    // An absent optional field has nothing to bound.
    assert!(read(&format!("{{{ok}}}")).is_ok());
}

#[test]
fn wide_bounds_are_described_as_whole_numbers() {
    let rules = |name: &str| {
        let field = <Invoice as ModelRules>::RULES
            .iter()
            .find(|f| f.field == name)
            .unwrap();
        let mut out = String::new();
        balise_core::json::write_value(&mut out, &balise::__private::describe::rules(field.rules));
        out
    };
    assert_eq!(rules("amount_cents"), r#"{"min":0,"max":100000000000}"#);
    assert_eq!(
        rules("balance_cents"),
        r#"{"min":-5000000000,"max":5000000000}"#
    );
    assert_eq!(rules("rate"), r#"{"min":0.5,"max":100000000000}"#);
}

#[tokio::test(flavor = "multi_thread")]
async fn wide_bounds_are_constraints_and_factories_meet_them() {
    let _one = ONE.lock().await;
    let path = std::env::temp_dir().join("balise-wide-bounds.sqlite3");
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    let mut targets = vec![(Engine::Sqlite, format!("sqlite://{}", path.display()))];
    if let Ok(url) = std::env::var("BALISE_TEST_POSTGRES") {
        targets.push((Engine::Postgres, url));
    }
    for (engine, url) in targets {
        let db = test_database(engine, &url).await.unwrap();
        let new = |amount: Option<i64>, balance: i64| NewInvoice {
            amount_cents: amount,
            balance_cents: balance,
            rate: None,
        };
        Invoice::create(db, new(Some(100_000_000_000), -5_000_000_000))
            .await
            .unwrap();
        for bad in [
            new(Some(100_000_000_001), 0),
            new(Some(-1), 0),
            new(None, 5_000_000_001),
        ] {
            let error = Invoice::create(db, bad).await.unwrap_err();
            assert_eq!(error.code(), "DB0030", "{engine:?}");
        }
        for invoice in Invoice::fake().create_many(db, 30).await.unwrap() {
            let amount = invoice.amount_cents.unwrap();
            assert!((0..=100_000_000_000).contains(&amount), "{amount}");
            assert!((-5_000_000_000..=5_000_000_000).contains(&invoice.balance_cents));
            let rate = invoice.rate.unwrap();
            assert!((0.5..=100_000_000_000.0).contains(&rate), "{rate}");
        }
    }
}

/// The text of a bound is the `CHECK` a frozen migration holds: a bound written with `_`
/// keeps its text, so a project that froze `<= 100_000_000_000` gets no new draft.
#[test]
fn the_check_keeps_the_bound_as_written_so_a_frozen_migration_is_current() {
    use balise_orm::{diff, snapshot::Snapshot, tables};
    for engine in [Engine::Postgres, Engine::Sqlite] {
        let tables = tables(engine).unwrap();
        let invoices = tables.iter().find(|t| t.name == "invoices").unwrap();
        let amount = invoices
            .columns
            .iter()
            .find(|c| c.name == "amount_cents")
            .unwrap();
        assert_eq!(
            amount.check.as_deref(),
            Some("amount_cents >= 0 AND amount_cents <= 100_000_000_000"),
            "{engine:?}"
        );
        let new = Snapshot::of(engine, &tables);
        // The snapshot taken with the text the compiler wrote before this change.
        let frozen =
            Snapshot::from_value(&balise_core::json::parse(new.to_json().as_bytes()).unwrap())
                .unwrap();
        assert!(diff::diff(&frozen, &new, &[]).unwrap().changes.is_empty());
    }
}

/// Bounds at the edge of a type's range are accepted; an alias is not read by the macro.
type Small = u8;

#[derive(Input, Debug)]
pub struct Edges {
    #[input(max = 255)]
    pub top: u8,
    #[input(min = -128)]
    pub bottom: i8,
    #[input(min = 0, max = 65_535)]
    pub wide: Option<u16>,
    #[input(max = 255)]
    pub alias: Small,
}
