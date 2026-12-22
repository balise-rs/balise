//! `#[derive(Model)]`: ids, ownership and the schema of each engine.

use balise::__private::{Fields, Input};
use balise::prelude::*;

#[derive(Model)]
pub struct User {
    pub id: UserId,
    pub email: String,
    pub created_at: DateTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
pub enum OrderStatus {
    Pending,
    Paid,
}

#[derive(Model)]
#[model(owned_by = User)]
pub struct Order {
    pub id: OrderId,
    pub user: BelongsTo<User>,
    pub status: OrderStatus,
    pub quantity: u32,
    pub note: Option<String>,
    pub created_at: DateTime,
    pub updated_at: DateTime,
}

#[derive(Model)]
#[model(owned_through = order)]
pub struct OrderLine {
    pub id: OrderLineId,
    pub order: BelongsTo<Order>,
    #[field(column = "qty")]
    pub quantity: i32,
    pub delivered_on: Option<Date>,
}

#[derive(Debug, Input)]
struct CancelOrder {
    order: OrderId,
}

#[test]
fn ids_carry_the_model_and_refuse_another() {
    let id = OrderId::new();
    assert!(id.to_string().starts_with("order_"));
    let line = OrderLineId::new().to_string();
    assert!(line.starts_with("order_line_"), "{line}");

    let read = |json: &str| {
        let value = balise_core::json::parse(json.as_bytes()).unwrap();
        CancelOrder::from_fields(Fields::from_json(value).unwrap())
    };
    let cancel = read(&format!(r#"{{"order": "{id}"}}"#)).unwrap();
    assert_eq!(cancel.order, id);
    let error = &read(&format!(r#"{{"order": "{line}"}}"#)).unwrap_err()[0];
    assert_eq!(
        error.message,
        format!("must be order id, such as `order_01jb8xk3m2f7q9t0v5n6c4d2ha`, not `{line}`")
    );
}

#[test]
fn the_schema_has_one_table_per_model_with_engine_types() {
    use balise_orm::{Engine, tables, to_value};
    balise_orm::check().unwrap();
    let postgres = tables(Engine::Postgres).unwrap();
    let names: Vec<&str> = postgres.iter().map(|table| table.name).collect();
    // With the tables of the `auth` and `mail` modules, which these tests enable.
    assert_eq!(
        names,
        [
            "balise_auth_tokens",
            "balise_devices",
            "balise_job_rates",
            "balise_job_schedules",
            "balise_jobs",
            "balise_outbox",
            "balise_sessions",
            "balise_sign_in_failures",
            "order_lines",
            "orders",
            "users"
        ]
    );
    let postgres = &postgres[8..];

    let mut json = String::new();
    balise_core::json::write_value(&mut json, &to_value(Engine::Postgres, &postgres[1..2]));
    assert!(
        json.contains(
            r#"{"name":"user_id","type":"uuid","nullable":false,"field":"user","references":"users"}"#
        ),
        "{json}"
    );
    assert!(json.contains(r#"{"name":"status","type":"text","nullable":false,"check":"status IN ('pending', 'paid')"}"#), "{json}");
    assert!(
        json.contains(
            r#"{"name":"quantity","type":"bigint","nullable":false,"check":"quantity >= 0"}"#
        ),
        "{json}"
    );
    assert!(
        json.contains(r#"{"name":"note","type":"text","nullable":true}"#),
        "{json}"
    );
    assert!(
        json.contains(r#""owner":"owned by User, through `user`""#),
        "{json}"
    );

    let sqlite = tables(Engine::Sqlite).unwrap();
    let lines = sqlite
        .iter()
        .find(|table| table.name == "order_lines")
        .unwrap();
    let types: Vec<(&str, &str, bool)> = lines
        .columns
        .iter()
        .map(|c| (c.name, c.sql.as_str(), c.nullable))
        .collect();
    assert_eq!(
        types,
        [
            ("id", "BLOB", false),
            ("order_id", "BLOB", false),
            ("qty", "INTEGER", false),
            ("delivered_on", "TEXT", true),
        ]
    );
}
