//! `Input` reads fields with their rules and reports every error; `Output` writes JSON.

use balise::__private::{FieldErrors, Fields, Input, Output};
use balise::prelude::*;

#[derive(Debug, Input)]
struct CreateOrder {
    #[input(default = 1, min = 1, max = 100)]
    quantity: u32,
    note: Option<String>,
    #[input(email)]
    contact: String,
    #[input(length(min = 1, max = 3))]
    tags: Vec<String>,
    #[input(one_of("standard", "express"), default = "standard")]
    shipping: String,
    #[input(url)]
    r#ref: Option<String>,
}

#[derive(Debug, PartialEq, Input)]
struct UpdateOrder {
    #[input(min = 1)]
    quantity: Patch<u32>,
    note: Patch<Option<String>>,
}

#[derive(Debug, Input)]
#[input(allow_unknown_fields)]
struct Webhook {
    event: String,
}

/// Whole-number bounds and defaults on decimal fields, written as for any number.
#[derive(Debug, Input)]
struct PriceFilters {
    #[input(min = 0, max = 1000)]
    min_price: Option<f64>,
    #[input(min = 0, default = 10)]
    max_price: f64,
}

fn from_json<T: Input>(json: &str) -> Result<T, FieldErrors> {
    let value = balise_core::json::parse(json.as_bytes()).unwrap();
    T::from_fields(Fields::from_json(value).unwrap())
}

fn errors(result: Result<impl std::fmt::Debug, FieldErrors>) -> Vec<String> {
    result
        .unwrap_err()
        .into_iter()
        .map(|e| format!("{} {} {}", e.field, e.code.code(), e.message))
        .collect()
}

#[test]
fn an_input_is_read_with_its_defaults() {
    let order: CreateOrder = from_json(r#"{"contact": "a@b.co", "tags": ["gift"]}"#).unwrap();
    assert_eq!((order.quantity, order.contact.as_str()), (1, "a@b.co"));
    assert_eq!(order.note, None);
    assert_eq!(order.shipping, "standard");
    assert_eq!(order.tags, ["gift"]);
    assert_eq!(order.r#ref, None);
}

#[test]
fn whole_numbers_bound_decimal_fields() {
    let filters: PriceFilters = from_json(r#"{"min_price": 2.5}"#).unwrap();
    assert_eq!((filters.min_price, filters.max_price), (Some(2.5), 10.0));
    assert_eq!(
        errors(from_json::<PriceFilters>(
            r#"{"min_price": -1, "max_price": 1e9}"#
        )),
        ["min_price VAL0006 must be at least 0"]
    );
}

#[test]
fn every_field_error_is_reported_at_once() {
    let result = from_json::<CreateOrder>(
        r#"{"quantity": 0, "note": 3, "tags": [], "shipping": "drone",
            "ref": "ftp://x", "quantiy": 2}"#,
    );
    assert_eq!(
        errors(result),
        [
            "quantity VAL0006 must be at least 1",
            "note VAL0005 must be text, not `3`",
            "contact VAL0004 is required",
            "tags VAL0006 must have from 1 to 3 items",
            "shipping VAL0006 must be one of `standard`, `express`",
            "ref VAL0006 must be an http or https URL",
            "quantiy VAL0007 is not a field of this input; did you mean `quantity`?",
        ]
    );
}

/// What a field error says for an app that shows its own text: the rule and its params.
fn rules_of(result: Result<impl std::fmt::Debug, FieldErrors>) -> Vec<String> {
    result
        .unwrap_err()
        .into_iter()
        .map(|e| {
            let mut params = String::new();
            e.params.write_json(&mut params);
            format!("{} {} {params}", e.field, e.rule)
        })
        .collect()
}

#[test]
fn every_field_error_says_its_rule_and_params() {
    let result = from_json::<CreateOrder>(
        r#"{"quantity": 0, "note": 3, "tags": [], "shipping": "drone",
            "ref": "ftp://x", "quantiy": 2}"#,
    );
    assert_eq!(
        rules_of(result),
        [
            r#"quantity min {"min":1}"#,
            r#"note type {"expected":"text","found":"integer"}"#,
            "contact required {}",
            r#"tags length {"min":1,"max":3,"unit":"items"}"#,
            r#"shipping one_of {"values":["standard","express"]}"#,
            "ref url {}",
            r#"quantiy unknown_field {"closest":"quantity"}"#,
        ]
    );
}

#[test]
fn a_patch_tells_absent_from_null() {
    let update: UpdateOrder = from_json(r#"{"note": null}"#).unwrap();
    assert_eq!(
        update,
        UpdateOrder {
            quantity: Patch::Unchanged,
            note: Patch::Set(None),
        }
    );
    assert_eq!(
        errors(from_json::<UpdateOrder>(r#"{"quantity": 0}"#)),
        ["quantity VAL0006 must be at least 1"]
    );
    assert_eq!(
        errors(from_json::<UpdateOrder>(r#"{"quantity": null}"#)),
        ["quantity VAL0005 must be a value (this field cannot be cleared), not null"]
    );
}

#[test]
fn unknown_fields_pass_when_the_input_allows_them() {
    let webhook: Webhook = from_json(r#"{"event": "paid", "livemode": true}"#).unwrap();
    assert_eq!(webhook.event, "paid");
}

#[test]
fn a_query_string_is_read_from_text() {
    let pairs = [("quantity", "3"), ("contact", "a@b.co"), ("tags", "a,b")]
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .to_vec();
    let order = CreateOrder::from_fields(Fields::from_query(pairs)).unwrap();
    assert_eq!((order.quantity, order.tags.len()), (3, 2));
}

#[derive(Output)]
struct LineView {
    sku: String,
    quantity: u32,
}

#[derive(Output)]
#[output(from = Invoice)]
struct InvoiceView {
    id: String,
    lines: Vec<LineView>,
    note: Option<String>,
    r#type: String,
}

struct Invoice {
    id: String,
    lines: Vec<LineView>,
    note: Option<String>,
    r#type: String,
}

#[test]
fn an_output_is_written_as_json_in_declaration_order() {
    let invoice = Invoice {
        id: "inv_1".into(),
        lines: vec![LineView {
            sku: "tea".into(),
            quantity: 2,
        }],
        note: None,
        r#type: "final".into(),
    };
    let view: InvoiceView = invoice.into();
    let mut json = String::new();
    view.write_json(&mut json);
    assert_eq!(
        json,
        r#"{"id":"inv_1","lines":[{"sku":"tea","quantity":2}],"note":null,"type":"final"}"#
    );
}

#[derive(Output)]
#[output(from = Invoice)]
struct InvoiceSummary {
    id: String,
    #[output(from = |invoice| invoice.lines.len())]
    line_count: usize,
    #[output(from = |invoice| invoice.note.is_some())]
    has_note: bool,
    note: Option<String>,
}

#[test]
fn a_field_of_a_view_is_computed_from_its_row() {
    let invoice = Invoice {
        id: "inv_2".into(),
        lines: vec![
            LineView {
                sku: "tea".into(),
                quantity: 2,
            },
            LineView {
                sku: "mug".into(),
                quantity: 1,
            },
        ],
        note: Some("gift".into()),
        r#type: "final".into(),
    };
    let view: InvoiceSummary = invoice.into();
    let mut json = String::new();
    view.write_json(&mut json);
    assert_eq!(
        json,
        r#"{"id":"inv_2","line_count":2,"has_note":true,"note":"gift"}"#
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
enum Delivery {
    Standard,
    NextDay,
}

#[derive(Debug, Input)]
struct Schedule {
    delivery: Delivery,
    at: DateTime,
    on: Option<Date>,
}

#[derive(Output)]
struct ScheduleView {
    delivery: Delivery,
    at: DateTime,
    on: Option<Date>,
}

#[test]
fn enums_and_dates_are_fields_written_as_text() {
    let schedule: Schedule =
        from_json(r#"{"delivery": "next_day", "at": "2026-10-19T14:00:00+02:00"}"#).unwrap();
    assert_eq!((schedule.delivery, schedule.on), (Delivery::NextDay, None));
    assert_eq!(schedule.delivery.to_string(), "next_day");
    let view = ScheduleView {
        delivery: schedule.delivery,
        at: schedule.at,
        on: Some(schedule.at.date()),
    };
    let mut json = String::new();
    view.write_json(&mut json);
    assert_eq!(
        json,
        r#"{"delivery":"next_day","at":"2026-10-19T12:00:00Z","on":"2026-10-19"}"#
    );
    assert_eq!(
        errors(from_json::<Schedule>(
            r#"{"delivery": "NextDay", "at": "today"}"#
        )),
        [
            "delivery VAL0005 must be one of `standard`, `next_day`, not `NextDay`",
            "at VAL0005 must be a date and time in ISO 8601, such as `2026-10-19T12:34:56Z`, not `today`",
        ]
    );
}
