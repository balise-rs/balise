//! Connections to the database, `size` at most, opened when needed and kept for the next
//! request. A request that finds none free waits `pool_wait`, then fails with `DB0019`: the
//! database is busy, not down. A connection the server closed is dropped.
//!
//! PostgreSQL has one pool; SQLite has two: its writer, a pool of one held by a transaction,
//! and its readers, which WAL lets read while the writer writes.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use balise_core::event::Event;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// A connection a pool keeps.
pub(crate) trait Pooled: Send + 'static {
    /// Whether the server closed it: it is dropped instead of given again.
    fn is_closed(&self) -> bool;
}

/// How a pool opens a connection: `DB0003` when it cannot.
pub(crate) type Opener<C> =
    Box<dyn Fn() -> Pin<Box<dyn Future<Output = Result<C, Event>> + Send>> + Send + Sync>;

pub(crate) struct Pool<C> {
    inner: Arc<Inner<C>>,
}

struct Inner<C> {
    idle: Mutex<Vec<C>>,
    permits: Arc<Semaphore>,
    wait: Duration,
    open: Opener<C>,
}

/// Why no connection was given.
pub(crate) enum Unavailable {
    /// Every connection was in use for `pool_wait`.
    Busy(Duration),
    /// A new one could not open: `DB0003`.
    Unreachable(Box<Event>),
}

/// A connection taken from the pool, given back when dropped.
pub(crate) struct Lease<C: Pooled> {
    pool: Arc<Inner<C>>,
    connection: Option<C>,
    _permit: OwnedSemaphorePermit,
}

impl<C: Pooled> Pool<C> {
    /// A pool of `size` connections, which starts with `first` when given.
    pub fn new(size: u32, wait: Duration, first: Option<C>, open: Opener<C>) -> Pool<C> {
        Pool {
            inner: Arc::new(Inner {
                idle: Mutex::new(first.into_iter().collect()),
                permits: Arc::new(Semaphore::new(size as usize)),
                wait,
                open,
            }),
        }
    }

    pub async fn get(&self) -> Result<Lease<C>, Unavailable> {
        let inner = &self.inner;
        let permit = tokio::time::timeout(inner.wait, inner.permits.clone().acquire_owned())
            .await
            .map_err(|_| Unavailable::Busy(inner.wait))?
            .expect("the pool's semaphore is never closed");
        let idle = {
            let mut idle = inner.idle.lock().unwrap_or_else(|e| e.into_inner());
            idle.retain(|connection| !connection.is_closed());
            idle.pop()
        };
        let connection = match idle {
            Some(connection) => connection,
            None => (inner.open)()
                .await
                .map_err(|event| Unavailable::Unreachable(Box::new(event)))?,
        };
        Ok(Lease {
            pool: inner.clone(),
            connection: Some(connection),
            _permit: permit,
        })
    }
}

impl<C: Pooled> Lease<C> {
    /// Closes the connection instead of giving it back: what is left of a transaction that
    /// did not end goes with it.
    #[cfg(feature = "postgres")]
    pub fn discard(mut self) {
        self.connection = None;
    }
}

impl<C: Pooled> std::ops::Deref for Lease<C> {
    type Target = C;

    fn deref(&self) -> &C {
        self.connection.as_ref().expect("held until dropped")
    }
}

impl<C: Pooled> Drop for Lease<C> {
    fn drop(&mut self) {
        if let Some(connection) = self.connection.take()
            && !connection.is_closed()
        {
            let mut idle = self.pool.idle.lock().unwrap_or_else(|e| e.into_inner());
            idle.push(connection);
        }
    }
}
