//! Replica membership and usage sync through one NATS KV bucket.
//!
//! Every replica puts `edge.<id>` once per sync interval: a heartbeat carrying its smoothed
//! **demand** (requests offered per second, accepted or not) for every key it saw recently.
//! Every replica watches `edge.*`, so peers' entries are pushed to it.
//!
//! * **Membership.** A peer is live while its heartbeats keep coming (`member_ttl`, 3 s by
//!   default). A graceful leave deletes the key (peers drop it at once); a crash is noticed by
//!   the missing heartbeats. NATS 2.10 does not tell watchers when `max_age` removes a message,
//!   so liveness is judged locally from arrival times, not from the bucket.
//! * **Shares.** For a key with demand `d_i` on replica `i` (from the heartbeats every replica
//!   sees, so all replicas compute from the same numbers), replica `i`'s share is
//!   `(d_i + eps) / (sum(d) + N * eps)` with `eps = eps_frac * sum(d) / N`. Shares sum to 1; if
//!   every replica is constrained the cluster admits exactly the budget, and a replica with no
//!   traffic keeps a small slice so its first requests are not all rejected. No demand anywhere
//!   means `1/N`.
//!   A replica's *own* `d_i` is also taken from the watch (the echo of its own heartbeat), not
//!   from its local counters, so it uses exactly what its peers see. Mixing fresh local demand
//!   with frozen peer demand made the shares sum to more than 1 during an outage (+5..9 %).
//! * **Partition.** Peers are never expired while this replica is disconnected from NATS, for
//!   `member_ttl` after it reconnects, or while the watch has not echoed this replica's own
//!   heartbeat within `member_ttl`: the shares freeze at their last values instead of every
//!   replica concluding it is alone and granting the whole budget. The echo rule matters after
//!   a NATS restart: the connection comes back at once, but the watch's consumer is gone and
//!   async-nats only recreates it after missed idle heartbeats (about 5 s). Without the rule
//!   every replica expired its peers and took a share of 1 for those seconds (+45 %).
//! * **Watchdog.** The watch is recreated from the last revision seen on every reconnect, and
//!   when the echo is older than [`STALL_AFTER`] sync intervals while connected.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use async_nats::jetstream::{self, kv};
use bytes::Bytes;
use futures::StreamExt as _;
use serde::{Deserialize, Serialize};
use tokio::sync::{RwLock, watch};

use crate::conn::ConnState;
use crate::error::{Result, nats, with_timeout};
use crate::now_ms;

/// The watch counts as stalled when this replica's own heartbeat has not come back through it
/// for this many sync intervals while connected.
pub const STALL_AFTER: f64 = 2.5;

#[derive(Debug, Clone)]
pub struct ClusterConfig {
    pub bucket: String,
    pub id: String,
    pub sync_interval: Duration,
    pub member_ttl: Duration,
    pub ewma_alpha: f64,
    pub eps_frac: f64,
    pub op_timeout: Duration,
}

impl ClusterConfig {
    pub fn new(cluster: &str, id: &str) -> Self {
        Self {
            bucket: format!("kn_edge_{cluster}"),
            id: id.to_owned(),
            sync_interval: Duration::from_secs(1),
            member_ttl: Duration::from_secs(3),
            ewma_alpha: 0.3,
            eps_frac: 0.05,
            op_timeout: Duration::from_millis(500),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Heartbeat {
    pub id: String,
    pub seq: u64,
    pub sent_ms: u64,
    /// key -> offered requests per second (EWMA).
    pub demand: HashMap<String, f64>,
}

struct Peer {
    last_seen: Instant,
    demand: HashMap<String, f64>,
}

pub struct Cluster {
    pub cfg: ClusterConfig,
    kv: kv::Store,
    conn: ConnState,
    peers: RwLock<HashMap<String, Peer>>,
    /// This replica's demand as its peers see it: the last own heartbeat echoed by the watch.
    published: RwLock<HashMap<String, f64>>,
    /// When the watch last delivered this replica's own heartbeat, and its seq.
    echo_at: RwLock<Option<Instant>>,
    echo_seq: watch::Sender<u64>,
    pub watch_restarts: AtomicU64,
    ewma: RwLock<HashMap<String, f64>>,
    seq: AtomicU64,
    pub put_failures: AtomicU64,
    reconnected_at: RwLock<Option<Instant>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitMode {
    /// Every replica enforces the whole budget (what an in-memory limiter does today: N x).
    Local,
    /// `1/N` of the budget per live replica, no usage sync.
    Static,
    /// Demand-weighted shares from the usage sync.
    Sync,
}

impl Cluster {
    pub async fn join(
        js: &jetstream::Context,
        conn: ConnState,
        cfg: ClusterConfig,
    ) -> Result<Arc<Self>> {
        let kv = js
            .create_or_update_key_value(kv::Config {
                bucket: cfg.bucket.clone(),
                history: 1,
                // Storage hygiene only: crashed replicas' entries leave the bucket by themselves.
                // File storage so the bucket survives a NATS restart (memory streams do not).
                max_age: cfg.member_ttl * 10,
                storage: jetstream::stream::StorageType::File,
                ..Default::default()
            })
            .await
            .map_err(nats("create edge bucket"))?;
        let me = Arc::new(Self {
            kv,
            conn,
            peers: RwLock::new(HashMap::new()),
            published: RwLock::new(HashMap::new()),
            echo_at: RwLock::new(None),
            echo_seq: watch::Sender::new(0),
            watch_restarts: AtomicU64::new(0),
            ewma: RwLock::new(HashMap::new()),
            seq: AtomicU64::new(0),
            put_failures: AtomicU64::new(0),
            reconnected_at: RwLock::new(None),
            cfg,
        });
        let w = me.clone();
        tokio::spawn(async move { w.watch_loop().await });
        let r = me.clone();
        tokio::spawn(async move {
            let mut rx = r.conn.subscribe_reconnects();
            while rx.changed().await.is_ok() {
                *r.reconnected_at.write().await = Some(Instant::now());
            }
        });
        Ok(me)
    }

    async fn watch_loop(self: Arc<Self>) {
        let mut last_rev = 0u64;
        loop {
            let watch = if last_rev == 0 {
                self.kv.watch_with_history("edge.*").await
            } else {
                self.kv.watch_from_revision("edge.*", last_rev + 1).await
            };
            let Ok(mut watch) = watch else {
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            };
            let started = Instant::now();
            let stall = self.cfg.sync_interval.mul_f64(STALL_AFTER);
            let mut reconnects = self.conn.subscribe_reconnects();
            reconnects.mark_unchanged();
            loop {
                let next = tokio::select! {
                    r = tokio::time::timeout(Duration::from_millis(250), watch.next()) => r,
                    // A NATS restart loses the watch's consumer; do not wait for async-nats.
                    _ = reconnects.changed() => break,
                };
                let e = match next {
                    Ok(Some(Ok(e))) => e,
                    // Error or end of stream: recreate from the last revision.
                    Ok(_) => break,
                    Err(_) => {
                        let echo_age = self.echo_at.read().await.map(|t| t.elapsed());
                        let stalled = echo_age.is_none_or(|a| a > stall);
                        if self.conn.is_connected()
                            && self.conn.in_state_for() > stall
                            && started.elapsed() > stall
                            && stalled
                        {
                            self.watch_restarts.fetch_add(1, Ordering::Relaxed);
                            break;
                        }
                        continue;
                    }
                };
                last_rev = e.revision;
                let id = e.key.strip_prefix("edge.").unwrap_or(&e.key).to_owned();
                if id == self.cfg.id {
                    if e.operation == kv::Operation::Put
                        && let Ok(hb) = serde_json::from_slice::<Heartbeat>(&e.value)
                    {
                        let age = Duration::from_millis(now_ms().saturating_sub(hb.sent_ms));
                        if age <= self.cfg.member_ttl {
                            *self.published.write().await = hb.demand;
                            *self.echo_at.write().await = Some(Instant::now());
                            self.echo_seq.send_replace(hb.seq);
                        }
                    }
                    continue;
                }
                match e.operation {
                    kv::Operation::Put => {
                        if let Ok(hb) = serde_json::from_slice::<Heartbeat>(&e.value) {
                            // Replayed history older than the TTL is not a live member.
                            let age = Duration::from_millis(now_ms().saturating_sub(hb.sent_ms));
                            if age > self.cfg.member_ttl {
                                continue;
                            }
                            self.peers.write().await.insert(
                                id,
                                Peer {
                                    last_seen: Instant::now()
                                        .checked_sub(age)
                                        .unwrap_or_else(Instant::now),
                                    demand: hb.demand,
                                },
                            );
                        }
                    }
                    _ => {
                        self.peers.write().await.remove(&id);
                    }
                }
            }
            while !self.conn.is_connected() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    }

    /// Peers may be expired only while we are connected and have been for a full TTL, and the
    /// watch is delivering (our own heartbeat came back within the TTL).
    async fn can_expire(&self) -> bool {
        if !self.conn.is_connected() || self.conn.in_state_for() < self.cfg.member_ttl {
            return false;
        }
        match *self.echo_at.read().await {
            Some(t) if t.elapsed() <= self.cfg.member_ttl => {}
            _ => return false,
        }
        match *self.reconnected_at.read().await {
            Some(t) => t.elapsed() >= self.cfg.member_ttl,
            None => true,
        }
    }

    pub async fn live_peers(&self) -> usize {
        let expire = self.can_expire().await;
        let mut g = self.peers.write().await;
        if expire {
            let ttl = self.cfg.member_ttl;
            g.retain(|_, p| p.last_seen.elapsed() <= ttl);
        }
        g.len()
    }

    /// Feeds this tick's offered counts (requests since the last tick) and publishes the
    /// heartbeat. Returns once the put is acknowledged and echoed by the watch (at most
    /// `op_timeout` more), or has failed (counted, not fatal: shares then run on the last known
    /// numbers).
    pub async fn publish(&self, offered: &[(String, u64)]) {
        let secs = self.cfg.sync_interval.as_secs_f64();
        let a = self.cfg.ewma_alpha;
        let demand = {
            let mut ew = self.ewma.write().await;
            for (k, n) in offered {
                let rate = *n as f64 / secs;
                let e = ew.entry(k.clone()).or_insert(rate);
                *e = a * rate + (1.0 - a) * *e;
            }
            // Keys not seen this tick decay too.
            for (k, e) in ew.iter_mut() {
                if !offered.iter().any(|(o, _)| o == k) {
                    *e *= 1.0 - a;
                }
            }
            ew.retain(|_, e| *e >= 0.01);
            ew.clone()
        };
        let seq = self.seq.fetch_add(1, Ordering::AcqRel) + 1;
        let hb = Heartbeat {
            id: self.cfg.id.clone(),
            seq,
            sent_ms: now_ms(),
            demand,
        };
        let Ok(v) = serde_json::to_vec(&hb) else {
            return;
        };
        let key = format!("edge.{}", self.cfg.id);
        let r = with_timeout("heartbeat put", self.cfg.op_timeout, async {
            self.kv
                .put(key.as_str(), Bytes::from(v))
                .await
                .map_err(nats("heartbeat put"))
        })
        .await;
        if r.is_err() {
            self.put_failures.fetch_add(1, Ordering::Relaxed);
            return;
        }
        // Shares are computed right after this returns; wait for our own echo so they use the
        // demand just published.
        let mut rx = self.echo_seq.subscribe();
        let _ = tokio::time::timeout(self.cfg.op_timeout, rx.wait_for(|s| *s >= seq)).await;
    }

    /// Whether any live peer reports demand for `key` (a new local limiter then starts drained).
    pub async fn peers_busy(&self, key: &str) -> bool {
        self.peers
            .read()
            .await
            .values()
            .any(|p| p.demand.get(key).copied().unwrap_or(0.0) > 0.0)
    }

    /// This replica's share of `key`'s budget.
    pub async fn share(&self, key: &str, mode: SplitMode) -> f64 {
        match mode {
            SplitMode::Local => 1.0,
            SplitMode::Static => 1.0 / (self.live_peers().await + 1) as f64,
            SplitMode::Sync => {
                let _ = self.live_peers().await;
                let mine = self.published.read().await.get(key).copied().unwrap_or(0.0);
                let peers = self.peers.read().await;
                let n = (peers.len() + 1) as f64;
                let total = mine
                    + peers
                        .values()
                        .map(|p| p.demand.get(key).copied().unwrap_or(0.0))
                        .sum::<f64>();
                if total <= 0.0 {
                    return 1.0 / n;
                }
                let eps = self.cfg.eps_frac * total / n;
                if std::env::var("KN_DEBUG_KEY").is_ok_and(|k| k == key) {
                    let ps: Vec<String> = peers
                        .iter()
                        .map(|(id, p)| {
                            format!("{id}={:.1}", p.demand.get(key).copied().unwrap_or(0.0))
                        })
                        .collect();
                    eprintln!(
                        "{} share {key}: mine={mine:.1} peers={ps:?} -> {:.4}",
                        self.cfg.id,
                        (mine + eps) / (total + n * eps)
                    );
                }
                (mine + eps) / (total + n * eps)
            }
        }
    }

    /// Sum of live peers' demand per key (for sizing a limiter created between ticks).
    pub async fn peer_totals(&self) -> HashMap<String, f64> {
        let mut out: HashMap<String, f64> = HashMap::new();
        for p in self.peers.read().await.values() {
            for (k, d) in &p.demand {
                *out.entry(k.clone()).or_insert(0.0) += *d;
            }
        }
        out
    }

    /// Graceful leave: peers drop this replica at once instead of after `member_ttl`.
    pub async fn leave(&self) -> Result<()> {
        let key = format!("edge.{}", self.cfg.id);
        with_timeout("leave", self.cfg.op_timeout, async {
            self.kv.delete(key.as_str()).await.map_err(nats("leave"))
        })
        .await
    }
}
