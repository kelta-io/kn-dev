//! A bounded TTL cache with single flight, for the principal cache (spec p1/10 → Principal) and,
//! in Phase 2, the PAT cache.
//!
//! - Concurrent misses for one key make one call: the first miss starts the fetch, the others
//!   wait for the same shared future.
//! - The caller picks each answer's lifetime: the full TTL, a shorter negative TTL, or none (a
//!   failure is never cached).
//! - The cache holds at most the caller's `max` entries; the oldest insert goes first.
//! - Invalidation bumps an epoch and records the keys it covers: a fetch that started before it
//!   never inserts an answer for a covered key, so a change that lands during a call cannot be
//!   undone by that call, and a caller that decides under [`TtlCache::with_epoch`] never decides
//!   on one. Other keys are not affected: a burst of drops for one
//!   tenant does not cancel another tenant's requests. An answer older than the record reaches
//!   counts as covered.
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

/// The keys one invalidation covers.
type Covers<K> = Box<dyn Fn(&K) -> bool + Send>;

/// The invalidations kept: about nine new tenants' bundles of grants landing during one call. An
/// answer older than the oldest is refused, which costs a retry and never lets a covered answer
/// through.
const INVALIDATIONS_KEPT: usize = 256;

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
    /// The epoch each kept [`Self::remove_where`] produced, oldest first.
    invalidations: VecDeque<(u64, Covers<K>)>,
    /// Answers from before this epoch are covered, whatever their key.
    floor: u64,
    seq: u64,
}

impl<K, V, E> Inner<K, V, E> {
    /// Whether an answer for `key` from `epoch` is still good: no invalidation since covers it.
    fn current(&self, key: &K, epoch: u64) -> bool {
        epoch != u64::MAX
            && epoch >= self.floor
            && !self
                .invalidations
                .iter()
                .rev()
                .take_while(|(at, _)| *at > epoch)
                .any(|(_, covers)| covers(key))
    }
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
                invalidations: VecDeque::new(),
                floor: 0,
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
        let (answer, hit, _) = self.get_or_fetch_with_epoch(key, max, ttl, fetch).await;
        (answer, hit)
    }

    /// Fetches with the invalidation epoch that owns the answer. Authorization consumers
    /// must hold [`Self::with_epoch`] over their synchronous decision, not just insertion.
    pub async fn get_or_fetch_with_epoch<F, T>(&self, key: K, max: usize, ttl: T, fetch: F) -> (Result<V, E>, bool, u64)
    where
        F: FnOnce() -> BoxFuture<'static, Result<V, E>>,
        T: Fn(&Result<V, E>) -> Option<Duration>,
    {
        let (flight, epoch) = {
            let mut inner = self.lock();
            let now = Instant::now();
            match inner.entries.get(&key) {
                Some(entry) if entry.until > now => return (entry.value.clone(), true, inner.epoch),
                Some(_) => {
                    inner.entries.remove(&key);
                }
                None => {}
            }
            let epoch = inner.epoch;
            match inner.flights.get(&key) {
                Some((started, flight)) if inner.current(&key, *started) => (flight.clone(), *started),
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
        if inner.current(&key, epoch)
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
        (value, false, epoch)
    }

    /// Executes only while no invalidation since `epoch` covers `key`. The lock covers the whole
    /// decision; an invalidation cannot race between that check and policy evaluation. Epoch
    /// exhaustion fails closed and can never wrap an old binding back into admission.
    pub fn with_epoch<R>(&self, key: &K, epoch: u64, decide: impl FnOnce() -> R) -> Option<R> {
        let inner = self.lock();
        if !inner.current(key, epoch) {
            return None;
        }
        Some(decide())
    }

    /// [`TtlCache::with_epoch`] over several bindings at once (a delegated token's caller and
    /// actor, kn-dev spec p5/01 C14): `decide` runs under the one lock only while no
    /// invalidation since its epoch covers any of them.
    pub fn with_epochs<R>(&self, bindings: &[(&K, u64)], decide: impl FnOnce() -> R) -> Option<R> {
        let inner = self.lock();
        if !bindings.iter().all(|(key, epoch)| inner.current(key, *epoch)) {
            return None;
        }
        Some(decide())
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

    /// Drops every entry whose key matches `predicate`; fetches in flight for those keys do not
    /// insert, and [`Self::with_epoch`] refuses them.
    pub fn remove_where(&self, predicate: impl Fn(&K) -> bool + Send + 'static) {
        let mut inner = self.lock();
        inner.entries.retain(|key, _| !predicate(key));
        inner.flights.retain(|key, _| !predicate(key));
        inner.epoch = inner.epoch.saturating_add(1);
        let epoch = inner.epoch;
        inner.invalidations.push_back((epoch, Box::new(predicate)));
        if inner.invalidations.len() > INVALIDATIONS_KEPT
            && let Some((dropped, _)) = inner.invalidations.pop_front()
        {
            inner.floor = dropped;
        }
    }

    /// Drops everything; fetches in flight do not insert.
    pub fn clear(&self) {
        let mut inner = self.lock();
        inner.entries.clear();
        inner.order.clear();
        inner.epoch = inner.epoch.saturating_add(1);
        inner.floor = inner.epoch;
        inner.invalidations.clear();
        inner.flights.clear();
    }

    /// Whether `key` holds an entry that has not expired.
    pub fn contains(&self, key: &K) -> bool {
        self.lock()
            .entries
            .get(key)
            .is_some_and(|entry| entry.until > Instant::now())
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

    #[tokio::test]
    async fn decision_epoch_guard_rejects_an_answer_after_invalidation() {
        let cache = Cache::new();
        let (_, _, epoch) = cache
            .get_or_fetch_with_epoch(1, 10, always, || Box::pin(async { Ok(7) }))
            .await;
        assert_eq!(cache.with_epoch(&1, epoch, || 7), Some(7));
        cache.clear();
        assert!(
            cache
                .with_epoch(&1, epoch, || panic!("old epoch must not decide"))
                .is_none()
        );
    }

    async fn answer_epoch(cache: &Cache, key: u32) -> u64 {
        let (_, _, epoch) = cache
            .get_or_fetch_with_epoch(key, 10, always, || Box::pin(async { Ok(7) }))
            .await;
        epoch
    }

    #[tokio::test]
    async fn invalidation_of_another_key_leaves_a_decision_current() {
        let cache = Cache::new();
        let epoch = answer_epoch(&cache, 1).await;
        for _ in 0..3 {
            cache.remove_where(|key| *key == 2);
        }
        assert_eq!(cache.with_epoch(&1, epoch, || 7), Some(7));
        cache.remove_where(|key| *key == 1);
        assert!(
            cache
                .with_epoch(&1, epoch, || panic!("a covered key must not decide"))
                .is_none()
        );
        // An answer fetched after the invalidation is good again.
        let epoch = answer_epoch(&cache, 1).await;
        assert_eq!(cache.with_epoch(&1, epoch, || 7), Some(7));
    }

    #[tokio::test]
    async fn invalidation_during_a_fetch_blocks_only_its_own_key() {
        for (dropped, inserted) in [(2, true), (1, false)] {
            let cache = Arc::new(Cache::new());
            let release = Arc::new(tokio::sync::Notify::new());
            let (running, waiting) = (cache.clone(), release.clone());
            let fetch = tokio::spawn(async move {
                running
                    .get_or_fetch_with_epoch(1, 10, always, move || {
                        Box::pin(async move {
                            waiting.notified().await;
                            Ok(7)
                        })
                    })
                    .await
            });
            tokio::task::yield_now().await;
            cache.remove_where(move |key| *key == dropped);
            release.notify_one();
            let (_, _, epoch) = fetch.await.unwrap();
            assert_eq!(cache.len() == 1, inserted);
            assert_eq!(cache.with_epoch(&1, epoch, || ()).is_some(), inserted);
        }
    }

    /// A covering invalidation that has left the record must still refuse: the answer's age alone
    /// does it, whatever the later invalidations cover.
    #[tokio::test]
    async fn an_answer_older_than_the_record_is_refused() {
        let cache = Cache::new();
        let epoch = answer_epoch(&cache, 1).await;
        cache.remove_where(|key| *key == 1);
        for _ in 0..INVALIDATIONS_KEPT {
            cache.remove_where(|key| *key == 2);
        }
        assert!(cache.with_epoch(&1, epoch, || ()).is_none());
        // Even unrelated answers of that age: refused, never decided unchecked.
        let unrelated = Cache::new();
        let epoch = answer_epoch(&unrelated, 1).await;
        for _ in 0..INVALIDATIONS_KEPT {
            unrelated.remove_where(|key| *key == 2);
        }
        assert!(
            unrelated.with_epoch(&1, epoch, || ()).is_some(),
            "the record still reaches it"
        );
        unrelated.remove_where(|key| *key == 2);
        assert!(unrelated.with_epoch(&1, epoch, || ()).is_none());
        assert!(unrelated.lock().invalidations.len() <= INVALIDATIONS_KEPT);
    }

    #[tokio::test]
    async fn clear_covers_every_key_and_forgets_the_record() {
        let cache = Cache::new();
        let epoch = answer_epoch(&cache, 1).await;
        cache.remove_where(|key| *key == 2);
        cache.clear();
        assert!(cache.with_epoch(&1, epoch, || ()).is_none());
        assert!(cache.lock().invalidations.is_empty());
    }
}
