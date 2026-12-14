//! Responses computed from the live edge, shared between viewers until the world's data next changes.
//!
//! Every update makes each open dashboard refetch the same few queries at once. Entries are grouped by
//! world and keyed by the world's revision (see [`super::hub::Snapshot::revision`]); concurrent requests for
//! the same key wait for one computation instead of each running the query.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::OnceCell;

/// Most distinct queries kept per world and revision; beyond that, requests are computed but not stored.
const MAX_ENTRIES: usize = 256;

pub struct LiveCache<V> {
    worlds: Mutex<HashMap<String, Generation<V>>>,
}

struct Generation<V> {
    revision: u64,
    entries: HashMap<String, Arc<OnceCell<V>>>,
}

impl<V> Default for LiveCache<V> {
    fn default() -> Self {
        LiveCache { worlds: Mutex::default() }
    }
}

impl<V: Clone> LiveCache<V> {
    pub async fn get_or_try_init<E, F, Fut>(&self, world: &str, revision: u64, key: String, init: F) -> Result<V, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<V, E>>,
    {
        match self.cell(world, revision, key) {
            Some(cell) => cell.get_or_try_init(init).await.cloned(),
            None => init().await,
        }
    }

    /// The shared cell for this key, or None if the result must not be stored: the revision is older than
    /// the cached one (a request that raced an update) or the generation is full.
    fn cell(&self, world: &str, revision: u64, key: String) -> Option<Arc<OnceCell<V>>> {
        let mut worlds = self.worlds.lock().unwrap_or_else(PoisonError::into_inner);
        let generation =
            worlds.entry(world.to_owned()).or_insert_with(|| Generation { revision, entries: HashMap::new() });
        if revision < generation.revision {
            return None;
        }
        if revision > generation.revision {
            *generation = Generation { revision, entries: HashMap::new() };
        }
        let full = generation.entries.len() >= MAX_ENTRIES;
        match generation.entries.get(&key) {
            Some(cell) => Some(cell.clone()),
            None if full => None,
            None => Some(generation.entries.entry(key).or_default().clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    async fn get(cache: &LiveCache<u64>, revision: u64, key: &str, calls: &AtomicUsize) -> u64 {
        cache
            .get_or_try_init("w", revision, key.to_owned(), || async {
                calls.fetch_add(1, Ordering::SeqCst);
                tokio::task::yield_now().await;
                Ok::<_, ()>(revision)
            })
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn concurrent_requests_share_one_computation_per_revision() {
        let cache = LiveCache::default();
        let calls = AtomicUsize::new(0);
        let results = futures_util::future::join_all((0..50).map(|_| get(&cache, 1, "rates", &calls))).await;
        assert!(results.iter().all(|&r| r == 1));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // A different query is its own entry; a new revision drops the old ones.
        get(&cache, 1, "series", &calls).await;
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(get(&cache, 2, "rates", &calls).await, 2);
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        // A request still holding an older revision is answered but does not replace newer entries.
        assert_eq!(get(&cache, 1, "rates", &calls).await, 1);
        assert_eq!(get(&cache, 2, "rates", &calls).await, 2);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn failures_are_not_cached_and_size_is_bounded() {
        let cache = LiveCache::<u64>::default();
        let failed = cache.get_or_try_init("w", 1, "k".into(), || async { Err::<u64, _>("boom") }).await;
        assert_eq!(failed, Err("boom"));
        let calls = AtomicUsize::new(0);
        assert_eq!(get(&cache, 1, "k", &calls).await, 1);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        for i in 0..MAX_ENTRIES {
            get(&cache, 1, &format!("q{i}"), &calls).await;
        }
        let before = calls.load(Ordering::SeqCst);
        get(&cache, 1, "overflow", &calls).await;
        get(&cache, 1, "overflow", &calls).await;
        assert_eq!(calls.load(Ordering::SeqCst), before + 2, "a full generation stores nothing new");
    }
}
