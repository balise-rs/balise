//! Models: structs that derive `Model`, one table each. The derive implements [`Model`] and
//! registers what the schema needs: each field, its column and its shape.

use balise_core::input::Rule;
use balise_core::shape::{Shape, Stored};

use crate::id::Id;
use crate::query::Condition;

/// A struct that derives `Model`. Written by the derive, never by hand.
pub trait Model: Sized + Send + Sync + 'static {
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
    /// Its columns with `sql_type`, and their type on PostgreSQL.
    #[doc(hidden)]
    const CASTS: &'static [(&'static str, &'static str)] = &[];
    /// The columns the closures of a query receive: `|o| o.quantity.gt(3)`.
    type Columns;
    fn columns() -> Self::Columns;
    /// The columns an `upsert` key closure receives: `|o| o.reference`, `|o| (o.user, o.reference)`.
    #[doc(hidden)]
    type KeyColumns;
    #[doc(hidden)]
    fn key_columns() -> Self::KeyColumns;
    /// Its relations, as the closure of `.with()` receives them: `|o| o.shop`.
    type Relations;
    fn relations() -> Self::Relations;
    /// What a relation to it needs before it loads: `Free` for a public model, `Unscoped`
    /// for one whose rows belong to their owners.
    #[doc(hidden)]
    type RelationScope;
    /// Reads a row: one value per column, in order. Its relations are not loaded.
    fn from_row(values: Vec<Stored>) -> Result<Self, String>;
    /// Its values, one per column, in order.
    fn to_row(&self) -> Vec<Stored>;
    /// Its id.
    #[doc(hidden)]
    fn row_id(&self) -> Id<Self>;
    /// Takes the relations `before` loaded that still refer to the same rows: the row an
    /// update returns.
    #[doc(hidden)]
    fn keep_loaded(&mut self, before: Self);
    /// A copy, its relations loaded as they are: for a view of a row other rows share.
    #[doc(hidden)]
    fn duplicate(&self) -> Self;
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
    message = "CMP0029: `{Self}` has no owner: its rows are everyone's, or it declares none",
    label = "not owned",
    note = "fix: The rows of a public model have no owner to choose: drop `.owned_by(…)`, and set a field that refers to a user as any reference, `user.id.into()`. To give `{Self}` owners, declare `owned_by = User` with a `BelongsTo<User>` field; `owned_through` names a field to a model that has owners.",
    note = "more: balise explain CMP0029"
)]
pub trait Owned: Model {
    /// The model of its owners: `User`.
    type Owner: Model;
    /// The rows of the owner whose id is `owner`.
    fn owner_filter(owner: Stored) -> Condition;
}

/// A model with an `updated_at` field, which every write sets: what a page read of a row
/// tells whether it changed since, `row.unchanged_since(read)`.
#[diagnostic::on_unimplemented(
    message = "CMP0055: `{Self}` has no `updated_at`, which tells whether a row changed since it was read",
    label = "no `updated_at`",
    note = "fix: Add `pub updated_at: DateTime` to `{Self}`: Balise sets it at each write, and `balise dev` adds its column.",
    note = "more: balise explain CMP0055"
)]
pub trait Stamped: Model {}

/// Checks at compile time that `T` is owned. Called by the code the derive writes.
#[doc(hidden)]
pub fn owned<T: Owned>() {}

/// From this many declared rows, a table is large: a query that reads it whole is a warning.
/// Below, it is not reported; without a declaration, it is information.
pub const LARGE_TABLE: u64 = 100_000;

/// How a finding about a query on a table of `expected_rows` is reported: `None` for not.
pub fn ranked(expected_rows: Option<u64>) -> Option<balise_core::event::Level> {
    use balise_core::event::Level;
    match expected_rows {
        None => Some(Level::Info),
        Some(rows) if rows >= LARGE_TABLE => Some(Level::Warn),
        Some(_) => None,
    }
}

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
    /// How many rows its table will hold, `#[model(expected_rows = "1M")]`: what ranks the
    /// findings about its queries.
    pub expected_rows: Option<u64>,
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
    /// `sql_type = "inet"`: the column's type on PostgreSQL, for a `String` read and written
    /// as text.
    pub sql_type: Option<&'static str>,
}

/// A key of a model: columns that are unique together, or an index to find rows by them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexInfo {
    pub columns: &'static [&'static str],
    pub unique: bool,
    /// `when(is_cover = true)`: the key holds only for the rows that meet every condition.
    pub when: &'static [KeyCondition],
}

/// A condition of a partial key: `is_cover = true`, `deleted_at = None`, `status != Archived`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyCondition {
    /// The column the field is stored in.
    pub column: &'static str,
    pub not: bool,
    pub value: KeyValue,
}

/// The value a condition compares a column to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyValue {
    Bool(bool),
    /// `None`: the column is empty.
    Null,
    /// A variant of an enum, as it is stored.
    Text(&'static str),
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static MODELS: [ModelInfo];

/// The table of the files of the rows deleted: a model of Balise's own, which exists only
/// where a model holds a `StoredFile`.
pub(crate) const FILE_TRASH: &str = "balise_file_trash";

/// Whether a model of the application has a `StoredFile` column, optional or not.
pub(crate) fn holds_files() -> bool {
    MODELS.iter().any(|model| {
        model.table != FILE_TRASH
            && (model.fields)().iter().any(|field| {
                let shape = match &field.shape {
                    Shape::Optional(inner) => inner.as_ref(),
                    shape => shape,
                };
                matches!(shape, Shape::File)
            })
    })
}

/// Every model of the application, and those of Balise's own that it needs: the table of
/// deleted files only with a model that holds a `StoredFile`.
pub fn models() -> &'static [&'static ModelInfo] {
    static ALL: std::sync::OnceLock<Vec<&'static ModelInfo>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| {
        let files = holds_files();
        MODELS
            .iter()
            .filter(|model| files || model.table != FILE_TRASH)
            .collect()
    })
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
