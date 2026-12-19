//! Data loaded in bulk for a page, then taken row by row: `.index_by(key)` keeps one value per
//! key, `.group_by(key)` all of them. For what has no relation; a relation loads with `.with()`.
//! `take` removes the value and takes `&mut self`: bind the result with `let mut`.
//!
//! ```ignore
//! let users = User::query().page(db, page).await?;
//! let mut orders = Order::all_owners("the orders of a page of users")
//!     .query()
//!     .filter(|o| o.user.is_in(users.ids()))
//!     .unbounded("at most the orders of one page of users")
//!     .all(db)
//!     .await?
//!     .group_by(|o| o.user.id());
//! Ok(users.map(|user| UserView::new(orders.take(user.id), user)))
//! ```

use std::collections::HashMap;
use std::hash::Hash;

/// Indexes a list by a key: `.index_by(|s| s.user_id)`, `.group_by(|o| o.user.id())`. For
/// every `Vec`, written by no one: `use balise::prelude::*` brings it.
pub trait IndexBy<T> {
    /// One value per key, the first in the list's order: `take(key)` gives it once. `take` needs
    /// `&mut`: `let mut users = list.index_by(…);`.
    #[doc(alias("key_by", "to_map", "hashmap", "by_id", "lookup"))]
    fn index_by<K: Hash + Eq>(self, key: impl FnMut(&T) -> K) -> Indexed<K, T>;

    /// Every value of each key, in the list's order: `take(key)` gives them, an empty list
    /// for a key without any. `take` needs `&mut`: `let mut groups = list.group_by(…);`.
    #[doc(alias("group", "partition", "bucket", "chunk_by", "multimap"))]
    fn group_by<K: Hash + Eq>(self, key: impl FnMut(&T) -> K) -> Grouped<K, T>;
}

impl<T> IndexBy<T> for Vec<T> {
    fn index_by<K: Hash + Eq>(self, mut key: impl FnMut(&T) -> K) -> Indexed<K, T> {
        let mut values = HashMap::with_capacity(self.len());
        for value in self {
            values.entry(key(&value)).or_insert(value);
        }
        Indexed { values }
    }

    fn group_by<K: Hash + Eq>(self, mut key: impl FnMut(&T) -> K) -> Grouped<K, T> {
        let mut groups: HashMap<K, Vec<T>> = HashMap::new();
        for value in self {
            groups.entry(key(&value)).or_default().push(value);
        }
        Grouped { groups }
    }
}

/// Values by key, one each: what `.index_by(key)` gives.
#[derive(Debug, Clone)]
pub struct Indexed<K, T> {
    values: HashMap<K, T>,
}

impl<K: Hash + Eq, T> Indexed<K, T> {
    /// The value of `key`, taken out: `None` when there is none, or once taken. Takes `&mut self`:
    /// the indexed value must be `let mut`.
    pub fn take(&mut self, key: K) -> Option<T> {
        self.values.remove(&key)
    }
}

/// Values by key, several each: what `.group_by(key)` gives.
#[derive(Debug, Clone)]
pub struct Grouped<K, T> {
    groups: HashMap<K, Vec<T>>,
}

impl<K: Hash + Eq, T> Grouped<K, T> {
    /// The values of `key`, taken out, in the list's order: empty when there are none, or
    /// once taken. Takes `&mut self`: the grouped value must be `let mut`.
    pub fn take(&mut self, key: K) -> Vec<T> {
        self.groups.remove(&key).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_taken_by_key() {
        let mut first = vec![(1, "a"), (2, "b"), (1, "c")].index_by(|(k, _)| *k);
        assert_eq!(first.take(1), Some((1, "a")));
        assert_eq!(first.take(1), None);
        assert_eq!(first.take(3), None);
        let mut groups = vec![(1, "a"), (2, "b"), (1, "c")].group_by(|(k, _)| *k);
        assert_eq!(groups.take(1), [(1, "a"), (1, "c")]);
        assert!(groups.take(1).is_empty());
        assert_eq!(groups.take(2), [(2, "b")]);
    }
}
