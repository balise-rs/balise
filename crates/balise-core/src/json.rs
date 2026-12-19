//! JSON as Balise reads and writes it.
//!
//! Parsing text is delegated to `serde_json`; what comes out is Balise's own [`Value`], so
//! that the code generated for inputs and outputs never names a delegated crate.

use std::fmt::Write as _;

/// A JSON value of any shape, read, kept or written as it is: the field of an `Input`, an
/// `Output` or a model, or what `.json::<JsonValue>()` reads from a service. It is
/// `balise::JsonValue`.
///
/// ```ignore
/// #[derive(Input)]
/// pub struct Parcel { pub id: String, pub geometry: JsonValue }
///
/// let ring = parcel.geometry["coordinates"][0].as_array();
/// ```
///
/// Reading never panics: `value["a"]["b"][0]` is `null` where a key, an index or a level is
/// missing, and `get`, `at` and the `as_…` functions give `None`. Object keys are in
/// alphabetical order: the order sent is not kept.
#[doc(alias("serde_json", "any", "untyped", "dynamic", "raw", "geojson"))]
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(Number),
    String(String),
    Array(Vec<Value>),
    /// Keys in alphabetical order: the order sent by the client is not kept.
    Object(Vec<(String, Value)>),
}

/// A JSON number, kept in the most precise form it fits in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Number {
    Integer(i64),
    Unsigned(u64),
    Float(f64),
}

static NULL: Value = Value::Null;

impl Value {
    /// Parses JSON text of any root: an object, a list or a scalar (`VAL0010` when it is not
    /// JSON).
    pub fn parse(text: &str) -> Result<Value, crate::error::Error> {
        parse(text.as_bytes()).map_err(|cause| {
            crate::error::Error::coded(422, crate::error_codes::VAL0010, &[("cause", &cause)])
        })
    }

    /// An object; its keys are put in alphabetical order, as when it is read, and a key
    /// given twice keeps the last value.
    pub fn object(entries: impl IntoIterator<Item = (String, Value)>) -> Value {
        let mut sorted: Vec<(String, Value)> = Vec::new();
        for (key, value) in entries {
            match sorted.iter_mut().find(|(known, _)| *known == key) {
                Some(entry) => entry.1 = value,
                None => sorted.push((key, value)),
            }
        }
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        Value::Object(sorted)
    }

    /// A list.
    pub fn array(items: impl IntoIterator<Item = Value>) -> Value {
        Value::Array(items.into_iter().collect())
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(text) => Some(text),
            _ => None,
        }
    }

    /// A whole number that fits an `i64`; a number written with a fraction is not one.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Number(Number::Integer(n)) => Some(*n),
            Value::Number(Number::Unsigned(n)) => i64::try_from(*n).ok(),
            _ => None,
        }
    }

    /// A whole number that is not negative; a number written with a fraction is not one.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Number(Number::Integer(n)) => u64::try_from(*n).ok(),
            Value::Number(Number::Unsigned(n)) => Some(*n),
            _ => None,
        }
    }

    /// Any number; whole numbers convert.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Number(Number::Integer(n)) => Some(*n as f64),
            Value::Number(Number::Unsigned(n)) => Some(*n as f64),
            Value::Number(Number::Float(n)) => Some(*n),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(items) => Some(items),
            _ => None,
        }
    }

    /// The value of `key`; `None` for a value that is not an object, or has no such key.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Object(entries) => entries
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    /// The item at `index`; `None` for a value that is not a list, or is shorter.
    pub fn at(&self, index: usize) -> Option<&Value> {
        match self {
            Value::Array(items) => items.get(index),
            _ => None,
        }
    }

    /// The kind of value, as messages name it: `a string`, `a number`…
    pub fn kind(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "a boolean",
            Value::Number(_) => "a number",
            Value::String(_) => "a string",
            Value::Array(_) => "a list",
            Value::Object(_) => "an object",
        }
    }

    /// The kind of value as a token the client can match: `text`, `integer`, `number`,
    /// `boolean`, `list`, `object`, `null`. Stable, unlike the English of [`kind`](Self::kind).
    #[doc(hidden)]
    pub fn token(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(Number::Float(_)) => "number",
            Value::Number(_) => "integer",
            Value::String(_) => "text",
            Value::Array(_) => "list",
            Value::Object(_) => "object",
        }
    }
}

impl std::ops::Index<&str> for Value {
    type Output = Value;

    /// `null` where the key is missing or the value is not an object.
    fn index(&self, key: &str) -> &Value {
        self.get(key).unwrap_or(&NULL)
    }
}

impl std::ops::Index<usize> for Value {
    type Output = Value;

    /// `null` where the list is shorter or the value is not a list.
    fn index(&self, index: usize) -> &Value {
        self.at(index).unwrap_or(&NULL)
    }
}

/// Compact JSON text, with no space.
impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut text = String::new();
        write_value(&mut text, self);
        f.write_str(&text)
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Value {
        Value::Bool(value)
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Value {
        Value::String(value.to_string())
    }
}

impl From<String> for Value {
    fn from(value: String) -> Value {
        Value::String(value)
    }
}

impl From<i32> for Value {
    fn from(value: i32) -> Value {
        Value::Number(Number::Integer(i64::from(value)))
    }
}

impl From<i64> for Value {
    fn from(value: i64) -> Value {
        Value::Number(Number::Integer(value))
    }
}

impl From<u32> for Value {
    fn from(value: u32) -> Value {
        Value::Number(Number::Integer(i64::from(value)))
    }
}

impl From<u64> for Value {
    fn from(value: u64) -> Value {
        Value::Number(match i64::try_from(value) {
            Ok(n) => Number::Integer(n),
            Err(_) => Number::Unsigned(value),
        })
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Value {
        Value::Number(Number::Float(value))
    }
}

impl From<Vec<Value>> for Value {
    fn from(items: Vec<Value>) -> Value {
        Value::Array(items)
    }
}

impl From<Option<Value>> for Value {
    fn from(value: Option<Value>) -> Value {
        value.unwrap_or(Value::Null)
    }
}

/// The token of a kind that [`Value::kind`] named.
pub fn kind_token(kind: &str) -> &'static str {
    match kind {
        "a boolean" => "boolean",
        "a number" => "number",
        "a string" => "text",
        "a list" => "list",
        "an object" => "object",
        _ => "null",
    }
}

/// Parses JSON text, or explains in one line why it is not valid JSON.
pub fn parse(text: &[u8]) -> Result<Value, String> {
    let value: serde_json::Value =
        serde_json::from_slice(text).map_err(|error| error.to_string())?;
    Ok(from_serde(value))
}

fn from_serde(value: serde_json::Value) -> Value {
    match value {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(b) => Value::Bool(b),
        serde_json::Value::Number(n) => Value::Number(match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => Number::Integer(i),
            (None, Some(u)) => Number::Unsigned(u),
            _ => Number::Float(n.as_f64().unwrap_or(f64::NAN)),
        }),
        serde_json::Value::String(s) => Value::String(s),
        serde_json::Value::Array(items) => {
            Value::Array(items.into_iter().map(from_serde).collect())
        }
        serde_json::Value::Object(map) => {
            Value::Object(map.into_iter().map(|(k, v)| (k, from_serde(v))).collect())
        }
    }
}

/// Appends `value` to `out` as JSON.
pub fn write_value(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(Number::Integer(n)) => {
            let _ = write!(out, "{n}");
        }
        Value::Number(Number::Unsigned(n)) => {
            let _ = write!(out, "{n}");
        }
        Value::Number(Number::Float(n)) if n.is_finite() => {
            let _ = write!(out, "{n}");
        }
        Value::Number(Number::Float(_)) => out.push_str("null"),
        Value::String(text) => write_string(out, text),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value(out, item);
            }
            out.push(']');
        }
        Value::Object(entries) => {
            out.push('{');
            for (i, (name, item)) in entries.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_string(out, name);
                out.push(':');
                write_value(out, item);
            }
            out.push('}');
        }
    }
}

/// Appends `text` to `out` as a JSON string, quotes included.
pub fn write_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_into_balise_values() {
        assert_eq!(
            parse(br#"{"quantity": 2, "note": null, "tags": ["a"], "price": -1.5}"#),
            Ok(Value::Object(vec![
                ("note".into(), Value::Null),
                ("price".into(), Value::Number(Number::Float(-1.5))),
                ("quantity".into(), Value::Number(Number::Integer(2))),
                ("tags".into(), Value::Array(vec![Value::String("a".into())])),
            ]))
        );
        assert!(parse(b"{\"quantity\": }").unwrap_err().contains("line 1"));
    }

    #[test]
    fn reads_without_panicking() {
        let value =
            Value::parse(r#"{"a": {"b": [10, 2.5, "x", true]}, "big": 18446744073709551615}"#)
                .unwrap();
        assert_eq!(value["a"]["b"][0].as_i64(), Some(10));
        assert_eq!(value["a"]["b"][0].as_u64(), Some(10));
        assert_eq!(value["a"]["b"][0].as_f64(), Some(10.0));
        assert_eq!(value["a"]["b"][1].as_f64(), Some(2.5));
        assert_eq!(value["a"]["b"][1].as_i64(), None);
        assert_eq!(value["a"]["b"][2].as_str(), Some("x"));
        assert_eq!(value["a"]["b"][3].as_bool(), Some(true));
        assert_eq!(value["big"].as_u64(), Some(u64::MAX));
        assert_eq!(value["big"].as_i64(), None);
        assert!(value["missing"]["deeper"][3].is_null());
        assert!(value["a"]["b"][9].is_null());
        assert!(value["a"][0].is_null());
        assert_eq!(
            value.get("a").and_then(|a| a.get("b")).map(|b| b.kind()),
            Some("a list")
        );
        assert_eq!(value["a"]["b"].as_array().map(<[Value]>::len), Some(4));
        assert_eq!(value.get("nope"), None);
        assert_eq!(value["a"]["b"].at(7), None);
        assert_eq!(Value::from("x").get("k"), None);
    }

    #[test]
    fn builds_objects_with_sorted_keys() {
        let value = Value::object([
            ("b".to_string(), Value::from(1)),
            ("a".to_string(), Value::from(true)),
            ("b".to_string(), Value::from("last")),
        ]);
        assert_eq!(value.to_string(), r#"{"a":true,"b":"last"}"#);
        let list = Value::array([Value::from(1u32), Value::from(2.5), Value::from(None)]);
        assert_eq!(list.to_string(), "[1,2.5,null]");
        assert_eq!(Value::from(u64::MAX).to_string(), "18446744073709551615");
        assert_eq!(Value::from(vec![Value::Null]).to_string(), "[null]");
        assert_eq!(Value::from(String::from("a\"b")).to_string(), r#""a\"b""#);
        assert_eq!(Value::from(-3i64).to_string(), "-3");
    }

    #[test]
    fn parses_any_root_and_round_trips() {
        for text in [
            r#"[1,{"a":null}]"#,
            "42",
            r#""text""#,
            "true",
            "null",
            r#"{"a":[],"b":{}}"#,
        ] {
            assert_eq!(Value::parse(text).unwrap().to_string(), text);
        }
        assert_eq!(Value::parse(" [ 1 , 2 ] ").unwrap().to_string(), "[1,2]");
    }

    #[test]
    fn text_that_is_not_json_is_val0010() {
        let error = Value::parse("{\"a\": }").unwrap_err();
        assert_eq!(error.code(), "VAL0010");
        assert!(error.to_string().contains("line 1"), "{error}");
    }

    #[test]
    fn writes_non_finite_floats_as_null() {
        assert_eq!(Value::from(f64::NAN).to_string(), "null");
        assert_eq!(Value::from(f64::INFINITY).to_string(), "null");
    }

    #[test]
    fn writes_escaped_strings() {
        let mut out = String::new();
        write_string(&mut out, "a\"b\\c\nd\u{1}");
        assert_eq!(out, r#""a\"b\\c\nd\u0001""#);
    }
}
