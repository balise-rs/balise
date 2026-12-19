//! `Json<T>`: a value stored as a JSON document, in one column, `jsonb` on PostgreSQL. `T` is
//! a struct that derives `Input` and `Output`, or a list of them: what the application reads
//! and writes as a whole, never filters on.

use std::ops::{Deref, DerefMut};

use crate::input::{InputValue, Problem};
use crate::json::{self, Value};
use crate::output::OutputValue;
use crate::shape::{Shape, Shaped, Stored};

/// A field of a model stored as a JSON document: `jsonb` on PostgreSQL, text checked by
/// `json_valid` on SQLite. `T` derives `Input` and `Output`; it reads as `T`: `order.address.city`.
///
/// ```ignore
/// #[derive(Input, Output, Debug, Clone)]
/// pub struct Address { pub street: String, pub city: String }
///
/// #[derive(Model)]
/// pub struct Order { pub id: OrderId, pub address: Json<Address>, … }
/// ```
///
/// Read back from the database, its fields' types are checked, not their rules: a rule made
/// stricter keeps the rows written before readable. A field that queries filter on is a
/// column of its own. Not a request's body, which is `Body<T>`.
#[doc(alias("jsonb", "document", "json_column", "serde_json", "embedded"))]
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Json<T>(pub T);

impl<T> Deref for Json<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> DerefMut for Json<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T> From<T> for Json<T> {
    fn from(value: T) -> Json<T> {
        Json(value)
    }
}

impl<T: InputValue + OutputValue> Shaped for Json<T> {
    fn shape() -> Shape {
        Shape::Json
    }

    fn store(&self) -> Stored {
        let mut text = String::new();
        self.0.write_json(&mut text);
        Stored::Text(text)
    }

    fn load(value: Stored) -> Result<Json<T>, String> {
        let Stored::Text(text) = value else {
            return Err(crate::shape::unexpected(&value, "a JSON document"));
        };
        let value =
            json::parse(text.as_bytes()).map_err(|_| "a text that is not JSON".to_string())?;
        T::read_nested(value, true)
            .map(Json)
            .map_err(|problem| format!("a JSON document where {}", problem.describe("$")))
    }
}

impl<T: InputValue> InputValue for Json<T> {
    fn kind() -> &'static str {
        T::kind()
    }

    fn expected() -> String {
        T::expected()
    }

    fn from_json(value: Value) -> Option<Json<T>> {
        T::from_json(value).map(Json)
    }

    fn from_text(text: &str) -> Option<Json<T>> {
        T::from_text(text).map(Json)
    }

    fn read_nested(value: Value, stored: bool) -> Result<Json<T>, Problem> {
        T::read_nested(value, stored).map(Json)
    }
}

impl<T: OutputValue> OutputValue for Json<T> {
    fn write_json(&self, out: &mut String) {
        self.0.write_json(out);
    }
}

/// Any JSON value as a field: it is read as it is, `null` and absent being "missing" as for
/// any required field (`Option<JsonValue>` accepts both), and stored as a JSON document, the
/// column of a `Json<T>`.
impl InputValue for Value {
    fn kind() -> &'static str {
        "json"
    }

    fn expected() -> String {
        "any JSON value".to_string()
    }

    fn from_json(value: Value) -> Option<Value> {
        Some(value)
    }

    fn from_text(_: &str) -> Option<Value> {
        None
    }
}

impl OutputValue for Value {
    fn write_json(&self, out: &mut String) {
        json::write_value(out, self);
    }
}

impl Shaped for Value {
    fn shape() -> Shape {
        Shape::Json
    }

    fn store(&self) -> Stored {
        let mut text = String::new();
        json::write_value(&mut text, self);
        Stored::Text(text)
    }

    fn load(value: Stored) -> Result<Value, String> {
        let Stored::Text(text) = value else {
            return Err(crate::shape::unexpected(&value, "a JSON document"));
        };
        json::parse(text.as_bytes()).map_err(|_| "a text that is not JSON".to_string())
    }
}
