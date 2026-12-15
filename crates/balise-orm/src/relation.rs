//! Relations: a field `shop: BelongsTo<Shop>`, and its other side, `orders: HasMany<Order>`,
//! loaded with the rows that hold them.
//!
//! ```ignore
//! let shop = Shop::get(db, id)
//!     .with(|s| s.orders.order_by(|o| o.created_at.desc()).limit(20))
//!     .await?;
//! let orders = shop.orders.loaded();
//! ```
//!
//! Each relation loaded is one query, `IN (…)` on the ids of the rows read: the number of
//! queries depends on the relations, never on the number of rows. Reading a relation never
//! runs a query: one not loaded is a bug of the code, a panic with `DB0032`.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::marker::PhantomData;
use std::panic::Location;
use std::pin::Pin;
use std::sync::Arc;

use balise_core::error::Error;
use balise_core::error_codes::{DB0032, DB0042};
use balise_core::shape::{Shape, Shaped, Stored};

use crate::db::{Access, Db, located};
use crate::id::{Id, load_bits};
use crate::model::{Model, Owned};
use crate::owner::Owner;
use crate::query::{
    Bounded, Column, Condition, Expr, HasOwners, Ordered, Query, Sort, Sql, Subquery, Unbounded,
    read_row,
};
use crate::sql::ident;
use crate::write::columns;

/// A field that refers to a row of another model: `shop: BelongsTo<Shop>`, stored in the
/// column `shop_id` with a foreign key to `shops`. Its id is always there,
/// `order.shop.id()`; the row once loaded with `.with(|o| o.shop)`, `order.shop.loaded()`.
/// With the `orm` module.
#[doc(alias("foreign_key", "references", "relation", "belongs_to", "many_to_one"))]
pub struct BelongsTo<T> {
    id: Id<T>,
    loaded: Option<Arc<T>>,
}

impl<T: Model> BelongsTo<T> {
    /// The id of the row it refers to, loaded or not.
    pub fn id(&self) -> Id<T> {
        self.id
    }

    /// The row it refers to, loaded with the row that holds it: `.with(|o| o.shop)` on the
    /// query or the `get` that read it. Not loaded, it panics (`DB0032`): reading a relation
    /// never runs a query.
    #[doc(alias("get", "load", "fetch", "related", "deref"))]
    #[track_caller]
    pub fn loaded(&self) -> &T {
        match &self.loaded {
            Some(row) => row,
            None => not_loaded(&format!("the `{}` a row refers to", T::RUST_NAME)),
        }
    }
}

impl<T> BelongsTo<T> {
    /// A reference a factory sets before the row is written: to a new parent, unless the
    /// test gives one.
    #[doc(hidden)]
    pub fn unset() -> BelongsTo<T> {
        BelongsTo {
            id: Id::from_bits(0),
            loaded: None,
        }
    }

    #[doc(hidden)]
    pub fn is_unset(&self) -> bool {
        self.id.bits() == 0
    }
}

impl<T> From<Id<T>> for BelongsTo<T> {
    fn from(id: Id<T>) -> BelongsTo<T> {
        BelongsTo { id, loaded: None }
    }
}

/// A reference to a user that is not the row's owner, `shop.owner = user.owner().into()`:
/// the same id as `user.id.into()`.
impl<T: Model> From<Owner<T>> for BelongsTo<T> {
    fn from(owner: Owner<T>) -> BelongsTo<T> {
        BelongsTo::from(owner.id())
    }
}

// Written by hand: a derive would require `T` to implement each trait too.
impl<T> Clone for BelongsTo<T> {
    fn clone(&self) -> BelongsTo<T> {
        BelongsTo {
            id: self.id,
            loaded: self.loaded.clone(),
        }
    }
}

/// Two references are equal when they refer to the same row, loaded or not.
impl<T> PartialEq for BelongsTo<T> {
    fn eq(&self, other: &BelongsTo<T>) -> bool {
        self.id == other.id
    }
}

impl<T> Eq for BelongsTo<T> {}

impl<T: Model> fmt::Debug for BelongsTo<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.id, f)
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
        self.id.store()
    }
    fn load(value: Stored) -> Result<BelongsTo<T>, String> {
        Id::load(value).map(BelongsTo::from)
    }
}

/// The rows of another model that refer to this one: `orders: HasMany<Order>` on `Shop`, the
/// other side of `Order.shop`. No column: loaded with `.with(|s| s.orders.limit(20))`, read
/// with `shop.orders.loaded()`. With the `orm` module.
#[doc(alias("has_many", "one_to_many", "children", "relation", "association"))]
pub struct HasMany<T> {
    loaded: Option<Arc<Vec<T>>>,
}

impl<T: Model> HasMany<T> {
    /// Not loaded yet: how a row is read.
    #[doc(hidden)]
    pub fn unloaded() -> HasMany<T> {
        HasMany { loaded: None }
    }

    /// The rows, loaded with the row that holds them: `.with(|s| s.orders.limit(20))` on the
    /// query or the `get` that read it, in the order it says. Not loaded, it panics
    /// (`DB0032`): reading a relation never runs a query.
    #[doc(alias("get", "load", "fetch", "all", "iter", "children"))]
    #[track_caller]
    pub fn loaded(&self) -> &[T] {
        match &self.loaded {
            Some(rows) => rows,
            None => not_loaded(&format!("the `{}` rows of a `HasMany`", T::RUST_NAME)),
        }
    }
}

impl<T> Clone for HasMany<T> {
    fn clone(&self) -> HasMany<T> {
        HasMany {
            loaded: self.loaded.clone(),
        }
    }
}

impl<T: Model> fmt::Debug for HasMany<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.loaded {
            Some(rows) => write!(f, "HasMany({} loaded)", rows.len()),
            None => f.write_str("HasMany(not loaded)"),
        }
    }
}

#[track_caller]
fn not_loaded(relation: &str) -> ! {
    // The code first: the panic hook reports it with its own code, and a test shows it.
    panic!(
        "{}: {}",
        DB0032.code(),
        DB0032.format_message(&[("relation", relation)])
    )
}

/// A field that holds a relation, which a model keeps or copies with its row. Used by
/// `#[derive(Model)]`.
#[doc(hidden)]
pub trait Relation: Clone {
    /// Keeps what `before` loaded, when it still refers to the same rows: after an update.
    fn keep(&mut self, before: Self);
}

impl<T> Relation for BelongsTo<T> {
    fn keep(&mut self, before: BelongsTo<T>) {
        if self.id == before.id {
            self.loaded = before.loaded;
        }
    }
}

impl<T> Relation for Option<BelongsTo<T>> {
    fn keep(&mut self, before: Option<BelongsTo<T>>) {
        if let (Some(after), Some(before)) = (self, before) {
            after.keep(before);
        }
    }
}

impl<T> Relation for HasMany<T> {
    fn keep(&mut self, before: HasMany<T>) {
        self.loaded = before.loaded;
    }
}

/// What a relation needs before it loads: nothing, its target being public or reached
/// through the row that owns it.
#[doc(hidden)]
pub struct Free;
/// The rows of the target belong to their owners: a scope is chosen first.
#[doc(hidden)]
pub struct Unscoped;
/// A scope chosen: `.owned_by(owner)` or `.all_owners(reason)`.
#[doc(hidden)]
pub struct Scoped;
/// What the other side of a `HasMany` on `P` needs: `Free` when it is the field its model is
/// owned through, as [`Parent::Scope`] says.
#[doc(hidden)]
pub struct Via<P>(PhantomData<fn() -> P>);

/// A relation to `T` whose scope is chosen, or needs none.
#[diagnostic::on_unimplemented(
    message = "CMP0039: the rows of `{T}` belong to their owners: say whose before reading them through a relation",
    label = "whose rows?",
    note = "fix: Choose the scope on the relation. To many rows: `.with(|s| s.orders.owned_by(owner).limit(20))`. To one row: `.with(|r| r.order.owned_by(owner))`. To sort by them: `.order_by(|s| s.orders.owned_by(owner).min(|o| o.created_at).asc())`. Or `.all_owners(\"reason\")` for an admin screen or a job.",
    note = "more: balise explain CMP0039"
)]
pub trait ScopeChosen<T> {}
impl<T> ScopeChosen<T> for Free {}
impl<T> ScopeChosen<T> for Scoped {}
impl<P, T: Parent<P>> ScopeChosen<T> for Via<P> where T::Scope: ScopeChosen<T> {}

/// A relation to many rows of `T` that says how many.
#[diagnostic::on_unimplemented(
    message = "CMP0038: loading a relation reads every `{T}` row it holds, and it says neither how many nor why all",
    label = "a relation without `.limit(n)` or `.unbounded(reason)`",
    note = "fix: Bound it, `.with(|s| s.orders.limit(20))`, with `.order_by(…)` to say which; or say why every row is needed: `.with(|s| s.orders.unbounded(\"an invoice lists every line\"))`. A page of them is a query: `Order::query().filter(|o| o.shop.eq(id)).page(db, page)`.",
    note = "more: balise explain CMP0038"
)]
pub trait RelationBounded<T> {}
impl<T> RelationBounded<T> for Bounded {}

/// The model `P` that this one refers to with one field `BelongsTo<P>`: the other side of a
/// `HasMany<Self>` on `P`. Written by `#[derive(Model)]`.
#[diagnostic::on_unimplemented(
    message = "CMP0040: `HasMany<{Self}>` on `{P}` needs one field `BelongsTo<{P}>` on `{Self}`",
    label = "no single field of `{Self}` refers to `{P}`",
    note = "fix: Add a field of type `BelongsTo<{P}>` to `{Self}`; with several, say which one with `#[relation(by = field)]` on the `HasMany`.",
    note = "more: balise explain CMP0040"
)]
#[doc(hidden)]
pub trait Parent<P>: Model {
    /// `Free` when the field is the one the model is owned through.
    type Scope;
    fn key() -> Column<Self, Id<P>>;
}

/// The rows of `T` that refer to a row of `F`, as the closure of `.order_by(…)` receives them:
/// `|p| p.visits`. Orders the rows of `F` by the smallest or the largest value of a column of
/// theirs, among those a filter keeps. Its type parameters are Balise's, never written: the
/// third says whether the rows of `T` need a scope.
pub struct Related<F, T, S> {
    /// The column of `T` that refers to `F`: read when the key is built, since a model
    /// related to itself would otherwise build its columns forever.
    key: fn() -> Column<T, Id<F>>,
    /// What the rows of `T` must match: the filters, and the scope of their owner.
    filter: Vec<Expr>,
    scope: Option<Expr>,
    state: PhantomData<fn() -> S>,
}

impl<F, T, S> Clone for Related<F, T, S> {
    fn clone(&self) -> Related<F, T, S> {
        Related {
            key: self.key,
            filter: self.filter.clone(),
            scope: self.scope.clone(),
            state: PhantomData,
        }
    }
}

impl<F: Model, T: Model, S> Related<F, T, S> {
    #[doc(hidden)]
    pub fn new(key: fn() -> Column<T, Id<F>>) -> Related<F, T, S> {
        Related {
            key,
            filter: Vec::new(),
            scope: None,
            state: PhantomData,
        }
    }

    /// Only the rows that match: `p.visits.filter(|v| v.starts_at.gte(now))`. With several
    /// calls, those that match all.
    #[doc(alias("where", "filter_by"))]
    pub fn filter(&self, condition: impl FnOnce(&T::Columns) -> Condition) -> Related<F, T, S> {
        let mut related = self.clone();
        related.filter.push(condition(&T::columns()).0);
        related
    }

    /// The rows of `owner` only.
    pub fn owned_by(&self, owner: impl Into<Owner<<T as Owned>::Owner>>) -> Related<F, T, Scoped>
    where
        T: HasOwners,
    {
        let mut related = self.with_state();
        related.scope = Some(T::owner_filter(owner.into().id().store()).0);
        related
    }

    /// Every owner's rows, deliberately: the reason says why, and the audit lists it.
    pub fn all_owners(&self, reason: &'static str) -> Related<F, T, Scoped>
    where
        T: HasOwners,
    {
        let _ = reason;
        let mut related = self.with_state();
        related.scope = None;
        related
    }

    fn with_state<S2>(&self) -> Related<F, T, S2> {
        Related {
            key: self.key,
            filter: self.filter.clone(),
            scope: self.scope.clone(),
            state: PhantomData,
        }
    }

    /// The smallest value of a column among these rows: `.min(|v| v.starts_at).asc()`. The
    /// rows of `F` without any have no value, and come last.
    #[doc(alias("lowest", "earliest", "next"))]
    pub fn min<V: Ordered>(&self, column: impl FnOnce(&T::Columns) -> Column<T, V>) -> Extreme
    where
        S: ScopeChosen<T>,
    {
        self.extreme("MIN", column(&T::columns()).name)
    }

    /// The largest value of a column among these rows: `.max(|v| v.created_at).desc()`. The
    /// rows of `F` without any have no value, and come last.
    #[doc(alias("highest", "latest", "last"))]
    pub fn max<V: Ordered>(&self, column: impl FnOnce(&T::Columns) -> Column<T, V>) -> Extreme
    where
        S: ScopeChosen<T>,
    {
        self.extreme("MAX", column(&T::columns()).name)
    }

    fn extreme(&self, aggregate: &'static str, value: &'static str) -> Extreme {
        let mut filter = self.filter.clone();
        filter.extend(self.scope.clone());
        Extreme(Subquery {
            aggregate,
            table: T::TABLE,
            key: (self.key)().name,
            value,
            parent: F::TABLE,
            parent_id: F::COLUMNS[0],
            filter: match filter.len() {
                0 => None,
                _ => Some(Expr::All(filter)),
            },
            casts: T::CASTS,
        })
    }
}

/// The smallest or the largest value of the related rows of a row, to order the rows by:
/// `.asc()` or `.desc()`.
pub struct Extreme(Subquery);

impl Extreme {
    /// Smallest first: `.order_by(|p| p.visits.min(|v| v.starts_at).asc())`. A row without a
    /// value comes last.
    pub fn asc(self) -> Sort {
        Sort::of_related(self.0, false)
    }

    /// Largest first. A row without a value comes last.
    pub fn desc(self) -> Sort {
        Sort::of_related(self.0, true)
    }
}

/// A relation the closure of `.with()` gives: `|o| o.shop`, `|s| s.orders.limit(20)`.
pub trait Load<M>: Send + 'static {
    #[doc(hidden)]
    fn loader(self) -> Box<dyn Loader<M>>;
}

/// Loads a relation of rows of `M` already read.
#[doc(hidden)]
pub trait Loader<M>: Send {
    fn load<'a>(
        self: Box<Self>,
        db: Db,
        rows: &'a mut [M],
        at: &'static Location<'static>,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>>;
}

/// The loaders of relations nested in another: `.with(|o| o.shop.with(|s| s.owner))`.
type Nested<T> = Vec<Box<dyn Loader<T>>>;

/// Runs `loaders` on `rows`, one after the other.
pub(crate) async fn load_all<M>(
    loaders: Vec<Box<dyn Loader<M>>>,
    db: Db,
    rows: &mut [M],
    at: &'static Location<'static>,
) -> Result<(), Error> {
    if rows.is_empty() {
        return Ok(());
    }
    for loader in loaders {
        loader.load(db, rows, at).await?;
    }
    Ok(())
}

/// How many ids one `IN (…)` holds at most: far below what a statement allows, and the
/// longest list padded, so that a relation makes few statements.
const IDS_PER_QUERY: usize = crate::query::PADDED_IN;

/// A relation to one row, `|o| o.shop`, as `.with()` receives it. Its type parameters are
/// Balise's, never written.
#[must_use = "a relation loads when `.with(…)` receives it"]
pub struct ToOne<F, T, S> {
    slot: fn(&mut F) -> Option<&mut BelongsTo<T>>,
    scope: Option<Expr>,
    nested: Nested<T>,
    state: PhantomData<fn() -> S>,
}

impl<F: Model, T: Model, S> ToOne<F, T, S> {
    #[doc(hidden)]
    pub fn new(slot: fn(&mut F) -> Option<&mut BelongsTo<T>>) -> ToOne<F, T, S> {
        ToOne {
            slot,
            scope: None,
            nested: Vec::new(),
            state: PhantomData,
        }
    }

    fn scoped(self, scope: Option<Expr>) -> ToOne<F, T, Scoped> {
        ToOne {
            slot: self.slot,
            scope,
            nested: self.nested,
            state: PhantomData,
        }
    }

    /// Loads the row's own relations too: `.with(|o| o.shop.with(|s| s.owner))`.
    pub fn with<L: Load<T>>(mut self, relation: impl FnOnce(T::Relations) -> L) -> Self {
        self.nested.push(relation(T::relations()).loader());
        self
    }

    /// The row only if it is `owner`'s: one of another owner answers `404`, as
    /// `T::owned_by(owner).get(db, id)` would.
    pub fn owned_by(self, owner: impl Into<Owner<<T as Owned>::Owner>>) -> ToOne<F, T, Scoped>
    where
        T: HasOwners,
    {
        let filter = T::owner_filter(owner.into().id().store());
        self.scoped(Some(filter.0))
    }

    /// The row whoever owns it, deliberately: the reason says why, and the audit lists it.
    /// The guards of the route that runs it decide who reads it, not the database.
    pub fn all_owners(self, reason: &'static str) -> ToOne<F, T, Scoped>
    where
        T: HasOwners,
    {
        let _ = reason;
        self.scoped(None)
    }
}

impl<F: Model, T: Model, S: ScopeChosen<T> + 'static> Load<F> for ToOne<F, T, S> {
    fn loader(self) -> Box<dyn Loader<F>> {
        Box::new(self)
    }
}

impl<F: Model, T: Model, S: 'static> Loader<F> for ToOne<F, T, S> {
    fn load<'a>(
        self: Box<Self>,
        db: Db,
        rows: &'a mut [F],
        at: &'static Location<'static>,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>> {
        Box::pin(async move {
            let ToOne {
                slot,
                scope,
                nested,
                ..
            } = *self;
            let mut ids: Vec<Id<T>> = rows
                .iter_mut()
                .filter_map(|row| slot(row).map(|to| to.id))
                .collect();
            ids.sort();
            ids.dedup();
            let mut found: Vec<T> = Vec::with_capacity(ids.len());
            for chunk in ids.chunks(IDS_PER_QUERY) {
                let mut query = Query::<T, Unbounded>::scoped(scope.clone());
                query.filters.push(Expr::In {
                    column: T::COLUMNS[0],
                    values: chunk.iter().map(|id| id.store()).collect(),
                });
                found.extend(query.read(db, at).await?);
            }
            load_all(nested, db, &mut found, at).await?;
            let found: HashMap<Id<T>, Arc<T>> = found
                .into_iter()
                .map(|row| (row.row_id(), Arc::new(row)))
                .collect();
            for row in rows.iter_mut() {
                let Some(to) = slot(row) else { continue };
                // Out of the scope chosen: as reading it by id would.
                let Some(target) = found.get(&to.id) else {
                    let which = format!("with id {}", to.id);
                    return Err(located(
                        Error::coded(404, DB0042, &[("model", T::RUST_NAME), ("which", &which)]),
                        at,
                    ));
                };
                to.loaded = Some(Arc::clone(target));
            }
            Ok(())
        })
    }
}

/// A relation to many rows, `|s| s.orders`, as `.with()` receives it. Its type parameters
/// are Balise's, never written: the third says whether it is bounded.
#[must_use = "a relation loads when `.with(…)` receives it"]
pub struct ToMany<F, T, B, S> {
    slot: fn(&mut F) -> &mut HasMany<T>,
    /// The column of `T` that refers to `F`.
    key: Column<T, Id<F>>,
    scope: Option<Expr>,
    sorts: Vec<Sort>,
    limit: Option<u64>,
    nested: Nested<T>,
    /// The findings `.accept(…)` accepts.
    accepted: Vec<&'static str>,
    state: PhantomData<fn() -> (B, S)>,
}

impl<F: Model, T: Model, B, S> ToMany<F, T, B, S> {
    #[doc(hidden)]
    pub fn new(key: Column<T, Id<F>>, slot: fn(&mut F) -> &mut HasMany<T>) -> ToMany<F, T, B, S> {
        ToMany {
            slot,
            key,
            scope: None,
            sorts: Vec::new(),
            limit: None,
            nested: Vec::new(),
            accepted: Vec::new(),
            state: PhantomData,
        }
    }

    /// The column of `T` that refers to `F`.
    #[doc(hidden)]
    pub fn foreign_key(&self) -> Column<T, Id<F>> {
        self.key
    }

    /// Through the one field of `T` that refers to `F`.
    #[doc(hidden)]
    pub fn by_parent(slot: fn(&mut F) -> &mut HasMany<T>) -> ToMany<F, T, B, S>
    where
        T: Parent<F>,
    {
        ToMany::new(T::key(), slot)
    }

    fn with_state<B2, S2>(self) -> ToMany<F, T, B2, S2> {
        ToMany {
            slot: self.slot,
            key: self.key,
            scope: self.scope,
            sorts: self.sorts,
            limit: self.limit,
            nested: self.nested,
            accepted: self.accepted,
            state: PhantomData,
        }
    }

    /// Orders the rows of each: `.order_by(|o| o.created_at.desc())`, then by the next
    /// call's key, the id last.
    #[doc(alias("sort", "sort_by", "order"))]
    pub fn order_by(mut self, sort: impl FnOnce(&T::Columns) -> Sort) -> Self {
        self.sorts.push(sort(&T::columns()));
        self
    }

    /// At most `n` rows for each, the first in its order.
    #[doc(alias("take", "top", "first_n"))]
    pub fn limit(mut self, n: u64) -> ToMany<F, T, Bounded, S> {
        self.limit = Some(n);
        self.with_state()
    }

    /// Every row of each, deliberately: the reason says why, and the audit lists it.
    pub fn unbounded(self, reason: &'static str) -> ToMany<F, T, Bounded, S> {
        let _ = reason;
        self.with_state()
    }

    /// Accepts a finding about the query of this relation, with why it is right:
    /// `.accept(PERF0005, "a few orders a shop")`. A sensitive decision, as on a query.
    #[doc(alias("allow", "ignore", "suppress", "silence"))]
    pub fn accept(mut self, finding: crate::accept::Acceptable, reason: &'static str) -> Self {
        let _ = reason;
        if !self.accepted.contains(&finding.code()) {
            self.accepted.push(finding.code());
        }
        self
    }

    /// Loads the rows' own relations too: `.with(|s| s.orders.limit(20).with(|o| o.lines…))`.
    pub fn with<L: Load<T>>(mut self, relation: impl FnOnce(T::Relations) -> L) -> Self {
        self.nested.push(relation(T::relations()).loader());
        self
    }

    /// The rows of `owner` only.
    pub fn owned_by(
        mut self,
        owner: impl Into<Owner<<T as Owned>::Owner>>,
    ) -> ToMany<F, T, B, Scoped>
    where
        T: HasOwners,
    {
        self.scope = Some(T::owner_filter(owner.into().id().store()).0);
        self.with_state()
    }

    /// Every owner's rows, deliberately: the reason says why, and the audit lists it.
    /// The guards of the route that runs it decide who reads them, not the database.
    pub fn all_owners(mut self, reason: &'static str) -> ToMany<F, T, B, Scoped>
    where
        T: HasOwners,
    {
        let _ = reason;
        self.scope = None;
        self.with_state()
    }
}

impl<F: Model, T: Model, B: RelationBounded<T> + 'static, S: ScopeChosen<T> + 'static> Load<F>
    for ToMany<F, T, B, S>
{
    fn loader(self) -> Box<dyn Loader<F>> {
        Box::new(self)
    }
}

impl<F: Model, T: Model, B: 'static, S: 'static> Loader<F> for ToMany<F, T, B, S> {
    fn load<'a>(
        self: Box<Self>,
        db: Db,
        rows: &'a mut [F],
        at: &'static Location<'static>,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>> {
        Box::pin(async move {
            let ToMany {
                slot,
                key,
                scope,
                sorts,
                limit,
                nested,
                accepted,
                ..
            } = *self;
            crate::accept::register(at, T::TABLE, &accepted);
            let ids: Vec<Stored> = rows.iter().map(|row| row.row_id().store()).collect();
            let mut parents = Vec::new();
            let mut children = Vec::new();
            for chunk in ids.chunks(IDS_PER_QUERY) {
                let sql = children_sql::<T>(db, key.name, chunk, scope.as_ref(), &sorts, limit);
                let rows = db.fetch(Access::Read, &sql.text, &sql.params, at).await?;
                for row in rows.rows {
                    let parent = load_bits(row[key.index].clone()).ok();
                    parents.push(parent);
                    children.push(read_row::<T>(row, at)?);
                }
            }
            load_all(nested, db, &mut children, at).await?;
            let mut by_parent: HashMap<u128, Vec<T>> = HashMap::new();
            for (parent, child) in parents.into_iter().zip(children) {
                if let Some(parent) = parent {
                    by_parent.entry(parent).or_default().push(child);
                }
            }
            for row in rows.iter_mut() {
                let found = by_parent.remove(&row.row_id().bits()).unwrap_or_default();
                slot(row).loaded = Some(Arc::new(found));
            }
            Ok(())
        })
    }
}

/// The rows of `T` whose `key` is one of `ids`, in the order of `sorts` then the id; with a
/// limit, the first of each parent, numbered by a window function.
fn children_sql<T: Model>(
    db: Db,
    key: &'static str,
    ids: &[Stored],
    scope: Option<&Expr>,
    sorts: &[Sort],
    limit: Option<u64>,
) -> Sql {
    let mut sql = Sql::of::<T>(db.engine());
    let mut filters = vec![Expr::In {
        column: key,
        values: ids.to_vec(),
    }];
    filters.extend(scope.cloned());
    let filter = sql.expr(&Expr::All(filters));
    let mut order: Vec<String> = sorts.iter().map(|sort| sort.sql(&mut sql)).collect();
    if !sorts.iter().any(|sort| sort.index == 0) {
        let direction = match sorts.last().is_some_and(|sort| sort.descending) {
            true => "DESC",
            false => "ASC",
        };
        order.push(format!("{} {direction}", ident(T::COLUMNS[0])));
    }
    let mut outer: Vec<String> = Vec::new();
    // A value of other rows is correlated with the table: outside the ranked rows, where
    // the table is out of scope, it is read from a column of them.
    let mut related = String::new();
    for (i, sort) in sorts.iter().enumerate() {
        let subquery = match limit {
            Some(_) => sort.related_sql(&mut sql),
            None => None,
        };
        match subquery {
            Some(subquery) => {
                related.push_str(&format!(", {subquery} AS balise_sort_{i}"));
                outer.push(sort.ordered(format!("balise_sort_{i}")));
            }
            None => outer.push(order[i].clone()),
        }
    }
    outer.extend(order[sorts.len()..].iter().cloned());
    let order = order.join(", ");
    let outer = outer.join(", ");
    let table = ident(T::TABLE);
    let columns = columns::<T>(db.engine());
    sql.text = match limit {
        None => format!("SELECT {columns} FROM {table} WHERE {filter} ORDER BY {order}"),
        Some(n) => format!(
            "SELECT {columns} FROM (SELECT {columns}, row_number() OVER (PARTITION BY {} ORDER BY {order}) AS balise_rank{related} FROM {table} WHERE {filter}) AS balise_ranked WHERE balise_rank <= {n} ORDER BY {outer}",
            ident(key)
        ),
    };
    sql
}

/// A field of an `Output` built from a model's field, `#[output(from = Order)]`: a relation
/// becomes the view of what it loaded, `shop: ShopView` from `BelongsTo<Shop>`. Used by
/// `#[derive(Output)]`.
#[doc(hidden)]
pub trait RelationField<V> {
    #[track_caller]
    fn into_field(self) -> V;
}

/// A loaded row, moved out when no other row shares it, copied otherwise.
fn owned<T: Model>(row: Arc<T>) -> T {
    Arc::try_unwrap(row).unwrap_or_else(|shared| shared.duplicate())
}

impl<T: Model, V: From<T>> RelationField<V> for balise_core::output::OutputField<BelongsTo<T>> {
    #[track_caller]
    fn into_field(self) -> V {
        let to = self.take();
        match to.loaded {
            Some(row) => V::from(owned(row)),
            None => not_loaded(&format!("the `{}` a row refers to", T::RUST_NAME)),
        }
    }
}

impl<T: Model, V: From<T>> RelationField<Option<V>>
    for balise_core::output::OutputField<Option<BelongsTo<T>>>
{
    #[track_caller]
    fn into_field(self) -> Option<V> {
        let to = self.take()?;
        match to.loaded {
            Some(row) => Some(V::from(owned(row))),
            None => not_loaded(&format!("the `{}` a row refers to", T::RUST_NAME)),
        }
    }
}

/// A field of an `Output` typed as an id, built from a model's field: a relation becomes the
/// id it holds, `category: CategoryId` from `BelongsTo<Category>`, loaded or not. Any other
/// field is copied as it is. Used by `#[derive(Output)]`.
#[doc(hidden)]
pub trait RelationId<V> {
    fn into_field(self) -> V;
}

impl<T: Model> RelationId<Id<T>> for balise_core::output::OutputField<BelongsTo<T>> {
    fn into_field(self) -> Id<T> {
        self.take().id
    }
}

impl<T: Model> RelationId<Option<Id<T>>>
    for balise_core::output::OutputField<Option<BelongsTo<T>>>
{
    fn into_field(self) -> Option<Id<T>> {
        self.take().map(|to| to.id)
    }
}

impl<T: Model, V: From<T>> RelationField<Vec<V>> for balise_core::output::OutputField<HasMany<T>> {
    #[track_caller]
    fn into_field(self) -> Vec<V> {
        let many = self.take();
        match many.loaded {
            Some(rows) => match Arc::try_unwrap(rows) {
                Ok(rows) => rows.into_iter().map(V::from).collect(),
                Err(shared) => shared.iter().map(|row| V::from(row.duplicate())).collect(),
            },
            None => not_loaded(&format!("the `{}` rows of a `HasMany`", T::RUST_NAME)),
        }
    }
}
