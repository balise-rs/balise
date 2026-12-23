//! Queries: built with closures over the columns of a model, typed, without a macro.
//!
//! ```ignore
//! let orders = Order::owned_by(owner)
//!     .query()
//!     .filter(|o| o.shop.eq(shop_id).and(o.quantity.gt(3)))
//!     .order_by(|o| o.created_at.desc())
//!     .page(db, page)
//!     .await?;
//! ```
//!
//! Whose rows a read reads is said first, on a model owned by its users:
//! `Order::owned_by(owner).get(db, id)`, `Order::all_owners(reason).query()`; a public model
//! reads them directly: `Shop::get(db, id)`, `Shop::query()`. The type of a query then tracks
//! one thing: whether it is bounded (`.limit()`, `.unbounded()`, or a terminal that reads one
//! row or a page). Filters and ordering keep the type, so a query can be built with `if`.

use std::future::{Future, IntoFuture};
use std::marker::PhantomData;
use std::panic::Location;
use std::pin::Pin;
use std::sync::Arc;

use balise_core::error::Error;
use balise_core::error_codes::{DB0026, DB0042, DB0052, DB0054};
use balise_core::geo::{Point, Polygon};
use balise_core::page::{NumberedPage, Page, PageParams, invalid_cursor, other_mode};
use balise_core::shape::{Shaped, Stored};
use balise_core::time::{Date, DateTime, Time};
use balise_core::watch;

use crate::db::{Access, Db, located};
use crate::id::Id;
use crate::model::{Model, Owned};
use crate::owner::Owner;
use crate::relation::{Load, Loader, load_all};
use crate::schema::Engine;
use crate::sql::ident;
use crate::write::{Assignments, Locked, assignments, columns};

/// A column of `M` whose values are `V`, as the closures of a query receive it: `o.quantity`.
/// Written by `#[derive(Model)]`.
pub struct Column<M, V> {
    pub(crate) name: &'static str,
    pub(crate) index: usize,
    pub(crate) nullable: bool,
    model: PhantomData<fn() -> (M, V)>,
}

// Written by hand: a derive would require `M` and `V` to be `Copy` too. `|o| o.reference`
// gives a column by value.
impl<M, V> Clone for Column<M, V> {
    fn clone(&self) -> Column<M, V> {
        *self
    }
}

impl<M, V> Copy for Column<M, V> {}

impl<M, V> Column<M, V> {
    #[doc(hidden)]
    pub const fn new(name: &'static str, index: usize, nullable: bool) -> Column<M, V> {
        Column {
            name,
            index,
            nullable,
            model: PhantomData,
        }
    }
}

/// A value a column of `V` is compared with: a `V`, or `&str` for text.
pub trait Comparable<V> {
    fn stored(self) -> Stored;
}

impl<V: Shaped> Comparable<V> for V {
    fn stored(self) -> Stored {
        self.store()
    }
}

impl Comparable<String> for &str {
    fn stored(self) -> Stored {
        Stored::Text(self.to_string())
    }
}

impl<M, V: Shaped> Column<M, V> {
    fn compare(&self, op: &'static str, value: Stored) -> Condition {
        Condition(Expr::Compare {
            column: self.name,
            op,
            value,
        })
    }

    /// Equal to `value`: `o.status.eq(Status::Paid)`.
    pub fn eq(&self, value: impl Comparable<V>) -> Condition {
        self.compare("=", value.stored())
    }

    /// Not equal to `value`.
    pub fn ne(&self, value: impl Comparable<V>) -> Condition {
        self.compare("<>", value.stored())
    }

    /// Greater than `value`.
    pub fn gt(&self, value: impl Comparable<V>) -> Condition {
        self.compare(">", value.stored())
    }

    /// Greater than or equal to `value`.
    pub fn gte(&self, value: impl Comparable<V>) -> Condition {
        self.compare(">=", value.stored())
    }

    /// Less than `value`.
    pub fn lt(&self, value: impl Comparable<V>) -> Condition {
        self.compare("<", value.stored())
    }

    /// Less than or equal to `value`.
    pub fn lte(&self, value: impl Comparable<V>) -> Condition {
        self.compare("<=", value.stored())
    }

    /// One of `values`; none matches nothing.
    #[doc(alias("in", "any"))]
    pub fn is_in(&self, values: impl IntoIterator<Item = V>) -> Condition {
        Condition(Expr::In {
            column: self.name,
            values: values.into_iter().map(|value| value.store()).collect(),
        })
    }

    /// Empty, for an `Option` field.
    pub fn is_null(&self) -> Condition {
        Condition(Expr::Null {
            column: self.name,
            null: true,
        })
    }

    /// Set, for an `Option` field.
    pub fn is_not_null(&self) -> Condition {
        Condition(Expr::Null {
            column: self.name,
            null: false,
        })
    }

    /// Smallest first: `.order_by(|o| o.quantity.asc())`. An empty value comes last.
    pub fn asc(&self) -> Sort {
        self.sort(false)
    }

    /// Largest first: `.order_by(|o| o.created_at.desc())`. An empty value comes last.
    pub fn desc(&self) -> Sort {
        self.sort(true)
    }

    fn sort(&self, descending: bool) -> Sort {
        Sort {
            column: self.name,
            index: self.index,
            nullable: self.nullable,
            descending,
            reversed: false,
            near: None,
            related: None,
        }
    }
}

/// A column of places, `Point` or `Option<Point>`.
#[diagnostic::on_unimplemented(
    message = "CMP0057: a column of `{Self}` is not a place",
    label = "not a `Point`",
    note = "fix: Use a field of type `Point` (or `Option<Point>`): `.filter(|s| s.location.within(here, 1_000.0))`, `.with_distance(|s| s.location, here)`.",
    note = "more: balise explain CMP0057"
)]
pub trait Placed: Shaped {}
impl Placed for Point {}
impl Placed for Option<Point> {}

/// A column of areas, `Polygon` or `Option<Polygon>`.
#[diagnostic::on_unimplemented(
    message = "CMP0058: a column of `{Self}` is not an area",
    label = "not a `Polygon`",
    note = "fix: Use a field of type `Polygon` (or `Option<Polygon>`): `.filter(|p| p.outline.intersects(&zone))`, `.with_area(|p| p.outline)`.",
    note = "more: balise explain CMP0058"
)]
pub trait Areal: Shaped {}
impl Areal for Polygon {}
impl Areal for Option<Polygon> {}

/// The distance from a column of places to a point, to order by: `.asc()` nearest first,
/// `.desc()` farthest first. In metres, on the spheroid.
#[derive(Debug, Clone, Copy)]
pub struct Distance {
    column: &'static str,
    index: usize,
    nullable: bool,
    point: Point,
}

impl Distance {
    /// Nearest first: `.order_by(|s| s.location.distance_to(here).asc())`. A row without a
    /// place comes last.
    pub fn asc(&self) -> Sort {
        self.sort(false)
    }

    /// Farthest first. A row without a place comes last.
    pub fn desc(&self) -> Sort {
        self.sort(true)
    }

    fn sort(&self, descending: bool) -> Sort {
        Sort {
            column: self.column,
            index: self.index,
            nullable: self.nullable,
            descending,
            reversed: false,
            near: Some(self.point),
            related: None,
        }
    }
}

macro_rules! places {
    ($($v:ty),*) => {$(
        impl<M> Column<M, $v> {
            /// At most `metres` from `point`, on the spheroid: `.filter(|s| s.location.within(here, 1_000.0))`.
            /// A spatial index serves it. A radius below zero, or not a number, matches nothing.
            #[doc(alias("near", "nearby", "radius", "distance", "ST_DWithin", "around", "perimeter"))]
            pub fn within(&self, point: Point, metres: f64) -> Condition {
                match metres >= 0.0 {
                    true => Condition(Expr::Place {
                        column: self.name,
                        op: PlaceOp::Within(metres),
                        shape: point.store(),
                    }),
                    false => Condition(Expr::Nothing),
                }
            }

            /// Inside `area`: `.filter(|s| s.location.inside(&zone))`. A place exactly on the border may be
            /// either side of it, as the arithmetic of floating point rounds. A spatial index serves it.
            #[doc(alias("contained", "in", "covered", "ST_Covers", "containment", "polygon"))]
            pub fn inside(&self, area: &Polygon) -> Condition {
                Condition(Expr::Place {
                    column: self.name,
                    op: PlaceOp::InsideArea,
                    shape: area.store(),
                })
            }

            /// The distance to `point`, in metres, to order the rows by:
            /// `.order_by(|s| s.location.distance_to(here).asc())`. Read with `.with_distance(…)`.
            #[doc(alias("nearest", "closest", "sort", "order", "ST_Distance", "proximity"))]
            pub fn distance_to(&self, point: Point) -> Distance {
                Distance {
                    column: self.name,
                    index: self.index,
                    nullable: self.nullable,
                    point,
                }
            }
        }
    )*};
}

places!(Point, Option<Point>);

macro_rules! areas {
    ($($v:ty),*) => {$(
        impl<M> Column<M, $v> {
            /// Sharing a point with `area`: `.filter(|p| p.outline.intersects(&zone))`. A spatial index
            /// serves it.
            #[doc(alias("overlaps", "overlapping", "crosses", "touches", "ST_Intersects", "polygon"))]
            pub fn intersects(&self, area: &Polygon) -> Condition {
                Condition(Expr::Place {
                    column: self.name,
                    op: PlaceOp::Intersects,
                    shape: area.store(),
                })
            }

            /// Holding `point`: the parcel a house stands on,
            /// `.filter(|p| p.outline.contains(house.location))`. A spatial index serves it.
            #[doc(alias("covers", "holds", "includes", "ST_Covers", "point in polygon"))]
            pub fn contains(&self, point: Point) -> Condition {
                Condition(Expr::Place {
                    column: self.name,
                    op: PlaceOp::Contains,
                    shape: point.store(),
                })
            }
        }
    )*};
}

areas!(Polygon, Option<Polygon>);

impl<M> Column<M, String> {
    /// Holding `text`, with its case: `o.name.contains("tea")`.
    #[doc(alias("like", "ilike", "search"))]
    pub fn contains(&self, text: &str) -> Condition {
        Condition(Expr::Contains {
            column: self.name,
            text: text.to_string(),
            start: false,
        })
    }

    /// Starting with `text`, with its case.
    #[doc(alias("prefix", "like"))]
    pub fn starts_with(&self, text: &str) -> Condition {
        Condition(Expr::Contains {
            column: self.name,
            text: text.to_string(),
            start: true,
        })
    }
}

/// What a query's rows must match: `o.quantity.gt(3).and(o.note.is_null())`.
#[derive(Debug, Clone)]
pub struct Condition(pub(crate) Expr);

impl Condition {
    /// The rows whose `column` is `owner`: a model owned by its owner field.
    #[doc(hidden)]
    pub fn owner(column: &'static str, owner: Stored) -> Condition {
        Condition(Expr::Compare {
            column,
            op: "=",
            value: owner,
        })
    }

    /// The rows whose `column` refers to a row of `P` that `parent` keeps: a model owned
    /// through another one.
    #[doc(hidden)]
    pub fn through<P: Model>(column: &'static str, parent: Condition) -> Condition {
        Condition(Expr::Within {
            column,
            table: P::TABLE,
            id: P::COLUMNS[0],
            filter: Box::new(parent.0),
        })
    }

    /// Both.
    pub fn and(self, other: Condition) -> Condition {
        Condition(Expr::All(vec![self.0, other.0]))
    }

    /// Either.
    pub fn or(self, other: Condition) -> Condition {
        Condition(Expr::Any(vec![self.0, other.0]))
    }
}

/// A sort key: `o.created_at.desc()`, or the smallest or the largest value of the rows of
/// another table that refer to the row: `p.visits.min(|v| v.starts_at).asc()`.
#[derive(Debug, Clone)]
pub struct Sort {
    column: &'static str,
    pub(crate) index: usize,
    nullable: bool,
    pub(crate) descending: bool,
    /// Read backwards, for the page before a cursor: the other direction, empty values
    /// first.
    reversed: bool,
    /// By the distance of the column's places to this one, not by the column.
    near: Option<Point>,
    /// By a value of another table, not by a column of this one.
    related: Option<Arc<Subquery>>,
}

impl Sort {
    /// As `ORDER BY` writes it, empty values last. A column that cannot be empty says
    /// nothing of them: SQLite reads an index in its order only for the order it is built in,
    /// and `NULLS LAST` after `ASC` is not that order.
    pub(crate) fn sql(&self, sql: &mut Sql) -> String {
        let key = match (&self.related, self.near) {
            (Some(subquery), _) => subquery.sql(sql),
            (None, Some(point)) => {
                let param = sql.param(point.store());
                format!("ST_Distance({}, {param}::geography)", ident(self.column))
            }
            (None, None) => ident(self.column),
        };
        self.ordered(key)
    }

    /// By the smallest or the largest value of other rows: empty for a row without any, so
    /// last, and never an index to start at.
    pub(crate) fn of_related(subquery: Subquery, descending: bool) -> Sort {
        Sort {
            column: subquery.value,
            index: usize::MAX,
            nullable: true,
            descending,
            reversed: false,
            near: None,
            related: Some(Arc::new(subquery)),
        }
    }

    /// The value of other rows this sort is by, as a scalar subquery, if it is by one.
    pub(crate) fn related_sql(&self, sql: &mut Sql) -> Option<String> {
        self.related.as_ref().map(|subquery| subquery.sql(sql))
    }

    /// `key` in this sort's direction.
    pub(crate) fn ordered(&self, key: String) -> String {
        let direction = match self.descending != self.reversed {
            true => "DESC",
            false => "ASC",
        };
        if !self.nullable {
            return format!("{key} {direction}");
        }
        let nulls = if self.reversed { "FIRST" } else { "LAST" };
        format!("{key} {direction} NULLS {nulls}")
    }

    fn reversed(self) -> Sort {
        Sort {
            reversed: true,
            ..self
        }
    }
}

/// The smallest or the largest value of a column of the rows of `table` that refer to a row,
/// among those a filter keeps: what a sort by `p.visits.min(|v| v.starts_at)` reads. Empty
/// for a row without any.
#[derive(Debug, Clone)]
pub(crate) struct Subquery {
    /// `MIN` or `MAX`.
    pub(crate) aggregate: &'static str,
    pub(crate) table: &'static str,
    /// The column of `table` that refers to the row.
    pub(crate) key: &'static str,
    /// The column whose values are compared.
    pub(crate) value: &'static str,
    /// The table of the row, and its id.
    pub(crate) parent: &'static str,
    pub(crate) parent_id: &'static str,
    /// What the rows of `table` must match: the filter, and the scope of their owner.
    pub(crate) filter: Option<Expr>,
    /// The conversions of the columns of `table`.
    pub(crate) casts: &'static [(&'static str, &'static str)],
}

impl Subquery {
    /// The value as a scalar subquery, correlated with the row of `parent`. The table has an
    /// alias, so that a model related to itself reads its own rows apart.
    pub(crate) fn sql(&self, sql: &mut Sql) -> String {
        let mut condition = format!(
            "balise_related.{} = {}.{}",
            ident(self.key),
            ident(self.parent),
            ident(self.parent_id)
        );
        if let Some(filter) = &self.filter {
            // The columns of the other table: none of this model's conversions.
            let casts = std::mem::replace(&mut sql.casts, self.casts);
            let filter = sql.expr(filter);
            sql.casts = casts;
            condition.push_str(&format!(" AND {filter}"));
        }
        format!(
            "(SELECT {}(balise_related.{}) FROM {} AS balise_related WHERE {condition})",
            self.aggregate,
            ident(self.value),
            ident(self.table)
        )
    }

    /// What the key is, without the values of its filter: a cursor holds the sort values,
    /// and is read again with the filter's new ones, such as the time of the next request.
    fn shape(&self) -> String {
        let filter = self.filter.as_ref().map(shape).unwrap_or_default();
        format!(
            "{}({}.{} by {}){{{filter}}}",
            self.aggregate, self.table, self.value, self.key
        )
    }
}

/// An expression as text, its values left out.
fn shape(expr: &Expr) -> String {
    let many = |all: &[Expr]| all.iter().map(shape).collect::<Vec<_>>().join(",");
    match expr {
        Expr::Compare { column, op, .. } => format!("{column}{op}?"),
        Expr::In { column, .. } => format!("{column} in ?"),
        Expr::Null { column, null } => format!("{column} null={null}"),
        Expr::Contains { column, start, .. } => format!("{column} text start={start}"),
        Expr::Within {
            column,
            table,
            id,
            filter,
        } => format!("{column} in {table}.{id}{{{}}}", shape(filter)),
        Expr::Place { column, op, .. } => format!("{column} {op:?}"),
        Expr::RelatedCompare { subquery, op, .. } => format!("{}{op}?", subquery.shape()),
        Expr::RelatedNull { subquery, null } => format!("{} null={null}", subquery.shape()),
        Expr::All(all) => format!("all({})", many(all)),
        Expr::Any(any) => format!("any({})", many(any)),
        Expr::Nothing => "nothing".to_string(),
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Expr {
    Compare {
        column: &'static str,
        op: &'static str,
        value: Stored,
    },
    In {
        column: &'static str,
        values: Vec<Stored>,
    },
    Null {
        column: &'static str,
        null: bool,
    },
    Contains {
        column: &'static str,
        text: String,
        start: bool,
    },
    /// The column is the id of a row of `table` that matches `filter`: a model owned
    /// through another one.
    Within {
        column: &'static str,
        table: &'static str,
        id: &'static str,
        filter: Box<Expr>,
    },
    /// A condition on a place or an area, in PostGIS: `shape` is its binary form.
    Place {
        column: &'static str,
        op: PlaceOp,
        shape: Stored,
    },
    /// A related value, as `Compare` reads a column's.
    RelatedCompare {
        subquery: Arc<Subquery>,
        op: &'static str,
        value: Stored,
    },
    RelatedNull {
        subquery: Arc<Subquery>,
        null: bool,
    },
    All(Vec<Expr>),
    Any(Vec<Expr>),
    Nothing,
}

/// What a spatial condition asks of a column.
#[derive(Debug, Clone, Copy)]
pub(crate) enum PlaceOp {
    /// A place at most this many metres from the point.
    Within(f64),
    /// A place inside the area.
    InsideArea,
    /// An area that shares a point with the area.
    Intersects,
    /// An area that holds the point.
    Contains,
}

/// SQL as it is written, with its parameters.
pub(crate) struct Sql {
    engine: Engine,
    pub text: String,
    pub params: Vec<Stored>,
    /// The columns of the model with `sql_type`, written as text on PostgreSQL.
    casts: &'static [(&'static str, &'static str)],
}

impl Sql {
    pub fn new(engine: Engine) -> Sql {
        Sql {
            engine,
            text: String::new(),
            params: Vec::new(),
            casts: &[],
        }
    }

    /// For a statement on the table of `M`: its columns with `sql_type` are converted.
    pub fn of<M: Model>(engine: Engine) -> Sql {
        Sql {
            casts: M::CASTS,
            ..Sql::new(engine)
        }
    }

    pub fn param(&mut self, value: Stored) -> String {
        self.params.push(value);
        match self.engine {
            Engine::Postgres => format!("${}", self.params.len()),
            Engine::Sqlite => format!("?{}", self.params.len()),
        }
    }

    /// The type of `column` on PostgreSQL, when the model names it with `sql_type`.
    fn cast(&self, column: &str) -> Option<&'static str> {
        match self.engine {
            Engine::Postgres => self
                .casts
                .iter()
                .find(|(name, _)| *name == column)
                .map(|(_, sql_type)| *sql_type),
            Engine::Sqlite => None,
        }
    }

    /// A parameter for `column`: converted from text to its type when the model names one.
    pub fn param_for(&mut self, column: &str, value: Stored) -> String {
        let param = self.param(value);
        match self.cast(column) {
            Some(sql_type) => format!("{param}::text::{sql_type}"),
            None => param,
        }
    }

    pub(crate) fn expr(&mut self, expr: &Expr) -> String {
        match expr {
            Expr::Compare { column, op, value } => {
                let value = self.param_for(column, value.clone());
                format!("{} {op} {value}", ident(column))
            }
            Expr::In { values, .. } if values.is_empty() => self.expr(&Expr::Nothing),
            Expr::In { column, values } => {
                let padding = padded(values.len()) - values.len();
                let last = values.iter().last().into_iter().cycle().take(padding);
                let values: Vec<String> = values
                    .iter()
                    .chain(last)
                    .map(|v| self.param_for(column, v.clone()))
                    .collect();
                format!("{} IN ({})", ident(column), values.join(", "))
            }
            Expr::Null { column, null } => {
                let not = if *null { "" } else { " NOT" };
                format!("{} IS{not} NULL", ident(column))
            }
            Expr::Contains {
                column,
                text,
                start,
            } => {
                let value = self.param(Stored::Text(text.clone()));
                let column = match self.cast(column) {
                    Some(_) => format!("{}::text", ident(column)),
                    None => ident(column),
                };
                match (self.engine, start) {
                    (Engine::Postgres, false) => format!("strpos({column}, {value}) > 0"),
                    (Engine::Postgres, true) => format!("starts_with({column}, {value})"),
                    (Engine::Sqlite, false) => format!("instr({column}, {value}) > 0"),
                    (Engine::Sqlite, true) => {
                        format!("substr({column}, 1, length({value})) = {value}")
                    }
                }
            }
            Expr::Within {
                column,
                table,
                id,
                filter,
            } => {
                // Another table's: none of this model's conversions.
                let casts = std::mem::take(&mut self.casts);
                let filter = self.expr(filter);
                self.casts = casts;
                format!(
                    "{} IN (SELECT {} FROM {} WHERE {filter})",
                    ident(column),
                    ident(id),
                    ident(table)
                )
            }
            // Places exist on PostgreSQL only: SQLite stops at startup, when a model has one.
            Expr::Place { .. } if self.engine == Engine::Sqlite => "1 = 0".to_string(),
            Expr::Place { column, op, shape } => {
                let value = self.param(shape.clone());
                let column = ident(column);
                match op {
                    PlaceOp::Within(metres) => {
                        let metres = self.param(Stored::Float(*metres));
                        format!("ST_DWithin({column}, {value}::geography, {metres})")
                    }
                    PlaceOp::InsideArea => format!("ST_Covers({value}::geography, {column})"),
                    PlaceOp::Intersects => format!("ST_Intersects({column}, {value}::geography)"),
                    PlaceOp::Contains => format!("ST_Covers({column}, {value}::geography)"),
                }
            }
            Expr::RelatedCompare {
                subquery,
                op,
                value,
            } => {
                let key = subquery.sql(self);
                let value = self.param(value.clone());
                format!("{key} {op} {value}")
            }
            Expr::RelatedNull { subquery, null } => {
                let not = if *null { "" } else { " NOT" };
                format!("{} IS{not} NULL", subquery.sql(self))
            }
            Expr::All(all) => self.join(all, " AND "),
            Expr::Any(any) => self.join(any, " OR "),
            Expr::Nothing => "1 = 0".to_string(),
        }
    }

    fn join(&mut self, exprs: &[Expr], with: &str) -> String {
        let parts: Vec<String> = exprs.iter().map(|e| self.expr(e)).collect();
        format!("({})", parts.join(with))
    }
}

/// The longest list of `IN (…)` padded: a relation loads its ids by lists of this length at
/// most.
pub(crate) const PADDED_IN: usize = 8192;

/// The length a list of `IN (…)` is sent with: the power of two above it, the last value
/// repeated, up to [`PADDED_IN`]. Each length is a statement prepared on each connection: a
/// relation loading from 1 to 8,192 ids makes 14 of them rather than one for each length,
/// which would fill the connection's cache and have each statement prepared again.
fn padded(len: usize) -> usize {
    match len {
        0 => 0,
        len if len <= PADDED_IN => len.next_power_of_two(),
        len => len,
    }
}

/// A column whose values add up, for [`Query::sum`] and [`Query::avg`]: integers, which add
/// up as an `i64`, `f64`, and `Option` of them.
#[diagnostic::on_unimplemented(
    message = "CMP0052: the values of a column of `{Self}` do not add up",
    label = "not a column of numbers",
    note = "fix: Sum or average a column of integers or `f64`: `.sum(db, |o| o.quantity)`; count the rows with `.count(db)`.",
    note = "more: balise explain CMP0052"
)]
pub trait Summable: Shaped {
    /// What the sum is.
    type Sum: Shaped + Send + 'static;
    #[doc(hidden)]
    const FLOAT: bool;
}

macro_rules! summable {
    ($($t:ty),*) => {$(
        impl Summable for $t {
            type Sum = i64;
            const FLOAT: bool = false;
        }
    )*};
}

summable!(i8, i16, i32, i64, u8, u16, u32);

impl Summable for f64 {
    type Sum = f64;
    const FLOAT: bool = true;
}

impl<T: Summable> Summable for Option<T> {
    type Sum = T::Sum;
    const FLOAT: bool = T::FLOAT;
}

/// A column whose values are ordered, for [`Query::min`] and [`Query::max`]: numbers, text,
/// `DateTime`, `Date`, `Time`, and `Option` of them.
#[diagnostic::on_unimplemented(
    message = "CMP0053: the values of a column of `{Self}` have no order to take the smallest or the largest of",
    label = "not a column of numbers, text, or dates",
    note = "fix: Take the `min` or `max` of a column of numbers, text, `DateTime`, `Date` or `Time`: `.max(db, |o| o.created_at)`, or to sort by it: `.order_by(|s| s.orders.max(|o| o.created_at).desc())`.",
    note = "more: balise explain CMP0053"
)]
pub trait Ordered: Shaped {
    /// The value, without its `Option`.
    type Value: Shaped + Send + 'static;
}

macro_rules! ordered {
    ($($t:ty),*) => {$(
        impl Ordered for $t {
            type Value = $t;
        }
    )*};
}

ordered!(
    i8, i16, i32, i64, u8, u16, u32, f64, String, DateTime, Date, Time
);

/// What an aggregate reads: a column, or a calculation over columns,
/// `o.quantity.times(o.unit_price_cents)`.
pub trait Operand<M> {
    /// The type of its values.
    type Value: Shaped;
    #[doc(hidden)]
    fn node(&self) -> Node;
}

impl<M, V: Shaped> Operand<M> for Column<M, V> {
    type Value = V;
    fn node(&self) -> Node {
        Node::Column(self.name)
    }
}

/// A calculation over the columns of `M` whose values are `N`, an `i64` or an `f64`: what
/// `times`, `plus` and `minus` give.
pub struct Calc<M, N> {
    node: Node,
    model: PhantomData<fn() -> (M, N)>,
}

impl<M, N: Shaped> Operand<M> for Calc<M, N> {
    type Value = N;
    fn node(&self) -> Node {
        self.node.clone()
    }
}

/// A number written in a calculation: `o.unit_price_cents.times(2)`, `o.weight.times(1.5)`.
impl<M> Operand<M> for i64 {
    type Value = i64;
    fn node(&self) -> Node {
        Node::Int(*self)
    }
}

impl<M> Operand<M> for f64 {
    type Value = f64;
    fn node(&self) -> Node {
        Node::Float(*self)
    }
}

#[doc(hidden)]
#[derive(Debug, Clone)]
pub enum Node {
    Column(&'static str),
    Int(i64),
    Float(f64),
    /// An integer operand, widened to 64 bits on PostgreSQL, where `int4 * int4` is an `int4`.
    Widened(Box<Node>),
    Op(Box<Node>, char, Box<Node>),
}

impl Node {
    #[doc(hidden)]
    pub fn sql(&self, engine: Engine) -> String {
        match self {
            Node::Column(name) => ident(name),
            Node::Int(n) => format!("({n})"),
            // A number that is not finite is no value: NULL, which an aggregate leaves out.
            Node::Float(n) if n.is_finite() => format!("({n:?})"),
            Node::Float(_) => "NULL".to_string(),
            Node::Widened(node) if engine == Engine::Postgres => {
                format!("CAST({} AS bigint)", node.sql(engine))
            }
            Node::Widened(node) => node.sql(engine),
            Node::Op(left, op, right) => {
                format!("({} {op} {})", left.sql(engine), right.sql(engine))
            }
        }
    }
}

/// The kind of number two operands of a calculation make: integers with integers, `f64` with
/// `f64`. An integer with an `f64` makes [`Mixed`], which nothing sums.
pub trait Mix<Other> {
    /// The kind of the result.
    type Out: Shaped;
}

impl Mix<i64> for i64 {
    type Out = i64;
}

impl Mix<f64> for f64 {
    type Out = f64;
}

impl Mix<f64> for i64 {
    type Out = Mixed;
}

impl Mix<i64> for f64 {
    type Out = Mixed;
}

/// A kind of number a calculation can make: an `i64` or an `f64`.
#[diagnostic::on_unimplemented(
    message = "CMP0056: an integer and an `f64` cannot be in one calculation",
    label = "an integer and an `f64`",
    note = "fix: Calculate over integers only or over `f64` only: write `2` for an integer and `2.0` for an `f64`; the types of the columns do not mix.",
    note = "more: balise explain CMP0056"
)]
pub trait Whole {}

impl Whole for i64 {}
impl Whole for f64 {}

/// What an integer and an `f64` in one calculation make: no value, and no sum.
#[doc(hidden)]
#[derive(Debug)]
pub enum Mixed {}

impl Shaped for Mixed {
    fn shape() -> balise_core::shape::Shape {
        unreachable!("`Mixed` has no value")
    }
    fn store(&self) -> Stored {
        match *self {}
    }
    fn load(_: Stored) -> Result<Mixed, String> {
        Err("an integer and an `f64` cannot be calculated together".to_string())
    }
}

fn calc<M, A, B, N>(left: &A, op: char, right: &B) -> Calc<M, N>
where
    A: Operand<M>,
    B: Operand<M>,
    A::Value: Summable,
    B::Value: Summable,
{
    let term = |node: Node, float: bool| match float {
        true => node,
        false => Node::Widened(Box::new(node)),
    };
    Calc {
        node: Node::Op(
            Box::new(term(left.node(), <A::Value as Summable>::FLOAT)),
            op,
            Box::new(term(right.node(), <B::Value as Summable>::FLOAT)),
        ),
        model: PhantomData,
    }
}

macro_rules! arithmetic {
    ($($name:ident, $op:literal, $doc:literal, $alias:literal;)*) => {$(
        #[doc = $doc]
        #[doc(alias($alias))]
        pub fn $name<R>(
            &self,
            other: R,
        ) -> Calc<M, <<Self as Calculable>::Sum as Mix<<R::Value as Summable>::Sum>>::Out>
        where
            Self: Calculable,
            R: Operand<M>,
            R::Value: Summable,
            <Self as Calculable>::Sum: Mix<<R::Value as Summable>::Sum>,
            <<Self as Calculable>::Sum as Mix<<R::Value as Summable>::Sum>>::Out: Whole,
        {
            calc(self, $op, &other)
        }
    )*};
}

/// What a calculation starts from: a column of numbers, or a calculation.
#[doc(hidden)]
pub trait Calculable {
    type Sum;
}

impl<M, V: Summable> Calculable for Column<M, V> {
    type Sum = V::Sum;
}

impl<M, N: Summable> Calculable for Calc<M, N> {
    type Sum = N::Sum;
}

impl<M, V: Summable> Column<M, V> {
    arithmetic! {
        times, '*', "Multiplied by a column, a calculation or a number, to sum or average over the rows: `.sum(db, |o| o.quantity.times(o.unit_price_cents))`. Integers of any size mix and give an `i64`; they do not mix with an `f64`. A row where one value is empty counts for nothing.", "multiply";
        plus, '+', "Added to a column, a calculation or a number: `.sum(db, |o| o.price.plus(o.shipping))`.", "add";
        minus, '-', "Less a column, a calculation or a number: `.sum(db, |o| o.price.minus(o.discount))`.", "subtract";
    }
}

impl<M, N: Summable> Calc<M, N> {
    arithmetic! {
        times, '*', "Multiplied by a column, a calculation or a number.", "multiply";
        plus, '+', "Added to a column, a calculation or a number.", "add";
        minus, '-', "Less a column, a calculation or a number.", "subtract";
    }
}

impl<T: Ordered> Ordered for Option<T> {
    type Value = T::Value;
}

/// A query not bounded yet.
pub struct Unbounded;
/// A query bounded by `.limit()` or `.unbounded()`.
pub struct Bounded;

/// Implemented by a bounded query only: what `.all(db)` needs.
#[diagnostic::on_unimplemented(
    message = "CMP0032: `.all(db)` reads every row the query matches, and this query says neither how many nor why all",
    label = "a query without `.limit(n)` or `.unbounded(reason)`",
    note = "fix: Page it with `.page(db, page)`, bound it with `.limit(n).all(db)`, or say why every row is needed: `.unbounded(\"nightly export\").all(db)`.",
    note = "more: balise explain CMP0032"
)]
pub trait IsBounded {}
impl IsBounded for Bounded {}

/// A model whose rows are everyone's (`#[model(public)]`): it reads them directly. A model
/// owned by its users says whose first.
#[diagnostic::on_unimplemented(
    message = "CMP0033: the rows of `{Self}` belong to their owners: say whose before reading them",
    label = "whose rows?",
    note = "fix: Start with `{Self}::owned_by(owner)` to read one owner's rows, `{Self}::owned_by(owner).get(db, id)`, or with `{Self}::all_owners(\"reason\")` for an admin screen or a job.",
    note = "more: balise explain CMP0033"
)]
pub trait Public: Model {}

/// A model owned by its users (`owned_by`, `owned_through`): its reads say whose rows.
#[diagnostic::on_unimplemented(
    message = "CMP0034: the rows of `{Self}` are everyone's: they have no owner to choose",
    label = "a public model",
    note = "fix: Read them directly: `{Self}::get(db, id)`, `{Self}::query()`.",
    note = "more: balise explain CMP0034"
)]
pub trait HasOwners: Owned {}

/// How a model reads its rows: `Shop::get(db, id)`, `Order::owned_by(owner).query()`. For
/// every model, written by no one: `use balise::prelude::*` brings it.
pub trait Read: Model {
    /// The row with this id: a `404` (`DB0042`) when there is none.
    ///
    /// When the row may be gone and that is a normal case, read it with a query, which gives
    /// an `Option` and leaves every other error an error:
    /// `Shop::query().filter(|s| s.id.eq(id)).first(db)`. `let Ok(shop) = … else` or `.ok()`
    /// on `get` also drops those errors: a lock outside a transaction, a database down.
    #[doc(alias("find", "find_by_id", "fetch", "load", "by_id"))]
    #[track_caller]
    fn get(db: Db, id: Id<Self>) -> Get<Self>
    where
        Self: Public,
    {
        Rows::<Self>::everyone().get(db, id)
    }

    /// The rows of these ids that exist, in one query, in the order of their ids.
    #[track_caller]
    fn get_many(db: Db, ids: impl IntoIterator<Item = Id<Self>>) -> GetMany<Self>
    where
        Self: Public,
    {
        Rows::<Self>::everyone().get_many(db, ids)
    }

    /// A query on the rows: `.filter(…)`, `.order_by(…)`, then `.page(db, page)`,
    /// `.one(db)`, `.first(db)`…
    #[doc(alias("where", "filter", "objects", "select", "all"))]
    fn query() -> Query<Self, Unbounded>
    where
        Self: Public,
    {
        Rows::<Self>::everyone().query()
    }

    /// The rows of one owner, read with `.get(db, id)`, `.get_many(db, ids)` or `.query()`:
    /// another owner's rows are not there, and a `404` does not reveal them.
    #[doc(alias("for_user", "scope", "where_user", "belonging_to", "current_user"))]
    fn owned_by(owner: impl Into<Owner<<Self as Owned>::Owner>>) -> Rows<Self>
    where
        Self: HasOwners,
    {
        let owner = owner.into().id();
        Rows {
            scope: Some(Self::owner_filter(owner.store()).0),
            owner: Some(owner.to_string()),
            model: PhantomData,
        }
    }

    /// The rows that refer, through a field, to a row of another owned model that one owner
    /// owns: the orders placed in the shops of a user, each order still its customer's.
    /// `.owned_by(owner)` ends it, and what it gives is read like any scope.
    ///
    /// ```ignore
    /// let orders = Order::through(|o| o.shop).owned_by(&user).query();
    /// ```
    #[doc(alias(
        "parent",
        "nested",
        "owner_of_parent",
        "shop_owner",
        "tenant",
        "scope_through"
    ))]
    fn through<P: Owned>(
        parent: impl FnOnce(&Self::Columns) -> Column<Self, Id<P>>,
    ) -> Through<Self, P>
    where
        Self: HasOwners,
    {
        Through {
            column: parent(&Self::columns()).name,
            model: PhantomData,
        }
    }

    /// Every owner's rows, deliberately: an admin screen, a job. The reason says why, and
    /// the audit lists it.
    ///
    /// It protects in the app, not in the database: the database's user reads every row,
    /// and the guards of the route that runs it decide who calls it. In a route without a
    /// guard, whoever calls the route reads them: `balise check` warns of it (`DEV0022`).
    fn all_owners(reason: &'static str) -> Rows<Self>
    where
        Self: HasOwners,
    {
        let _ = reason;
        Rows::everyone()
    }
}

impl<M: Model> Read for M {}

/// The rows that refer to a row of `P`, by a field of `M`, which a user owns:
/// `Order::through(|o| o.shop)`, to end with `.owned_by(&user)`.
#[must_use = "say whose parents with `.owned_by(owner)`"]
pub struct Through<M, P> {
    column: &'static str,
    model: PhantomData<fn() -> (M, P)>,
}

impl<M: Model, P: Owned> Through<M, P> {
    /// The rows that refer to a row of `P` that `owner` owns, read with `.get(db, id)`,
    /// `.get_many(db, ids)` or `.query()`: those of other owners' parents are not there.
    pub fn owned_by(self, owner: impl Into<Owner<<P as Owned>::Owner>>) -> Rows<M> {
        let owner = owner.into().id();
        Rows {
            scope: Some(Condition::through::<P>(self.column, P::owner_filter(owner.store())).0),
            owner: Some(owner.to_string()),
            model: PhantomData,
        }
    }
}

/// The rows a read may see: one owner's, or every row. `Order::owned_by(owner)`.
#[must_use = "read them with `.get(db, id)`, `.get_many(db, ids)` or `.query()`"]
pub struct Rows<M> {
    scope: Option<Expr>,
    /// The owner's id, for the detail of a row not found.
    owner: Option<String>,
    model: PhantomData<fn() -> M>,
}

impl<M: Model> Rows<M> {
    fn everyone() -> Rows<M> {
        Rows {
            scope: None,
            owner: None,
            model: PhantomData,
        }
    }

    /// The row with this id among them: a `404` (`DB0042`) when there is none.
    ///
    /// When the row may be gone and that is a normal case, read it with a query, which gives
    /// an `Option` and leaves every other error an error:
    /// `Order::owned_by(owner).query().filter(|o| o.id.eq(id)).first(db)`, `None` for another
    /// owner's row too. `let Ok(order) = … else` or `.ok()` on `get` also drops those errors.
    #[track_caller]
    pub fn get(self, db: Db, id: Id<M>) -> Get<M> {
        let owner = self.owner.clone();
        let mut query = self.query();
        query.filters.push(Expr::Compare {
            column: M::COLUMNS[0],
            op: "=",
            value: id.store(),
        });
        Get {
            db,
            id,
            owner,
            query,
            at: Location::caller(),
        }
    }

    /// The rows of these ids among them, in one query, in the order of their ids.
    #[track_caller]
    pub fn get_many(self, db: Db, ids: impl IntoIterator<Item = Id<M>>) -> GetMany<M> {
        let mut query = self.query();
        query.filters.push(Expr::In {
            column: M::COLUMNS[0],
            values: ids.into_iter().map(|id| id.store()).collect(),
        });
        GetMany {
            db,
            query,
            at: Location::caller(),
        }
    }

    /// A query on them: `.filter(…)`, `.order_by(…)`, then `.page(db, page)`…
    pub fn query(self) -> Query<M, Unbounded> {
        Query::scoped(self.scope)
    }
}

/// The type parameters of a query, without values.
type State<M, B> = PhantomData<fn() -> (M, B)>;

/// A query on the rows of `M`: `Shop::query()`, `Order::owned_by(owner).query()`. Its type
/// parameters are Balise's, never written: the second says whether it is bounded.
#[must_use = "a query runs only with a terminal method: `.page(db, page)`, `.one(db)`, `.first(db)`…"]
pub struct Query<M, B> {
    pub(crate) filters: Vec<Expr>,
    sorts: Vec<Sort>,
    limit: Option<u64>,
    /// `.unbounded(reason)` was said.
    everything: bool,
    scope: Option<Expr>,
    /// The relations `.with()` loads with the rows.
    loaders: Vec<Box<dyn Loader<M>>>,
    /// Rows skipped first: a numbered page.
    offset: Option<u64>,
    /// Read in the other order: the page before a cursor.
    backward: bool,
    /// The findings `.accept(…)` accepts.
    accepted: Vec<&'static str>,
    /// A distance or an area read with each row: `.with_distance(…)`.
    measure: Option<Measure>,
    state: State<M, B>,
}

impl<M: Model> Query<M, Unbounded> {
    /// The rows `scope` keeps, every row for `None`.
    pub(crate) fn scoped(scope: Option<Expr>) -> Query<M, Unbounded> {
        Query {
            filters: Vec::new(),
            sorts: Vec::new(),
            limit: None,
            everything: false,
            scope,
            loaders: Vec::new(),
            offset: None,
            backward: false,
            accepted: Vec::new(),
            measure: None,
            state: PhantomData,
        }
    }

    /// Every row it matches, with its relations.
    pub(crate) async fn read(
        self,
        db: Db,
        at: &'static Location<'static>,
    ) -> Result<Vec<M>, Error> {
        self.rows(db, Access::Read, None, None, at)
            .await
            .map(|(rows, _)| rows)
    }
}

impl<M: Model, B> Query<M, B> {
    fn with_state<B2>(self) -> Query<M, B2> {
        Query {
            filters: self.filters,
            sorts: self.sorts,
            limit: self.limit,
            everything: self.everything,
            scope: self.scope,
            loaders: self.loaders,
            offset: self.offset,
            backward: self.backward,
            accepted: self.accepted,
            measure: self.measure,
            state: PhantomData,
        }
    }

    /// Accepts a finding about this query, with why it is right:
    /// `.accept(PERF0007, "a name search on a table capped at 10k rows")`. Dev and
    /// `balise check` no longer report it here. A sensitive decision: `balise check` lists it
    /// until `balise approve` records it, and it comes back when the table's declared size
    /// grows tenfold.
    #[doc(alias("allow", "ignore", "suppress", "silence"))]
    pub fn accept(mut self, finding: crate::accept::Acceptable, reason: &'static str) -> Self {
        let _ = reason;
        if !self.accepted.contains(&finding.code()) {
            self.accepted.push(finding.code());
        }
        self
    }

    /// Says to the instrumentation of dev what the query accepts, before it runs at `at`.
    fn accepting(&self, at: &'static Location<'static>) {
        crate::accept::register(at, M::TABLE, &self.accepted);
    }

    /// Loads a relation with the rows: `.with(|o| o.shop)`, `.with(|s| s.orders.limit(20))`,
    /// read with `order.shop.loaded()`. One query per relation, whatever the number of rows.
    #[doc(alias(
        "include",
        "includes",
        "preload",
        "eager_load",
        "join",
        "prefetch_related",
        "select_related",
        "populate"
    ))]
    pub fn with<L: Load<M>>(mut self, relation: impl FnOnce(M::Relations) -> L) -> Self {
        self.loaders.push(relation(M::relations()).loader());
        self
    }

    /// Keeps the rows that match: `.filter(|o| o.quantity.gt(3))`. Several filters all
    /// apply.
    #[doc(alias("where", "filter_by", "find_by", "objects"))]
    pub fn filter(mut self, condition: impl FnOnce(&M::Columns) -> Condition) -> Self {
        self.filters.push(condition(&M::columns()).0);
        self
    }

    /// Orders the rows: `.order_by(|o| o.created_at.desc())`, then by the next call's key.
    /// The id always comes last, so that the order is the same at each read.
    #[doc(alias("sort", "sort_by", "order"))]
    pub fn order_by(mut self, sort: impl FnOnce(&M::Columns) -> Sort) -> Self {
        self.sorts.push(sort(&M::columns()));
        self
    }

    /// At most `n` rows, for `.all(db)`.
    #[doc(alias("take", "top", "first_n"))]
    pub fn limit(mut self, n: u64) -> Query<M, Bounded> {
        self.limit = Some(n);
        self.with_state()
    }

    /// Every row, deliberately, for `.all(db)`: the reason says why, and the audit lists it.
    pub fn unbounded(mut self, reason: &'static str) -> Query<M, Bounded> {
        let _ = reason;
        self.everything = true;
        self.with_state()
    }

    /// The rows, in the query's order: after `.limit(n)` or `.unbounded(reason)`.
    #[doc(alias("load", "fetch", "to_vec", "collect", "find_all"))]
    #[track_caller]
    pub fn all(self, db: Db) -> impl Future<Output = Result<Vec<M>, Error>> + Send
    where
        B: IsBounded,
    {
        let at = Location::caller();
        let limit = self.limit;
        watched(M::RUST_NAME, "query().all", at, async move {
            self.rows(db, Access::Read, limit, None, at)
                .await
                .map(|(rows, _)| rows)
        })
    }

    /// The only row the query matches: none is a `404` (`DB0042`).
    #[doc(alias("get", "single", "find_one", "first_or_404"))]
    #[track_caller]
    pub fn one(self, db: Db) -> One<M> {
        One {
            db,
            query: self.with_state(),
            at: Location::caller(),
        }
    }

    /// The first row in the query's order, or `None`: when a missing row is a normal case.
    #[doc(alias("find", "find_by", "first_or_none", "optional"))]
    #[track_caller]
    pub fn first(self, db: Db) -> First<M> {
        First {
            db,
            query: self.with_state(),
            at: Location::caller(),
        }
    }

    /// How many rows the query matches. With `.sum(db, |o| o.quantity)`, `.avg(…)`,
    /// `.min(…)` and `.max(…)`, the aggregates of a query: each one reads the rows the query
    /// matches, its owner's when it has one.
    #[doc(alias("aggregate", "total", "statistics", "stats", "count_all"))]
    #[track_caller]
    pub fn count(self, db: Db) -> impl Future<Output = Result<u64, Error>> + Send {
        let at = Location::caller();
        self.accepting(at);
        let sql = self.count_sql(db.engine());
        watched(M::RUST_NAME, "query().count", at, count(db, sql, at))
    }

    /// The sum of a column over the rows the query matches: `0` when none does, and the
    /// empty values of an `Option` left out. Integers add up as an `i64`.
    ///
    /// ```ignore
    /// let items: i64 = Order::owned_by(&user)
    ///     .query()
    ///     .filter(|o| o.status.eq(OrderStatus::Pending))
    ///     .sum(db, |o| o.quantity)
    ///     .await?;
    /// ```
    ///
    /// Over a calculation: `.sum(db, |o| o.quantity.times(o.unit_price_cents))`.
    #[doc(alias("total", "aggregate", "statistics", "stats", "revenue", "SUM"))]
    #[track_caller]
    pub fn sum<R: Operand<M>>(
        self,
        db: Db,
        column: impl FnOnce(&M::Columns) -> R,
    ) -> impl Future<Output = Result<<R::Value as Summable>::Sum, Error>> + Send
    where
        R::Value: Summable,
    {
        let at = Location::caller();
        let engine = db.engine();
        let column = column(&M::columns()).node().sql(engine);
        let select = match (engine, <R::Value as Summable>::FLOAT) {
            (Engine::Postgres, false) => format!("CAST(COALESCE(SUM({column}), 0) AS bigint)"),
            (Engine::Postgres, true) => {
                format!("CAST(COALESCE(SUM({column}), 0) AS double precision)")
            }
            (Engine::Sqlite, false) => format!("COALESCE(SUM({column}), 0)"),
            (Engine::Sqlite, true) => format!("COALESCE(TOTAL({column}), 0.0)"),
        };
        self.aggregate(db, select, "sum", "query().sum", at)
    }

    /// The average of a column over the rows the query matches, `None` when none does; the
    /// empty values of an `Option` are left out.
    #[doc(alias("average", "mean", "aggregate", "statistics", "stats", "AVG"))]
    #[track_caller]
    pub fn avg<R: Operand<M>>(
        self,
        db: Db,
        column: impl FnOnce(&M::Columns) -> R,
    ) -> impl Future<Output = Result<Option<f64>, Error>> + Send
    where
        R::Value: Summable,
    {
        let at = Location::caller();
        let engine = db.engine();
        let column = column(&M::columns()).node().sql(engine);
        let select = match engine {
            Engine::Postgres => format!("CAST(AVG({column}) AS double precision)"),
            Engine::Sqlite => format!("AVG({column})"),
        };
        self.aggregate(db, select, "average", "query().avg", at)
    }

    /// The smallest value of a column over the rows the query matches, `None` when none
    /// does: the earliest date, the lowest price.
    #[doc(alias("minimum", "lowest", "earliest", "first", "aggregate", "MIN"))]
    #[track_caller]
    pub fn min<R: Operand<M>>(
        self,
        db: Db,
        column: impl FnOnce(&M::Columns) -> R,
    ) -> impl Future<Output = Result<Option<<R::Value as Ordered>::Value>, Error>> + Send
    where
        R::Value: Ordered,
    {
        let at = Location::caller();
        let select = format!("MIN({})", column(&M::columns()).node().sql(db.engine()));
        self.aggregate(db, select, "smallest value", "query().min", at)
    }

    /// The largest value of a column over the rows the query matches, `None` when none
    /// does: the latest date, the highest price.
    #[doc(alias("maximum", "highest", "latest", "last", "aggregate", "MAX"))]
    #[track_caller]
    pub fn max<R: Operand<M>>(
        self,
        db: Db,
        column: impl FnOnce(&M::Columns) -> R,
    ) -> impl Future<Output = Result<Option<<R::Value as Ordered>::Value>, Error>> + Send
    where
        R::Value: Ordered,
    {
        let at = Location::caller();
        let select = format!("MAX({})", column(&M::columns()).node().sql(db.engine()));
        self.aggregate(db, select, "largest value", "query().max", at)
    }

    /// `SELECT count(*)` of the rows the query matches.
    fn count_sql(&self, engine: Engine) -> Sql {
        self.select_sql(engine, "count(*)")
    }

    /// `SELECT <select>` over the rows the query matches.
    fn select_sql(&self, engine: Engine, select: &str) -> Sql {
        let mut sql = Sql::of::<M>(engine);
        let filter = self.where_clause(&mut sql, None);
        sql.text = format!("SELECT {select} FROM {}{filter}", ident(M::TABLE));
        sql
    }

    /// The one value of `SELECT <select>` over the rows the query matches, read as `T`.
    fn aggregate<T: Shaped>(
        self,
        db: Db,
        select: String,
        what: &'static str,
        method: &'static str,
        at: &'static Location<'static>,
    ) -> impl Future<Output = Result<T, Error>> + Send {
        self.accepting(at);
        let sql = self.select_sql(db.engine(), &select);
        watched(M::RUST_NAME, method, at, async move {
            let rows = db.fetch(Access::Read, &sql.text, &sql.params, at).await?;
            let value = rows
                .rows
                .into_iter()
                .next()
                .and_then(|row| row.into_iter().next())
                .unwrap_or(Stored::Null);
            T::load(value).map_err(|reason| {
                let message = format!("the {what} of `{}` cannot be read: {reason}", M::TABLE);
                let fix = "Bring the database to the migrations: `balise dev` does it, or start the app again.";
                located(
                    Error::coded(
                        500,
                        balise_core::error_codes::DB0018,
                        &[("cause", &message), ("fix", fix)],
                    ),
                    at,
                )
            })
        })
    }

    /// Whether the query matches a row.
    #[track_caller]
    pub fn exists(self, db: Db) -> impl Future<Output = Result<bool, Error>> + Send {
        let at = Location::caller();
        // Whether a row is there: its relations are not needed.
        let mut query = self;
        query.loaders.clear();
        watched(M::RUST_NAME, "query().exists", at, async move {
            let (rows, _) = query.rows(db, Access::Read, Some(1), None, at).await?;
            Ok(!rows.is_empty())
        })
    }

    /// A page of the rows, in the query's order, from `page`'s cursor, forwards with
    /// `next_cursor` or backwards with `prev_cursor`: what a list handler returns, converted
    /// with `.map(f)`. `.with_total()` counts the rows of the whole list too.
    #[doc(alias("paginate", "list", "pagination", "cursor"))]
    #[track_caller]
    pub fn page(self, db: Db, page: PageParams) -> GetPage<M> {
        GetPage {
            db,
            query: self.with_state(),
            page,
            total: Total::None,
            at: Location::caller(),
        }
    }

    /// A page of the rows with its number, `?page=3`, and the number of pages: for screens
    /// that show page numbers. It counts the rows, and skips those of the pages before, which
    /// costs more as the page number grows: a list read as it grows is a `.page()`.
    #[doc(alias("paginate", "offset", "page_number", "numbered", "paginator"))]
    #[track_caller]
    pub fn page_numbered(
        self,
        db: Db,
        page: PageParams,
    ) -> impl Future<Output = Result<NumberedPage<M>, Error>> + Send {
        let at = Location::caller();
        self.accepting(at);
        let total = self.count_sql(db.engine());
        let mut query = self;
        watched(M::RUST_NAME, "query().page_numbered", at, async move {
            if page.cursor().is_some() {
                return Err(other_mode(true));
            }
            let number = page.page().unwrap_or(1);
            let per_page = page.per_page() as u64;
            let total = count(db, total, at).await?;
            query.offset = Some(u64::from(number - 1) * per_page);
            let (items, _) = query
                .rows(db, Access::Read, Some(per_page), None, at)
                .await?;
            Ok(NumberedPage {
                items,
                page: number,
                per_page: per_page as u32,
                total,
                total_pages: total.div_ceil(per_page),
            })
        })
    }

    /// Changes every row the query matches, in SQL: `|p| p.stock.decrement(1)`, or a tuple
    /// of changes. Atomic, so it needs no lock. How many rows changed.
    ///
    /// What is taken only when there is enough is the condition of the same query, never a
    /// read then a write: `0` rows changed is not enough.
    ///
    /// ```ignore
    /// let taken = Product::query()
    ///     .filter(|p| p.id.eq(line.product))
    ///     .filter(|p| p.stock.gte(line.quantity))
    ///     .update(db, |p| p.stock.decrement(line.quantity))
    ///     .await?;
    /// if taken == 0 {
    ///     return Err(OrderError::OutOfStock.into()); // the request's writes are rolled back
    /// }
    /// ```
    #[doc(alias(
        "update_all",
        "bulk_update",
        "set",
        "increment",
        "decrement",
        "stock",
        "atomic",
        "compare_and_set"
    ))]
    #[track_caller]
    pub fn update<A: Assignments<M>>(
        self,
        db: Db,
        change: impl FnOnce(&M::Columns) -> A,
    ) -> impl Future<Output = Result<u64, Error>> + Send {
        let at = Location::caller();
        self.accepting(at);
        let changes = change(&M::columns()).changes();
        watched(M::RUST_NAME, "query().update", at, async move {
            self.everything_said("update", at)?;
            if let Some(set) = changes.iter().find(|set| set.clears_required()) {
                return Err(located(
                    Error::coded(
                        500,
                        DB0054,
                        &[("model", M::RUST_NAME), ("field", set.column)],
                    ),
                    at,
                ));
            }
            // The file columns this writes: the files they hold go to the trash.
            let files = crate::files::file_columns(M::TABLE);
            let targets: Vec<(&'static str, Option<Stored>)> = changes
                .iter()
                .filter(|set| files.contains(&set.column))
                .filter_map(|set| set.file_target())
                .collect();
            let mut select = Sql::of::<M>(db.engine());
            let select_filter = match targets.is_empty() {
                true => String::new(),
                false => self.where_clause(&mut select, None),
            };
            let mut sql = Sql::of::<M>(db.engine());
            let sets = assignments::<M>(&mut sql, changes);
            let filter = self.where_clause(&mut sql, None);
            sql.text = format!("UPDATE {} SET {sets}{filter}", ident(M::TABLE));
            let adopted: Vec<String> = targets
                .iter()
                .filter_map(|(_, new)| match new {
                    Some(Stored::Text(path)) => Some(path.clone()),
                    _ => None,
                })
                .collect();
            crate::files::replacing(db, !targets.is_empty(), adopted, move |db| async move {
                let mut paths = Vec::new();
                for (column, new) in &targets {
                    paths.extend(
                        crate::files::replaced_by(
                            db,
                            M::TABLE,
                            column,
                            &select_filter,
                            select.params.clone(),
                            new.as_ref(),
                        )
                        .await?,
                    );
                }
                Ok((db.run(&sql.text, &sql.params, at).await?, paths))
            })
            .await
        })
    }

    /// Deletes every row the query matches. How many rows were deleted. A row still
    /// referenced by others is refused, `409` (`DB0029`), unless their `#[field(on_delete = …)]`
    /// is `cascade` or `set_null`. Their files go after the commit.
    #[doc(alias("delete_all", "bulk_delete", "destroy_all", "remove"))]
    #[track_caller]
    pub fn delete(self, db: Db) -> impl Future<Output = Result<u64, Error>> + Send {
        let at = Location::caller();
        self.accepting(at);
        watched(M::RUST_NAME, "query().delete", at, async move {
            self.everything_said("delete", at)?;
            let mut sql = Sql::of::<M>(db.engine());
            let filter = self.where_clause(&mut sql, None);
            crate::files::delete_rows(db, M::TABLE, filter, sql.params, at).await
        })
    }

    /// A bulk write has a filter, or says why it writes every row: `DB0026` otherwise.
    fn everything_said(&self, verb: &str, at: &'static Location<'static>) -> Result<(), Error> {
        match self.filters.is_empty() && !self.everything {
            true => Err(located(
                Error::coded(500, DB0026, &[("verb", verb), ("model", M::RUST_NAME)]),
                at,
            )),
            false => Ok(()),
        }
    }

    /// The sort keys, the id last, in the direction of the key before it: an index on these
    /// columns is read in one direction, without a sort.
    fn keys(&self) -> Vec<Sort> {
        let mut keys = self.sorts.clone();
        if !keys.iter().any(|sort| sort.index == 0) {
            keys.push(Sort {
                column: M::COLUMNS[0],
                index: 0,
                nullable: false,
                descending: keys.last().is_some_and(|sort| sort.descending),
                reversed: false,
                near: None,
                related: None,
            });
        }
        keys
    }

    /// The sort keys in the order the rows are read: reversed for the page before a cursor.
    fn reading_keys(&self) -> Vec<Sort> {
        let keys = self.keys();
        match self.backward {
            true => keys.into_iter().map(Sort::reversed).collect(),
            false => keys,
        }
    }

    fn where_clause(&self, sql: &mut Sql, after: Option<Expr>) -> String {
        let mut all: Vec<Expr> = self.filters.clone();
        all.extend(self.scope.clone());
        // A row without a place has no distance, and a row without an area no surface.
        if let Some(measure) = self.measure.as_ref().filter(|m| m.nullable) {
            all.push(Expr::Null {
                column: measure.column,
                null: false,
            });
        }
        all.extend(after);
        match all.is_empty() {
            true => String::new(),
            false => format!(" WHERE {}", sql.expr(&Expr::All(all))),
        }
    }

    /// The rows, each with the values of its sort keys.
    async fn rows(
        self,
        db: Db,
        access: Access,
        limit: Option<u64>,
        after: Option<Expr>,
        at: &'static Location<'static>,
    ) -> Result<(Vec<M>, Vec<Vec<Stored>>), Error> {
        let (models, sorted, _) = self.measured_rows(db, access, limit, after, at).await?;
        Ok((models, sorted))
    }

    /// The rows, each with the values of its sort keys, and the measure `.with_distance(…)` or
    /// `.with_area(…)` reads with each one.
    async fn measured_rows(
        mut self,
        db: Db,
        access: Access,
        limit: Option<u64>,
        after: Option<Expr>,
        at: &'static Location<'static>,
    ) -> Result<(Vec<M>, Vec<Vec<Stored>>, Vec<f64>), Error> {
        self.accepting(at);
        let keys = self.reading_keys();
        let mut sql = Sql::of::<M>(db.engine());
        let measure = self.measure.as_ref().map(|measure| measure.sql(&mut sql));
        let filter = self.where_clause(&mut sql, after);
        // The value of another table is read once, with the row, and the rows are ordered by
        // it: it is the sort value of the cursor.
        let mut related = String::new();
        let order: Vec<String> = keys
            .iter()
            .enumerate()
            .map(|(i, key)| match &key.related {
                Some(subquery) => {
                    related.push_str(&format!(", {} AS balise_sort_{i}", subquery.sql(&mut sql)));
                    key.ordered(format!("balise_sort_{i}"))
                }
                None => key.sql(&mut sql),
            })
            .collect();
        let mut limit = limit.map(|n| format!(" LIMIT {n}")).unwrap_or_default();
        if let Some(offset) = self.offset {
            limit.push_str(&format!(" OFFSET {offset}"));
        }
        // SQLite has no row locks: the transaction holds the database's.
        let lock = match (access, sql.engine) {
            (Access::Lock, Engine::Postgres) => " FOR UPDATE",
            _ => "",
        };
        let measured = measure
            .map(|measure| format!(", {measure} AS balise_measure"))
            .unwrap_or_default();
        sql.text = format!(
            "SELECT {}{measured}{related} FROM {}{filter} ORDER BY {}{limit}{lock}",
            columns::<M>(sql.engine),
            ident(M::TABLE),
            order.join(", ")
        );
        let rows = db.fetch(access, &sql.text, &sql.params, at).await?;
        let mut models = Vec::with_capacity(rows.rows.len());
        let mut sorted = Vec::with_capacity(rows.rows.len());
        let mut measures = Vec::new();
        let others = keys.iter().filter(|key| key.related.is_some()).count();
        for mut row in rows.rows {
            // After the columns and the measure, in the order of the keys.
            let mut others_read = vec![Stored::Null; others];
            for value in others_read.iter_mut().rev() {
                *value = row.pop().unwrap_or(Stored::Null);
            }
            if self.measure.is_some() {
                measures.push(read_measure(row.pop().unwrap_or(Stored::Null), at)?);
            }
            let mut others_read = others_read.into_iter();
            sorted.push(
                keys.iter()
                    .map(|key| match key.related {
                        Some(_) => others_read.next().unwrap_or(Stored::Null),
                        None => row[key.index].clone(),
                    })
                    .collect(),
            );
            models.push(read_row(row, at)?);
        }
        // The relations, once the rows are read: on the transaction when the rows are locked.
        let loaders = std::mem::take(&mut self.loaders);
        load_all(loaders, db, &mut models, at).await?;
        Ok((models, sorted, measures))
    }
}

/// A distance or an area, read with each row of a query.
#[derive(Debug, Clone)]
pub(crate) struct Measure {
    column: &'static str,
    nullable: bool,
    kind: MeasureKind,
}

#[derive(Debug, Clone, Copy)]
enum MeasureKind {
    Distance(Point),
    Area,
}

impl Measure {
    /// The expression that gives it, its point a parameter of `sql`.
    fn sql(&self, sql: &mut Sql) -> String {
        match self.kind {
            MeasureKind::Distance(point) => {
                let param = sql.param(point.store());
                format!("ST_Distance({}, {param}::geography)", ident(self.column))
            }
            MeasureKind::Area => format!("ST_Area({})", ident(self.column)),
        }
    }
}

/// The number a measure gave, in metres or m².
fn read_measure(value: Stored, at: &'static Location<'static>) -> Result<f64, Error> {
    f64::load(value).map_err(|reason| {
        let message = format!("a distance or an area cannot be read: {reason}");
        let fix =
            "Bring the database to the migrations: `balise dev` does it, or start the app again.";
        located(
            Error::coded(
                500,
                balise_core::error_codes::DB0018,
                &[("cause", &message), ("fix", fix)],
            ),
            at,
        )
    })
}

/// A row with what a query measured: `row`, and `value`, its distance in metres from
/// `.with_distance(…)`, or its area in m² from `.with_area(…)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Measured<M> {
    pub row: M,
    pub value: f64,
}

/// A query that reads a distance or an area with each row, `.with_distance(|s| s.location,
/// here)`: read with `.all(db)` after `.limit(n)`, `.first(db)` or `.page_numbered(db, page)`.
#[must_use = "a query runs only with a terminal method: `.page_numbered(db, page)`, `.first(db)`, `.limit(n).all(db)`"]
pub struct Measuring<M, B> {
    query: Query<M, B>,
}

impl<M: Model, B> Measuring<M, B> {
    /// At most `n` rows, for `.all(db)`.
    pub fn limit(self, n: u64) -> Measuring<M, Bounded> {
        Measuring {
            query: self.query.limit(n),
        }
    }

    /// Every row, deliberately, for `.all(db)`: the reason says why, and the audit lists it.
    pub fn unbounded(self, reason: &'static str) -> Measuring<M, Bounded> {
        Measuring {
            query: self.query.unbounded(reason),
        }
    }

    /// The rows with their measure, in the query's order: after `.limit(n)` or
    /// `.unbounded(reason)`.
    #[doc(alias("load", "fetch", "to_vec", "collect"))]
    #[track_caller]
    pub fn all(self, db: Db) -> impl Future<Output = Result<Vec<Measured<M>>, Error>> + Send
    where
        B: IsBounded,
    {
        let at = Location::caller();
        let limit = self.query.limit;
        watched(M::RUST_NAME, "query().all", at, async move {
            self.query.measures(db, limit, at).await
        })
    }

    /// The first row in the query's order with its measure, or `None`.
    #[track_caller]
    pub fn first(self, db: Db) -> impl Future<Output = Result<Option<Measured<M>>, Error>> + Send {
        let at = Location::caller();
        watched(M::RUST_NAME, "query().first", at, async move {
            let mut rows = self.query.measures(db, Some(1), at).await?;
            Ok(rows.pop())
        })
    }

    /// A page of the rows with their measure, by number: `?page=2`. A cursor cannot follow a
    /// distance.
    #[track_caller]
    pub fn page_numbered(
        self,
        db: Db,
        page: PageParams,
    ) -> impl Future<Output = Result<NumberedPage<Measured<M>>, Error>> + Send {
        let at = Location::caller();
        let query = self.query;
        let total = query.count_sql(db.engine());
        watched(M::RUST_NAME, "query().page_numbered", at, async move {
            if page.cursor().is_some() {
                return Err(other_mode(true));
            }
            let number = page.page().unwrap_or(1);
            let per_page = page.per_page() as u64;
            let total = count(db, total, at).await?;
            let mut query = query;
            query.offset = Some(u64::from(number - 1) * per_page);
            let items = query.measures(db, Some(per_page), at).await?;
            Ok(NumberedPage {
                items,
                page: number,
                per_page: per_page as u32,
                total,
                total_pages: total.div_ceil(per_page),
            })
        })
    }
}

impl<M: Model, B> Query<M, B> {
    /// The rows with the distance in metres from a place to `point`, in `.value`: the distances
    /// of each house to the sales around it. Rows without a place, in an `Option<Point>`, are
    /// left out. Read with `.all(db)` after `.limit(n)`, `.first(db)` or
    /// `.page_numbered(db, page)`; order by it with `.order_by(|s| s.location.distance_to(here).asc())`.
    ///
    /// ```ignore
    /// let near = Sale::query()
    ///     .filter(|s| s.location.within(here, 1_000.0))
    ///     .order_by(|s| s.location.distance_to(here).asc())
    ///     .with_distance(|s| s.location, here)
    ///     .page_numbered(db, page)
    ///     .await?;                          // near.items[0].value is in metres
    /// ```
    #[doc(alias(
        "distance",
        "how far",
        "proximity",
        "ST_Distance",
        "nearest",
        "meters",
        "metres"
    ))]
    pub fn with_distance<V: Placed>(
        mut self,
        column: impl FnOnce(&M::Columns) -> Column<M, V>,
        point: Point,
    ) -> Measuring<M, B> {
        let column = column(&M::columns());
        self.measure = Some(Measure {
            column: column.name,
            nullable: column.nullable,
            kind: MeasureKind::Distance(point),
        });
        Measuring { query: self }
    }

    /// The rows with the area of a polygon in m², in `.value`: the surface of a parcel. Rows
    /// without an area, in an `Option<Polygon>`, are left out. Read as `.with_distance(…)`.
    ///
    /// ```ignore
    /// let parcels = Parcel::query().with_area(|p| p.outline).limit(50).all(db).await?;
    /// ```
    #[doc(alias("area", "surface", "square meters", "m2", "size", "ST_Area"))]
    pub fn with_area<V: Areal>(
        mut self,
        column: impl FnOnce(&M::Columns) -> Column<M, V>,
    ) -> Measuring<M, B> {
        let column = column(&M::columns());
        self.measure = Some(Measure {
            column: column.name,
            nullable: column.nullable,
            kind: MeasureKind::Area,
        });
        Measuring { query: self }
    }

    /// The rows with the measure of the query.
    async fn measures(
        self,
        db: Db,
        limit: Option<u64>,
        at: &'static Location<'static>,
    ) -> Result<Vec<Measured<M>>, Error> {
        let (rows, _, values) = self
            .measured_rows(db, Access::Read, limit, None, at)
            .await?;
        Ok(rows
            .into_iter()
            .zip(values)
            .map(|(row, value)| Measured { row, value })
            .collect())
    }
}

/// The number `sql`, a `SELECT count(*)`, reads.
async fn count(db: Db, sql: Sql, at: &'static Location<'static>) -> Result<u64, Error> {
    let rows = db.fetch(Access::Read, &sql.text, &sql.params, at).await?;
    let count = rows
        .rows
        .into_iter()
        .next()
        .and_then(|row| row.into_iter().next());
    Ok(match count {
        Some(Stored::Integer(n)) => n.max(0) as u64,
        _ => 0,
    })
}

/// The number `sql`, a `SELECT count(*)`, would read, as the planner of PostgreSQL estimates
/// it: the rows of the plan of the same query without the count. On SQLite, the count, which
/// it does not estimate. Whether it is an estimate.
async fn estimate(db: Db, sql: Sql, at: &'static Location<'static>) -> Result<(u64, bool), Error> {
    if sql.engine == Engine::Sqlite {
        return Ok((count(db, sql, at).await?, false));
    }
    let text = sql.text.replacen("SELECT count(*)", "EXPLAIN SELECT 1", 1);
    let rows = db.fetch(Access::Read, &text, &sql.params, at).await?;
    // `Seq Scan on orders  (cost=0.00..35.50 rows=2550 width=4)`: the first line is the plan.
    let first = rows
        .rows
        .into_iter()
        .next()
        .and_then(|row| row.into_iter().next());
    let estimated = match first {
        Some(Stored::Text(line)) => line
            .split("rows=")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|rows| rows.parse::<u64>().ok()),
        _ => None,
    };
    match estimated {
        Some(rows) => Ok((rows, true)),
        None => Ok((count(db, sql, at).await?, false)),
    }
}

/// A page of a query, `.page(db, page)`: from its cursor, forwards or backwards.
#[must_use = "it reads the page once awaited: `.page(db, page).await?`"]
pub struct GetPage<M> {
    db: Db,
    query: Query<M, Unbounded>,
    page: PageParams,
    total: Total,
    at: &'static Location<'static>,
}

/// Whether a page counts the rows of the whole list, and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Total {
    None,
    Exact,
    Estimated,
}

impl<M: Model> GetPage<M> {
    /// Counts the rows of the whole list too, in `total`: one more query, which reads every
    /// row the filters keep.
    #[doc(alias("count", "total_count", "with_count"))]
    pub fn with_total(mut self) -> Self {
        self.total = Total::Exact;
        self
    }

    /// The number of rows of the whole list as the database estimates it, in `total`, with
    /// `total_estimated`: for a large table, where counting reads every row. On PostgreSQL, it
    /// is the planner's estimate for the query, without reading the rows; SQLite has none,
    /// and counts.
    #[doc(alias("estimate", "approximate_count", "reltuples"))]
    pub fn with_estimated_total(mut self) -> Self {
        self.total = Total::Estimated;
        self
    }

    async fn read(self) -> Result<Page<M>, Error> {
        let GetPage {
            db,
            mut query,
            page,
            total,
            at,
        } = self;
        if page.page().is_some() {
            return Err(other_mode(false));
        }
        query.accepting(at);
        if query.sorts.iter().any(|sort| sort.near.is_some()) {
            return Err(located(
                Error::coded(500, DB0052, &[("model", M::RUST_NAME)]),
                at,
            ));
        }
        let sorts = query.keys();
        let cursor = match page.cursor() {
            Some(cursor) => Some(cursor::read(cursor, M::TABLE, &sorts)?),
            None => None,
        };
        let total = match total {
            Total::None => None,
            Total::Exact => Some((count(db, query.count_sql(db.engine()), at).await?, false)),
            Total::Estimated => Some(estimate(db, query.count_sql(db.engine()), at).await?),
        };
        // Backwards: the rows before the cursor, read in the other order, then put back.
        let backward = cursor.as_ref().is_some_and(|cursor| cursor.backward);
        query.backward = backward;
        let after = cursor
            .as_ref()
            .map(|cursor| cursor::after(&query.reading_keys(), &cursor.values));
        let per_page = page.per_page() as u64;
        let (mut items, mut raws) = query
            .rows(db, Access::Read, Some(per_page + 1), after, at)
            .await?;
        let beyond = items.len() as u64 > per_page;
        items.truncate(per_page as usize);
        raws.truncate(per_page as usize);
        if backward {
            items.reverse();
            raws.reverse();
        }
        let write = |values: Option<&Vec<Stored>>, backward: bool| {
            values.map(|values| cursor::write(M::TABLE, &sorts, values, backward))
        };
        // Forwards, a page after a cursor has one before; backwards, one after.
        let (next_cursor, prev_cursor) = match backward {
            false => (
                write(raws.last().filter(|_| beyond), false),
                write(raws.first().filter(|_| cursor.is_some()), true),
            ),
            true => (
                write(raws.last(), false),
                write(raws.first().filter(|_| beyond), true),
            ),
        };
        Ok(Page {
            items,
            has_more: next_cursor.is_some(),
            next_cursor,
            prev_cursor,
            total: total.map(|(rows, _)| rows),
            total_estimated: total.is_some_and(|(_, estimated)| estimated),
        })
    }
}

impl<M: Model> IntoFuture for GetPage<M> {
    type Output = Result<Page<M>, Error>;
    type IntoFuture = Pin<Box<dyn Future<Output = Result<Page<M>, Error>> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(watched(M::RUST_NAME, "query().page", self.at, self.read()))
    }
}

/// The ids of a page's rows, `users.ids()`, or of a list a query bounded with `.limit(n)`
/// read: to read what goes with them in one query, `o.user.is_in(users.ids())`. For pages
/// and lists of every model, written by no one: `use balise::prelude::*` brings it.
pub trait PageIds<M> {
    /// The ids of its rows, in its order.
    #[doc(alias("keys", "primary_keys", "id_list"))]
    fn ids(&self) -> Vec<Id<M>>;
}

impl<M: Model> PageIds<M> for Page<M> {
    fn ids(&self) -> Vec<Id<M>> {
        self.items.iter().map(Model::row_id).collect()
    }
}

impl<M: Model> PageIds<M> for NumberedPage<M> {
    fn ids(&self) -> Vec<Id<M>> {
        self.items.iter().map(Model::row_id).collect()
    }
}

impl<M: Model> PageIds<M> for Vec<M> {
    fn ids(&self) -> Vec<Id<M>> {
        self.iter().map(Model::row_id).collect()
    }
}

/// A row of `M`, read from the values of its columns in order: `DB0018` when they do not fit,
/// a database behind its migrations.
pub(crate) fn read_row<M: Model>(
    values: Vec<Stored>,
    at: &'static Location<'static>,
) -> Result<M, Error> {
    M::from_row(values).map_err(|reason| {
        let message = format!("a row of `{}` cannot be read: {reason}", M::TABLE);
        let fix =
            "Bring the database to the migrations: `balise dev` does it, or start the app again.";
        located(
            Error::coded(
                500,
                balise_core::error_codes::DB0018,
                &[("cause", &message), ("fix", fix)],
            ),
            at,
        )
    })
}

/// A row read by id, `Shop::get(db, id)`: a `404` when there is none.
#[must_use = "it reads the row once awaited: `Shop::get(db, id).await?`"]
pub struct Get<M> {
    db: Db,
    id: Id<M>,
    /// The owner whose rows it reads, when the model has owners.
    owner: Option<String>,
    query: Query<M, Unbounded>,
    at: &'static Location<'static>,
}

impl<M: Model> Get<M> {
    /// Loads a relation with the row: `.with(|o| o.shop)`, read with `order.shop.loaded()`.
    #[doc(alias("include", "includes", "preload", "eager_load", "join", "populate"))]
    pub fn with<L: Load<M>>(mut self, relation: impl FnOnce(M::Relations) -> L) -> Self {
        self.query = self.query.with(relation);
        self
    }

    /// The row, locked until the end of the request's transaction: what `update` and
    /// `delete` need. It opens the transaction.
    #[doc(alias("lock", "select_for_update", "with_lock"))]
    pub fn for_update(self) -> ForUpdate<Get<M>> {
        ForUpdate { read: self }
    }

    async fn read(self, access: Access) -> Result<M, Error> {
        let Get {
            db,
            id,
            owner,
            query,
            at,
        } = self;
        let (mut rows, _) = query.rows(db, access, Some(1), None, at).await?;
        if let Some(row) = rows.pop() {
            return Ok(row);
        }
        let error = not_found::<M>(&format!("with id {id}"), at);
        let Some(owner) = owner else {
            return Err(error);
        };
        // For the logs only: the answer is the same, so that the row's existence is not
        // revealed to the user.
        let mut everyone = Query::<M, Unbounded>::scoped(None);
        everyone.filters.push(Expr::Compare {
            column: M::COLUMNS[0],
            op: "=",
            value: id.store(),
        });
        let (others, _) = everyone.rows(db, Access::Read, Some(1), None, at).await?;
        let why = match others.is_empty() {
            true => "there is none",
            false => "it belongs to another user",
        };
        let name = M::RUST_NAME;
        Err(error.with_detail(format!("No {name} with id {id} for {owner}: {why}")))
    }
}

impl<M: Model> IntoFuture for Get<M> {
    type Output = Result<M, Error>;
    type IntoFuture = Pin<Box<dyn Future<Output = Result<M, Error>> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        let read = watched(M::RUST_NAME, "get", self.at, self.read(Access::Read));
        Box::pin(read)
    }
}

/// Rows read by id, `Shop::get_many(db, ids)`: those that exist, in the order of their ids.
#[must_use = "it reads the rows once awaited: `Shop::get_many(db, ids).await?`"]
pub struct GetMany<M> {
    db: Db,
    query: Query<M, Unbounded>,
    at: &'static Location<'static>,
}

impl<M: Model> GetMany<M> {
    /// Loads a relation with the rows: `.with(|o| o.shop)`, read with `order.shop.loaded()`.
    #[doc(alias("include", "includes", "preload", "eager_load", "join", "populate"))]
    pub fn with<L: Load<M>>(mut self, relation: impl FnOnce(M::Relations) -> L) -> Self {
        self.query = self.query.with(relation);
        self
    }
}

impl<M: Model> IntoFuture for GetMany<M> {
    type Output = Result<Vec<M>, Error>;
    type IntoFuture = Pin<Box<dyn Future<Output = Result<Vec<M>, Error>> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(watched(M::RUST_NAME, "get_many", self.at, async move {
            let GetMany { db, query, at } = self;
            query
                .rows(db, Access::Read, None, None, at)
                .await
                .map(|(rows, _)| rows)
        }))
    }
}

/// The only row a query matches, `.one(db)`: a `404` when there is none.
#[must_use = "it reads the row once awaited: `.one(db).await?`"]
pub struct One<M> {
    db: Db,
    query: Query<M, Unbounded>,
    at: &'static Location<'static>,
}

impl<M: Model> One<M> {
    /// The row, locked until the end of the request's transaction.
    #[doc(alias("lock", "select_for_update", "with_lock"))]
    pub fn for_update(self) -> ForUpdate<One<M>> {
        ForUpdate { read: self }
    }

    async fn read(self, access: Access) -> Result<M, Error> {
        let One { db, query, at } = self;
        let (mut rows, _) = query.rows(db, access, Some(1), None, at).await?;
        rows.pop()
            .ok_or_else(|| not_found::<M>("matches the query", at))
    }
}

impl<M: Model> IntoFuture for One<M> {
    type Output = Result<M, Error>;
    type IntoFuture = Pin<Box<dyn Future<Output = Result<M, Error>> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        let read = watched(
            M::RUST_NAME,
            "query().one",
            self.at,
            self.read(Access::Read),
        );
        Box::pin(read)
    }
}

/// The first row of a query, `.first(db)`, or `None`.
#[must_use = "it reads the row once awaited: `.first(db).await?`"]
pub struct First<M> {
    db: Db,
    query: Query<M, Unbounded>,
    at: &'static Location<'static>,
}

impl<M: Model> First<M> {
    /// The row, locked until the end of the request's transaction.
    #[doc(alias("lock", "select_for_update", "with_lock"))]
    pub fn for_update(self) -> ForUpdate<First<M>> {
        ForUpdate { read: self }
    }

    async fn read(self, access: Access) -> Result<Option<M>, Error> {
        let First { db, query, at } = self;
        let (mut rows, _) = query.rows(db, access, Some(1), None, at).await?;
        Ok(rows.pop())
    }
}

impl<M: Model> IntoFuture for First<M> {
    type Output = Result<Option<M>, Error>;
    type IntoFuture = Pin<Box<dyn Future<Output = Result<Option<M>, Error>> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        let read = watched(
            M::RUST_NAME,
            "query().first",
            self.at,
            self.read(Access::Read),
        );
        Box::pin(read)
    }
}

/// A read that locks its row, `.for_update()`: it gives a `Locked<M>`, which `update` and
/// `delete` write.
#[must_use = "it locks the row once awaited: `.for_update().await?`"]
pub struct ForUpdate<R> {
    read: R,
}

impl<M: Model> IntoFuture for ForUpdate<Get<M>> {
    type Output = Result<Locked<M>, Error>;
    type IntoFuture = Pin<Box<dyn Future<Output = Result<Locked<M>, Error>> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        let at = self.read.at;
        let read = watched(M::RUST_NAME, "get", at, self.read.read(Access::Lock));
        Box::pin(async move { read.await.map(Locked::new) })
    }
}

impl<M: Model> IntoFuture for ForUpdate<One<M>> {
    type Output = Result<Locked<M>, Error>;
    type IntoFuture = Pin<Box<dyn Future<Output = Result<Locked<M>, Error>> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        let at = self.read.at;
        let read = watched(
            M::RUST_NAME,
            "query().one",
            at,
            self.read.read(Access::Lock),
        );
        Box::pin(async move { read.await.map(Locked::new) })
    }
}

impl<M: Model> IntoFuture for ForUpdate<First<M>> {
    type Output = Result<Option<Locked<M>>, Error>;
    type IntoFuture = Pin<Box<dyn Future<Output = Result<Option<Locked<M>>, Error>> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        let at = self.read.at;
        let read = self.read.read(Access::Lock);
        Box::pin(watched(M::RUST_NAME, "query().first", at, async move {
            Ok(read.await?.map(Locked::new))
        }))
    }
}

/// `future`, a read or a bulk write of `model`: what its steps take is Balise's (`PERF0012`).
fn watched<F: Future>(
    model: &'static str,
    method: &'static str,
    at: &'static Location<'static>,
    future: F,
) -> impl Future<Output = F::Output> {
    watch::future(watch::Call::Method(model, method), Some(at), future)
}

fn not_found<M: Model>(which: &str, at: &'static Location<'static>) -> Error {
    located(
        Error::coded(404, DB0042, &[("model", M::RUST_NAME), ("which", which)]),
        at,
    )
}

/// Cursors: where the next page starts, as the sort values of the last row of this one.
mod cursor {
    use super::*;
    use balise_core::json::{self, Number, Value};

    /// Where a page starts: after the sort values of a row, or before them, `backward`.
    #[derive(Debug)]
    pub struct Cursor {
        pub values: Vec<Stored>,
        pub backward: bool,
    }

    /// The cursor after the row whose sort values are `row`, the last of a page; before it,
    /// the first of a page, when `backward`.
    pub fn write(table: &str, sorts: &[Sort], row: &[Stored], backward: bool) -> String {
        let values: Vec<Value> = row.iter().map(to_json).collect();
        let direction = if backward { "prev" } else { "next" };
        let mut body = String::new();
        json::write_value(
            &mut body,
            &Value::Array(vec![
                Value::Text(signature(table, sorts)),
                Value::Array(values),
                Value::Text(direction.into()),
            ]),
        );
        let sum = checksum(&body);
        encode(format!("{body}{sum}").as_bytes())
    }

    /// What the cursor says, or the `422` of a cursor that is not one of this list.
    pub fn read(cursor: &str, table: &str, sorts: &[Sort]) -> Result<Cursor, Error> {
        let text = decode(cursor).ok_or_else(invalid_cursor)?;
        let text = String::from_utf8(text).map_err(|_| invalid_cursor())?;
        let split = text.len().checked_sub(16).ok_or_else(invalid_cursor)?;
        let (body, sum) = (text.get(..split), text.get(split..));
        let (Some(body), Some(sum)) = (body, sum) else {
            return Err(invalid_cursor());
        };
        if checksum(body) != sum {
            return Err(invalid_cursor());
        }
        let value = json::parse(body.as_bytes()).map_err(|_| invalid_cursor())?;
        let Value::Array(parts) = value else {
            return Err(invalid_cursor());
        };
        let [
            Value::Text(signed),
            Value::Array(values),
            Value::Text(direction),
        ] = parts.as_slice()
        else {
            return Err(invalid_cursor());
        };
        let backward = match direction.as_str() {
            "next" => false,
            "prev" => true,
            _ => return Err(invalid_cursor()),
        };
        if *signed != signature(table, sorts) || values.len() != sorts.len() {
            return Err(invalid_cursor());
        }
        let values: Vec<Stored> = values
            .iter()
            .map(from_json)
            .collect::<Option<_>>()
            .ok_or_else(invalid_cursor)?;
        Ok(Cursor { values, backward })
    }

    /// Rows after these sort values in the order of `sorts`: the first key past its value,
    /// or equal to it and the next key past, and so on. The first key is bounded alone too,
    /// at its value or past it: the database reads its index from there, where the `OR` of
    /// the keys alone filters every row before, read on each page.
    pub fn after(sorts: &[Sort], values: &[Stored]) -> Expr {
        let mut any = Vec::new();
        for (i, (sort, value)) in sorts.iter().zip(values).enumerate() {
            let mut all: Vec<Expr> = sorts[..i]
                .iter()
                .zip(values)
                .map(|(sort, value)| equal(sort, value))
                .collect();
            all.push(past(sort, value));
            any.push(Expr::All(all));
        }
        let bound = sorts
            .first()
            .zip(values.first())
            .and_then(|(s, v)| bound(s, v));
        match bound {
            Some(bound) => Expr::All(vec![bound, Expr::Any(any)]),
            None => Expr::Any(any),
        }
    }

    /// The key at its value or past it, without empty values: none for an empty value, nor
    /// for a key whose empty values come after the others, which a comparison leaves out, nor
    /// for a value of another table, which has no index to start at.
    fn bound(sort: &Sort, value: &Stored) -> Option<Expr> {
        if *value == Stored::Null || (sort.nullable && !sort.reversed) || sort.related.is_some() {
            return None;
        }
        Some(compare(
            sort,
            if sort.descending != sort.reversed {
                "<="
            } else {
                ">="
            },
            value,
        ))
    }

    /// The key against a value: its column, or the value of another table.
    fn compare(sort: &Sort, op: &'static str, value: &Stored) -> Expr {
        match &sort.related {
            Some(subquery) => Expr::RelatedCompare {
                subquery: subquery.clone(),
                op,
                value: value.clone(),
            },
            None => Expr::Compare {
                column: sort.column,
                op,
                value: value.clone(),
            },
        }
    }

    /// The key is empty, or set.
    fn empty(sort: &Sort, null: bool) -> Expr {
        match &sort.related {
            Some(subquery) => Expr::RelatedNull {
                subquery: subquery.clone(),
                null,
            },
            None => Expr::Null {
                column: sort.column,
                null,
            },
        }
    }

    fn equal(sort: &Sort, value: &Stored) -> Expr {
        match value {
            Stored::Null => empty(sort, true),
            value => compare(sort, "=", value),
        }
    }

    fn past(sort: &Sort, value: &Stored) -> Expr {
        // Read backwards, empty values come first: every value is past one, and nothing
        // empty is past a value.
        if sort.reversed {
            return match value {
                Stored::Null => empty(sort, false),
                value => compare(sort, if sort.descending { ">" } else { "<" }, value),
            };
        }
        // Empty values come last: nothing is past one but other empty values, sorted by the
        // next key.
        if *value == Stored::Null {
            return Expr::Nothing;
        }
        let past = compare(sort, if sort.descending { "<" } else { ">" }, value);
        match sort.nullable {
            true => Expr::Any(vec![past, empty(sort, true)]),
            false => past,
        }
    }

    /// What the cursor is for: the table and its order, so that it is not used elsewhere. The
    /// order by a value of another table is its shape, never the values of its filter: they
    /// change from one request to the next, and the cursor must still be read.
    fn signature(table: &str, sorts: &[Sort]) -> String {
        let keys: Vec<String> = sorts
            .iter()
            .map(|sort| {
                let key = match &sort.related {
                    Some(subquery) => subquery.shape(),
                    None => sort.column.to_string(),
                };
                format!("{key}{}", if sort.descending { "-" } else { "+" })
            })
            .collect();
        checksum(&format!("{table}:{}", keys.join(",")))
    }

    fn to_json(value: &Stored) -> Value {
        let tagged = |tag: &str, value: Value| Value::Array(vec![Value::Text(tag.into()), value]);
        match value {
            Stored::Null => Value::Null,
            Stored::Bool(b) => tagged("b", Value::Bool(*b)),
            Stored::Integer(n) => tagged("i", Value::Number(Number::Integer(*n))),
            Stored::Float(n) => tagged("f", Value::Number(Number::Float(*n))),
            Stored::Text(text) => tagged("t", Value::Text(text.clone())),
            Stored::Bytes(bytes) => tagged("x", Value::Text(hex(bytes))),
            Stored::Uuid(bits) => tagged("u", Value::Text(format!("{bits:032x}"))),
            Stored::DateTime(at) => tagged("d", Value::Number(Number::Integer(at.as_micros()))),
            Stored::Date(date) => tagged(
                "c",
                Value::Number(Number::Integer(date.days_since_epoch().into())),
            ),
            Stored::Time(time) => tagged(
                "h",
                Value::Number(Number::Integer(time.micros_since_midnight())),
            ),
            Stored::List(items) => tagged("l", Value::Array(items.iter().map(to_json).collect())),
        }
    }

    fn from_json(value: &Value) -> Option<Stored> {
        let Value::Array(pair) = value else {
            return (*value == Value::Null).then_some(Stored::Null);
        };
        let [Value::Text(tag), value] = pair.as_slice() else {
            return None;
        };
        let integer = |value: &Value| match value {
            Value::Number(Number::Integer(n)) => Some(*n),
            Value::Number(Number::Unsigned(n)) => i64::try_from(*n).ok(),
            _ => None,
        };
        Some(match (tag.as_str(), value) {
            ("b", Value::Bool(b)) => Stored::Bool(*b),
            ("i", value) => Stored::Integer(integer(value)?),
            ("f", Value::Number(Number::Float(n))) => Stored::Float(*n),
            ("f", value) => Stored::Float(integer(value)? as f64),
            ("t", Value::Text(text)) => Stored::Text(text.clone()),
            ("x", Value::Text(text)) => Stored::Bytes(unhex(text)?),
            ("u", Value::Text(text)) => Stored::Uuid(u128::from_str_radix(text, 16).ok()?),
            ("d", value) => {
                Stored::DateTime(balise_core::time::DateTime::from_micros(integer(value)?)?)
            }
            ("c", value) => Stored::Date(balise_core::time::Date::from_days_since_epoch(
                i32::try_from(integer(value)?).ok()?,
            )?),
            ("h", value) => Stored::Time(balise_core::time::Time::from_micros_since_midnight(
                integer(value)?,
            )?),
            ("l", Value::Array(items)) => {
                Stored::List(items.iter().map(from_json).collect::<Option<_>>()?)
            }
            _ => return None,
        })
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn unhex(text: &str) -> Option<Vec<u8>> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
            .collect()
    }

    /// FNV-1a: whether the cursor was changed, not a protection: a client reads only what
    /// its query lets it read, whatever cursor it sends.
    fn checksum(text: &str) -> String {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in text.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        format!("{hash:016x}")
    }

    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

    /// Base64 for URLs, without padding.
    fn encode(bytes: &[u8]) -> String {
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let n = chunk
                .iter()
                .enumerate()
                .fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
            for i in 0..=chunk.len() {
                out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
            }
        }
        out
    }

    fn decode(text: &str) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        for chunk in text.as_bytes().chunks(4) {
            if chunk.len() == 1 {
                return None;
            }
            let mut n = 0u32;
            for (i, c) in chunk.iter().enumerate() {
                let value = ALPHABET.iter().position(|a| a == c)? as u32;
                n |= value << (18 - 6 * i);
            }
            for i in 0..chunk.len() - 1 {
                out.push((n >> (16 - 8 * i)) as u8);
            }
        }
        Some(out)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn sorts() -> Vec<Sort> {
            vec![
                Sort {
                    column: "created_at",
                    index: 3,
                    nullable: true,
                    descending: true,
                    reversed: false,
                    near: None,
                    related: None,
                },
                Sort {
                    column: "id",
                    index: 0,
                    nullable: false,
                    descending: false,
                    reversed: false,
                    near: None,
                    related: None,
                },
            ]
        }

        #[test]
        fn a_cursor_reads_back_and_refuses_changes() {
            for bytes in [&b""[..], b"a", b"ab", b"abc", b"abcd"] {
                assert_eq!(decode(&encode(bytes)).as_deref(), Some(bytes));
            }
            let last = [Stored::Null, Stored::Uuid(7)];
            let cursor = write("orders", &sorts(), &last, true);
            assert!(read(&cursor, "orders", &sorts()).unwrap().backward);
            assert!(read(&cursor, "shops", &sorts()).is_err());
            assert!(read(&cursor, "orders", &sorts()[1..]).is_err());
            let mut changed = cursor.clone().into_bytes();
            changed[4] = if changed[4] == b'A' { b'B' } else { b'A' };
            let changed = String::from_utf8(changed).unwrap();
            assert_eq!(
                read(&changed, "orders", &sorts()).unwrap_err().status(),
                422
            );
        }

        /// The latest visit from `at`, by the properties' ids.
        fn next_visit(at: i64, op: &'static str) -> Sort {
            Sort::of_related(
                Subquery {
                    aggregate: "MIN",
                    table: "visits",
                    key: "property_id",
                    value: "starts_at",
                    parent: "properties",
                    parent_id: "id",
                    filter: Some(Expr::Compare {
                        column: "starts_at",
                        op,
                        value: Stored::Integer(at),
                    }),
                    casts: &[],
                },
                false,
            )
        }

        #[test]
        fn a_cursor_of_a_related_key_holds_its_shape_never_the_values_of_its_filter() {
            let id = sorts().remove(1);
            let list = |at, op| vec![next_visit(at, op), id.clone()];
            let last = [Stored::Integer(40), Stored::Uuid(7)];
            let cursor = write("properties", &list(10, ">="), &last, false);
            // Another request, later: the same list.
            let read_later = read(&cursor, "properties", &list(99, ">=")).unwrap();
            assert_eq!(read_later.values, last);
            // Another comparison, another aggregate, or a plain column is another list.
            assert!(read(&cursor, "properties", &list(10, ">")).is_err());
            let mut max = list(10, ">=");
            let min = max[0].related.as_deref().unwrap().clone();
            max[0] = Sort::of_related(
                Subquery {
                    aggregate: "MAX",
                    ..min
                },
                false,
            );
            assert!(read(&cursor, "properties", &max).is_err());
            assert!(read(&cursor, "properties", &sorts()).is_err());
        }

        #[test]
        fn rows_after_a_related_value_compare_the_subquery_without_a_bound() {
            let keys = [next_visit(10, ">="), sorts().remove(1)];
            let after = after(&keys, &[Stored::Integer(40), Stored::Uuid(7)]);
            let mut sql = Sql::new(Engine::Sqlite);
            let text = sql.expr(&after);
            let key = "(SELECT MIN(balise_related.starts_at) FROM visits AS balise_related WHERE balise_related.property_id = properties.id AND starts_at >= ?";
            // Past the value, or empty, or equal and past the id: the key is read for each
            // comparison, with the filter's value each time, and not bounded alone, since it
            // has no index to start at.
            assert_eq!(text.matches(key).count(), 3, "{text}");
            assert_eq!(sql.params.len(), 6, "{text}");
            assert!(text.starts_with("(("), "{text}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(len: usize) -> Sql {
        let mut sql = Sql::new(Engine::Postgres);
        let values = (0..len as i64).map(Stored::Integer).collect();
        sql.text = sql.expr(&Expr::In {
            column: "id",
            values,
        });
        sql
    }

    #[test]
    fn a_list_is_padded_to_a_power_of_two() {
        let sql = listed(3);
        assert_eq!(sql.text, "id IN ($1, $2, $3, $4)");
        assert_eq!(sql.params.last(), Some(&Stored::Integer(2)));
        assert_eq!(listed(1).params.len(), 1);
        assert_eq!(listed(5).params.len(), 8);
        assert_eq!(listed(PADDED_IN).params.len(), PADDED_IN);
        assert_eq!(listed(PADDED_IN + 1).params.len(), PADDED_IN + 1);
        let lengths: std::collections::BTreeSet<usize> = (1..=PADDED_IN).map(padded).collect();
        assert_eq!(lengths.len(), 14);
    }

    struct Spot;

    struct Visit;

    #[test]
    fn a_sort_by_related_rows_is_a_correlated_subquery_with_its_own_parameters() {
        let at = DateTime::from_micros(1_700_000_000_000_000).unwrap();
        let next = |engine| {
            let mut sql = Sql::new(engine);
            let starts = Column::<Visit, DateTime>::new("starts_at", 2, false);
            let key = Sort::of_related(
                Subquery {
                    aggregate: "MIN",
                    table: "visits",
                    key: "property_id",
                    value: "starts_at",
                    parent: "properties",
                    parent_id: "id",
                    filter: Some(starts.gte(at).0),
                    casts: &[],
                },
                false,
            );
            let text = key.sql(&mut sql);
            (text, sql.params.len())
        };
        for (engine, mark) in [(Engine::Postgres, "$1"), (Engine::Sqlite, "?1")] {
            assert_eq!(
                next(engine),
                (
                    format!(
                        "(SELECT MIN(balise_related.starts_at) FROM visits AS balise_related WHERE balise_related.property_id = properties.id AND starts_at >= {mark}) ASC NULLS LAST"
                    ),
                    1
                ),
                "{engine:?}"
            );
        }
    }

    #[test]
    fn places_are_asked_of_postgis_with_one_parameter_each() {
        let here = Point::lat_lon(48.85, 2.35).unwrap();
        let zone = Polygon::circle(here, 100.0).unwrap();
        let places = Column::<Spot, Point>::new("location", 1, false);
        let areas = Column::<Spot, Polygon>::new("outline", 2, true);
        let text = |condition: Condition, engine| {
            let mut sql = Sql::new(engine);
            let text = sql.expr(&condition.0);
            (text, sql.params.len())
        };
        let pg = Engine::Postgres;
        assert_eq!(
            text(places.within(here, 500.0), pg),
            ("ST_DWithin(location, $1::geography, $2)".to_string(), 2)
        );
        assert_eq!(
            text(places.inside(&zone), pg),
            ("ST_Covers($1::geography, location)".to_string(), 1)
        );
        assert_eq!(
            text(areas.intersects(&zone), pg),
            ("ST_Intersects(outline, $1::geography)".to_string(), 1)
        );
        assert_eq!(
            text(areas.contains(here), pg),
            ("ST_Covers(outline, $1::geography)".to_string(), 1)
        );
        // A radius that is no distance matches nothing; SQLite has no places.
        assert_eq!(text(places.within(here, -1.0), pg).0, "1 = 0");
        assert_eq!(text(places.within(here, f64::NAN), pg).0, "1 = 0");
        assert_eq!(text(places.within(here, 5.0), Engine::Sqlite).0, "1 = 0");

        let mut sql = Sql::new(pg);
        let nearest = places.distance_to(here).asc();
        assert_eq!(
            nearest.sql(&mut sql),
            "ST_Distance(location, $1::geography) ASC"
        );
        let optional = Column::<Spot, Option<Point>>::new("spot", 3, true);
        assert_eq!(
            optional.distance_to(here).desc().sql(&mut sql),
            "ST_Distance(spot, $2::geography) DESC NULLS LAST"
        );
    }
}
