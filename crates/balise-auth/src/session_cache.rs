//! The sessions read lately, kept in memory for `session.cache`: most requests of a signed-in
//! user then skip the read of `balise_sessions`. Per process: a session revoked here is
//! forgotten at once, and on another instance after at most `session.cache`.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use crate::session::Found;
use crate::settings::settings;

/// How many sessions are kept: a bound for the memory, about 2.5 MB. Past it, the expired
/// ones go, then all if none was expired.
const MAX_ENTRIES: usize = 10_000;

struct Entry {
    found: Found,
    expires: Instant,
}

struct Cache {
    entries: HashMap<String, Entry>,
    /// Counts the invalidations, so that a read begun before one is not kept after it.
    generation: u64,
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(|| {
    Mutex::new(Cache {
        entries: HashMap::new(),
        generation: 0,
    })
});

fn cache() -> std::sync::MutexGuard<'static, Cache> {
    CACHE.lock().unwrap_or_else(|e| e.into_inner())
}

fn ttl() -> Duration {
    settings(|s| s.cache)
}

/// The session of a token hash read lately, while it is kept.
pub(crate) fn get(hash: &str) -> Option<Found> {
    if ttl().is_zero() {
        return None;
    }
    get_at(&mut cache(), hash, Instant::now())
}

/// Where a read begins: what `put` is given, to know whether an invalidation came since.
pub(crate) fn generation() -> u64 {
    cache().generation
}

/// Keeps a session read from the database, unless it was invalidated since the read began.
pub(crate) fn put(hash: &str, found: &Found, read_at: u64) {
    let ttl = ttl();
    if !ttl.is_zero() {
        put_at(&mut cache(), hash, found, read_at, Instant::now(), ttl);
    }
}

/// The session's last request was written.
pub(crate) fn seen(hash: &str, last_seen_at: balise_core::time::DateTime) {
    if let Some(entry) = cache().entries.get_mut(hash) {
        entry.found.last_seen_at = last_seen_at;
    }
}

/// Forgets a session: it ended.
pub(crate) fn remove(hash: &str) {
    let mut cache = cache();
    cache.generation += 1;
    cache.entries.remove(hash);
}

/// Forgets every session of a user, by its id as `sign_in` was given it.
pub(crate) fn remove_user(user: &str) {
    let mut cache = cache();
    cache.generation += 1;
    cache.entries.retain(|_, entry| entry.found.user_id != user);
}

fn get_at(cache: &mut Cache, hash: &str, now: Instant) -> Option<Found> {
    match cache.entries.get(hash) {
        Some(entry) if entry.expires > now => Some(entry.found.clone()),
        Some(_) => {
            cache.entries.remove(hash);
            None
        }
        None => None,
    }
}

fn put_at(cache: &mut Cache, hash: &str, found: &Found, read_at: u64, now: Instant, ttl: Duration) {
    if cache.generation != read_at {
        return;
    }
    if cache.entries.len() >= MAX_ENTRIES && !cache.entries.contains_key(hash) {
        cache.entries.retain(|_, entry| entry.expires > now);
        if cache.entries.len() >= MAX_ENTRIES {
            cache.entries.clear();
        }
    }
    cache.entries.insert(
        hash.to_string(),
        Entry {
            found: found.clone(),
            expires: now + ttl,
        },
    );
}

#[cfg(test)]
mod tests {
    use balise_core::time::DateTime;

    use super::*;

    fn empty() -> Cache {
        Cache {
            entries: HashMap::new(),
            generation: 0,
        }
    }

    fn found(user: &str) -> Found {
        Found {
            user_id: user.to_string(),
            created_at: DateTime::now(),
            last_seen_at: DateTime::now(),
        }
    }

    #[test]
    fn a_session_is_kept_for_its_time_only() {
        let (mut cache, now) = (empty(), Instant::now());
        let ttl = Duration::from_secs(10);
        put_at(&mut cache, "a", &found("u1"), 0, now, ttl);
        let at = |s| now + Duration::from_secs(s);
        assert_eq!(get_at(&mut cache, "a", at(9)).unwrap().user_id, "u1");
        assert!(get_at(&mut cache, "a", at(10)).is_none());
        assert!(cache.entries.is_empty(), "an expired session goes");
        assert!(get_at(&mut cache, "b", now).is_none());
    }

    #[test]
    fn a_read_begun_before_an_invalidation_is_not_kept() {
        let (mut cache, now) = (empty(), Instant::now());
        cache.generation += 1;
        put_at(
            &mut cache,
            "a",
            &found("u1"),
            0,
            now,
            Duration::from_secs(10),
        );
        assert!(cache.entries.is_empty());
        put_at(
            &mut cache,
            "a",
            &found("u1"),
            1,
            now,
            Duration::from_secs(10),
        );
        assert_eq!(cache.entries.len(), 1);
    }

    #[test]
    fn the_cache_is_bounded() {
        let (mut cache, now) = (empty(), Instant::now());
        let ttl = Duration::from_secs(10);
        for n in 0..MAX_ENTRIES {
            put_at(&mut cache, &n.to_string(), &found("u"), 0, now, ttl);
        }
        assert_eq!(cache.entries.len(), MAX_ENTRIES);
        // Once the first are expired, they go to make room.
        let later = now + Duration::from_secs(11);
        put_at(&mut cache, "new", &found("u"), 0, later, ttl);
        assert_eq!(cache.entries.len(), 1);
        // None expired: all go.
        cache.entries.clear();
        for n in 0..MAX_ENTRIES {
            put_at(&mut cache, &n.to_string(), &found("u"), 0, later, ttl);
        }
        put_at(&mut cache, "last", &found("u"), 0, later, ttl);
        assert_eq!(cache.entries.len(), 1);
    }
}
