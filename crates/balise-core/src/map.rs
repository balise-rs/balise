//! `Map<T>`: an object whose keys are not known in advance, such as the rates of a service
//! keyed by currency, `{"USD": 1.08, "GBP": 0.85}`.

use std::collections::BTreeMap;

use crate::extract::Params;
use crate::input::{InputValue, Problem};
use crate::json::Value;
use crate::output::OutputValue;

/// An object of any keys, every value of type `T`: a field of an `Input` or an `Output`,
/// read from and written as a JSON object. Keys are text, in alphabetical order.
///
/// ```
/// # use balise_core::map::Map;
/// let mut rates = Map::new();
/// rates.insert("USD".to_string(), 1.08);
/// assert_eq!(rates.get("USD"), Some(&1.08));
/// ```
#[doc(alias(
    "dictionary",
    "hashmap",
    "btreemap",
    "dynamic_keys",
    "object",
    "record"
))]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Map<T>(BTreeMap<String, T>);

impl<T> Map<T> {
    /// An empty map.
    pub fn new() -> Map<T> {
        Map(BTreeMap::new())
    }

    /// The value of `key`, if there is one.
    pub fn get(&self, key: &str) -> Option<&T> {
        self.0.get(key)
    }

    /// Whether `key` has a value.
    pub fn contains_key(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    /// Sets the value of `key`, and gives the one it replaces.
    pub fn insert(&mut self, key: String, value: T) -> Option<T> {
        self.0.insert(key, value)
    }

    /// The keys and values, by key.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &T)> {
        self.0.iter()
    }

    /// The keys, in alphabetical order.
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.0.keys()
    }

    /// The values, in the order of their keys.
    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.0.values()
    }

    /// How many keys it has.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether it has no key.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<T> FromIterator<(String, T)> for Map<T> {
    fn from_iter<I: IntoIterator<Item = (String, T)>>(items: I) -> Map<T> {
        Map(items.into_iter().collect())
    }
}

impl<T> IntoIterator for Map<T> {
    type Item = (String, T);
    type IntoIter = std::collections::btree_map::IntoIter<String, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'a, T> IntoIterator for &'a Map<T> {
    type Item = (&'a String, &'a T);
    type IntoIter = std::collections::btree_map::Iter<'a, String, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<T: InputValue> InputValue for Map<T> {
    fn kind() -> &'static str {
        "object"
    }

    fn expected() -> String {
        format!("an object where each value is {}", T::expected())
    }

    fn from_json(value: Value) -> Option<Map<T>> {
        Self::read_json(value).ok()
    }

    /// One wrong value makes the whole object wrong; the message names its key.
    fn read_json(value: Value) -> Result<Map<T>, String> {
        let Value::Object(entries) = value else {
            return Err(value.kind().to_string());
        };
        entries
            .into_iter()
            .map(|(key, item)| match T::read_json(item) {
                Ok(item) => Ok((key, item)),
                Err(found) => Err(format!("an object where `{key}` is {found}")),
            })
            .collect()
    }

    /// Each value read as an object, its errors named by its key: `rates.USD.value`.
    fn read_nested(value: Value, stored: bool) -> Result<Map<T>, Problem> {
        let Value::Object(entries) = value else {
            return Err(Problem::wrong_type(
                Self::expected(),
                value.kind().to_string(),
                "object",
                value.token(),
            ));
        };
        let mut read = Vec::with_capacity(entries.len());
        let mut errors = Vec::new();
        for (key, item) in entries {
            match T::read_nested(item, stored) {
                Ok(item) => read.push((key, item)),
                Err(Problem::Nested(nested)) => {
                    errors.extend(Problem::Nested(nested).into_field_errors(&key))
                }
                Err(Problem::WrongType { found, params, .. }) => {
                    return Err(Problem::WrongType {
                        expected: Self::expected(),
                        found: format!("an object where `{key}` is {found}"),
                        params: params.text("key", key),
                    });
                }
                Err(invalid @ Problem::Invalid { .. }) => {
                    errors.extend(invalid.into_field_errors(&key))
                }
                Err(Problem::Missing) => {
                    return Err(Problem::WrongType {
                        expected: Self::expected(),
                        found: format!("an object where `{key}` is null"),
                        params: Params::new()
                            .text("expected", T::kind())
                            .text("found", "null")
                            .text("key", key),
                    });
                }
            }
        }
        match errors.is_empty() {
            true => Ok(read.into_iter().collect()),
            false => Err(Problem::Nested(errors)),
        }
    }

    fn from_text(_: &str) -> Option<Map<T>> {
        None
    }
}

impl<T: OutputValue> OutputValue for Map<T> {
    fn write_json(&self, out: &mut String) {
        out.push('{');
        for (i, (key, item)) in self.0.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            crate::json::write_string(out, key);
            out.push(':');
            item.write_json(out);
        }
        out.push('}');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;

    fn read<T: InputValue>(text: &str) -> Result<Map<T>, String> {
        Map::<T>::read_json(json::parse(text.as_bytes()).unwrap())
    }

    #[test]
    fn an_object_of_any_keys_is_read_and_written_in_key_order() {
        let rates = read::<f64>(r#"{"USD": 1.08, "GBP": 1}"#).unwrap();
        assert_eq!(rates.get("USD"), Some(&1.08));
        assert_eq!(rates.keys().collect::<Vec<_>>(), ["GBP", "USD"]);
        let mut out = String::new();
        rates.write_json(&mut out);
        assert_eq!(out, r#"{"GBP":1,"USD":1.08}"#);
    }

    #[test]
    fn a_wrong_value_names_its_key() {
        assert_eq!(
            read::<f64>(r#"{"USD": "x"}"#).unwrap_err(),
            "an object where `USD` is a string"
        );
        assert_eq!(read::<f64>("[1]").unwrap_err(), "a list");
    }
}
