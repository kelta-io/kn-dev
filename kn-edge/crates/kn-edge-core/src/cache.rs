//! A bounded TTL cache with single flight, for the principal cache (spec p1/10 → Principal) and,
//! in Phase 2, the PAT cache.
//!
//! - Concurrent misses for one key make one call: the first miss starts the fetch, the others
//!   wait for the same shared future.
//! - The caller picks each answer's lifetime: the full TTL, a shorter negative TTL, or none (a
//!   failure is never cached).
//! - The cache holds at most the caller's `max` entries; the oldest insert goes first.
//! - Invalidation bumps an epoch: a fetch that started before it never inserts its answer, so a
//!   change that lands during a call cannot be undone by that call.
//!
//! Time is `tokio::time::Instant`, so tests can pause and advance it.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures::FutureExt as _;
use futures::future::{BoxFuture, Shared};
use tokio::time::Instant;

type Flight<V, E> = Shared<BoxFuture<'static, Result<V, E>>>;

struct Entry<V, E> {
    value: Result<V, E>,
    until: Instant,
    seq: u64,
}

struct Inner<K, V, E> {
    entries: HashMap<K, Entry<V, E>>,
    order: VecDeque<(K, u64)>,
    flights: HashMap<K, (u64, Flight<V, E>)>,
    epoch: u64,
    seq: u64,
}

/// The cache. `E` is the error type of a fetch; an error is cached only when the caller gives
/// it a lifetime (a `404`).
pub struct TtlCache<K, V, E> {
    inner: Mutex<Inner<K, V, E>>,
}

impl<K, V, E> std::fmt::Debug for TtlCache<K, V, E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TtlCache").finish_non_exhaustive()
    }
}

impl<K, V, E> Default for TtlCache<K, V, E> {
    fn default() -> Self {
        Self {
            inner: Mutex::new(Inner {
                entries: HashMap::new(),
                order: VecDeque::new(),
                flights: HashMap::new(),
                epoch: 0,
                seq: 0,
            }),
        }
    }
}

impl<K, V, E> TtlCache<K, V, E>
where
    K: Eq + Hash + Clone + Send + Sync + 'static,
    V: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + 'static,
{
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Inner<K, V, E>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The cached answer for `key`, or the answer of `fetch` (shared with every concurrent miss).
    /// `ttl` gives an answer's lifetime, `None` to not cache it; `max` bounds the entries. The
    /// flag is `true` on a hit.
    pub async fn get_or_fetch<F, T>(&self, key: K, max: usize, ttl: T, fetch: F) -> (Result<V, E>, bool)
    where
        F: FnOnce() -> BoxFuture<'static, Result<V, E>>,
        T: Fn(&Result<V, E>) -> Option<Duration>,
    {
        let (flight, epoch) = {
            let mut inner = self.lock();
            let now = Instant::now();
            match inner.entries.get(&key) {
                Some(entry) if entry.until > now => return (entry.value.clone(), true),
                Some(_) => {
                    inner.entries.remove(&key);
                }
                None => {}
            }
            let epoch = inner.epoch;
            match inner.flights.get(&key) {
                Some((started, flight)) if *started == epoch => (flight.clone(), epoch),
                _ => {
                    let flight = fetch().shared();
                    inner.flights.insert(key.clone(), (epoch, flight.clone()));
                    (flight, epoch)
                }
            }
        };
        let value = flight.await;
        let mut inner = self.lock();
        if inner.flights.get(&key).is_some_and(|(started, _)| *started == epoch) {
            inner.flights.remove(&key);
        }
        if inner.epoch == epoch
            && !inner.entries.contains_key(&key)
            && let Some(lifetime) = ttl(&value)
            && max > 0
        {
            inner.seq += 1;
            let seq = inner.seq;
            inner.entries.insert(
                key.clone(),
                Entry {
                    value: value.clone(),
                    until: Instant::now() + lifetime,
                    seq,
                },
            );
            inner.order.push_back((key, seq));
            Self::evict(&mut inner, max);
        }
        (value, false)
    }

    fn evict(inner: &mut Inner<K, V, E>, max: usize) {
        while inner.entries.len() > max {
            let Some((key, seq)) = inner.order.pop_front() else {
                break;
            };
            if inner.entries.get(&key).is_some_and(|e| e.seq == seq) {
                inner.entries.remove(&key);
            }
        }
        // Drop queue slots of entries removed or replaced since.
        if inner.order.len() > 2 * inner.entries.len() + 64 {
            let entries = &inner.entries;
            let kept: VecDeque<(K, u64)> = inner
                .order
                .iter()
                .filter(|(key, seq)| entries.get(key).is_some_and(|e| e.seq == *seq))
                .cloned()
                .collect();
            inner.order = kept;
        }
    }

    /// Drops every entry whose key matches `predicate`; fetches in flight do not insert.
    pub fn remove_where(&self, predicate: impl Fn(&K) -> bool) {
        let mut inner = self.lock();
        inner.entries.retain(|key, _| !predicate(key));
        inner.epoch += 1;
        inner.flights.clear();
    }

    /// Drops everything; fetches in flight do not insert.
    pub fn clear(&self) {
        let mut inner = self.lock();
        inner.entries.clear();
        inner.order.clear();
        inner.epoch += 1;
        inner.flights.clear();
    }

    /// The number of entries, expired ones included until they are next read.
    pub fn len(&self) -> usize {
        self.lock().entries.len()
    }

    /// `true` when empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    type Cache = TtlCache<u32, u32, String>;

    fn always(_: &Result<u32, String>) -> Option<Duration> {
        Some(Duration::from_secs(60))
    }

    #[tokio::test(start_paused = true)]
    async fn concurrent_misses_share_one_fetch() {
        let cache = Arc::new(Cache::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let mut joins = Vec::new();
        for _ in 0..10 {
            let (cache, calls) = (cache.clone(), calls.clone());
            joins.push(tokio::spawn(async move {
                cache
                    .get_or_fetch(1, 10, always, move || {
                        Box::pin(async move {
                            calls.fetch_add(1, Ordering::SeqCst);
                            tokio::time::sleep(Duration::from_millis(50)).await;
                            Ok(7)
                        })
                    })
                    .await
                    .0
            }));
        }
        for join in joins {
            assert_eq!(join.await.unwrap(), Ok(7));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn failures_without_a_lifetime_are_not_cached() {
        let cache = Cache::new();
        let (value, hit) = cache
            .get_or_fetch(1, 10, |_| None, || Box::pin(async { Err("down".to_owned()) }))
            .await;
        assert_eq!((value, hit), (Err("down".to_owned()), false));
        assert!(cache.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn invalidation_during_a_fetch_wins() {
        let cache = Arc::new(Cache::new());
        let fetch = {
            let cache = cache.clone();
            tokio::spawn(async move {
                cache
                    .get_or_fetch(1, 10, always, || {
                        Box::pin(async {
                            tokio::time::sleep(Duration::from_millis(50)).await;
                            Ok(1)
                        })
                    })
                    .await
            })
        };
        tokio::time::sleep(Duration::from_millis(10)).await;
        cache.clear();
        assert_eq!(fetch.await.unwrap().0, Ok(1));
        assert!(
            cache.is_empty(),
            "a fetch that started before the clear must not insert"
        );
    }
}
