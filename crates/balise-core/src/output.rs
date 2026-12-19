//! What the `Output` derive builds on: writing a value as JSON.
//!
//! The generated code writes each field with [`OutputValue::write_json`]; the field names
//! are written as declared, in declaration order.

use std::fmt::Write as _;

use crate::handler::{Answers, IntoResponse, Request, Response};
use crate::json;

/// A struct that derives `Output`: returned by a handler, sent as JSON.
pub trait Output {
    /// Whether it is a list: a page of items.
    #[doc(hidden)]
    const LIST: bool = false;

    fn write_json(&self, out: &mut String);
}

/// Implemented by the `Output` and `Model` derives, so that deriving both on one struct is a
/// conflict: a model is sent through its view, never as it is.
#[doc(hidden)]
pub trait AModelIsNeverAnOutput {}

/// A value an `Output` field can hold: text, numbers, booleans, lists, other outputs.
#[diagnostic::on_unimplemented(
    message = "CMP0010: `{Self}` cannot be a field of an `Output`",
    label = "Balise cannot write this type",
    note = "fix: Use text, numbers, booleans and lists of them; `JsonValue` for JSON of any shape; `Option<T>` and `Patch<T>` in an `Input`; another `Output` in an `Output`. A `StoredFile` stays on the server: a route of its own returns it.",
    note = "more: balise explain CMP0010"
)]
pub trait OutputValue {
    fn write_json(&self, out: &mut String);
}

impl<T: Output> OutputValue for T {
    fn write_json(&self, out: &mut String) {
        Output::write_json(self, out);
    }
}

impl<T: Output> IntoResponse for T {
    const ANSWERS: Answers = match T::LIST {
        true => Answers::List,
        false => Answers::Item,
    };

    fn into_response(self, _: &Request) -> Response {
        let mut body = String::new();
        Output::write_json(&self, &mut body);
        Response::json(200, body)
    }
}

/// A field of a model as `#[output(from = Order)]` copies it into the view: the value itself,
/// or, with the `orm` module, the view of a relation it loaded (`RelationField`). Used by
/// `#[derive(Output)]`.
#[doc(hidden)]
pub struct OutputField<S>(std::cell::Cell<Option<S>>);

impl<S> OutputField<S> {
    pub fn new(value: S) -> OutputField<S> {
        OutputField(std::cell::Cell::new(Some(value)))
    }

    pub fn take(&self) -> S {
        self.0.take().expect("a field is copied once")
    }
}

/// A field copied as it is: found after `RelationField`, which takes the field by value.
#[doc(hidden)]
pub trait PlainField<S> {
    fn into_field(self) -> S;
}

impl<S> PlainField<S> for &OutputField<S> {
    fn into_field(self) -> S {
        self.take()
    }
}

/// A field of a view computed from the source row, which `#[output(from = |order| …)]` on the
/// field gives: `has_photo: bool` from `order.photo.is_some()`.
#[doc(hidden)]
pub fn computed<S, T>(source: &S, compute: impl FnOnce(&S) -> T) -> T {
    compute(source)
}

/// The ORM's conversion of a relation; without it, implemented by nothing.
#[doc(hidden)]
pub trait RelationField<V> {
    fn into_field(self) -> V;
}

/// The ORM's id of a relation, for a field of the view typed as an id; without it,
/// implemented by nothing.
#[doc(hidden)]
pub trait RelationId<V> {
    fn into_field(self) -> V;
}

/// Writes one field, `"name":value`, preceded by a comma unless it is the first.
pub fn write_field<T: OutputValue>(out: &mut String, first: bool, name: &str, value: &T) {
    if !first {
        out.push(',');
    }
    json::write_string(out, name);
    out.push(':');
    value.write_json(out);
}

impl OutputValue for String {
    fn write_json(&self, out: &mut String) {
        json::write_string(out, self);
    }
}

impl OutputValue for bool {
    fn write_json(&self, out: &mut String) {
        out.push_str(if *self { "true" } else { "false" });
    }
}

macro_rules! integer_output {
    ($($t:ty),*) => {$(
        impl OutputValue for $t {
            fn write_json(&self, out: &mut String) {
                let _ = write!(out, "{self}");
            }
        }
    )*};
}

integer_output!(i8, i16, i32, u8, u16, u32);

/// The largest integer JavaScript holds exactly: 2⁵³.
const JAVASCRIPT_EXACT: u64 = 1 << 53;

/// Integers that can go beyond what JavaScript holds exactly: written as they are below
/// 2⁵³, a panic with `RUN0012` beyond, rather than a number the client rounds.
macro_rules! wide_integer_output {
    ($($t:ty),*) => {$(
        impl OutputValue for $t {
            fn write_json(&self, out: &mut String) {
                if (*self as i128).unsigned_abs() > u128::from(JAVASCRIPT_EXACT) {
                    too_large_for_javascript(&self.to_string());
                }
                let _ = write!(out, "{self}");
            }
        }
    )*};
}

wide_integer_output!(i64, isize, u64, usize);

fn too_large_for_javascript(value: &str) -> ! {
    use crate::error_codes::RUN0012;
    // The code first: the panic hook reports it with its own code, and a test shows it.
    panic!(
        "{}: {}",
        RUN0012.code(),
        RUN0012.format_message(&[("value", value)])
    )
}

impl OutputValue for f64 {
    /// JSON has no infinity or NaN: they are written `null`. `-0.0`, which `sum()` of no
    /// value gives, is written `0`.
    fn write_json(&self, out: &mut String) {
        if *self == 0.0 {
            out.push('0');
        } else if self.is_finite() {
            let _ = write!(out, "{self}");
        } else {
            out.push_str("null");
        }
    }
}

impl<T: OutputValue> OutputValue for Option<T> {
    fn write_json(&self, out: &mut String) {
        match self {
            Some(value) => value.write_json(out),
            None => out.push_str("null"),
        }
    }
}

impl<T: OutputValue> OutputValue for Vec<T> {
    fn write_json(&self, out: &mut String) {
        out.push('[');
        for (i, item) in self.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            item.write_json(out);
        }
        out.push(']');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Line {
        sku: String,
        quantity: u32,
    }

    impl Output for Line {
        fn write_json(&self, out: &mut String) {
            out.push('{');
            write_field(out, true, "sku", &self.sku);
            write_field(out, false, "quantity", &self.quantity);
            out.push('}');
        }
    }

    #[test]
    fn values_are_written_as_json() {
        let mut out = String::new();
        let lines = vec![Line {
            sku: "a\"b".into(),
            quantity: 2,
        }];
        out.push('{');
        write_field(&mut out, true, "lines", &lines);
        write_field(&mut out, false, "note", &None::<String>);
        write_field(&mut out, false, "ratio", &f64::NAN);
        write_field(&mut out, false, "paid", &true);
        write_field(&mut out, false, "count", &lines.len());
        write_field(&mut out, false, "total", &[0.0_f64; 0].iter().sum::<f64>());
        out.push('}');
        assert_eq!(
            out,
            r#"{"lines":[{"sku":"a\"b","quantity":2}],"note":null,"ratio":null,"paid":true,"count":1,"total":0}"#
        );
    }
}
