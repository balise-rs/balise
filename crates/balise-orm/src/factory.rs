//! Factories: `Order::fake()`, a valid row of fake values, written by `.create(db)`. Each
//! model has one, derived from its declaration: tests and seeds only say what matters. Dev
//! and test builds only.

use std::future::Future;
use std::panic::Location;
use std::pin::Pin;

use balise_core::error::Error;
use balise_core::error_codes::DB0053;
use balise_core::fake::{self, Faker};
use balise_core::geo::Point;

use crate::db::Db;
use crate::id::Id;
use crate::model::{Model, Owned};
use crate::owner::Owner;

/// What `#[derive(Model)]` writes for its factory.
#[doc(hidden)]
pub trait FakeModel: Model {
    /// A row of fake values, its references to parents unset.
    fn fake_row(faker: &mut Faker) -> Self;

    /// Gives the row to the owner of these bits: its field that refers to the owner.
    fn own(row: &mut Self, owner: u128);

    /// Creates a parent for each reference still unset, with its own factory: the one the
    /// model is owned through belongs to `owner`.
    fn parents(
        row: &mut Self,
        db: Db,
        owner: Option<u128>,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + '_>>;
}

/// What `.set(|o| …)` gives: it runs on each row.
type Setter<'a, M> = Box<dyn FnMut(&mut M) + Send + 'a>;

/// The factory of a model: `Order::fake()`. Its fields are set with `.set(|o| …)`, its
/// owner with `.owned_by(owner)`; `.create(db)` writes it, creating the parents it refers to
/// unless they are given.
///
/// ```ignore
/// let order = Order::fake().set(|o| o.quantity = 3).create(db).await?;
/// let orders = Order::fake().set(|o| o.shop = shop.id.into()).create_many(db, 20).await?;
/// ```
#[doc(alias("factory", "fixture", "faker", "seed", "build", "factory_bot"))]
pub struct Fake<'a, M> {
    sets: Vec<Setter<'a, M>>,
    owner: Option<u128>,
    around: Option<(Point, f64)>,
}

impl<'a, M: FakeModel> Fake<'a, M> {
    #[doc(hidden)]
    pub fn new() -> Fake<'a, M> {
        Fake {
            sets: Vec::new(),
            owner: None,
            around: None,
        }
    }

    /// Draws the places and areas of its rows (`Point`, `Polygon`) within `metres` of
    /// `center`: `Sale::fake().around(house.location, 500.0)`, so that each is at most 500 m
    /// from the house. Without it they are drawn within 10 km of 0°N 0°E. A reference
    /// created for the row (a parent) has its own factory and draws there.
    #[doc(alias("near", "nearby", "reference point", "center", "radius", "location"))]
    pub fn around(mut self, center: Point, metres: f64) -> Fake<'a, M> {
        self.around = Some((center, metres));
        self
    }

    /// Sets fields over the fake values: `.set(|o| o.quantity = 3)`. A reference set here
    /// creates no parent: `.set(|o| o.shop = shop.id.into())`.
    pub fn set(mut self, set: impl FnMut(&mut M) + Send + 'a) -> Fake<'a, M> {
        self.sets.push(Box::new(set));
        self
    }

    /// The row belongs to `owner`: `.owned_by(&user)`. Without it, a new owner is created.
    pub fn owned_by(mut self, owner: impl Into<Owner<<M as Owned>::Owner>>) -> Fake<'a, M>
    where
        M: Owned,
    {
        self.owner = Some(owner.into().id().bits());
        self
    }

    #[doc(hidden)]
    pub fn owner_bits(mut self, owner: Option<u128>) -> Fake<'a, M> {
        self.owner = owner;
        self
    }

    /// Writes the row, and returns it as written.
    #[track_caller]
    pub fn create(self, db: Db) -> impl Future<Output = Result<M, Error>> + Send + 'a {
        let at = Location::caller();
        async move {
            let mut rows = self.write(db, 1, at).await?;
            Ok(rows.pop().expect("one row written"))
        }
    }

    /// Writes `count` rows, each with its own fake values, in one insert.
    #[track_caller]
    pub fn create_many(
        self,
        db: Db,
        count: usize,
    ) -> impl Future<Output = Result<Vec<M>, Error>> + Send + 'a {
        let at = Location::caller();
        self.write(db, count, at)
    }

    async fn write(
        mut self,
        db: Db,
        count: usize,
        at: &'static Location<'static>,
    ) -> Result<Vec<M>, Error> {
        if let Some((_, metres)) = self.around
            && !(metres.is_finite() && metres > 0.0)
        {
            let metres = metres.to_string();
            return Err(Error::coded(500, DB0053, &[("metres", &metres)]).at(at.file(), at.line()));
        }
        let mut rows = Vec::with_capacity(count);
        for _ in 0..count {
            let mut row = match self.around {
                Some((center, metres)) => fake::with_around(center, metres, M::fake_row),
                None => fake::with(M::fake_row),
            };
            if let Some(owner) = self.owner {
                M::own(&mut row, owner);
            }
            for set in &mut self.sets {
                set(&mut row);
            }
            M::parents(&mut row, db, self.owner).await?;
            rows.push(row.to_row());
        }
        crate::write::insert::<M>(db, rows, at).await
    }
}

/// A new id: a reference to a row the test creates is set with `.set(…)`.
impl<T: Model> fake::Fake for Id<T> {
    fn fake(_: &mut Faker, _: &fake::Hint) -> Id<T> {
        Id::new()
    }
}

/// An id in a test's body, as a client sends it.
impl<T: Model> balise_core::wire::SendJson for Id<T> {
    fn write_sent(&self, out: &mut String) {
        balise_core::output::OutputValue::write_json(self, out);
    }
}

/// An id in a response, read back.
impl<T: Model> balise_core::wire::ReadJson for Id<T> {
    fn read_json(value: balise_core::json::Value) -> Result<Id<T>, String> {
        let found = value.kind();
        <Id<T> as balise_core::input::InputValue>::from_json(value).ok_or_else(|| {
            format!(
                "expected {}, found {found}",
                <Id<T> as balise_core::input::InputValue>::expected()
            )
        })
    }
}

balise_core::__register_data_reset!(DATA_RESET, || Box::pin(reset()));

/// Deletes every row of the models' tables, children first: before a dataset is loaded.
async fn reset() -> Result<(), Error> {
    use balise_core::task::FromTask;
    let db = Db::from_task().await?;
    let engine = db.engine();
    // A startup check already reported models Balise cannot store.
    let Ok(tables) = crate::schema::tables(engine) else {
        return Ok(());
    };
    let mut left: Vec<&crate::schema::Table> = tables.iter().collect();
    while !left.is_empty() {
        // A table no other one left refers to; any, when they refer to each other.
        let referred = |name: &str| {
            left.iter().any(|other| {
                other.name != name && other.columns.iter().any(|c| c.references == Some(name))
            })
        };
        let next = left.iter().position(|t| !referred(t.name)).unwrap_or(0);
        let table = left.remove(next);
        let sql = format!("DELETE FROM {}", crate::sql::ident(table.name));
        db.run(&sql, &[], Location::caller()).await?;
    }
    Ok(())
}
