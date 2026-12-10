//! What the `Input` derive builds on: reading fields from a JSON object or a query string,
//! and the validation rules.
//!
//! The generated code stays small: for each field, one call to [`Fields::read`] (or
//! [`Fields::read_or`]) and one call per rule. Everything else lives here, compiled once.

use std::fmt::Display;

use crate::error::Error;
use crate::error_codes::VAL0008;
use crate::extract::{FieldError, FieldErrors};
use crate::file::{File, FileSpec};
use crate::json::{self, Number, Value};

/// A struct that derives `Input`: built from a JSON body, a query string, or a multipart
/// body when it has `File` fields, with its rules.
pub trait Input: Sized {
    /// Its `File` fields: a body with files is read as multipart, and the route's limits
    /// follow them.
    const FILES: &'static [FileSpec] = &[];

    fn from_fields(fields: Fields) -> Result<Self, FieldErrors>;

    /// Where this input and the inputs it holds are linked to a model (`#[input(model = …)]`),
    /// by the path of the field that holds them (`listing`; empty for this input): what names
    /// a database error's field as the request spelled it. Lists are not followed.
    #[doc(hidden)]
    fn links(prefix: &str, out: &mut Vec<InputLink>) {
        let _ = (prefix, out);
    }

    /// Reads JSON text as this input, with its rules, as a request's body is; `#[derive(Input)]`
    /// gives the struct the same function, `OrderLine::from_json_text(&payload)?`.
    fn from_json_text(text: &str) -> Result<Self, Error> {
        let fields = json::parse(text.as_bytes())
            .map_err(|cause| cause.to_string())
            .and_then(|value| {
                Fields::from_json(value).map_err(|kind| format!("expected an object, found {kind}"))
            })
            .map_err(|cause| Error::coded(422, VAL0008, &[("cause", &cause)]))?;
        Self::from_fields(fields).map_err(crate::extract::validation_failed)
    }
}

/// An input linked to a model, and where it sits in the input of a request.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputLink {
    /// The path of the field that holds it: `listing`, `` for the input itself.
    pub path: String,
    pub model: &'static str,
    /// Its fields as `(model field, wire name)`: `("ban_id", "banId")`.
    pub fields: &'static [(&'static str, &'static str)],
}

/// Reads the links of a field's type when it can be one, and none otherwise, so that a type
/// Balise cannot read is reported once (`CMP0010`), by the read, not again by the links.
#[doc(hidden)]
pub struct LinkProbe<T>(std::marker::PhantomData<T>);

impl<T> LinkProbe<T> {
    pub fn new() -> LinkProbe<T> {
        LinkProbe(std::marker::PhantomData)
    }
}

impl<T> Default for LinkProbe<T> {
    fn default() -> LinkProbe<T> {
        LinkProbe::new()
    }
}

#[doc(hidden)]
pub trait FieldLinks {
    fn links(&self, prefix: &str, out: &mut Vec<InputLink>);
}

impl<T: InputField> FieldLinks for LinkProbe<T> {
    fn links(&self, prefix: &str, out: &mut Vec<InputLink>) {
        T::links(prefix, out)
    }
}

/// Found after `FieldLinks`, for a type that is not an `InputField`.
#[doc(hidden)]
pub trait NoFieldLinks {
    fn links(&self, prefix: &str, out: &mut Vec<InputLink>);
}

impl<T> NoFieldLinks for &LinkProbe<T> {
    fn links(&self, _: &str, _: &mut Vec<InputLink>) {}
}

/// `listing` and `url` give `listing.url`; the input itself has no prefix.
#[doc(hidden)]
pub fn join_path(prefix: &str, name: &str) -> String {
    match prefix.is_empty() {
        true => name.to_string(),
        false => format!("{prefix}.{name}"),
    }
}

/// Reads the JSON an upstream service answered as `T`: types only, with no rule applied and
/// no unknown field refused, since the service's own contract is not the app's to enforce.
/// The error lists what does not fit, one line.
#[doc(hidden)]
pub fn read_upstream<T: Input>(text: &[u8]) -> Result<T, String> {
    let value = json::parse(text).map_err(|cause| format!("not valid JSON: {cause}"))?;
    let fields = Fields::from_stored(value)
        .map_err(|kind| format!("expected a JSON object, found {kind}"))?;
    T::from_fields(fields).map_err(|errors| {
        let lines: Vec<String> = errors
            .into_iter()
            .map(|e| format!("`{}` {}", e.field, e.message))
            .collect();
        lines.join("; ")
    })
}

/// The fields received, before they are read into an `Input`.
pub struct Fields {
    entries: Vec<(String, Raw)>,
    errors: FieldErrors,
    /// Fields marked `#[input(secret)]`: their values are never repeated in messages.
    secrets: Vec<&'static str>,
    /// Read from a database (`Json<T>`): the types only, not the rules nor unknown fields,
    /// so that a rule made stricter keeps the rows written before readable.
    stored: bool,
}

/// One value received: JSON, text from a query string or a form, or files.
#[doc(hidden)]
pub enum Raw {
    Json(Value),
    /// JSON read from a database: rules do not apply to it.
    Stored(Value),
    Text(String),
    /// The files of one form field; empty when they went to a field that is not a file.
    Files(Vec<File>),
}

impl Fields {
    /// The fields of a JSON object; any other JSON value is described in the error.
    pub fn from_json(value: Value) -> Result<Fields, &'static str> {
        match value {
            Value::Object(entries) => Ok(Fields {
                entries: entries
                    .into_iter()
                    .map(|(name, value)| (name, Raw::Json(value)))
                    .collect(),
                errors: Vec::new(),
                secrets: Vec::new(),
                stored: false,
            }),
            other => Err(other.kind()),
        }
    }

    /// The fields of a JSON object read from a database: their types are checked, not their
    /// rules.
    #[doc(hidden)]
    pub fn from_stored(value: Value) -> Result<Fields, &'static str> {
        let mut fields = Fields::from_json(value)?;
        fields.stored = true;
        fields.entries = fields
            .entries
            .into_iter()
            .map(|(name, raw)| match raw {
                Raw::Json(value) => (name, Raw::Stored(value)),
                raw => (name, raw),
            })
            .collect();
        Ok(fields)
    }

    /// The fields of a query string. A repeated name keeps its first value.
    pub fn from_query(pairs: Vec<(String, String)>) -> Fields {
        let mut entries: Vec<(String, Raw)> = Vec::with_capacity(pairs.len());
        for (name, value) in pairs {
            if !entries.iter().any(|(known, _)| *known == name) {
                entries.push((name, Raw::Text(value)));
            }
        }
        Fields {
            entries,
            errors: Vec::new(),
            secrets: Vec::new(),
            stored: false,
        }
    }

    /// The fields of a multipart body, as `multipart` reads them.
    #[cfg(feature = "runtime")]
    pub(crate) fn from_entries(entries: Vec<(String, Raw)>) -> Fields {
        Fields {
            entries,
            errors: Vec::new(),
            secrets: Vec::new(),
            stored: false,
        }
    }

    /// Reads a `File` field. `None` means it did not pass, and its error is recorded.
    pub fn read_file<T: FileField>(&mut self, name: &str) -> Option<T> {
        let raw = self.take(name);
        match T::read(raw) {
            Ok(value) => Some(value),
            Err(error) => {
                self.errors.extend(error.into_field_errors(name));
                None
            }
        }
    }

    /// Reads a field. `None` means it did not pass, and its error is recorded.
    pub fn read<T: InputField>(&mut self, name: &str) -> Option<T> {
        let raw = self.take(name);
        match T::read(raw) {
            Ok(value) => Some(value),
            Err(error) => {
                let error = self.redact(name, error);
                self.errors.extend(error.into_field_errors(name));
                None
            }
        }
    }

    /// Reads a field with a default: absent or `null` gives `default()`.
    pub fn read_or<T: InputField>(&mut self, name: &str, default: impl FnOnce() -> T) -> Option<T> {
        match self.take(name) {
            raw if is_null(&raw) => Some(default()),
            raw => match T::read(raw) {
                Ok(value) => Some(value),
                Err(error) => {
                    let error = self.redact(name, error);
                    self.errors.extend(error.into_field_errors(name));
                    None
                }
            },
        }
    }

    /// Marks a field `#[input(secret)]`: messages never repeat its value.
    pub fn secret(&mut self, name: &'static str) {
        self.secrets.push(name);
    }

    /// A secret field's value is never repeated: `#[input(secret)]`, or a name that
    /// contains `password`, `token` or `secret`.
    fn redact(&self, name: &str, problem: Problem) -> Problem {
        match problem {
            Problem::WrongType { expected, .. }
                if self.secrets.contains(&name) || crate::log::is_secret(name) =>
            {
                Problem::WrongType {
                    expected,
                    found: crate::log::REDACTED.to_string(),
                }
            }
            other => other,
        }
    }

    /// Records the result of a rule: `Err` holds what the rule requires.
    pub fn check(&mut self, name: &str, result: Result<(), String>) {
        if self.stored {
            return;
        }
        if let Err(rule) = result
            && !self.errors.iter().any(|error| error.field == name)
        {
            self.errors.push(FieldError::rule(name, &rule));
        }
    }

    /// Ends reading: what remains was not declared, and is an error unless the `Input`
    /// accepts unknown fields. `known` lists the declared names, for suggestions.
    pub fn finish(mut self, known: &[&str], allow_unknown: bool) -> FieldErrors {
        if !allow_unknown && !self.stored {
            for (name, _) in std::mem::take(&mut self.entries) {
                self.errors.push(FieldError::unknown(
                    &name,
                    crate::text::closest(&name, known),
                ));
            }
        }
        self.errors
    }

    fn take(&mut self, name: &str) -> Option<Raw> {
        let index = self.entries.iter().position(|(known, _)| known == name)?;
        Some(self.entries.remove(index).1)
    }
}

/// Why one field did not pass.
pub enum Problem {
    Missing,
    /// The received value, as messages show it: `a string`, `` `abc` ``.
    WrongType {
        expected: String,
        found: String,
    },
    /// The errors of the fields of an object it holds, named from it: `city` of the
    /// `address` field is `address.city`.
    Nested(FieldErrors),
    /// A value of the right kind that is not a valid place or area (`VAL0009`).
    Invalid {
        reason: String,
    },
}

impl Problem {
    pub(crate) fn into_field_errors(self, name: &str) -> FieldErrors {
        match self {
            Problem::Missing => vec![FieldError::missing(name)],
            Problem::WrongType { expected, found } => {
                vec![FieldError::wrong_type(name, &expected, &found)]
            }
            Problem::Invalid { reason } => vec![FieldError::invalid(name, &reason)],
            Problem::Nested(errors) => errors
                .into_iter()
                .map(|mut error| {
                    error.field = format!("{name}.{}", error.field);
                    error
                })
                .collect(),
        }
    }

    /// As one line, for a value read from a database: `` `address.city` is missing ``.
    pub fn describe(self, name: &str) -> String {
        let errors: Vec<String> = self
            .into_field_errors(name)
            .into_iter()
            .map(|error| format!("`{}`: {}", error.field, error.message))
            .collect();
        errors.join("; ")
    }
}

/// Absent, or `null`.
fn is_null(raw: &Option<Raw>) -> bool {
    matches!(
        raw,
        None | Some(Raw::Json(Value::Null)) | Some(Raw::Stored(Value::Null))
    )
}

/// A field that holds files: `File`, `Option<File>` or `Vec<File>`, declared with
/// `#[input(max_size = …, types(…))]`.
#[diagnostic::on_unimplemented(
    message = "CMP0017: `{Self}` cannot hold files",
    label = "declared with `max_size` and `types`, so it must hold files",
    note = "fix: Give the field the type `File`, `Option<File>` or `Vec<File>`, or remove `max_size`, `types` and `max_count`.",
    note = "more: balise explain CMP0017"
)]
pub trait FileField: Sized {
    /// The value rules apply to.
    type Inner;
    #[doc(hidden)]
    fn read(raw: Option<Raw>) -> Result<Self, Problem>;
    /// The value to check, when there is one.
    fn inner(&self) -> Option<&Self::Inner>;
}

/// What a field holding files received, when it is not files.
fn not_files(raw: Raw) -> Problem {
    let found = match raw {
        Raw::Json(value) | Raw::Stored(value) => describe(&value),
        Raw::Text(_) => "text".to_string(),
        Raw::Files(_) => "a file".to_string(),
    };
    Problem::WrongType {
        expected: "a file".to_string(),
        found,
    }
}

impl FileField for File {
    type Inner = File;

    fn read(raw: Option<Raw>) -> Result<File, Problem> {
        match raw {
            None => Err(Problem::Missing),
            Some(Raw::Files(files)) => files.into_iter().next().ok_or(Problem::Missing),
            Some(other) => Err(not_files(other)),
        }
    }

    fn inner(&self) -> Option<&File> {
        Some(self)
    }
}

impl FileField for Option<File> {
    type Inner = File;

    fn read(raw: Option<Raw>) -> Result<Option<File>, Problem> {
        match raw {
            None => Ok(None),
            Some(Raw::Files(files)) => Ok(files.into_iter().next()),
            Some(other) => Err(not_files(other)),
        }
    }

    fn inner(&self) -> Option<&File> {
        self.as_ref()
    }
}

impl FileField for Vec<File> {
    type Inner = Vec<File>;

    fn read(raw: Option<Raw>) -> Result<Vec<File>, Problem> {
        match raw {
            None => Err(Problem::Missing),
            Some(Raw::Files(files)) if files.is_empty() => Err(Problem::Missing),
            Some(Raw::Files(files)) => Ok(files),
            Some(other) => Err(not_files(other)),
        }
    }

    fn inner(&self) -> Option<&Vec<File>> {
        Some(self)
    }
}

/// A value an `Input` field can hold: text, numbers, booleans, lists.
pub trait InputValue: Sized {
    /// What the value must be, as messages say it: `a whole number`.
    fn expected() -> String;
    /// Reads a JSON value other than `null`; `None` if it has another type.
    fn from_json(value: Value) -> Option<Self>;
    /// Reads a query string value; `None` if it is not readable as this type.
    fn from_text(text: &str) -> Option<Self>;

    /// Like `from_json`, with what was received when it does not fit: `a string`.
    fn read_json(value: Value) -> Result<Self, String> {
        let found = describe(&value);
        Self::from_json(value).ok_or(found)
    }

    /// Like `read_json`, with the errors of each field of an object it holds; `stored`, read
    /// from a database, where rules do not apply.
    #[doc(hidden)]
    fn read_nested(value: Value, stored: bool) -> Result<Self, Problem> {
        let _ = stored;
        Self::read_json(value).map_err(|found| Problem::WrongType {
            expected: Self::expected(),
            found,
        })
    }

    /// The links of an input this value is, under `prefix`; none for any other value.
    #[doc(hidden)]
    fn links(prefix: &str, out: &mut Vec<InputLink>) {
        let _ = (prefix, out);
    }

    /// The number `min` and `max` compare, for the rules a model declares.
    #[doc(hidden)]
    fn number(&self) -> Option<f64> {
        None
    }

    /// The text `email` and `url` read.
    #[doc(hidden)]
    fn text(&self) -> Option<&str> {
        None
    }

    /// The length `length` measures, with its unit.
    #[doc(hidden)]
    fn measure(&self) -> Option<(usize, &'static str)> {
        None
    }
}

/// Reads a value written as text, such as a date or an enum: a text that does not parse is
/// shown as received, `` `tomorrow` ``, other values by kind.
pub fn read_text<T>(value: Value, parse: impl Fn(&str) -> Option<T>) -> Result<T, String> {
    match value {
        Value::String(text) => parse(&text).ok_or_else(|| format!("`{text}`")),
        other => Err(describe(&other)),
    }
}

/// A received value as messages show it: numbers as written, other values by kind.
pub(crate) fn describe(value: &Value) -> String {
    match value {
        Value::Number(number) => format!("`{}`", number_text(number)),
        other => other.kind().to_string(),
    }
}

/// How a field reads what was received, absent and `null` included: `T` requires a value,
/// `Option<T>` accepts none, `Patch<T>` tells absent from `null`.
#[diagnostic::on_unimplemented(
    message = "CMP0010: `{Self}` cannot be a field of an `Input`",
    label = "Balise cannot read this type",
    note = "fix: Use text, numbers, booleans and lists of them; `Option<T>` and `Patch<T>` in an `Input`; another `Output` in an `Output`. A `File` field declares `max_size` and `types`. A `StoredFile` stays on the server: a route of its own returns it.",
    note = "more: balise explain CMP0010"
)]
pub trait InputField: Sized {
    /// The value rules apply to.
    type Inner;
    #[doc(hidden)]
    fn read(raw: Option<Raw>) -> Result<Self, Problem>;
    /// The value to check, when there is one.
    fn inner(&self) -> Option<&Self::Inner>;
    /// The links of the input this field holds, if it holds one.
    #[doc(hidden)]
    fn links(prefix: &str, out: &mut Vec<InputLink>) {
        let _ = (prefix, out);
    }
}

impl<T: InputValue> InputField for T {
    type Inner = T;

    fn links(prefix: &str, out: &mut Vec<InputLink>) {
        T::links(prefix, out)
    }

    fn read(raw: Option<Raw>) -> Result<T, Problem> {
        match raw {
            raw if is_null(&raw) => Err(Problem::Missing),
            None => Err(Problem::Missing),
            Some(raw) => read_value(raw),
        }
    }

    fn inner(&self) -> Option<&T> {
        Some(self)
    }
}

impl<T: InputValue> InputField for Option<T> {
    type Inner = T;

    fn links(prefix: &str, out: &mut Vec<InputLink>) {
        T::links(prefix, out)
    }

    fn read(raw: Option<Raw>) -> Result<Option<T>, Problem> {
        match raw {
            raw if is_null(&raw) => Ok(None),
            None => Ok(None),
            Some(raw) => read_value(raw).map(Some),
        }
    }

    fn inner(&self) -> Option<&T> {
        self.as_ref()
    }
}

/// A field of a partial update: absent leaves it unchanged, a value sets it. On a nullable
/// field (`Patch<Option<T>>`), `null` sets it to `None`; elsewhere, `null` is an error.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Patch<T> {
    #[default]
    Unchanged,
    Set(T),
}

impl<T: InputField> InputField for Patch<T> {
    type Inner = T::Inner;

    fn links(prefix: &str, out: &mut Vec<InputLink>) {
        T::links(prefix, out)
    }

    fn read(raw: Option<Raw>) -> Result<Patch<T>, Problem> {
        match raw {
            None => Ok(Patch::Unchanged),
            raw if is_null(&raw) => match T::read(raw) {
                Ok(value) => Ok(Patch::Set(value)),
                Err(_) => Err(Problem::WrongType {
                    expected: "a value (this field cannot be cleared)".to_string(),
                    found: "null".to_string(),
                }),
            },
            raw => T::read(raw).map(Patch::Set),
        }
    }

    fn inner(&self) -> Option<&T::Inner> {
        match self {
            Patch::Unchanged => None,
            Patch::Set(value) => value.inner(),
        }
    }
}

/// Sets `field` to the patch's value, when it has one. Used by the `apply_to` that
/// `#[derive(Input)]` writes for an input with `#[input(model = …)]`.
#[doc(hidden)]
pub fn apply_patch<T: Clone + Into<F>, F>(patch: &Patch<T>, field: &mut F) {
    if let Patch::Set(value) = patch {
        *field = value.clone().into();
    }
}

fn read_value<T: InputValue>(raw: Raw) -> Result<T, Problem> {
    match raw {
        Raw::Json(value) => T::read_nested(value, false),
        Raw::Stored(value) => T::read_nested(value, true),
        Raw::Text(text) => T::from_text(&text).ok_or_else(|| Problem::WrongType {
            expected: T::expected(),
            found: format!("`{text}`"),
        }),
        Raw::Files(_) => Err(Problem::WrongType {
            expected: T::expected(),
            found: "a file".to_string(),
        }),
    }
}

fn number_text(number: &Number) -> String {
    match number {
        Number::Integer(n) => n.to_string(),
        Number::Unsigned(n) => n.to_string(),
        Number::Float(n) => n.to_string(),
    }
}

impl InputValue for String {
    fn expected() -> String {
        "text".to_string()
    }

    fn from_json(value: Value) -> Option<String> {
        match value {
            Value::String(text) => Some(text),
            _ => None,
        }
    }

    fn from_text(text: &str) -> Option<String> {
        Some(text.to_string())
    }

    fn text(&self) -> Option<&str> {
        Some(self)
    }

    fn measure(&self) -> Option<(usize, &'static str)> {
        Some(rules::Measured::measure(self))
    }
}

impl InputValue for bool {
    fn expected() -> String {
        "`true` or `false`".to_string()
    }

    fn from_json(value: Value) -> Option<bool> {
        match value {
            Value::Bool(b) => Some(b),
            _ => None,
        }
    }

    fn from_text(text: &str) -> Option<bool> {
        text.parse().ok()
    }
}

macro_rules! integer_value {
    ($($t:ty => $expected:literal),* $(,)?) => {$(
        impl InputValue for $t {
            fn expected() -> String {
                $expected.to_string()
            }

            fn from_json(value: Value) -> Option<$t> {
                match value {
                    Value::Number(Number::Integer(n)) => n.try_into().ok(),
                    Value::Number(Number::Unsigned(n)) => n.try_into().ok(),
                    _ => None,
                }
            }

            fn from_text(text: &str) -> Option<$t> {
                text.parse().ok()
            }

            fn number(&self) -> Option<f64> {
                Some(*self as f64)
            }
        }
    )*};
}

integer_value! {
    i8 => "a whole number from -128 to 127",
    i16 => "a whole number from -32768 to 32767",
    i32 => "a whole number",
    i64 => "a whole number",
    u8 => "a whole number from 0 to 255",
    u16 => "a whole number from 0 to 65535",
    u32 => "a whole number, 0 or more",
    u64 => "a whole number, 0 or more",
    isize => "a whole number",
    usize => "a whole number, 0 or more",
}

impl InputValue for f64 {
    fn expected() -> String {
        "a number".to_string()
    }

    fn from_json(value: Value) -> Option<f64> {
        match value {
            Value::Number(Number::Integer(n)) => Some(n as f64),
            Value::Number(Number::Unsigned(n)) => Some(n as f64),
            Value::Number(Number::Float(n)) => Some(n),
            _ => None,
        }
    }

    fn from_text(text: &str) -> Option<f64> {
        text.parse().ok().filter(|n: &f64| n.is_finite())
    }

    fn number(&self) -> Option<f64> {
        Some(*self)
    }
}

impl<T: InputValue> InputValue for Vec<T> {
    fn expected() -> String {
        format!("a list where each item is {}", T::expected())
    }

    fn from_json(value: Value) -> Option<Vec<T>> {
        Self::read_json(value).ok()
    }

    /// One wrong item makes the whole list wrong; the message names it, counting from 1.
    fn read_json(value: Value) -> Result<Vec<T>, String> {
        let Value::Array(items) = value else {
            return Err(describe(&value));
        };
        items
            .into_iter()
            .enumerate()
            .map(|(i, item)| {
                T::read_json(item)
                    .map_err(|found| format!("a list where item {} is {found}", i + 1))
            })
            .collect()
    }

    /// Each item read as an object, its errors named by its index from 0: `lines.0.sku`.
    fn read_nested(value: Value, stored: bool) -> Result<Vec<T>, Problem> {
        let Value::Array(items) = value else {
            return Err(Problem::WrongType {
                expected: Self::expected(),
                found: describe(&value),
            });
        };
        let mut read = Vec::with_capacity(items.len());
        let mut errors = Vec::new();
        for (i, item) in items.into_iter().enumerate() {
            match T::read_nested(item, stored) {
                Ok(item) => read.push(item),
                Err(Problem::Nested(nested)) => {
                    errors.extend(Problem::Nested(nested).into_field_errors(&i.to_string()))
                }
                Err(invalid @ Problem::Invalid { .. }) => {
                    errors.extend(invalid.into_field_errors(&i.to_string()))
                }
                Err(Problem::WrongType { found, .. }) => {
                    return Err(Problem::WrongType {
                        expected: Self::expected(),
                        found: format!("a list where item {} is {found}", i + 1),
                    });
                }
                Err(Problem::Missing) => {
                    return Err(Problem::WrongType {
                        expected: Self::expected(),
                        found: format!("a list where item {} is null", i + 1),
                    });
                }
            }
        }
        match errors.is_empty() {
            true => Ok(read),
            false => Err(Problem::Nested(errors)),
        }
    }

    /// `?tag=a,b`: comma-separated items.
    fn from_text(text: &str) -> Option<Vec<T>> {
        if text.is_empty() {
            return Some(Vec::new());
        }
        text.split(',').map(T::from_text).collect()
    }

    fn measure(&self) -> Option<(usize, &'static str)> {
        Some(rules::Measured::measure(self))
    }
}

/// A rule of a field, as data: what a model declares on its field, which an input linked to
/// it with `#[input(model = …)]` applies to its field of the same name.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Rule {
    Min {
        value: f64,
        shown: &'static str,
    },
    Max {
        value: f64,
        shown: &'static str,
    },
    Length {
        min: Option<usize>,
        max: Option<usize>,
    },
    Email,
    Url,
    /// A text that matches one of `values` is refused with `message`, which continues the
    /// field's name: `must be a work address`.
    Refuse {
        by: Match,
        values: &'static [&'static str],
        message: &'static str,
    },
}

/// How a `refuse` rule compares a text with its values: ASCII case-insensitive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Match {
    Equals,
    StartsWith,
    EndsWith,
    Contains,
}

impl Match {
    /// As the attribute writes it, and as `rules.ts` names it.
    pub fn name(&self) -> &'static str {
        match self {
            Match::Equals => "equals",
            Match::StartsWith => "starts_with",
            Match::EndsWith => "ends_with",
            Match::Contains => "contains",
        }
    }

    pub fn from_name(name: &str) -> Option<Match> {
        [
            Match::Equals,
            Match::StartsWith,
            Match::EndsWith,
            Match::Contains,
        ]
        .into_iter()
        .find(|by| by.name() == name)
    }

    /// Whether `text` matches one of `values`, ignoring ASCII case.
    pub fn matches(&self, text: &str, values: &[&str]) -> bool {
        let text = text.to_ascii_lowercase();
        values.iter().any(|value| {
            let value = value.to_ascii_lowercase();
            match self {
                Match::Equals => text == value,
                Match::StartsWith => text.starts_with(&value),
                Match::EndsWith => text.ends_with(&value),
                Match::Contains => text.contains(&value),
            }
        })
    }
}

impl Rule {
    /// Checks `value`, read by the rule's kind; a value the rule does not read passes.
    pub fn check<T: InputValue>(&self, value: &T) -> Result<(), String> {
        match self {
            Rule::Min { value: min, shown } => match value.number() {
                Some(n) if n < *min => Err(format!("must be at least {shown}")),
                _ => Ok(()),
            },
            Rule::Max { value: max, shown } => match value.number() {
                Some(n) if n > *max => Err(format!("must be at most {shown}")),
                _ => Ok(()),
            },
            Rule::Length { min, max } => match value.measure() {
                Some((length, unit)) => rules::fits(length, unit, *min, *max),
                None => Ok(()),
            },
            Rule::Email => value.text().map_or(Ok(()), rules::email_text),
            Rule::Url => value.text().map_or(Ok(()), rules::url_text),
            Rule::Refuse {
                by,
                values,
                message,
            } => match value.text() {
                Some(text) if by.matches(text, values) => Err((*message).to_string()),
                _ => Ok(()),
            },
        }
    }

    /// As the attribute declares it: `min = 1`, `length(max = 500)`, `email`.
    pub fn declared(&self) -> String {
        match self {
            Rule::Min { shown, .. } => format!("min = {shown}"),
            Rule::Max { shown, .. } => format!("max = {shown}"),
            Rule::Length { min, max } => {
                let bounds: Vec<String> = [("min", min), ("max", max)]
                    .iter()
                    .filter_map(|(name, bound)| bound.map(|b| format!("{name} = {b}")))
                    .collect();
                format!("length({})", bounds.join(", "))
            }
            Rule::Email => "email".to_string(),
            Rule::Url => "url".to_string(),
            Rule::Refuse {
                by,
                values,
                message,
            } => {
                let values: Vec<String> = values.iter().map(|v| format!("{v:?}")).collect();
                format!(
                    "refuse({}({}), message = {message:?})",
                    by.name(),
                    values.join(", ")
                )
            }
        }
    }

    /// Whether this rule, an input's, lets through a value that `other`, its model's of the
    /// same kind, refuses.
    pub fn looser_than(&self, other: &Rule) -> bool {
        let lower =
            |a: Option<usize>, b: Option<usize>| matches!((a, b), (Some(a), Some(b)) if a < b);
        match (self, other) {
            (Rule::Min { value: a, .. }, Rule::Min { value: b, .. }) => a < b,
            (Rule::Max { value: a, .. }, Rule::Max { value: b, .. }) => a > b,
            (Rule::Length { min: a, max: c }, Rule::Length { min: b, max: d }) => {
                lower(*a, *b) || lower(*d, *c)
            }
            _ => false,
        }
    }
}

/// The rules of one field.
#[derive(Debug)]
pub struct FieldRules {
    pub field: &'static str,
    pub rules: &'static [Rule],
}

/// The rules `model` declares on the field `name`: those an input linked to it inherits.
pub fn inherited(model: &'static [FieldRules], name: &str) -> &'static [Rule] {
    model
        .iter()
        .find(|field| field.field == name)
        .map_or(&[], |field| field.rules)
}

/// A model's rules, which `#[derive(Model)]` declares and inputs linked to it read.
#[diagnostic::on_unimplemented(
    message = "CMP0036: `{Self}` is not a model, and an input links to a model",
    label = "not a model",
    note = "fix: Name a struct that derives `Model` in `#[input(model = …)]`, or remove the attribute: an input without a model declares its own rules.",
    note = "more: balise explain CMP0036"
)]
pub trait ModelRules {
    const RULES: &'static [FieldRules];
    /// The fields of a unique key, `#[field(unique)]` or `#[unique(…)]`: an input linked to
    /// the model numbers their fake values.
    const UNIQUE: &'static [&'static str];
}

/// The validation rules, called by the code the derive generates. Each returns what the
/// value must satisfy when it does not.
pub mod rules {
    use super::*;

    /// A type `min` and `max` apply to.
    #[diagnostic::on_unimplemented(
        message = "CMP0009: `min` and `max` do not apply to `{Self}`",
        label = "not a number",
        note = "fix: Use `min` and `max` on numbers, and `length(min = …, max = …)` on text and lists.",
        note = "more: balise explain CMP0009"
    )]
    pub trait Numeric: PartialOrd + Display {}

    impl Numeric for i8 {}
    impl Numeric for i16 {}
    impl Numeric for i32 {}
    impl Numeric for i64 {}
    impl Numeric for u8 {}
    impl Numeric for u16 {}
    impl Numeric for u32 {}
    impl Numeric for u64 {}
    impl Numeric for isize {}
    impl Numeric for usize {}
    impl Numeric for f64 {}

    /// A type `length` applies to.
    #[diagnostic::on_unimplemented(
        message = "CMP0009: `length` does not apply to `{Self}`",
        label = "not text or a list",
        note = "fix: Use `length` on `String` and `Vec` fields, and `min` / `max` on numbers.",
        note = "more: balise explain CMP0009"
    )]
    pub trait Measured {
        /// Characters for text, items for a list.
        fn measure(&self) -> (usize, &'static str);
    }

    impl Measured for String {
        fn measure(&self) -> (usize, &'static str) {
            (self.chars().count(), "characters")
        }
    }

    impl<T> Measured for Vec<T> {
        fn measure(&self) -> (usize, &'static str) {
            (self.len(), "items")
        }
    }

    /// A type `email`, `url`, `one_of` and `refuse` apply to.
    #[diagnostic::on_unimplemented(
        message = "CMP0009: `email`, `url`, `one_of` and `refuse` do not apply to `{Self}`",
        label = "not text",
        note = "fix: Use these rules on `String` fields; for a fixed set of values, an enum is clearer.",
        note = "more: balise explain CMP0009"
    )]
    pub trait Text {
        fn text(&self) -> &str;
    }

    impl Text for String {
        fn text(&self) -> &str {
            self
        }
    }

    pub fn min<T: Numeric>(value: &T, min: T) -> Result<(), String> {
        if *value >= min {
            Ok(())
        } else {
            Err(format!("must be at least {min}"))
        }
    }

    pub fn max<T: Numeric>(value: &T, max: T) -> Result<(), String> {
        if *value <= max {
            Ok(())
        } else {
            Err(format!("must be at most {max}"))
        }
    }

    pub fn length<T: Measured>(
        value: &T,
        min: Option<usize>,
        max: Option<usize>,
    ) -> Result<(), String> {
        let (length, unit) = value.measure();
        fits(length, unit, min, max)
    }

    pub(crate) fn fits(
        length: usize,
        unit: &str,
        min: Option<usize>,
        max: Option<usize>,
    ) -> Result<(), String> {
        let fits = min.is_none_or(|min| length >= min) && max.is_none_or(|max| length <= max);
        if fits {
            return Ok(());
        }
        Err(match (min, max) {
            (Some(min), Some(max)) => format!("must have from {min} to {max} {unit}"),
            (Some(min), None) => format!("must have at least {min} {unit}"),
            (None, Some(max)) => format!("must have at most {max} {unit}"),
            (None, None) => unreachable!("a length without bounds always fits"),
        })
    }

    /// One `@` with text on both sides, and a dot in the domain. Whether the address exists
    /// is only known by sending to it.
    pub fn email<T: Text>(value: &T) -> Result<(), String> {
        email_text(value.text())
    }

    pub(crate) fn email_text(text: &str) -> Result<(), String> {
        let valid = match text.split_once('@') {
            Some((local, domain)) => {
                !local.is_empty()
                    && !domain.contains('@')
                    && domain.contains('.')
                    && !domain.starts_with('.')
                    && !domain.ends_with('.')
                    && !text.contains(char::is_whitespace)
            }
            None => false,
        };
        if valid {
            Ok(())
        } else {
            Err("must be an email address".to_string())
        }
    }

    /// An `http` or `https` URL with a host.
    pub fn url<T: Text>(value: &T) -> Result<(), String> {
        url_text(value.text())
    }

    pub(crate) fn url_text(text: &str) -> Result<(), String> {
        let rest = text
            .strip_prefix("https://")
            .or_else(|| text.strip_prefix("http://"));
        let valid = rest.is_some_and(|rest| {
            let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
            !host.is_empty() && !text.contains(char::is_whitespace)
        });
        if valid {
            Ok(())
        } else {
            Err("must be an http or https URL".to_string())
        }
    }

    /// The rules `model` declares on the field `name`, which an input with
    /// `#[input(model = …)]` inherits: what the first refused requires.
    pub fn inherited<T: InputValue>(
        value: &T,
        name: &str,
        model: &[FieldRules],
    ) -> Result<(), String> {
        match model.iter().find(|field| field.field == name) {
            Some(field) => field.rules.iter().try_for_each(|rule| rule.check(value)),
            None => Ok(()),
        }
    }

    /// `refuse(ends_with("@gmail.com"), message = "must be a work address")`: a text that
    /// matches one of the values, whatever its case.
    pub fn refuse<T: Text>(
        value: &T,
        by: Match,
        values: &[&str],
        message: &str,
    ) -> Result<(), String> {
        match by.matches(value.text(), values) {
            true => Err(message.to_string()),
            false => Ok(()),
        }
    }

    pub fn one_of<T: Text>(value: &T, allowed: &[&str]) -> Result<(), String> {
        if allowed.contains(&value.text()) {
            Ok(())
        } else {
            let list: Vec<String> = allowed.iter().map(|a| format!("`{a}`")).collect();
            Err(format!("must be one of {}", list.join(", ")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::rules::*;
    use super::*;

    fn json(text: &str) -> Fields {
        Fields::from_json(crate::json::parse(text.as_bytes()).unwrap()).unwrap()
    }

    #[test]
    fn required_optional_and_patch_fields_read_absent_and_null_differently() {
        let mut fields = json(r#"{"a": null, "b": null, "c": null}"#);
        assert_eq!(fields.read::<u32>("a"), None);
        assert_eq!(fields.read::<Option<u32>>("b"), Some(None));
        assert_eq!(
            fields.read::<Patch<Option<u32>>>("c"),
            Some(Patch::Set(None))
        );
        assert_eq!(fields.read::<Patch<u32>>("d"), Some(Patch::Unchanged));
        let errors = fields.finish(&[], false);
        assert_eq!(errors, [FieldError::missing("a")]);
    }

    #[test]
    fn null_on_a_patch_that_cannot_be_cleared_is_a_wrong_type() {
        let mut fields = json(r#"{"quantity": null}"#);
        assert_eq!(fields.read::<Patch<u32>>("quantity"), None);
        assert_eq!(fields.finish(&[], false)[0].code.code(), "VAL0005");
    }

    #[test]
    fn wrong_types_name_what_was_expected_and_received() {
        let mut fields = json(r#"{"a": "2", "b": 300, "c": [1, "x"]}"#);
        fields.read::<u32>("a");
        fields.read::<u8>("b");
        fields.read::<Vec<u32>>("c");
        let messages: Vec<String> = fields
            .finish(&[], false)
            .into_iter()
            .map(|e| e.message)
            .collect();
        assert_eq!(
            messages,
            [
                "must be a whole number, 0 or more, not a string",
                "must be a whole number from 0 to 255, not `300`",
                "must be a list where each item is a whole number, 0 or more, not a list where item 2 is a string",
            ]
        );
    }

    #[test]
    fn secret_values_are_never_repeated() {
        let pairs = vec![
            ("reset_token".to_string(), "abc".to_string()),
            ("pin".to_string(), "x1".to_string()),
        ];
        let mut fields = Fields::from_query(pairs);
        fields.secret("pin");
        fields.read::<u32>("reset_token");
        fields.read::<u32>("pin");
        let messages: Vec<String> = fields
            .finish(&[], false)
            .into_iter()
            .map(|e| e.message)
            .collect();
        assert_eq!(
            messages,
            [
                "must be a whole number, 0 or more, not ***",
                "must be a whole number, 0 or more, not ***"
            ]
        );
    }

    #[test]
    fn query_values_are_read_from_text() {
        let pairs = vec![
            ("page".to_string(), "2".to_string()),
            ("tags".to_string(), "a,b".to_string()),
            ("page".to_string(), "3".to_string()),
        ];
        let mut fields = Fields::from_query(pairs);
        assert_eq!(fields.read::<u32>("page"), Some(2));
        assert_eq!(
            fields.read::<Vec<String>>("tags"),
            Some(vec!["a".into(), "b".into()])
        );
        assert_eq!(fields.read_or::<bool>("archived", || false), Some(false));
        assert!(fields.finish(&[], false).is_empty());
    }

    #[test]
    fn unknown_fields_are_rejected_with_the_closest_name() {
        let fields = json(r#"{"quantiy": 2, "zzz": 1}"#);
        let errors = fields.finish(&["quantity", "note"], false);
        let messages: Vec<(&str, &str)> = errors
            .iter()
            .map(|e| (e.field.as_str(), e.message.as_str()))
            .collect();
        assert_eq!(
            messages,
            [
                (
                    "quantiy",
                    "is not a field of this input; did you mean `quantity`?"
                ),
                ("zzz", "is not a field of this input"),
            ]
        );
        assert!(json(r#"{"zzz": 1}"#).finish(&[], true).is_empty());
    }

    #[test]
    fn rules_say_what_the_value_must_satisfy() {
        assert_eq!(min(&0u32, 1), Err("must be at least 1".into()));
        assert_eq!(max(&5u32, 10), Ok(()));
        assert_eq!(
            length(&"short".to_string(), Some(12), Some(128)),
            Err("must have from 12 to 128 characters".into())
        );
        assert_eq!(length(&vec![1], None, Some(1)), Ok(()));
        assert_eq!(email(&"a@b.co".to_string()), Ok(()));
        for bad in ["a@b", "@b.co", "a@@b.co", "a b@c.co", "a@.co"] {
            assert!(email(&bad.to_string()).is_err(), "{bad}");
        }
        assert_eq!(url(&"https://balise.rs/docs".to_string()), Ok(()));
        assert!(url(&"ftp://x".to_string()).is_err());
        assert_eq!(
            one_of(&"red".to_string(), &["green", "blue"]),
            Err("must be one of `green`, `blue`".into())
        );
    }

    #[test]
    fn a_rule_is_reported_once_per_field_after_its_type() {
        let mut fields = json(r#"{"quantity": 0}"#);
        let quantity = fields.read::<u32>("quantity");
        if let Some(value) = quantity.as_ref().and_then(InputField::inner) {
            fields.check("quantity", min(value, 1));
            fields.check("quantity", max(value, 100));
        }
        let errors = fields.finish(&["quantity"], false);
        assert_eq!(errors, [FieldError::rule("quantity", "must be at least 1")]);
    }
}
