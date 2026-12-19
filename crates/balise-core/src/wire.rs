//! What a test sends and reads: an `Input` written as the JSON a client sends, and an
//! `Output` read back from the JSON the app answers, so that a test speaks in the types of
//! the API. Dev and test builds only (feature `fake`); the derives write the impls of each
//! struct.

use crate::document::Json;
use crate::geo::{Point, Polygon};
use crate::input::{InputValue, Patch};
use crate::json::{self, Value};
use crate::map::Map;
use crate::output::OutputValue;
use crate::page::{NumberedPage, Page};
use crate::time::{Date, DateTime, Time};

/// A value a test sends in a body: what an `Input` reads, written as JSON.
pub trait SendJson {
    fn write_sent(&self, out: &mut String);

    /// Whether the field is left out of the body: an unchanged `Patch`.
    fn absent(&self) -> bool {
        false
    }
}

/// A value a test reads from a response: what an `Output` writes, read back. The error says
/// what was found instead, with the path of the field.
pub trait ReadJson: Sized {
    fn read_json(value: Value) -> Result<Self, String>;
}

macro_rules! leaves {
    ($($t:ty),*) => {$(
        impl SendJson for $t {
            fn write_sent(&self, out: &mut String) {
                OutputValue::write_json(self, out);
            }
        }

        impl ReadJson for $t {
            fn read_json(value: Value) -> Result<$t, String> {
                let found = value.kind();
                <$t as InputValue>::from_json(value)
                    .ok_or_else(|| format!("expected {}, found {found}", <$t as InputValue>::expected()))
            }
        }
    )*};
}

leaves!(
    String, bool, i8, i16, i32, i64, isize, u8, u16, u32, u64, usize, f64, Date, DateTime, Time,
    Point, Polygon
);

impl SendJson for str {
    fn write_sent(&self, out: &mut String) {
        json::write_string(out, self);
    }
}

impl<T: SendJson + ?Sized> SendJson for &T {
    fn write_sent(&self, out: &mut String) {
        (**self).write_sent(out);
    }

    fn absent(&self) -> bool {
        (**self).absent()
    }
}

impl SendJson for Value {
    fn write_sent(&self, out: &mut String) {
        json::write_value(out, self);
    }
}

impl<T: SendJson> SendJson for Option<T> {
    fn write_sent(&self, out: &mut String) {
        match self {
            Some(value) => value.write_sent(out),
            None => out.push_str("null"),
        }
    }
}

impl<T: SendJson> SendJson for Patch<T> {
    fn write_sent(&self, out: &mut String) {
        if let Patch::Set(value) = self {
            value.write_sent(out);
        }
    }

    fn absent(&self) -> bool {
        matches!(self, Patch::Unchanged)
    }
}

impl<T: SendJson> SendJson for Vec<T> {
    fn write_sent(&self, out: &mut String) {
        out.push('[');
        for (i, item) in self.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            item.write_sent(out);
        }
        out.push(']');
    }
}

impl<T: SendJson> SendJson for Map<T> {
    fn write_sent(&self, out: &mut String) {
        out.push('{');
        for (i, (key, item)) in self.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            json::write_string(out, key);
            out.push(':');
            item.write_sent(out);
        }
        out.push('}');
    }
}

impl<T: SendJson> SendJson for Json<T> {
    fn write_sent(&self, out: &mut String) {
        self.0.write_sent(out);
    }
}

/// Writes one field of an input, `"name":value`, unless it is absent; whether it wrote one.
pub fn write_field<T: SendJson>(out: &mut String, written: bool, name: &str, value: &T) -> bool {
    if value.absent() {
        return written;
    }
    if written {
        out.push(',');
    }
    json::write_string(out, name);
    out.push(':');
    value.write_sent(out);
    true
}

/// A field of an input, as the derive writes it: `(&Sent(&self.quantity)).write(…)`. A type
/// that cannot be sent is one the derive reports already (`CMP0010`): it is not reported a
/// second time here.
#[doc(hidden)]
pub struct Sent<'a, T>(pub &'a T);

#[doc(hidden)]
pub trait SendField {
    fn write(&self, out: &mut String, written: bool, name: &str) -> bool;
}

impl<T: SendJson> SendField for Sent<'_, T> {
    fn write(&self, out: &mut String, written: bool, name: &str) -> bool {
        write_field(out, written, name, self.0)
    }
}

/// Found after `SendField`, for a type that cannot be sent.
#[doc(hidden)]
pub trait NoSend {
    fn write(&self, out: &mut String, written: bool, name: &str) -> bool;
}

impl<T> NoSend for &Sent<'_, T> {
    fn write(&self, _: &mut String, written: bool, _: &str) -> bool {
        written
    }
}

/// The value of `value`, as JSON: what `json!` makes of an expression.
pub fn to_value<T: SendJson>(value: T) -> Value {
    let mut out = String::new();
    value.write_sent(&mut out);
    json::parse(out.as_bytes()).expect("Balise writes valid JSON")
}

impl<T: ReadJson> ReadJson for Option<T> {
    fn read_json(value: Value) -> Result<Option<T>, String> {
        match value {
            Value::Null => Ok(None),
            value => T::read_json(value).map(Some),
        }
    }
}

impl<T: ReadJson> ReadJson for Vec<T> {
    fn read_json(value: Value) -> Result<Vec<T>, String> {
        match value {
            Value::Array(items) => items
                .into_iter()
                .enumerate()
                .map(|(i, item)| T::read_json(item).map_err(|e| at(&i.to_string(), &e)))
                .collect(),
            other => Err(format!("expected a list, found {}", other.kind())),
        }
    }
}

impl<T: ReadJson> ReadJson for Map<T> {
    fn read_json(value: Value) -> Result<Map<T>, String> {
        match value {
            Value::Object(entries) => entries
                .into_iter()
                .map(|(key, item)| match T::read_json(item) {
                    Ok(item) => Ok((key, item)),
                    Err(error) => Err(at(&key, &error)),
                })
                .collect(),
            other => Err(format!("expected an object, found {}", other.kind())),
        }
    }
}

impl ReadJson for Value {
    fn read_json(value: Value) -> Result<Value, String> {
        Ok(value)
    }
}

impl<T: ReadJson> ReadJson for Json<T> {
    fn read_json(value: Value) -> Result<Json<T>, String> {
        T::read_json(value).map(Json)
    }
}

/// The fields of an object, taken one by one by the reader of a struct.
pub struct Fields(Vec<(String, Value)>);

impl Fields {
    pub fn of(value: Value, name: &str) -> Result<Fields, String> {
        match value {
            Value::Object(fields) => Ok(Fields(fields)),
            other => Err(format!("expected a `{name}`, found {}", other.kind())),
        }
    }

    /// The field `name`, read; absent, it reads as `null`.
    pub fn take<T: ReadJson>(&mut self, name: &str) -> Result<T, String> {
        let value = match self.0.iter().position(|(key, _)| key == name) {
            Some(i) => self.0.remove(i).1,
            None => Value::Null,
        };
        T::read_json(value).map_err(|e| at(name, &e))
    }
}

/// `items.0.quantity: expected a whole number`.
fn at(field: &str, error: &str) -> String {
    match error.split_once(": ") {
        Some((path, rest)) if !path.contains(' ') => format!("{field}.{path}: {rest}"),
        _ => format!("{field}: {error}"),
    }
}

impl<T: ReadJson> ReadJson for Page<T> {
    fn read_json(value: Value) -> Result<Page<T>, String> {
        let mut fields = Fields::of(value, "Page")?;
        Ok(Page {
            items: fields.take("items")?,
            next_cursor: fields.take("next_cursor")?,
            prev_cursor: fields.take("prev_cursor")?,
            has_more: fields.take("has_more")?,
            total: fields.take("total")?,
            total_estimated: fields.take("total_estimated")?,
        })
    }
}

impl<T: ReadJson> ReadJson for NumberedPage<T> {
    fn read_json(value: Value) -> Result<NumberedPage<T>, String> {
        let mut fields = Fields::of(value, "NumberedPage")?;
        Ok(NumberedPage {
            items: fields.take("items")?,
            page: fields.take("page")?,
            per_page: fields.take("per_page")?,
            total: fields.take("total")?,
            total_pages: fields.take("total_pages")?,
        })
    }
}

/// A field's reader, as the derive of `Output` writes it: `(&Field::<T>::new()).read(…)`. A
/// type without a reader is one the derive reports already: here, an error of the test.
#[doc(hidden)]
pub struct Field<T>(std::marker::PhantomData<T>);

impl<T> Field<T> {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Field<T> {
        Field(std::marker::PhantomData)
    }
}

#[doc(hidden)]
pub trait ReadField<T> {
    fn read(&self, fields: &mut Fields, name: &str) -> Result<T, String>;
}

impl<T: ReadJson> ReadField<T> for Field<T> {
    fn read(&self, fields: &mut Fields, name: &str) -> Result<T, String> {
        fields.take(name)
    }
}

#[doc(hidden)]
pub trait NoRead<T> {
    fn read(&self, fields: &mut Fields, name: &str) -> Result<T, String>;
}

impl<T> NoRead<T> for &Field<T> {
    fn read(&self, _: &mut Fields, name: &str) -> Result<T, String> {
        Err(format!(
            "{name}: `{}` cannot be read back",
            std::any::type_name::<T>()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_go_and_come_back() {
        let mut out = String::new();
        let mut written = write_field(&mut out, false, "name", &"Ann".to_string());
        written = write_field(&mut out, written, "note", &Patch::<String>::Unchanged);
        write_field(&mut out, written, "tags", &vec![Some(1u32), None]);
        assert_eq!(out, r#""name":"Ann","tags":[1,null]"#);

        let page = json::parse(
            br#"{"items":[1,2],"next_cursor":null,"prev_cursor":"a","has_more":true,"total":null,"total_estimated":false}"#,
        )
        .unwrap();
        let page = Page::<u32>::read_json(page).unwrap();
        assert_eq!(
            (page.items, page.prev_cursor),
            (vec![1, 2], Some("a".into()))
        );
        let wrong = json::parse(br#"{"items":[1,"x"]}"#).unwrap();
        assert_eq!(
            Page::<u32>::read_json(wrong).err().unwrap(),
            "items.1: expected a whole number, 0 or more, found a string"
        );
    }
}
