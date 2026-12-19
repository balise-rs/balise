//! What a value is, whatever writes it: the column of a model, and later its TypeScript type.
//! Each field type says its shape, and how it is stored: the modules that write values
//! somewhere else read them.

use crate::time::{Date, DateTime, Time};

/// The shape of a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shape {
    Text,
    Bool,
    Integer {
        bits: u8,
        signed: bool,
    },
    Float,
    DateTime,
    Date,
    Time,
    /// A JSON document: `Json<T>`, or `JsonValue` of any shape.
    Json,
    /// A place on Earth: `Point`.
    Point,
    /// An area on Earth, one or more polygons: `Polygon`.
    Polygon,
    /// The path of a file in `storage.dir`: `StoredFile`.
    File,
    /// One of these texts: an enum that derives `Enum`.
    OneOf(&'static [&'static str]),
    /// The id of a model, with its prefix: `order`.
    Id {
        prefix: &'static str,
    },
    /// The id of another model, in a field that refers to it: its table and prefix.
    Reference {
        table: &'static str,
        prefix: &'static str,
    },
    /// `Option<T>`: the value, or nothing.
    Optional(Box<Shape>),
    List(Box<Shape>),
}

impl Shape {
    /// As Rust writes the type, for messages: `u64`, `Option<String>`.
    pub fn rust(&self) -> String {
        match self {
            Shape::Text => "String".into(),
            Shape::Bool => "bool".into(),
            Shape::Integer { bits, signed } => format!("{}{bits}", if *signed { 'i' } else { 'u' }),
            Shape::Float => "f64".into(),
            Shape::DateTime => "DateTime".into(),
            Shape::Date => "Date".into(),
            Shape::Time => "Time".into(),
            Shape::Json => "Json<T>".into(),
            Shape::Point => "Point".into(),
            Shape::Polygon => "Polygon".into(),
            Shape::File => "StoredFile".into(),
            Shape::OneOf(_) => "an enum".into(),
            Shape::Id { .. } | Shape::Reference { .. } => "an id".into(),
            Shape::Optional(inner) => format!("Option<{}>", inner.rust()),
            Shape::List(inner) => format!("Vec<{}>", inner.rust()),
        }
    }
}

/// A value as a database holds it, whatever the engine: each driver writes and reads these.
#[derive(Debug, Clone, PartialEq)]
pub enum Stored {
    Null,
    Bool(bool),
    Integer(i64),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
    Uuid(u128),
    DateTime(DateTime),
    Date(Date),
    Time(Time),
    /// A list, an array on PostgreSQL: `Vec<String>`, the ids of a page.
    List(Vec<Stored>),
}

impl Stored {
    /// What it is, for messages: `text`, `an integer`.
    pub fn kind(&self) -> &'static str {
        match self {
            Stored::Null => "NULL",
            Stored::Bool(_) => "a boolean",
            Stored::Integer(_) => "an integer",
            Stored::Float(_) => "a number",
            Stored::Text(_) => "text",
            Stored::Bytes(_) => "bytes",
            Stored::Uuid(_) => "a UUID",
            Stored::DateTime(_) => "a date and time",
            Stored::Date(_) => "a date",
            Stored::Time(_) => "a time",
            Stored::List(_) => "a list",
        }
    }
}

/// Why a stored value cannot be read as a type: `text, where a bool is expected`.
pub fn unexpected(value: &Stored, expected: &str) -> String {
    format!("{}, where {expected} is expected", value.kind())
}

/// A type whose values have a known shape.
#[diagnostic::on_unimplemented(
    message = "CMP0010: `{Self}` cannot be a field of a model",
    label = "Balise cannot store this type",
    note = "fix: Use text, numbers, booleans, `DateTime`, `Date`, `Time`, an enum that derives `Enum`, an id, `BelongsTo<T>`, `Json<T>`, `JsonValue`, `StoredFile`, `Point`, `Polygon`, and `Option` of them.",
    note = "more: balise explain CMP0010"
)]
pub trait Shaped: Sized {
    fn shape() -> Shape;
    /// The value as a database stores it.
    fn store(&self) -> Stored;
    /// The value a database returned, or why it is not one of this type.
    fn load(value: Stored) -> Result<Self, String>;
}

impl Shaped for String {
    fn shape() -> Shape {
        Shape::Text
    }
    fn store(&self) -> Stored {
        Stored::Text(self.clone())
    }
    fn load(value: Stored) -> Result<String, String> {
        match value {
            Stored::Text(text) => Ok(text),
            other => Err(unexpected(&other, "text")),
        }
    }
}

impl Shaped for bool {
    fn shape() -> Shape {
        Shape::Bool
    }
    fn store(&self) -> Stored {
        Stored::Bool(*self)
    }
    fn load(value: Stored) -> Result<bool, String> {
        match value {
            Stored::Bool(b) => Ok(b),
            // SQLite stores booleans as integers.
            Stored::Integer(0) => Ok(false),
            Stored::Integer(1) => Ok(true),
            other => Err(unexpected(&other, "a boolean")),
        }
    }
}

impl Shaped for f64 {
    fn shape() -> Shape {
        Shape::Float
    }
    fn store(&self) -> Stored {
        Stored::Float(*self)
    }
    fn load(value: Stored) -> Result<f64, String> {
        match value {
            Stored::Float(n) => Ok(n),
            // SQLite returns a whole number stored in a `REAL` column as an integer.
            Stored::Integer(n) => Ok(n as f64),
            other => Err(unexpected(&other, "a number")),
        }
    }
}

impl Shaped for DateTime {
    fn shape() -> Shape {
        Shape::DateTime
    }
    fn store(&self) -> Stored {
        Stored::DateTime(*self)
    }
    fn load(value: Stored) -> Result<DateTime, String> {
        match value {
            Stored::DateTime(at) => Ok(at),
            // SQLite stores them as ISO 8601 text.
            Stored::Text(text) => text
                .parse()
                .map_err(|_| format!("`{text}`, where a date and time is expected")),
            other => Err(unexpected(&other, "a date and time")),
        }
    }
}

impl Shaped for Date {
    fn shape() -> Shape {
        Shape::Date
    }
    fn store(&self) -> Stored {
        Stored::Date(*self)
    }
    fn load(value: Stored) -> Result<Date, String> {
        match value {
            Stored::Date(date) => Ok(date),
            Stored::Text(text) => text
                .parse()
                .map_err(|_| format!("`{text}`, where a date is expected")),
            other => Err(unexpected(&other, "a date")),
        }
    }
}

impl Shaped for Time {
    fn shape() -> Shape {
        Shape::Time
    }
    fn store(&self) -> Stored {
        Stored::Time(*self)
    }
    fn load(value: Stored) -> Result<Time, String> {
        match value {
            Stored::Time(time) => Ok(time),
            Stored::Text(text) => text
                .parse()
                .map_err(|_| format!("`{text}`, where a time is expected")),
            other => Err(unexpected(&other, "a time")),
        }
    }
}

macro_rules! integers {
    ($($t:ty: $signed:expr),*) => {$(
        impl Shaped for $t {
            fn shape() -> Shape {
                Shape::Integer { bits: <$t>::BITS as u8, signed: $signed }
            }
            fn store(&self) -> Stored {
                // A type too large for a database integer is refused at startup (`RUN0010`).
                Stored::Integer(i64::try_from(*self).unwrap_or(i64::MAX))
            }
            fn load(value: Stored) -> Result<$t, String> {
                match value {
                    Stored::Integer(n) => <$t>::try_from(n)
                        .map_err(|_| format!("{n}, which does not fit in a `{}`", stringify!($t))),
                    other => Err(unexpected(&other, "an integer")),
                }
            }
        }
    )*};
}

integers!(i8: true, i16: true, i32: true, i64: true, isize: true);
integers!(u8: false, u16: false, u32: false, u64: false, usize: false);

impl<T: Shaped> Shaped for Option<T> {
    fn shape() -> Shape {
        Shape::Optional(Box::new(T::shape()))
    }
    fn store(&self) -> Stored {
        match self {
            Some(value) => value.store(),
            None => Stored::Null,
        }
    }
    fn load(value: Stored) -> Result<Option<T>, String> {
        match value {
            Stored::Null => Ok(None),
            value => T::load(value).map(Some),
        }
    }
}

/// Whether a list of `T` is bytes, `Vec<u8>`, rather than a list of values.
fn is_bytes<T: Shaped>() -> bool {
    T::shape()
        == Shape::Integer {
            bits: 8,
            signed: false,
        }
}

/// `Vec<u8>` is bytes; any other list is an array on PostgreSQL, refused on SQLite at
/// startup (`RUN0010`).
impl<T: Shaped> Shaped for Vec<T> {
    fn shape() -> Shape {
        Shape::List(Box::new(T::shape()))
    }
    fn store(&self) -> Stored {
        if !is_bytes::<T>() {
            return Stored::List(self.iter().map(Shaped::store).collect());
        }
        let bytes = self
            .iter()
            .map(|item| match item.store() {
                Stored::Integer(n) => u8::try_from(n).unwrap_or_default(),
                _ => 0,
            })
            .collect();
        Stored::Bytes(bytes)
    }
    fn load(value: Stored) -> Result<Vec<T>, String> {
        match value {
            Stored::Bytes(bytes) if is_bytes::<T>() => bytes
                .into_iter()
                .map(|byte| T::load(Stored::Integer(i64::from(byte))))
                .collect(),
            Stored::List(items) => items
                .into_iter()
                .enumerate()
                .map(|(i, item)| {
                    T::load(item).map_err(|reason| format!("item {} is {reason}", i + 1))
                })
                .collect(),
            other => Err(unexpected(&other, "a list")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_say_their_shape() {
        assert_eq!(
            <Option<u32>>::shape(),
            Shape::Optional(Box::new(Shape::Integer {
                bits: 32,
                signed: false
            }))
        );
        assert_eq!(<Vec<Option<i64>>>::shape().rust(), "Vec<Option<i64>>");
    }

    #[test]
    fn values_load_what_they_store() {
        assert_eq!(
            u8::load(300u16.store()),
            Err("300, which does not fit in a `u8`".into())
        );
        assert_eq!(<Option<u32>>::load(Some(7u32).store()), Ok(Some(7)));
        assert_eq!(<Option<u32>>::load(Stored::Null), Ok(None));
        assert_eq!(bool::load(Stored::Integer(1)), Ok(true));
        assert_eq!(<Vec<u8>>::load(vec![1u8, 2].store()), Ok(vec![1, 2]));
        let at: DateTime = "2026-10-19T12:34:56.5Z".parse().unwrap();
        assert_eq!(DateTime::load(Stored::Text(at.to_string())), Ok(at));
        assert_eq!(
            String::load(Stored::Integer(3)),
            Err("an integer, where text is expected".into())
        );
    }
}
