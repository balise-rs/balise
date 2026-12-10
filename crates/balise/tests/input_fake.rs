//! `#[input(fake = …)]`: pinning what `Input::fake()` produces for a field.
#![deny(unused_variables)]

use std::cell::Cell;

use balise::__private::fake;
use balise::__private::wire::SendJson;
use balise::prelude::*;

thread_local! {
    static CALLS: Cell<u32> = const { Cell::new(0) };
}

#[cfg(any(test, feature = "dev"))]
fn next_parcel_id() -> Option<String> {
    let n = CALLS.with(|c| {
        let next = c.get() + 1;
        c.set(next);
        next
    });
    Some(format!("75056000AB{:04}", n))
}

#[derive(Input, Debug, PartialEq)]
struct CreateProperty {
    pub title: String,
    #[input(fake = None)]
    pub boundary_geojson: Option<String>,
    #[input(fake = next_parcel_id())]
    pub parcel_id: Option<String>,
    #[input(fake = 0)]
    pub surface_m2: f64,
    #[input(default = 1, fake = 42)]
    pub floor: u32,
    #[input(rename = "banId", fake = "ban_fixed".to_string())]
    pub ban_id: String,
}

#[derive(Input, Debug, PartialEq)]
struct UpdateProperty {
    #[input(fake = Patch::Unchanged)]
    pub boundary_geojson: Patch<Option<String>>,
    #[input(fake = Patch::Set("75056000AB0001".to_string()))]
    pub parcel_id: Patch<String>,
}

/// Every field has `fake = …`: `faker` in the generated `Fake::fake` must not warn.
#[derive(Input, Debug, PartialEq)]
struct AllFixed {
    #[input(fake = "fixed".to_string())]
    pub name: String,
    #[input(fake = 7)]
    pub count: u32,
}

#[derive(Input, Debug, PartialEq)]
struct ChildInput {
    #[input(fake = None)]
    pub optional_tag: Option<String>,
    #[input(fake = "child_ok".to_string())]
    pub label: String,
}

#[derive(Input, Debug, PartialEq)]
struct OuterInput {
    pub child: ChildInput,
    #[input(fake = None)]
    pub extra: Option<ChildInput>,
}

#[derive(Input, Debug)]
struct OwnRefusedInput {
    #[input(
        refuse(equals("root"), message = "is reserved"),
        fake = "ro".to_string() + "ot"
    )]
    pub username: String,
}

#[test]
fn optional_none_and_helper_and_coercions_hold_across_seeds() {
    let before = CALLS.with(Cell::get);
    for seed in 1..=50 {
        fake::reseed(seed);
        let p = CreateProperty::fake();
        assert_eq!(p.boundary_geojson, None, "seed {seed}");
        let expected_call = before + seed as u32;
        assert_eq!(
            p.parcel_id.as_deref(),
            Some(format!("75056000AB{:04}", expected_call).as_str()),
            "seed {seed}"
        );
        assert_eq!(p.surface_m2, 0.0);
        // `fake = 42` wins over `default = 1` in `fake()`.
        assert_eq!(p.floor, 42);
        assert_eq!(p.ban_id, "ban_fixed");
    }
    assert_eq!(CALLS.with(Cell::get), before + 50);

    // Absent `floor` still uses `default = 1` when reading JSON.
    let parsed =
        CreateProperty::from_json_text(r#"{"title":"House","surface_m2":12.5,"banId":"ban_1"}"#)
            .expect("valid json");
    assert_eq!(parsed.floor, 1);
    assert_eq!(parsed.ban_id, "ban_1");
}

#[test]
fn renamed_field_with_fake_serializes_under_wire_name() {
    let p = CreateProperty::fake();
    let mut json = String::new();
    p.write_sent(&mut json);
    assert!(
        json.contains(r#""banId":"ban_fixed""#),
        "expected renamed wire key in {json}"
    );
    assert!(
        !json.contains(r#""ban_id""#),
        "unexpected rust field name in {json}"
    );
}

#[test]
fn patch_fields_accept_unchanged_and_set() {
    let u = UpdateProperty::fake();
    assert_eq!(u.boundary_geojson, Patch::Unchanged);
    assert_eq!(u.parcel_id, Patch::Set("75056000AB0001".to_string()));
}

#[test]
fn all_fields_fixed_compiles_without_unused_variables_warning() {
    let v = AllFixed::fake();
    assert_eq!(v.name, "fixed");
    assert_eq!(v.count, 7);
}

#[test]
fn nested_input_respects_fake_attributes() {
    for seed in 1..=20 {
        fake::reseed(seed);
        let outer = OuterInput::fake();
        assert_eq!(outer.child.optional_tag, None);
        assert_eq!(outer.child.label, "child_ok");
        assert_eq!(outer.extra, None);
    }
}

#[test]
fn own_refuse_rule_rejects_runtime_fake_with_db0050() {
    let err = std::panic::catch_unwind(OwnRefusedInput::fake).expect_err("must panic");
    let message = err
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| err.downcast_ref::<&str>().copied())
        .unwrap_or("");
    assert!(
        message.contains("DB0050")
            && message.contains("username")
            && message.contains("OwnRefusedInput")
            && message.contains("is reserved"),
        "unexpected panic: {message}"
    );
}

#[cfg(feature = "orm")]
mod linked {
    use balise::prelude::*;

    #[derive(Model, Debug)]
    #[model(public)]
    pub struct Lead {
        pub id: LeadId,
        #[field(refuse(ends_with("@gmail.com"), message = "must be a work address"))]
        pub contact: String,
    }

    #[derive(Input, Debug)]
    #[input(model = Lead)]
    struct CreateLead {
        #[input(fake = "ana".to_string() + "@gmail.com")]
        pub contact: String,
    }

    #[test]
    fn inherited_refuse_rule_rejects_runtime_fake_with_db0050() {
        let err = std::panic::catch_unwind(CreateLead::fake).expect_err("must panic");
        let message = err
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| err.downcast_ref::<&str>().copied())
            .unwrap_or("");
        assert!(
            message.contains("DB0050")
                && message.contains("contact")
                && message.contains("CreateLead")
                && message.contains("must be a work address"),
            "unexpected panic: {message}"
        );
    }
}
