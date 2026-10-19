//! `Owner`: whose rows a query on an owned model reads.

use crate::id::Id;
use crate::model::Model;

/// The owner of rows, for `.owned_by(owner)` on a model declared `owned_by` or
/// `owned_through`. Never built from an id a client sent: `Owner::trusted` says why the id is
/// the current user's. The `auth` module will give it from `CurrentUser`.
#[doc(alias("current_user", "tenant", "scope"))]
pub struct Owner<T> {
    id: Id<T>,
}

impl<T: Model> Owner<T> {
    /// An owner from an id the app trusts, with why: `Owner::trusted(user_id, "the session's user")`.
    pub fn trusted(id: Id<T>, reason: &'static str) -> Owner<T> {
        let _ = reason;
        Owner { id }
    }

    /// Its id.
    pub fn id(&self) -> Id<T> {
        self.id
    }
}

impl<T> Clone for Owner<T> {
    fn clone(&self) -> Owner<T> {
        *self
    }
}

impl<T> Copy for Owner<T> {}
