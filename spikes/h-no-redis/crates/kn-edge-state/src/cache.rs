//! In-process `moka` cache invalidated over NATS, with a TTL backstop.
//!
//! Replaces the Redis read-through caches of today's gateway: `pat:<sha256>` (PAT metadata,
//! written by the worker at mint, re-cached on a miss, TTL = token expiry) and
//! `user-identity:<tenant>:<email>` (5 min). Staleness is bounded three ways:
//!
//! 1. **Invalidation message** on `kn.inval.<cache>.<key>` (or `*` for all), published by the
//!    writer after its commit. Normal case: staleness = publish latency (sub-millisecond).
//! 2. **Flush on reconnect.** Core-NATS messages published while this process was disconnected
//!    are lost, so every reconnect empties the cache.
//! 3. **TTL.** If an invalidation is lost without a disconnect (writer crashed between commit
//!    and publish, which the outbox prevents in production), the entry dies at its TTL.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures::StreamExt as _;

use crate::conn::ConnState;
use crate::error::{Result, nats};

pub const ALL: &str = "*";

pub fn subject(cache: &str, key: &str) -> String {
    format!("kn.inval.{cache}.{key}")
}

#[derive(Default)]
pub struct CacheStats {
    pub loads: AtomicU64,
    pub invalidations: AtomicU64,
    pub flushes: AtomicU64,
}

#[derive(Clone)]
pub struct InvalidatingCache<V: Clone + Send + Sync + 'static> {
    name: String,
    inner: moka::future::Cache<String, V>,
    pub stats: Arc<CacheStats>,
}

impl<V: Clone + Send + Sync + 'static> InvalidatingCache<V> {
    pub fn new(name: &str, max_capacity: u64, ttl: Duration) -> Self {
        Self {
            name: name.to_owned(),
            inner: moka::future::Cache::builder()
                .max_capacity(max_capacity)
                .time_to_live(ttl)
                .build(),
            stats: Arc::new(CacheStats::default()),
        }
    }

    /// Read-through: concurrent misses on one key share a single load (moka coalesces them).
    pub async fn get_with<F>(&self, key: &str, load: F) -> V
    where
        F: Future<Output = V>,
    {
        let stats = self.stats.clone();
        self.inner
            .get_with(key.to_owned(), async move {
                stats.loads.fetch_add(1, Ordering::Relaxed);
                load.await
            })
            .await
    }

    pub async fn invalidate(&self, key: &str) {
        self.inner.invalidate(key).await;
    }

    pub fn invalidate_all(&self) {
        self.inner.invalidate_all();
    }

    /// Subscribes to this cache's invalidation subject and flushes on every reconnect.
    pub async fn start_invalidation(
        &self,
        client: async_nats::Client,
        conn: ConnState,
    ) -> Result<()> {
        let mut sub = client
            .subscribe(subject(&self.name, ">"))
            .await
            .map_err(nats("subscribe invalidations"))?;
        let prefix = format!("kn.inval.{}.", self.name);
        let me = self.clone();
        tokio::spawn(async move {
            while let Some(msg) = sub.next().await {
                let key = msg
                    .subject
                    .as_str()
                    .strip_prefix(prefix.as_str())
                    .unwrap_or_default();
                me.stats.invalidations.fetch_add(1, Ordering::Relaxed);
                if key == ALL {
                    me.invalidate_all();
                } else {
                    me.invalidate(key).await;
                }
            }
        });
        let me = self.clone();
        let mut reconnects = conn.subscribe_reconnects();
        tokio::spawn(async move {
            while reconnects.changed().await.is_ok() {
                me.stats.flushes.fetch_add(1, Ordering::Relaxed);
                me.invalidate_all();
            }
        });
        Ok(())
    }
}

/// Publishes an invalidation (core NATS, fire-and-forget; production sends it from the outbox).
pub async fn publish_invalidation(
    client: &async_nats::Client,
    cache: &str,
    key: &str,
) -> Result<()> {
    client
        .publish(subject(cache, key), bytes::Bytes::new())
        .await
        .map_err(nats("publish invalidation"))?;
    client.flush().await.map_err(nats("flush invalidation"))
}
