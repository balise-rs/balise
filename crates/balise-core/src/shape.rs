//! What a value is, whatever writes it: the column of a model, and later its TypeScript type.
//! Each field type says its shape; the modules that write values somewhere else read it.

use crate::time::{Date, DateTime};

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
            Shape::OneOf(_) => "an enum".into(),
            Shape::Id { .. } | Shape::Reference { .. } => "an id".into(),
            Shape::Optional(inner) => format!("Option<{}>", inner.rust()),
            Shape::List(inner) => format!("Vec<{}>", inner.rust()),
        }
    }
}

/// A type whose values have a known shape.
#[diagnostic::on_unimplemented(
    message = "CMP0010: `{Self}` cannot be a field of a model",
    label = "Balise cannot store this type",
    note = "fix: Use text, numbers, booleans, `DateTime`, `Date`, an enum that derives `Enum`, an id, `BelongsTo<T>`, and `Option` of them.",
    note = "more: balise explain CMP0010"
)]
pub trait Shaped {
    fn shape() -> Shape;
}

macro_rules! shaped {
    ($($t:ty => $shape:expr),* $(,)?) => {$(
        impl Shaped for $t {
            fn shape() -> Shape {
                $shape
            }
        }
    )*};
}

macro_rules! integers {
    ($($t:ty: $signed:expr),*) => {$(
        shaped!($t => Shape::Integer { bits: <$t>::BITS as u8, signed: $signed });
    )*};
}

shaped! {
    String => Shape::Text,
    bool => Shape::Bool,
    f64 => Shape::Float,
    DateTime => Shape::DateTime,
    Date => Shape::Date,
}

integers!(i8: true, i16: true, i32: true, i64: true, isize: true);
integers!(u8: false, u16: false, u32: false, u64: false, usize: false);

impl<T: Shaped> Shaped for Option<T> {
    fn shape() -> Shape {
        Shape::Optional(Box::new(T::shape()))
    }
}

impl<T: Shaped> Shaped for Vec<T> {
    fn shape() -> Shape {
        Shape::List(Box::new(T::shape()))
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
}
