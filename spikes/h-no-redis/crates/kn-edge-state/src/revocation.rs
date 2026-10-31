//! Token revocation pushed to every edge through a KV watch.
//!
//! Today: the worker writes `pat:revoked:<sha256>` (366 d) and deletes `pat:<sha256>`, and
//! writes `user:revoked:<tenant>:<user>` = epoch seconds (2 h, must outlive the longest access
//! token); the gateway does a Redis GET for each on **every** request (two round trips).
//!
//! Here: the writer puts `pat.<sha256>` / `user.<tenant>.<user>` into one bucket; every edge
//! runs a [`RevocationView`], a watch that first replays the bucket (last value per key) and
//! then streams changes into an in-memory map. The request-path check is a hash lookup.
//!
//! A marker only has to outlive whatever an edge could still accept without asking the source
//! of truth: the longest access-token TTL for user markers, the positive PAT cache TTL for PAT
//! markers (an edge that starts later has an empty PAT cache and asks Postgres, where the token
//! row already says `revoked`). So one bucket with `max_age` = 2 h serves both, instead of
//! today's 366-day PAT markers.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use async_nats::jetstream::{self, kv};
use bytes::Bytes;
use futures::StreamExt as _;
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use crate::conn::ConnState;
use crate::error::{Result, nats, with_timeout};
use crate::{now_ms, now_us};

#[derive(Debug, Clone)]
pub struct RevocationConfig {
    pub bucket: String,
    pub max_age: Duration,
    pub replicas: usize,
    pub op_timeout: Duration,
}

impl Default for RevocationConfig {
    fn default() -> Self {
        Self {
            bucket: "kn_revocations".into(),
            max_age: Duration::from_secs(2 * 3600),
            replicas: 1,
            op_timeout: Duration::from_secs(1),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Marker {
    /// When the revocation took effect (ms). Tokens issued at or before it are revoked.
    pub revoked_at_ms: u64,
}

pub fn pat_key(token_hash: &str) -> String {
    format!("pat.{token_hash}")
}

pub fn user_key(tenant: &str, user: &str) -> String {
    format!("user.{tenant}.{user}")
}

pub struct RevocationStore {
    kv: kv::Store,
    cfg: RevocationConfig,
}

pub async fn ensure_bucket(js: &jetstream::Context, cfg: &RevocationConfig) -> Result<kv::Store> {
    js.create_or_update_key_value(kv::Config {
        bucket: cfg.bucket.clone(),
        history: 1,
        max_age: cfg.max_age,
        num_replicas: cfg.replicas,
        ..Default::default()
    })
    .await
    .map_err(nats("create revocation bucket"))
}

impl RevocationStore {
    pub async fn ensure(js: &jetstream::Context, cfg: RevocationConfig) -> Result<Self> {
        Ok(Self {
            kv: ensure_bucket(js, &cfg).await?,
            cfg,
        })
    }

    pub fn kv(&self) -> &kv::Store {
        &self.kv
    }

    /// Writes a marker; returns its revision once JetStream has it on disk.
    pub async fn put(&self, key: &str, marker: Marker) -> Result<u64> {
        let v = Bytes::from(serde_json::to_vec(&marker)?);
        with_timeout("revocation put", self.cfg.op_timeout, async {
            self.kv.put(key, v).await.map_err(nats("revocation put"))
        })
        .await
    }

    pub async fn revoke_pat(&self, token_hash: &str) -> Result<u64> {
        self.put(
            &pat_key(token_hash),
            Marker {
                revoked_at_ms: now_ms(),
            },
        )
        .await
    }

    pub async fn revoke_user(&self, tenant: &str, user: &str) -> Result<u64> {
        self.put(
            &user_key(tenant, user),
            Marker {
                revoked_at_ms: now_ms(),
            },
        )
        .await
    }
}

/// Callback for every applied change: (key, marker, local receive time in µs).
pub type OnChange = Box<dyn Fn(&str, Option<Marker>, u64) + Send + Sync>;

pub struct RevocationView {
    inner: Arc<ViewInner>,
}

struct ViewInner {
    entries: RwLock<HashMap<String, Marker>>,
    synced: AtomicBool,
    synced_after_ms: AtomicU64,
    last_revision: AtomicU64,
    resubscribes: AtomicU64,
    max_age: Duration,
}

#[derive(Debug, Clone, Copy)]
pub struct ViewStatus {
    pub synced: bool,
    /// Time from `start` to the end of the initial replay.
    pub synced_after_ms: u64,
    pub entries: usize,
    pub last_revision: u64,
    pub resubscribes: u64,
}

impl RevocationView {
    /// Starts the watch task. The view answers immediately, but [`ViewStatus::synced`] is false
    /// until the initial replay is done; an edge should not serve authenticated traffic before
    /// that (or must fall back to the source of truth).
    pub async fn start(
        kv: kv::Store,
        conn: ConnState,
        max_age: Duration,
        on_change: Option<OnChange>,
    ) -> Self {
        let inner = Arc::new(ViewInner {
            entries: RwLock::new(HashMap::new()),
            synced: AtomicBool::new(false),
            synced_after_ms: AtomicU64::new(0),
            last_revision: AtomicU64::new(0),
            resubscribes: AtomicU64::new(0),
            max_age,
        });
        let task = inner.clone();
        tokio::spawn(async move { watch_loop(kv, conn, task, on_change).await });
        Self { inner }
    }

    pub async fn status(&self) -> ViewStatus {
        ViewStatus {
            synced: self.inner.synced.load(Ordering::Acquire),
            synced_after_ms: self.inner.synced_after_ms.load(Ordering::Acquire),
            entries: self.inner.entries.read().await.len(),
            last_revision: self.inner.last_revision.load(Ordering::Acquire),
            resubscribes: self.inner.resubscribes.load(Ordering::Acquire),
        }
    }

    async fn marker(&self, key: &str) -> Option<Marker> {
        let g = self.inner.entries.read().await;
        // max_age expiry in NATS 2.10 sends no delete to watchers, so expire locally too.
        let max_age = self.inner.max_age.as_millis() as u64;
        g.get(key)
            .filter(|m| now_ms().saturating_sub(m.revoked_at_ms) < max_age)
            .copied()
    }

    pub async fn is_pat_revoked(&self, token_hash: &str) -> bool {
        self.marker(&pat_key(token_hash)).await.is_some()
    }

    /// Today's `RevokedUserFilter.isRevoked`: revoked when the token was issued at or before
    /// the marker; a token without a readable `iat` counts as revoked.
    pub async fn is_user_token_revoked(
        &self,
        tenant: &str,
        user: &str,
        iat_ms: Option<u64>,
    ) -> bool {
        match self.marker(&user_key(tenant, user)).await {
            None => false,
            Some(m) => iat_ms.is_none_or(|iat| iat <= m.revoked_at_ms),
        }
    }
}

async fn watch_loop(
    kv: kv::Store,
    conn: ConnState,
    inner: Arc<ViewInner>,
    on_change: Option<OnChange>,
) {
    let started = Instant::now();
    let mut backoff = Duration::from_millis(50);
    loop {
        let last = inner.last_revision.load(Ordering::Acquire);
        // First subscription: replay the last value of every key, then stream. After an error:
        // resume right after the last applied revision, so nothing written meanwhile is missed.
        let watch = if last == 0 {
            // An empty bucket never delivers, so "synced" comes from the bucket's message count.
            if let Ok(Ok(st)) = tokio::time::timeout(Duration::from_secs(2), kv.status()).await
                && st.values() == 0
                && !inner.synced.swap(true, Ordering::AcqRel)
            {
                inner
                    .synced_after_ms
                    .store(started.elapsed().as_millis() as u64, Ordering::Release);
            }
            kv.watch_with_history(">").await
        } else {
            kv.watch_all_from_revision(last + 1).await
        };
        let mut watch = match watch {
            Ok(w) => w,
            Err(_) => {
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(1));
                continue;
            }
        };
        backoff = Duration::from_millis(50);
        // After a NATS restart the connection is back at once, but the ordered consumer behind
        // the watch is gone and async-nats only recreates it after missed idle heartbeats
        // (markers acked in that gap reached the views ~9 s late). Recreate it on reconnect.
        let mut reconnects = conn.subscribe_reconnects();
        reconnects.mark_unchanged();
        loop {
            let item = tokio::select! {
                item = watch.next() => item,
                _ = reconnects.changed() => break,
            };
            let Some(Ok(e)) = item else { break };
            let recv = now_us();
            let marker = match e.operation {
                kv::Operation::Put => serde_json::from_slice::<Marker>(&e.value).ok(),
                _ => None,
            };
            {
                let mut g = inner.entries.write().await;
                match marker {
                    Some(m) => {
                        g.insert(e.key.clone(), m);
                    }
                    None => {
                        g.remove(&e.key);
                    }
                }
            }
            inner.last_revision.store(e.revision, Ordering::Release);
            if (e.seen_current || e.delta == 0) && !inner.synced.swap(true, Ordering::AcqRel) {
                inner
                    .synced_after_ms
                    .store(started.elapsed().as_millis() as u64, Ordering::Release);
            }
            if let Some(cb) = &on_change {
                cb(&e.key, marker, recv);
            }
        }
        // Reconnected, or the ordered consumer gave up (server gone for longer than its reset
        // logic covers).
        inner.resubscribes.fetch_add(1, Ordering::AcqRel);
        while !conn.is_connected() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}
