//! The compiled cache (spec p4/11 → Compilation): an in-memory LRU keyed by content digests, so
//! it needs no invalidation. One compile per digest (single flight); per tenant, one compile in
//! flight and a rolling-hour rate; each tenant's entries bounded, and eviction takes from the
//! tenant furthest over its share first. Nothing here is persisted or shared between processes.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::watch;
use uuid::Uuid;

use crate::caps;
use crate::compile::Digest;
use crate::shares::Clock;

/// What a compiled artifact is keyed by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    /// The code's SHA-256.
    pub code: Digest,
    /// The engine config's fingerprint.
    pub engine: Digest,
    /// For a bundle, the JavaScript engine's SHA-256.
    pub js_engine: Option<Digest>,
}

/// The cache's settings (`wasm.cache.*`, `wasm.compile.max-per-hour-per-tenant`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheLimits {
    /// `wasm.cache.max-compiled-bytes`.
    pub max_bytes: u64,
    /// `wasm.cache.max-compiled-bytes-per-tenant`.
    pub max_bytes_per_tenant: u64,
    /// `wasm.compile.max-per-hour-per-tenant`.
    pub max_per_hour_per_tenant: u64,
}

impl Default for CacheLimits {
    fn default() -> Self {
        Self {
            max_bytes: 536_870_912,
            max_bytes_per_tenant: 134_217_728,
            max_per_hour_per_tenant: 100,
        }
    }
}

impl CacheLimits {
    fn clamped(self) -> Self {
        Self {
            max_bytes: self.max_bytes.min(caps::CACHE_BYTES),
            max_bytes_per_tenant: self.max_bytes_per_tenant.min(caps::CACHE_BYTES_PER_TENANT),
            max_per_hour_per_tenant: self.max_per_hour_per_tenant.min(caps::COMPILES_PER_HOUR_PER_TENANT),
        }
    }
}

/// Why the cache has no code to give.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Miss<E> {
    /// The tenant is past its compiles for this hour: `compiling`.
    Limited,
    /// The compile failed.
    Failed(E),
    /// The compile ended without an answer (its task was cancelled or panicked).
    Lost,
}

struct Entry<V> {
    value: Arc<V>,
    bytes: u64,
    /// The tenant whose write asked first: its share is charged.
    tenant: Uuid,
    used: u64,
}

type Flight<V, E> = watch::Receiver<Option<Result<Arc<V>, Miss<E>>>>;

struct Inner<V, E> {
    entries: HashMap<Key, Entry<V>>,
    flights: HashMap<Key, Flight<V, E>>,
    /// Each tenant's compile starts of the last hour, and its one-at-a-time lock.
    tenants: HashMap<Uuid, (VecDeque<Duration>, Arc<tokio::sync::Mutex<()>>)>,
    bytes: u64,
    clock: u64,
}

/// The compiled cache of one process.
pub struct Cache<V, E> {
    inner: Arc<Mutex<Inner<V, E>>>,
    time: Arc<dyn Clock>,
    /// Whether a tenant's compiles count toward its hour.
    counted: bool,
}

impl<V, E> std::fmt::Debug for Cache<V, E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cache").finish_non_exhaustive()
    }
}

fn lock<V, E>(inner: &Mutex<Inner<V, E>>) -> MutexGuard<'_, Inner<V, E>> {
    inner.lock().unwrap_or_else(PoisonError::into_inner)
}

const HOUR: Duration = Duration::from_secs(3600);

impl<V: Send + Sync + 'static, E: Clone + Send + Sync + 'static> Cache<V, E> {
    /// An empty cache on `time`.
    #[must_use]
    pub fn new(time: Arc<dyn Clock>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                entries: HashMap::new(),
                flights: HashMap::new(),
                tenants: HashMap::new(),
                bytes: 0,
                clock: 0,
            })),
            time,
            counted: true,
        }
    }

    /// An empty cache whose compiles do not count toward
    /// `wasm.compile.max-per-hour-per-tenant`: a flow script's compile is a sandboxed engine call
    /// on its tenant's fuel, never a Cranelift compile (kn-dev spec p8/42 R13).
    #[must_use]
    pub fn uncounted(time: Arc<dyn Clock>) -> Self {
        Self {
            counted: false,
            ..Self::new(time)
        }
    }

    /// The compiled bytes held now (`kn.wasm.cache.bytes`).
    #[must_use]
    pub fn bytes(&self) -> u64 {
        lock(&self.inner).bytes
    }

    /// The entry for `key`, if compiled. It is pinned for as long as the caller holds it:
    /// eviction cannot drop code mid-write.
    #[must_use]
    pub fn get(&self, key: &Key) -> Option<Arc<V>> {
        let mut inner = lock(&self.inner);
        inner.clock += 1;
        let clock = inner.clock;
        inner.entries.get_mut(key).map(|entry| {
            entry.used = clock;
            Arc::clone(&entry.value)
        })
    }

    /// The entry for `key`, compiling it with `compile` when it is missing. `compile` answers the
    /// artifact and its size in bytes. Concurrent callers of one key share one compile, which
    /// runs to its end even when every caller stops waiting; the compile is charged to `tenant`.
    ///
    /// # Errors
    ///
    /// [`Miss`].
    pub async fn get_or_compile<F, Fut>(
        &self,
        key: Key,
        tenant: Uuid,
        limits: CacheLimits,
        compile: F,
    ) -> Result<Arc<V>, Miss<E>>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<(V, u64), E>> + Send + 'static,
    {
        let limits = limits.clamped();
        let mut flight = {
            let mut inner = lock(&self.inner);
            inner.clock += 1;
            let clock = inner.clock;
            if let Some(entry) = inner.entries.get_mut(&key) {
                entry.used = clock;
                return Ok(Arc::clone(&entry.value));
            }
            if let Some(flight) = inner.flights.get(&key) {
                flight.clone()
            } else {
                let now = self.time.now();
                let (starts, turn) = inner
                    .tenants
                    .entry(tenant)
                    .or_insert_with(|| (VecDeque::new(), Arc::new(tokio::sync::Mutex::new(()))));
                while starts.front().is_some_and(|start| now.saturating_sub(*start) >= HOUR) {
                    starts.pop_front();
                }
                if self.counted {
                    if starts.len() as u64 >= limits.max_per_hour_per_tenant {
                        return Err(Miss::Limited);
                    }
                    starts.push_back(now);
                }
                let turn = Arc::clone(turn);
                let (done, flight) = watch::channel(None);
                inner.flights.insert(key, flight.clone());
                let landing = Landing {
                    inner: Arc::clone(&self.inner),
                    key,
                    done,
                    landed: false,
                };
                tokio::spawn(async move {
                    let mut landing = landing;
                    // One compile in flight per tenant: its next waits here, taking no thread.
                    let _turn = turn.lock().await;
                    let result = compile().await;
                    landing.land(result, tenant, limits);
                });
                flight
            }
        };
        loop {
            if let Some(result) = flight.borrow_and_update().clone() {
                return result;
            }
            if flight.changed().await.is_err() {
                return flight.borrow().clone().unwrap_or(Err(Miss::Lost));
            }
        }
    }
}

/// A compile in flight. However it ends, its key leaves the flights.
struct Landing<V, E> {
    inner: Arc<Mutex<Inner<V, E>>>,
    key: Key,
    done: watch::Sender<Option<Result<Arc<V>, Miss<E>>>>,
    landed: bool,
}

impl<V, E> Landing<V, E> {
    fn land(&mut self, result: Result<(V, u64), E>, tenant: Uuid, limits: CacheLimits) {
        self.landed = true;
        let mut inner = lock(&self.inner);
        inner.flights.remove(&self.key);
        let result = match result {
            Ok((value, bytes)) => {
                let value = Arc::new(value);
                inner.clock += 1;
                let used = inner.clock;
                inner.bytes += bytes;
                inner.entries.insert(
                    self.key,
                    Entry {
                        value: Arc::clone(&value),
                        bytes,
                        tenant,
                        used,
                    },
                );
                evict(&mut inner, &limits);
                Ok(value)
            }
            Err(error) => Err(Miss::Failed(error)),
        };
        drop(inner);
        // No waiter is no error: the entry is in the cache.
        let _ = self.done.send(Some(result));
    }
}

impl<V, E> Drop for Landing<V, E> {
    fn drop(&mut self) {
        if !self.landed {
            lock(&self.inner).flights.remove(&self.key);
        }
    }
}

/// Evicts until the cache and every tenant fit. A tenant over its share loses its own least
/// recently used code first; then the cache as a whole does.
fn evict<V, E>(inner: &mut Inner<V, E>, limits: &CacheLimits) {
    loop {
        let mut per_tenant: HashMap<Uuid, u64> = HashMap::new();
        for entry in inner.entries.values() {
            *per_tenant.entry(entry.tenant).or_default() += entry.bytes;
        }
        let furthest = per_tenant
            .iter()
            .filter(|(_, bytes)| **bytes > limits.max_bytes_per_tenant)
            .max_by_key(|(tenant, bytes)| (**bytes - limits.max_bytes_per_tenant, **tenant));
        let victim_of = |tenant: Option<Uuid>| {
            inner
                .entries
                .iter()
                .filter(|(_, entry)| tenant.is_none_or(|t| entry.tenant == t))
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| *key)
        };
        let victim = match furthest {
            Some((tenant, _)) => victim_of(Some(*tenant)),
            None if inner.bytes > limits.max_bytes => victim_of(None),
            None => return,
        };
        let Some(victim) = victim else {
            return;
        };
        if let Some(entry) = inner.entries.remove(&victim) {
            inner.bytes = inner.bytes.saturating_sub(entry.bytes);
        }
    }
}

#[cfg(test)]
mod tests;
