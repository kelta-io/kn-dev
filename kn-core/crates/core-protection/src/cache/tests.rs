#![allow(clippy::unwrap_used)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;

use super::*;
use crate::directory::{Created, DekDirectory, KeyError, MemoryDirectory};
use crate::field_keys::FieldKeys;
use crate::provider::LocalProvider;
use crate::{DekRecord, OpenFailure};

fn key(byte: u8) -> Secret<[u8; 32]> {
    Secret::new([byte; 32])
}

fn id(n: u128) -> DekId {
    DekId(uuid::Uuid::from_u128(n))
}

fn owner() -> Owner {
    Owner::Tenant(uuid::Uuid::from_u128(1))
}

/// R15, R18: a key lives for the ttl, then is stale for the stale period, then is gone; the least
/// recently used goes first past the bound.
#[test]
fn ttl_expiry_and_lru() {
    let cache = DekCache::new();
    let settings = CacheSettings {
        max_entries: 2,
        ttl: Duration::from_secs(10),
        stale: Duration::from_secs(20),
    };
    cache.insert(owner(), dek(id(1), DekState::Active, key(1)), &settings);
    let now = Instant::now();
    assert!(matches!(
        cache.lookup_at(owner(), id(1), &settings, now),
        Lookup::Fresh(_)
    ));
    assert!(matches!(
        cache.lookup_at(owner(), id(1), &settings, now + Duration::from_secs(11)),
        Lookup::Stale(_)
    ));
    assert!(matches!(
        cache.lookup_at(owner(), id(1), &settings, now + Duration::from_secs(31)),
        Lookup::Miss
    ));
    assert!(cache.is_empty());
    // Another owner's lookup of the same id is a miss.
    cache.insert(owner(), dek(id(1), DekState::Active, key(1)), &settings);
    assert!(matches!(cache.lookup(Owner::Platform, id(1), &settings), Lookup::Miss));
    // LRU: touch 1, insert 2 and 3, and 2 is the one evicted.
    cache.insert(owner(), dek(id(2), DekState::Active, key(2)), &settings);
    let _ = cache.lookup(owner(), id(1), &settings);
    cache.insert(owner(), dek(id(3), DekState::Active, key(3)), &settings);
    assert!(matches!(cache.lookup(owner(), id(2), &settings), Lookup::Miss));
    assert!(matches!(cache.lookup(owner(), id(1), &settings), Lookup::Fresh(_)));
    assert!(matches!(cache.lookup(owner(), id(3), &settings), Lookup::Fresh(_)));
    // `stale: 0` serves nothing past the life; `ttl: 0` caches nothing.
    let no_stale = CacheSettings {
        stale: Duration::ZERO,
        ..settings
    };
    assert!(matches!(
        cache.lookup_at(owner(), id(1), &no_stale, Instant::now() + Duration::from_secs(11)),
        Lookup::Miss
    ));
    let none = CacheSettings {
        ttl: Duration::ZERO,
        ..settings
    };
    cache.clear();
    cache.insert(owner(), dek(id(9), DekState::Active, key(9)), &none);
    assert!(cache.is_empty());
}

/// A directory that counts unwraps and can be made to fail.
struct Counting {
    inner: MemoryDirectory,
    unwraps: AtomicUsize,
    down: std::sync::atomic::AtomicBool,
    settings: CacheSettings,
}

#[async_trait]
impl DekDirectory for Counting {
    async fn settings(&self) -> CacheSettings {
        self.settings
    }
    async fn find(&self, owner: Owner, id: DekId) -> Result<Option<DekRecord>, KeyError> {
        self.inner.find(owner, id).await
    }
    async fn active(&self, owner: Owner, purpose: &str) -> Result<Option<DekRecord>, KeyError> {
        self.inner.active(owner, purpose).await
    }
    async fn openable(&self, owner: Owner) -> Result<Vec<DekRecord>, KeyError> {
        self.inner.openable(owner).await
    }
    async fn create(&self, owner: Owner, purpose: &str) -> Result<Created, KeyError> {
        self.inner.create(owner, purpose).await
    }
    async fn unwrap(&self, record: &DekRecord) -> Result<Secret<[u8; 32]>, KeyError> {
        self.unwraps.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(30)).await;
        if self.down.load(Ordering::SeqCst) {
            return Err(KeyError::Unavailable);
        }
        self.inner.unwrap(record).await
    }
}

fn counting(settings: CacheSettings) -> (std::sync::Arc<Counting>, FieldKeys) {
    let keys = FieldKeys::new([1; 32], Vec::new()).unwrap();
    let directory = std::sync::Arc::new(Counting {
        inner: MemoryDirectory::new(LocalProvider::new(keys.ring().clone())),
        unwraps: AtomicUsize::new(0),
        down: std::sync::atomic::AtomicBool::new(false),
        settings,
    });
    (directory.clone(), keys.with_directory(directory))
}

/// R15: concurrent misses on one DEK id make one unwrap.
#[tokio::test(flavor = "multi_thread")]
async fn single_flight_per_dek_id() {
    let (directory, keys) = counting(CacheSettings::default());
    let created = directory.inner.create_now_for_tests(owner(), "field");
    let keys = std::sync::Arc::new(keys);
    let mut tasks = Vec::new();
    for _ in 0..20 {
        let keys = keys.clone();
        tasks.push(tokio::spawn(async move { keys.ensure_open(owner(), created).await }));
    }
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    assert_eq!(directory.unwraps.load(Ordering::SeqCst), 1);
    // A second round is all hits.
    keys.ensure_open(owner(), created).await.unwrap();
    assert_eq!(directory.unwraps.load(Ordering::SeqCst), 1);
}

/// R18: with the provider down, a held key serves until its stale period ends, then reads degrade.
#[tokio::test]
async fn a_held_key_serves_stale_then_degrades_while_the_provider_is_down() {
    let settings = CacheSettings {
        max_entries: 10,
        ttl: Duration::from_millis(60),
        stale: Duration::from_millis(250),
    };
    let (directory, keys) = counting(settings);
    let id = directory.inner.create_now_for_tests(owner(), "field");
    keys.ensure_open(owner(), id).await.unwrap();
    directory.down.store(true, Ordering::SeqCst);
    // Within the ttl: nothing changes, no unwrap.
    let before = directory.unwraps.load(Ordering::SeqCst);
    keys.ensure_open(owner(), id).await.unwrap();
    assert_eq!(directory.unwraps.load(Ordering::SeqCst), before);
    // Past the ttl, within stale: the unwrap is tried, fails, the key still serves.
    tokio::time::sleep(Duration::from_millis(80)).await;
    keys.ensure_open(owner(), id).await.unwrap();
    assert!(directory.unwraps.load(Ordering::SeqCst) > before);
    // Past stale: the key is dropped and the read degrades.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        keys.ensure_open(owner(), id).await.unwrap_err(),
        OpenFailure::KeyUnavailable
    );
    // The provider is back: it reads again.
    directory.down.store(false, Ordering::SeqCst);
    keys.ensure_open(owner(), id).await.unwrap();
}
