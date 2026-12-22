//! What a durable job's payload is: a struct that derives `JobArgs`, written as JSON when
//! the job is queued and read when it runs.

use crate::input::InputValue;
use crate::json::{self, Value};
use crate::output::OutputValue;

/// The payload of a job: `#[derive(JobArgs)] struct ReadListing { listing: Id<Listing> }`.
/// Written by `jobs.enqueue(…)`, read by the worker, possibly after a deploy.
#[diagnostic::on_unimplemented(
    message = "CMP0061: `{Self}` is not a job payload",
    label = "not a payload",
    note = "fix: Derive `JobArgs` on a struct with named fields of text, numbers, booleans, dates, ids, enums, `Option` and lists of them, and declare the job that takes it with `#[balise::job]`.",
    note = "more: balise explain CMP0061"
)]
pub trait JobArgs: Sized + Send + 'static {
    #[doc(hidden)]
    fn to_json(&self) -> String;
    #[doc(hidden)]
    fn from_json(text: &str) -> Result<Self, String>;
}

/// The job that takes a payload: written by `#[balise::job]`, once per payload type.
#[diagnostic::on_unimplemented(
    message = "CMP0061: no job takes `{Self}`",
    label = "no `#[balise::job]` has this payload",
    note = "fix: Declare the job, `#[balise::job] async fn run(args: {Self}, …) -> Result<()>`, with the payload as its first parameter.",
    note = "more: balise explain CMP0061"
)]
#[doc(hidden)]
pub trait JobOf {
    /// The name the queue stores: the module path of the function.
    const NAME: &'static str;
    /// Whether an equal payload is skipped while one is already pending.
    const UNIQUE: bool;
}

/// A field of a payload: what a value can be written and read as.
#[diagnostic::on_unimplemented(
    message = "CMP0061: `{Self}` cannot be a field of a job payload",
    label = "Balise cannot store this type",
    note = "fix: Use text, numbers, booleans, dates, ids, enums, `Option<T>` and lists of them; pass the id of a row and read the row in the job.",
    note = "more: balise explain CMP0061"
)]
#[doc(hidden)]
pub trait JobField: Sized {
    fn write_json(&self, out: &mut String);
    fn expected() -> String;
    fn read_json(value: Value) -> Result<Self, String>;
}

impl<T: InputValue + OutputValue> JobField for T {
    fn write_json(&self, out: &mut String) {
        OutputValue::write_json(self, out);
    }

    fn expected() -> String {
        <T as InputValue>::expected()
    }

    fn read_json(value: Value) -> Result<T, String> {
        <T as InputValue>::read_json(value)
    }
}

impl<T: JobField> JobField for Option<T> {
    fn write_json(&self, out: &mut String) {
        match self {
            Some(value) => value.write_json(out),
            None => out.push_str("null"),
        }
    }

    fn expected() -> String {
        T::expected()
    }

    fn read_json(value: Value) -> Result<Option<T>, String> {
        match value {
            Value::Null => Ok(None),
            value => T::read_json(value).map(Some),
        }
    }
}

/// What `#[derive(JobArgs)]` writes uses.
#[doc(hidden)]
pub mod write {
    use super::*;

    /// Starts the object.
    pub fn open(out: &mut String) {
        out.push('{');
    }

    pub fn field(out: &mut String, first: bool, name: &str, value: &impl JobField) {
        if !first {
            out.push(',');
        }
        json::write_string(out, name);
        out.push(':');
        JobField::write_json(value, out);
    }

    pub fn close(out: &mut String) {
        out.push('}');
    }
}

/// The fields of a payload read from its JSON, taken one by one.
#[doc(hidden)]
pub struct Reading(Vec<(String, Value)>);

impl Reading {
    pub fn of(text: &str) -> Result<Reading, String> {
        match json::parse(text.as_bytes())? {
            Value::Object(fields) => Ok(Reading(fields)),
            other => Err(format!("{}, not an object", other.kind())),
        }
    }

    fn take_value(&mut self, name: &str) -> Option<Value> {
        let at = self.0.iter().position(|(key, _)| key == name)?;
        Some(self.0.swap_remove(at).1)
    }

    /// A required field.
    pub fn take<T: JobField>(&mut self, name: &str) -> Result<T, String> {
        match self.take_value(name) {
            None | Some(Value::Null) => Err(format!("`{name}` is missing")),
            Some(value) => T::read_json(value)
                .map_err(|found| format!("`{name}` must be {}, not {found}", T::expected())),
        }
    }

    /// An optional field: missing or `null` is `None`.
    pub fn take_optional<T: JobField>(&mut self, name: &str) -> Result<Option<T>, String> {
        match self.take_value(name) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => T::read_json(value)
                .map(Some)
                .map_err(|found| format!("`{name}` must be {}, not {found}", T::expected())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_are_taken_by_name() {
        let mut reading = Reading::of(r#"{"name":"a","count":3,"note":null}"#).unwrap();
        assert_eq!(reading.take::<String>("name").unwrap(), "a");
        assert_eq!(reading.take::<u32>("count").unwrap(), 3);
        assert_eq!(reading.take_optional::<String>("note").unwrap(), None);
        assert_eq!(reading.take_optional::<String>("absent").unwrap(), None);
        assert_eq!(
            reading.take::<String>("name").unwrap_err(),
            "`name` is missing"
        );
    }

    #[test]
    fn a_wrong_type_says_what_it_found() {
        let mut reading = Reading::of(r#"{"count":"three"}"#).unwrap();
        let error = reading.take::<u32>("count").unwrap_err();
        assert!(error.starts_with("`count` must be "), "{error}");
        assert!(Reading::of("[1]").is_err());
    }
}
