//! What the `Enum` derive builds on: an enum without data, read and written as one of its
//! values in snake_case.
//!
//! The derive writes the impls of the field traits itself, each one line calling a function
//! of this module, compiled once.

use crate::json::Value;

/// An enum that derives `Enum`.
pub trait Enum: Sized + 'static {
    /// Its values in declaration order, as JSON writes them: `["pending", "cancelled"]`.
    const VALUES: &'static [&'static str];
    /// The position of this variant in [`Enum::VALUES`].
    fn index(&self) -> usize;
    /// The variant at this position of [`Enum::VALUES`].
    fn from_index(index: usize) -> Self;
}

/// Its value as text: `"pending"`.
pub fn text<T: Enum>(value: &T) -> &'static str {
    T::VALUES[value.index()]
}

/// The variant written `text`, if there is one.
pub fn parse<T: Enum>(text: &str) -> Option<T> {
    T::VALUES
        .iter()
        .position(|value| *value == text)
        .map(T::from_index)
}

/// A JSON value: the text of one variant.
pub fn from_json<T: Enum>(value: Value) -> Option<T> {
    crate::input::read_text(value, parse).ok()
}

/// Stored as its text.
pub fn store<T: Enum>(value: &T) -> crate::shape::Stored {
    crate::shape::Stored::Text(text(value).to_string())
}

/// Read back from its text.
pub fn load<T: Enum>(value: crate::shape::Stored) -> Result<T, String> {
    match value {
        crate::shape::Stored::Text(text) => {
            parse(&text).ok_or_else(|| format!("`{text}`, where {} is expected", expected::<T>()))
        }
        other => Err(crate::shape::unexpected(&other, "text")),
    }
}

/// What messages say a value must be: one of `pending`, `cancelled`.
pub fn expected<T: Enum>() -> String {
    let values: Vec<String> = T::VALUES.iter().map(|v| format!("`{v}`")).collect();
    format!("one of {}", values.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    enum Status {
        Pending,
        InProgress,
    }

    impl Enum for Status {
        const VALUES: &'static [&'static str] = &["pending", "in_progress"];
        fn index(&self) -> usize {
            match self {
                Status::Pending => 0,
                Status::InProgress => 1,
            }
        }
        fn from_index(index: usize) -> Status {
            match index {
                0 => Status::Pending,
                _ => Status::InProgress,
            }
        }
    }

    #[test]
    fn variants_are_read_and_written_by_their_value() {
        assert_eq!(text(&Status::InProgress), "in_progress");
        assert_eq!(parse::<Status>("pending"), Some(Status::Pending));
        assert_eq!(parse::<Status>("Pending"), None);
        assert_eq!(
            from_json::<Status>(Value::String("in_progress".into())),
            Some(Status::InProgress)
        );
        assert_eq!(expected::<Status>(), "one of `pending`, `in_progress`");
    }
}
