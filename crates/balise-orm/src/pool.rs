//! The connections to PostgreSQL: `pool_size` at most, opened when needed and kept for the
//! next request. A request that finds none free waits `pool_wait`, then fails with
//! `DB0019`: the database is busy, not down. A connection the server closed is dropped.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use balise_core::event::Event;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::database::{Address, Connection};
use crate::schema::Engine;

pub struct Pool {
    address: Address,
    idle: Mutex<Vec<tokio_postgres::Client>>,
    permits: Arc<Semaphore>,
    wait: Duration,
}

/// Why no connection was given.
pub enum Unavailable {
    /// Every connection was in use for `pool_wait`.
    Busy(Duration),
    /// A new one could not open: `DB0003`.
    Unreachable(Box<Event>),
}

/// A connection taken from the pool, given back when dropped.
pub struct Lease<'a> {
    pool: &'a Pool,
    client: Option<tokio_postgres::Client>,
    _permit: OwnedSemaphorePermit,
}

impl Pool {
    /// A pool that starts with `first`, the connection the migrations used.
    pub fn new(address: Address, size: u32, wait: Duration, first: tokio_postgres::Client) -> Pool {
        Pool {
            address,
            idle: Mutex::new(vec![first]),
            permits: Arc::new(Semaphore::new(size as usize)),
            wait,
        }
    }

    pub async fn get(&self) -> Result<Lease<'_>, Unavailable> {
        let permit = tokio::time::timeout(self.wait, self.permits.clone().acquire_owned())
            .await
            .map_err(|_| Unavailable::Busy(self.wait))?
            .expect("the pool's semaphore is never closed");
        let idle = {
            let mut idle = self.idle.lock().unwrap_or_else(|e| e.into_inner());
            idle.retain(|client| !client.is_closed());
            idle.pop()
        };
        let client = match idle {
            Some(client) => client,
            None => match Connection::open(&self.address, Engine::Postgres).await {
                Ok(Connection::Postgres(client)) => client,
                #[allow(unreachable_patterns)]
                Ok(_) => unreachable!("a PostgreSQL address opens a PostgreSQL connection"),
                Err(event) => return Err(Unavailable::Unreachable(Box::new(event))),
            },
        };
        Ok(Lease {
            pool: self,
            client: Some(client),
            _permit: permit,
        })
    }
}

impl std::ops::Deref for Lease<'_> {
    type Target = tokio_postgres::Client;

    fn deref(&self) -> &tokio_postgres::Client {
        self.client.as_ref().expect("held until dropped")
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Some(client) = self.client.take()
            && !client.is_closed()
        {
            let mut idle = self.pool.idle.lock().unwrap_or_else(|e| e.into_inner());
            idle.push(client);
        }
    }
}
