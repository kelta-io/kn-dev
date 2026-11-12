#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use super::*;

struct ManualClock(AtomicU64);

impl Clock for ManualClock {
    fn now(&self) -> Duration {
        Duration::from_secs(self.0.load(Ordering::Relaxed))
    }
}

type TestCache = Cache<String, String>;

fn cache() -> (Arc<TestCache>, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock(AtomicU64::new(0)));
    let time: Arc<dyn Clock> = Arc::<ManualClock>::clone(&clock);
    (Arc::new(Cache::new(time)), clock)
}

fn key(code: u8) -> Key {
    Key {
        code: [code; 32],
        engine: [0xe; 32],
        js_engine: None,
    }
}

fn tenant(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

/// Compiles `name` at `bytes`, counting the compiles.
async fn put(
    cache: &TestCache,
    key: Key,
    tenant: Uuid,
    limits: CacheLimits,
    name: &str,
    bytes: u64,
    compiles: &Arc<AtomicU64>,
) -> Result<Arc<String>, Miss<String>> {
    let (name, compiles) = (name.to_owned(), Arc::clone(compiles));
    cache
        .get_or_compile(key, tenant, limits, move || async move {
            compiles.fetch_add(1, Ordering::Relaxed);
            Ok((name, bytes))
        })
        .await
}

const ROOMY: CacheLimits = CacheLimits {
    max_bytes: 1000,
    max_bytes_per_tenant: 1000,
    max_per_hour_per_tenant: 100,
};

/// Spec p4/11 → Compilation: the key is the code's digest, the engine's fingerprint and, for a
/// bundle, the JavaScript engine's digest.
#[tokio::test]
async fn keyed_by_digest_and_engine() {
    let (cache, _) = cache();
    let compiles = Arc::new(AtomicU64::new(0));
    let code = key(1);
    let other_engine = Key {
        engine: [0xf; 32],
        ..code
    };
    let bundle = Key {
        js_engine: Some([7; 32]),
        ..code
    };
    let other_js = Key {
        js_engine: Some([8; 32]),
        ..code
    };
    for (key, name) in [(code, "a"), (other_engine, "b"), (bundle, "c"), (other_js, "d")] {
        assert_eq!(
            *put(&cache, key, tenant(1), ROOMY, name, 10, &compiles).await.unwrap(),
            name
        );
    }
    assert_eq!(compiles.load(Ordering::Relaxed), 4);
    // Each is its own entry; a second ask compiles nothing.
    for (key, name) in [(code, "a"), (other_engine, "b"), (bundle, "c"), (other_js, "d")] {
        assert_eq!(
            *put(&cache, key, tenant(2), ROOMY, "again", 10, &compiles)
                .await
                .unwrap(),
            name
        );
        assert_eq!(cache.get(&key).as_deref().map(String::as_str), Some(name));
    }
    assert_eq!(compiles.load(Ordering::Relaxed), 4);
    assert_eq!(cache.bytes(), 40);
    assert!(cache.get(&key(9)).is_none());
}

/// Spec p4/11 → Compilation: an LRU bounded by `wasm.cache.max-compiled-bytes`.
#[tokio::test]
async fn evicts_by_compiled_bytes() {
    let (cache, _) = cache();
    let compiles = Arc::new(AtomicU64::new(0));
    let limits = CacheLimits {
        max_bytes: 100,
        ..ROOMY
    };
    for code in 1..=3 {
        put(&cache, key(code), tenant(u128::from(code)), limits, "x", 40, &compiles)
            .await
            .unwrap();
        // The oldest is used again, so it is not the least recently used.
        assert!(cache.get(&key(1)).is_some());
    }
    // 120 bytes do not fit 100: the least recently used, 2, went.
    assert_eq!(cache.bytes(), 80);
    assert!(cache.get(&key(1)).is_some() && cache.get(&key(2)).is_none() && cache.get(&key(3)).is_some());
    // An entry a caller still holds stays usable after it is evicted.
    let held = cache.get(&key(1)).unwrap();
    assert!(cache.get(&key(3)).is_some());
    put(&cache, key(4), tenant(4), limits, "y", 40, &compiles)
        .await
        .unwrap();
    assert!(cache.get(&key(1)).is_none());
    assert_eq!(*held, "x");
    // A setting past the hard cap is clamped.
    assert_eq!(
        CacheLimits {
            max_bytes: u64::MAX,
            max_bytes_per_tenant: u64::MAX,
            max_per_hour_per_tenant: u64::MAX
        }
        .clamped()
        .max_bytes,
        caps::CACHE_BYTES
    );
}

/// Spec p4/11 → Compilation: concurrent writes that need one digest share one compile, and it is
/// charged to the tenant whose write asked first.
#[tokio::test]
async fn one_compile_per_digest() {
    let (cache, _) = cache();
    let compiles = Arc::new(AtomicU64::new(0));
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let mut waiters = Vec::new();
    for n in 0..10u128 {
        let (cache, compiles, gate) = (Arc::clone(&cache), Arc::clone(&compiles), Arc::clone(&gate));
        waiters.push(tokio::spawn(async move {
            cache
                .get_or_compile(key(1), tenant(n), ROOMY, move || async move {
                    compiles.fetch_add(1, Ordering::Relaxed);
                    let _ = gate.acquire().await;
                    Ok(("compiled".to_owned(), 10))
                })
                .await
        }));
        tokio::task::yield_now().await;
    }
    gate.add_permits(1);
    for waiter in waiters {
        assert_eq!(*waiter.await.unwrap().unwrap(), "compiled");
    }
    assert_eq!(compiles.load(Ordering::Relaxed), 1);

    // A waiter that gives up does not stop the compile: the next ask finds the code.
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let slow = {
        let (compiles, gate) = (Arc::clone(&compiles), Arc::clone(&gate));
        cache.get_or_compile(key(2), tenant(1), ROOMY, move || async move {
            compiles.fetch_add(1, Ordering::Relaxed);
            let _ = gate.acquire().await;
            Ok(("slow".to_owned(), 10))
        })
    };
    assert!(tokio::time::timeout(Duration::from_millis(20), slow).await.is_err());
    gate.add_permits(1);
    assert_eq!(
        *put(&cache, key(2), tenant(1), ROOMY, "never", 10, &compiles)
            .await
            .unwrap(),
        "slow"
    );
    assert_eq!(compiles.load(Ordering::Relaxed), 2);

    // A failed compile is answered to every waiter and is not cached.
    let failed = cache
        .get_or_compile(key(3), tenant(1), ROOMY, || async { Err("invalid".to_owned()) })
        .await;
    assert_eq!(failed, Err(Miss::Failed("invalid".to_owned())));
    assert_eq!(
        *put(&cache, key(3), tenant(1), ROOMY, "fixed", 10, &compiles)
            .await
            .unwrap(),
        "fixed"
    );
}

/// Spec p4/11 → Compilation: one tenant has at most one compile in flight; its next waits behind
/// it. Another tenant's compile does not wait.
#[tokio::test]
async fn one_compile_per_tenant_in_flight() {
    let (cache, _) = cache();
    let running = Arc::new(AtomicU64::new(0));
    let most = Arc::new(AtomicU64::new(0));
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let start = |code: u8, owner: u128| {
        let (cache, running, most, gate) = (
            Arc::clone(&cache),
            Arc::clone(&running),
            Arc::clone(&most),
            Arc::clone(&gate),
        );
        tokio::spawn(async move {
            cache
                .get_or_compile(key(code), tenant(owner), ROOMY, move || async move {
                    let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                    most.fetch_max(now, Ordering::SeqCst);
                    let _ = gate.acquire().await;
                    running.fetch_sub(1, Ordering::SeqCst);
                    Ok((format!("code {code}"), 10))
                })
                .await
        })
    };
    let (a, b, c) = (start(1, 1), start(2, 1), start(3, 1));
    tokio::time::sleep(Duration::from_millis(30)).await;
    // Three digests of one tenant: one compiles, two wait.
    assert_eq!(running.load(Ordering::SeqCst), 1);
    // Another tenant's compile starts beside it.
    let other = start(4, 2);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(running.load(Ordering::SeqCst), 2);
    gate.add_permits(4);
    for task in [a, b, c, other] {
        task.await.unwrap().unwrap();
    }
    assert_eq!(most.load(Ordering::SeqCst), 2);
}

/// Spec p4/11 → Compilation: at most `wasm.compile.max-per-hour-per-tenant` compiles of one
/// tenant's code in a rolling hour.
#[tokio::test]
async fn tenant_compile_rate() {
    let (cache, clock) = cache();
    let compiles = Arc::new(AtomicU64::new(0));
    let limits = CacheLimits {
        max_per_hour_per_tenant: 3,
        ..ROOMY
    };
    for code in 1..=3 {
        put(&cache, key(code), tenant(1), limits, "x", 1, &compiles)
            .await
            .unwrap();
        clock.0.fetch_add(600, Ordering::Relaxed);
    }
    // The fourth in the hour is refused; what is compiled still answers; another tenant compiles.
    assert_eq!(
        put(&cache, key(4), tenant(1), limits, "x", 1, &compiles).await,
        Err(Miss::Limited)
    );
    assert!(put(&cache, key(1), tenant(1), limits, "x", 1, &compiles).await.is_ok());
    assert!(put(&cache, key(4), tenant(2), limits, "y", 1, &compiles).await.is_ok());
    assert_eq!(compiles.load(Ordering::Relaxed), 4);
    // The first compile was at 0 s: at 3600 s it has left the hour.
    clock.0.store(3599, Ordering::Relaxed);
    assert_eq!(
        put(&cache, key(5), tenant(1), limits, "x", 1, &compiles).await,
        Err(Miss::Limited)
    );
    clock.0.store(3600, Ordering::Relaxed);
    assert!(put(&cache, key(5), tenant(1), limits, "x", 1, &compiles).await.is_ok());
    assert_eq!(
        put(&cache, key(6), tenant(1), limits, "x", 1, &compiles).await,
        Err(Miss::Limited)
    );
}

/// Spec p4/11 → Compilation: each tenant's entries are bounded, and when the cache is full the
/// tenant furthest over its share loses its own code first.
#[tokio::test]
async fn eviction_takes_from_the_tenant_over_its_share() {
    let (cache, _) = cache();
    let compiles = Arc::new(AtomicU64::new(0));
    let limits = CacheLimits {
        max_bytes: 100,
        max_bytes_per_tenant: 40,
        max_per_hour_per_tenant: 100,
    };
    // Tenant 1 has the oldest entry; tenant 2 then churns through three.
    put(&cache, key(1), tenant(1), limits, "quiet", 30, &compiles)
        .await
        .unwrap();
    for code in 2..=4 {
        put(&cache, key(code), tenant(2), limits, "churn", 30, &compiles)
            .await
            .unwrap();
    }
    // Tenant 2 never holds more than its 40 bytes, and tenant 1's older code is still there.
    assert!(cache.get(&key(1)).is_some());
    assert!(cache.get(&key(2)).is_none() && cache.get(&key(3)).is_none() && cache.get(&key(4)).is_some());
    assert_eq!(cache.bytes(), 60);
    // One entry larger than a tenant's whole share is compiled and answered, but not kept.
    let large = put(&cache, key(5), tenant(3), limits, "large", 50, &compiles)
        .await
        .unwrap();
    assert_eq!(*large, "large");
    assert!(cache.get(&key(5)).is_none() && cache.get(&key(1)).is_some());
}
