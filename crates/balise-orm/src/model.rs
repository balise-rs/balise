//! Models: structs that derive `Model`, one table each. The derive implements [`Model`] and
//! registers what the schema needs: each field, its column and its shape.

use std::fmt;

use balise_core::input::Rule;
use balise_core::shape::{Shape, Shaped, Stored};

use crate::id::Id;
use crate::query::Condition;

/// A struct that derives `Model`. Written by the derive, never by hand.
pub trait Model: Sized + Send + 'static {
    /// Its table: `orders`.
    const TABLE: &'static str;
    /// The prefix of its ids: `order`.
    const PREFIX: &'static str;
    /// Its name in messages: `order line`.
    const NAME: &'static str;
    /// Its struct's name: `OrderLine`.
    const RUST_NAME: &'static str;
    /// What a path parameter holding its id must be: ``order id (`order_…`)``.
    const ID_EXPECTED: &'static str;
    /// Its columns in declaration order, the id first.
    const COLUMNS: &'static [&'static str];
    /// Where `updated_at` is among its columns, which a write sets.
    const UPDATED_AT: Option<usize>;
    /// The columns the closures of a query receive: `|o| o.quantity.gt(3)`.
    type Columns;
    fn columns() -> Self::Columns;
    /// Reads a row: one value per column, in order.
    fn from_row(values: Vec<Stored>) -> Result<Self, String>;
    /// Its values, one per column, in order.
    fn to_row(&self) -> Vec<Stored>;
}

/// The value of a model's field, for `from_row`. Used by `#[derive(Model)]`.
#[doc(hidden)]
pub fn field<T>(
    values: &mut std::vec::IntoIter<Stored>,
    name: &str,
    load: fn(Stored) -> Result<T, String>,
) -> Result<T, String> {
    let value = values
        .next()
        .ok_or_else(|| format!("no value for `{name}`"))?;
    load(value).map_err(|reason| format!("`{name}` is {reason}"))
}

/// A field that refers to a row of another model: `shop: BelongsTo<Shop>`, stored in the
/// column `shop_id` with a foreign key to `shops`. With the `orm` module.
#[doc(alias("foreign_key", "references", "relation", "belongs_to", "many_to_one"))]
pub struct BelongsTo<T>(Id<T>);

impl<T: Model> BelongsTo<T> {
    /// The id of the row it refers to.
    pub fn id(&self) -> Id<T> {
        self.0
    }
}

impl<T> From<Id<T>> for BelongsTo<T> {
    fn from(id: Id<T>) -> BelongsTo<T> {
        BelongsTo(id)
    }
}

impl<T> Clone for BelongsTo<T> {
    fn clone(&self) -> BelongsTo<T> {
        *self
    }
}

impl<T> Copy for BelongsTo<T> {}

impl<T> PartialEq for BelongsTo<T> {
    fn eq(&self, other: &BelongsTo<T>) -> bool {
        self.0 == other.0
    }
}

impl<T> Eq for BelongsTo<T> {}

impl<T: Model> fmt::Debug for BelongsTo<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

impl<T: Model> Shaped for BelongsTo<T> {
    fn shape() -> Shape {
        Shape::Reference {
            table: T::TABLE,
            prefix: T::PREFIX,
        }
    }
    fn store(&self) -> Stored {
        self.0.store()
    }
    fn load(value: Stored) -> Result<BelongsTo<T>, String> {
        Id::load(value).map(BelongsTo)
    }
}

/// Who a model's rows belong to: every query on an owned model will choose its scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ownership {
    /// Everyone's: `#[model(public)]`, or a model without an owner.
    Public,
    /// `#[model(owned_by = User)]`: the rows of one owner, through the field to it.
    OwnedBy {
        owner: &'static str,
        field: &'static str,
    },
    /// `#[model(owned_through = order)]`: the owner of the row this field refers to.
    OwnedThrough { field: &'static str },
}

/// A model whose rows have an owner: `owned_by` or `owned_through`.
#[diagnostic::on_unimplemented(
    message = "CMP0029: `{Self}` has no owner, so a model cannot be owned through it",
    label = "not owned",
    note = "fix: `owned_through` names a field to a model that declares `owned_by` or `owned_through`; otherwise, declare `owned_by = User` with a `BelongsTo<User>` field.",
    note = "more: balise explain CMP0029"
)]
pub trait Owned: Model {
    /// The model of its owners: `User`.
    type Owner: Model;
    /// The rows of the owner whose id is `owner`.
    fn owner_filter(owner: Stored) -> Condition;
}

/// Checks at compile time that `T` is owned. Called by the code the derive writes.
#[doc(hidden)]
pub fn owned<T: Owned>() {}

/// A model as the derive registers it, for the schema.
pub struct ModelInfo {
    /// The struct's name: `Order`.
    pub name: &'static str,
    pub table: &'static str,
    pub prefix: &'static str,
    pub ownership: Ownership,
    pub fields: fn() -> Vec<FieldInfo>,
    /// Its keys: `#[unique(…)]`, `#[index(…)]`, and the fields declared `unique`.
    pub indexes: &'static [IndexInfo],
    /// Where it is declared: `src/orders/model.rs:12`.
    pub file: &'static str,
    pub line: u32,
}

/// A field of a model: its name, its column, its shape and what `#[field(…)]` declares.
pub struct FieldInfo {
    pub name: &'static str,
    pub column: &'static str,
    pub shape: Shape,
    /// `min`, `max`, `length`: a `CHECK` in the database too.
    pub rules: &'static [Rule],
    /// The value of a new row that does not set it, stored.
    pub default: Option<fn() -> Stored>,
    /// For a `BelongsTo`: `cascade` or `set null`; `restrict` when none.
    pub on_delete: Option<&'static str>,
    /// `check = "…"`, in the engine's SQL.
    pub check: Option<&'static str>,
    /// The name of the column's `CHECK`, for an existing database.
    pub constraint: Option<&'static str>,
}

/// A key of a model: columns that are unique together, or an index to find rows by them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexInfo {
    pub columns: &'static [&'static str],
    pub unique: bool,
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static MODELS: [ModelInfo];

/// Every model of the application.
pub fn models() -> &'static [ModelInfo] {
    &MODELS
}

/// Registers a model. Used by `#[derive(Model)]`, never written by hand.
#[doc(hidden)]
#[macro_export]
macro_rules! __register_model {
    ($name:ident, $model:expr) => {
        #[$crate::__linkme::distributed_slice($crate::MODELS)]
        #[linkme(crate = $crate::__linkme)]
        static $name: $crate::ModelInfo = $model;
    };
}
