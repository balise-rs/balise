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

mod given {
    use balise::prelude::*;

    pub struct Visit {
        pub id: String,
        pub note: Option<String>,
    }

    #[derive(Output)]
    #[output(from = Visit)]
    pub struct VisitRow {
        #[output(given)]
        r#type: String,
        id: String,
        #[output(from = |visit| visit.note.is_some())]
        has_note: bool,
        #[output(given)]
        next_visit: Option<u64>,
        note: Option<String>,
        #[output(from = |_| "visit".to_string())]
        kind: String,
    }
}

#[test]
fn the_given_fields_of_a_view_are_arguments_in_declaration_order() {
    let visit = given::Visit {
        id: "v_1".into(),
        note: Some("call first".into()),
    };
    let view = given::VisitRow::from(visit, "planned".into(), None);
    let mut json = String::new();
    view.write_json(&mut json);
    assert_eq!(
        json,
        r#"{"type":"planned","id":"v_1","has_note":true,"next_visit":null,"note":"call first","kind":"visit"}"#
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

#[derive(Debug, Input)]
// A field in two groups repeats its name, which clippy takes for a duplicated attribute.
#[allow(clippy::duplicated_attributes)]
#[input(at_least_one(url, content))]
#[input(at_least_one(content, notes, url))]
struct Import {
    #[input(url)]
    url: Option<String>,
    #[input(rename = "pasted")]
    content: Option<String>,
    notes: Option<Vec<String>>,
    #[input(min = 1)]
    count: Option<u32>,
}

#[derive(Debug, Input)]
#[input(at_least_one(email, phone))]
struct Contact {
    email: Option<String>,
    phone: Option<String>,
    flag: Option<bool>,
}

fn fields_of(result: Result<impl std::fmt::Debug, FieldErrors>) -> Vec<(String, String, String)> {
    result
        .unwrap_err()
        .into_iter()
        .map(|e| {
            let mut params = String::new();
            e.params.write_json(&mut params);
            (e.field, format!("{} {}", e.code.code(), e.rule), params)
        })
        .collect()
}

#[test]
fn a_group_needs_one_of_its_fields_and_names_the_others_on_each() {
    let broken = from_json::<Contact>(r#"{}"#).unwrap_err();
    let shown: Vec<(String, String, String)> = broken
        .iter()
        .map(|e| {
            (
                e.field.clone(),
                e.code.code().to_string(),
                e.message.clone(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            (
                "email".into(),
                "VAL0006".into(),
                "is required unless `phone` is given".into()
            ),
            (
                "phone".into(),
                "VAL0006".into(),
                "is required unless `email` is given".into()
            ),
        ]
    );
    assert_eq!(broken[0].rule, "at_least_one");
    assert_eq!(
        fields_of(from_json::<Contact>(r#"{"flag": true}"#)),
        [
            (
                "email".into(),
                "VAL0006 at_least_one".into(),
                r#"{"fields":["email","phone"]}"#.into()
            ),
            (
                "phone".into(),
                "VAL0006 at_least_one".into(),
                r#"{"fields":["email","phone"]}"#.into()
            ),
        ]
    );
    assert!(from_json::<Contact>(r#"{"email": "a@b.co"}"#).is_ok());
    assert!(from_json::<Contact>(r#"{"phone": "0102"}"#).is_ok());
}

#[test]
fn null_empty_text_and_empty_list_are_not_given_but_whitespace_is() {
    for body in [
        r#"{"email": null}"#,
        r#"{"email": ""}"#,
        r#"{"email": "", "phone": null}"#,
    ] {
        assert_eq!(errors(from_json::<Contact>(body)).len(), 2, "{body}");
    }
    assert!(from_json::<Contact>(r#"{"email": " "}"#).is_ok());
    let body = r#"{"notes": []}"#;
    assert_eq!(errors(from_json::<Import>(body)).len(), 3, "{body}");
    // A list with an item meets the second group only: the first still lacks `url` or `pasted`.
    assert_eq!(errors(from_json::<Import>(r#"{"notes": ["a"]}"#)).len(), 2);
}

#[test]
fn a_field_with_its_own_error_keeps_it_and_a_type_error_skips_the_group() {
    // `url` is "" so not given: it fails its own rule, `content` says what it lacks.
    assert_eq!(
        fields_of(from_json::<Import>(r#"{"url": ""}"#)),
        [
            ("url".into(), "VAL0006 url".into(), "{}".into()),
            (
                "pasted".into(),
                "VAL0006 at_least_one".into(),
                r#"{"fields":["url","pasted"]}"#.into()
            ),
            (
                "notes".into(),
                "VAL0006 at_least_one".into(),
                r#"{"fields":["pasted","notes","url"]}"#.into()
            ),
        ]
    );
    // A field that cannot be read leaves the group aside: its type error is the answer.
    assert_eq!(
        errors(from_json::<Contact>(r#"{"email": 3}"#)),
        ["email VAL0005 must be text, not `3`"]
    );
}

#[test]
fn a_group_uses_the_wire_names_and_a_field_can_be_in_two_groups() {
    let broken = from_json::<Import>(r#"{"count": 2}"#).unwrap_err();
    let messages: Vec<(String, String)> = broken
        .iter()
        .map(|e| (e.field.clone(), e.message.clone()))
        .collect();
    // The first group is checked first and records `url` and `pasted`; the second adds `notes`.
    assert_eq!(
        messages,
        [
            ("url".into(), "is required unless `pasted` is given".into()),
            ("pasted".into(), "is required unless `url` is given".into()),
            (
                "notes".into(),
                "is required unless `pasted` or `url` is given".into()
            ),
        ]
    );
    assert!(from_json::<Import>(r#"{"pasted": "text"}"#).is_ok());
}

#[test]
fn a_fake_input_meets_its_group() {
    for _ in 0..20 {
        let contact = Contact::fake();
        assert!(contact.email.is_some() || contact.phone.is_some());
    }
}
