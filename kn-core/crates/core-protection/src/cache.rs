//! The per-pod cache of unwrapped DEKs (spec p10/18 R15, R18–R20): bounded, least recently used,
//! with a life, a bounded stale period, and single-flight loading per DEK id.
//!
//! It is a derived cache, not a configuration registry: it never decides state, and it mutates only
//! through its loads and the broadcast's eviction (CLAUDE.md rule 3).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use kn_config::Secret;

use crate::OpenFailure;
use crate::dek::{DekId, DekState, Owner};

/// The cache's settings (R15, R18), read from the seeded settings by the directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheSettings {
    /// `protection.dek-cache.max-entries`.
    pub max_entries: usize,
    /// `protection.dek-cache.ttl-seconds`: how long an unwrapped key lives. `0`: every use unwraps.
    pub ttl: Duration,
    /// `protection.dek-cache.stale-seconds`: how long past its life a key stays usable while the
    /// provider is unavailable. `0` disables serving stale.
    pub stale: Duration,
}

impl Default for CacheSettings {
    fn default() -> Self {
        Self {
            max_entries: 10_000,
            ttl: Duration::from_secs(300),
            stale: Duration::from_secs(900),
        }
    }
}

/// An unwrapped DEK.
#[derive(Clone)]
pub struct Dek {
    /// The id.
    pub id: DekId,
    /// The state when it was read.
    pub state: DekState,
    /// The key. Never `Serialize`d, and not shown by `Debug`.
    pub key: Arc<Secret<[u8; 32]>>,
    /// Seals under it in this pod since the last flush (R23).
    pub seals: Arc<AtomicU64>,
}

/// What a lookup found.
pub enum Lookup {
    /// Within its life.
    Fresh(Dek),
    /// Past its life, within the stale period: usable only when the provider cannot be reached.
    Stale(Dek),
    /// Not held, or past the stale period.
    Miss,
}

struct Slot {
    owner: Owner,
    dek: Dek,
    /// When it was unwrapped.
    at: Instant,
    /// Least-recently-used order.
    tick: u64,
}

#[derive(Default)]
struct Inner {
    entries: HashMap<DekId, Slot>,
    active: HashMap<(Owner, String), (DekId, Instant)>,
    /// Outcomes that are not a key: a revoked, destroyed or unknown id, held for the life.
    failed: HashMap<DekId, (OpenFailure, Instant)>,
    tick: u64,
}

/// Cache counters (`kn_data_key_cache_total{result}`, R36).
#[derive(Default)]
pub struct CacheStats {
    /// Served from a live entry.
    pub hit: AtomicU64,
    /// Needed an unwrap.
    pub miss: AtomicU64,
    /// Served past the life during an outage.
    pub stale: AtomicU64,
}

/// The cache.
#[derive(Default)]
pub struct DekCache {
    inner: Mutex<Inner>,
    gates: Mutex<HashMap<DekId, Arc<tokio::sync::Mutex<()>>>>,
    stats: CacheStats,
}

impl DekCache {
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// The counters.
    pub fn stats(&self) -> &CacheStats {
        &self.stats
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The entry of `id` held for `owner`, judged at `now`.
    pub fn lookup_at(&self, owner: Owner, id: DekId, settings: &CacheSettings, now: Instant) -> Lookup {
        let mut inner = self.lock();
        inner.tick += 1;
        let tick = inner.tick;
        let Some(slot) = inner.entries.get_mut(&id) else {
            return Lookup::Miss;
        };
        if slot.owner != owner {
            return Lookup::Miss;
        }
        slot.tick = tick;
        let age = now.saturating_duration_since(slot.at);
        if age < settings.ttl {
            Lookup::Fresh(slot.dek.clone())
        } else if age < settings.ttl + settings.stale && !settings.stale.is_zero() {
            Lookup::Stale(slot.dek.clone())
        } else {
            let dropped = inner.entries.remove(&id);
            drop(dropped);
            Lookup::Miss
        }
    }

    /// [`Self::lookup_at`] now.
    pub fn lookup(&self, owner: Owner, id: DekId, settings: &CacheSettings) -> Lookup {
        self.lookup_at(owner, id, settings, Instant::now())
    }

    /// Holds `dek` for `owner`, evicting the least recently used past `max_entries`. A key that is
    /// not `ACTIVE` or `DECRYPT_ONLY` is not held (it opens nothing).
    pub fn insert(&self, owner: Owner, dek: Dek, settings: &CacheSettings) {
        if !dek.state.opens() || settings.ttl.is_zero() {
            return;
        }
        let mut inner = self.lock();
        inner.tick += 1;
        let tick = inner.tick;
        // A re-unwrap keeps the running seal counter.
        let seals = inner.entries.get(&dek.id).map(|slot| slot.dek.seals.clone());
        let dek = match seals {
            Some(seals) => Dek { seals, ..dek },
            None => dek,
        };
        inner.entries.insert(
            dek.id,
            Slot {
                owner,
                dek,
                at: Instant::now(),
                tick,
            },
        );
        while inner.entries.len() > settings.max_entries.max(1) {
            let Some(oldest) = inner
                .entries
                .iter()
                .min_by_key(|(_, slot)| slot.tick)
                .map(|(id, _)| *id)
            else {
                break;
            };
            inner.entries.remove(&oldest);
        }
    }

    /// The `ACTIVE` DEK id of `owner` and `purpose` when it was read within the life (R20).
    pub fn active_id(&self, owner: Owner, purpose: &str, settings: &CacheSettings, now: Instant) -> Option<DekId> {
        let inner = self.lock();
        let (id, at) = inner.active.get(&(owner, purpose.to_owned()))?;
        (now.saturating_duration_since(*at) < settings.ttl).then_some(*id)
    }

    /// Remembers the `ACTIVE` id of `owner` and `purpose`.
    pub fn set_active(&self, owner: Owner, purpose: &str, id: DekId) {
        self.lock()
            .active
            .insert((owner, purpose.to_owned()), (id, Instant::now()));
    }

    /// Remembers that `id` does not open, for the life.
    pub fn set_failure(&self, id: DekId, failure: OpenFailure) {
        self.lock().failed.insert(id, (failure, Instant::now()));
    }

    /// Why `id` did not open, when that was learned within the life.
    pub fn failure(&self, id: DekId, settings: &CacheSettings) -> Option<OpenFailure> {
        let inner = self.lock();
        let (failure, at) = inner.failed.get(&id)?;
        (at.elapsed() < settings.ttl).then_some(*failure)
    }

    /// Drops `id` and every active pointer to it: the broadcast's handler and a writing pod's own
    /// eviction (R19).
    pub fn evict(&self, id: DekId) {
        let mut inner = self.lock();
        inner.entries.remove(&id);
        inner.failed.remove(&id);
        inner.active.retain(|_, (active, _)| *active != id);
    }

    /// Drops every key of `owner` and its active pointers.
    pub fn evict_owner(&self, owner: Owner) {
        let mut inner = self.lock();
        inner.entries.retain(|_, slot| slot.owner != owner);
        inner.active.retain(|(o, _), _| *o != owner);
        inner.failed.clear();
    }

    /// Drops everything.
    pub fn clear(&self) {
        let mut inner = self.lock();
        inner.entries.clear();
        inner.active.clear();
        inner.failed.clear();
    }

    /// How many unwrapped keys are held.
    pub fn len(&self) -> usize {
        self.lock().entries.len()
    }

    /// Whether no key is held.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The seals counted per DEK since the last call, and reset (R23).
    pub fn drain_seal_counts(&self) -> Vec<(DekId, u64)> {
        let inner = self.lock();
        inner
            .entries
            .values()
            .filter_map(|slot| {
                let count = slot.dek.seals.swap(0, Ordering::Relaxed);
                (count > 0).then_some((slot.dek.id, count))
            })
            .collect()
    }

    /// The single-flight gate of `id` (R15): concurrent misses on one id queue behind one load and
    /// find it cached.
    pub async fn gate(&self, id: DekId) -> tokio::sync::OwnedMutexGuard<()> {
        let gate = {
            let mut gates = self.gates.lock().unwrap_or_else(PoisonError::into_inner);
            // Gates nobody holds or waits on are dropped, so the map does not grow.
            gates.retain(|_, gate| Arc::strong_count(gate) > 1);
            gates.entry(id).or_default().clone()
        };
        gate.lock_owned().await
    }
}

/// A new unwrapped key.
pub fn dek(id: DekId, state: DekState, key: Secret<[u8; 32]>) -> Dek {
    Dek {
        id,
        state,
        key: Arc::new(key),
        seals: Arc::new(AtomicU64::new(0)),
    }
}

#[cfg(test)]
mod tests;
