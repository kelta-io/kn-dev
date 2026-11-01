//! Rate limiting without a shared counter store: today's budgets and keys ([`policy`]), one
//! replica's GCRA slice on governor ([`limiter`]), and the membership + usage sync that sizes
//! the slices ([`cluster`]).

pub mod cluster;
pub mod limiter;
pub mod policy;

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use cluster::{Cluster, SplitMode};
use limiter::ShareLimiter;
use policy::{BurstPolicy, ExemptCidrs, IpPathBudgets, Limit};

#[derive(Debug, Clone)]
pub struct EdgePolicy {
    /// tenant id -> apiCallsPerDay (governor limit); unknown tenants get the default.
    pub api_calls_per_day: HashMap<String, u64>,
    pub user_share: f64,
    pub burst: BurstPolicy,
    pub ip_paths: IpPathBudgets,
    pub exempt: ExemptCidrs,
    pub burst_guard: bool,
}

impl Default for EdgePolicy {
    fn default() -> Self {
        Self {
            api_calls_per_day: HashMap::new(),
            user_share: policy::DEFAULT_USER_SHARE,
            burst: BurstPolicy::Window,
            ip_paths: IpPathBudgets::parse(policy::DEFAULT_IP_PATHS),
            exempt: ExemptCidrs::default(),
            burst_guard: true,
        }
    }
}

impl EdgePolicy {
    pub fn tenant_limit(&self, tenant: &str) -> Limit {
        let d = self
            .api_calls_per_day
            .get(tenant)
            .copied()
            .unwrap_or(policy::DEFAULT_API_CALLS_PER_DAY);
        Limit::new(
            policy::tenant_window_budget(d),
            policy::TENANT_WINDOW,
            self.burst,
        )
    }

    pub fn user_limit(&self, tenant: &str) -> Option<Limit> {
        let t = self.tenant_limit(tenant);
        policy::user_window_budget(t.per_window, self.user_share)
            .map(|b| Limit::new(b, policy::TENANT_WINDOW, self.burst))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Verdict {
    Allowed {
        remaining: u64,
        limit: u64,
    },
    /// Client IP in the exempt list: no limiter consulted.
    Exempt,
    /// Not covered by any limiter (e.g. a public path with no `ip-paths` entry).
    Unlimited,
    Rejected {
        by: &'static str,
        retry_after: Duration,
        limit: u64,
    },
}

impl Verdict {
    pub fn allowed(&self) -> bool {
        !matches!(self, Verdict::Rejected { .. })
    }
}

#[derive(Default)]
struct Snapshot {
    live: usize,
    peer_totals: HashMap<String, f64>,
}

pub struct EdgeLimiter {
    pub policy: EdgePolicy,
    pub mode: SplitMode,
    cluster: Option<Arc<Cluster>>,
    limiters: RwLock<HashMap<String, Arc<ShareLimiter>>>,
    snapshot: RwLock<Snapshot>,
}

impl EdgeLimiter {
    pub fn new(policy: EdgePolicy, mode: SplitMode, cluster: Option<Arc<Cluster>>) -> Arc<Self> {
        Arc::new(Self {
            policy,
            mode,
            cluster,
            limiters: RwLock::new(HashMap::new()),
            snapshot: RwLock::new(Snapshot {
                live: 1,
                peer_totals: HashMap::new(),
            }),
        })
    }

    fn initial_share(&self, key: &str) -> (f64, bool) {
        let snap = self.snapshot.read().unwrap_or_else(|e| e.into_inner());
        let n = snap.live.max(1) as f64;
        match self.mode {
            SplitMode::Local => (1.0, false),
            SplitMode::Static => (1.0 / n, false),
            SplitMode::Sync => {
                let total = snap.peer_totals.get(key).copied().unwrap_or(0.0);
                if total <= 0.0 {
                    (1.0 / n, false)
                } else {
                    let eps = self
                        .cluster
                        .as_ref()
                        .map(|c| c.cfg.eps_frac)
                        .unwrap_or(0.05)
                        * total
                        / n;
                    // Peers are busy on this key, so their buckets are spent: start drained.
                    (eps / (total + n * eps), true)
                }
            }
        }
    }

    fn limiter(&self, key: &str, limit: Limit) -> Arc<ShareLimiter> {
        if let Some(l) = self
            .limiters
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            && l.limit() == limit
        {
            return l.clone();
        }
        let (share, drained) = self.initial_share(key);
        let l = Arc::new(ShareLimiter::new(limit, share, self.policy.burst_guard));
        if drained {
            l.drain();
        }
        let mut g = self.limiters.write().unwrap_or_else(|e| e.into_inner());
        // A budget change (governor limit edited) replaces the limiter.
        match g.get(key) {
            Some(existing) if existing.limit() == limit => existing.clone(),
            _ => {
                g.insert(key.to_owned(), l.clone());
                l
            }
        }
    }

    /// An authenticated request (today's `RateLimitFilter`): exempt IPs bypass; the per-user
    /// window first (a rejection there does not spend the tenant budget), then the tenant's.
    pub fn check_request(&self, tenant: &str, username: Option<&str>, client_ip: &str) -> Verdict {
        if self.policy.exempt.is_exempt(client_ip) {
            return Verdict::Exempt;
        }
        if let (Some(user), Some(ul)) = (username, self.policy.user_limit(tenant)) {
            let d = self.limiter(&policy::user_key(tenant, user), ul).check();
            if !d.allowed {
                return Verdict::Rejected {
                    by: "user",
                    retry_after: d.retry_after,
                    limit: ul.per_window,
                };
            }
        }
        let tl = self.policy.tenant_limit(tenant);
        let d = self.limiter(&policy::tenant_key(tenant), tl).check();
        if d.allowed {
            Verdict::Allowed {
                remaining: d.remaining,
                limit: tl.per_window,
            }
        } else {
            Verdict::Rejected {
                by: "tenant",
                retry_after: d.retry_after,
                limit: tl.per_window,
            }
        }
    }

    /// An unauthenticated request on a configured public prefix (today's `IpRateLimitFilter`).
    pub fn check_public(&self, path: &str, client_ip: &str) -> Verdict {
        let Some((prefix, per_minute)) = self.policy.ip_paths.matching(path) else {
            return Verdict::Unlimited;
        };
        if self.policy.exempt.is_exempt(client_ip) {
            return Verdict::Exempt;
        }
        let limit = Limit::new(per_minute, policy::IP_WINDOW, self.policy.burst);
        let d = self
            .limiter(&policy::ip_key(prefix, client_ip), limit)
            .check();
        if d.allowed {
            Verdict::Allowed {
                remaining: d.remaining,
                limit: per_minute,
            }
        } else {
            Verdict::Rejected {
                by: "ip",
                retry_after: d.retry_after,
                limit: per_minute,
            }
        }
    }

    pub fn share_of(&self, key: &str) -> Option<f64> {
        self.limiters
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .map(|l| l.share())
    }

    /// One sync tick: publish demand, then resize every local limiter.
    pub async fn tick(&self) {
        let Some(cluster) = &self.cluster else { return };
        let all: Vec<(String, Arc<ShareLimiter>)> = self
            .limiters
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(k, l)| (k.clone(), l.clone()))
            .collect();
        let offered: Vec<(String, u64)> = all
            .iter()
            .map(|(k, l)| {
                (
                    k.clone(),
                    l.offered.swap(0, std::sync::atomic::Ordering::AcqRel),
                )
            })
            .collect();
        cluster.publish(&offered).await;
        let live = cluster.live_peers().await + 1;
        for (k, l) in &all {
            l.set_share(cluster.share(k, self.mode).await);
        }
        let peer_totals = cluster.peer_totals().await;
        *self.snapshot.write().unwrap_or_else(|e| e.into_inner()) = Snapshot { live, peer_totals };
    }

    pub fn start_sync(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let me = self.clone();
        tokio::spawn(async move {
            let every = me
                .cluster
                .as_ref()
                .map(|c| c.cfg.sync_interval)
                .unwrap_or(Duration::from_secs(1));
            let mut iv = tokio::time::interval(every);
            iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                iv.tick().await;
                me.tick().await;
            }
        })
    }

    pub async fn leave(&self) {
        if let Some(c) = &self.cluster {
            let _ = c.leave().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_window_first_and_exempt_bypass() {
        let mut p = EdgePolicy {
            burst: BurstPolicy::Seconds(10.0),
            ..Default::default()
        };
        p.exempt = ExemptCidrs::parse("10.0.0.0/8");
        let e = EdgeLimiter::new(p, SplitMode::Local, None);
        // Default tenant: 1735/5 min, user 1562/5 min; burst 10 s -> 58 tenant, 52 user.
        let mut by_user = 0;
        let mut ok = 0;
        for _ in 0..200 {
            match e.check_request("t1", Some("a@x"), "198.51.100.1") {
                Verdict::Allowed { .. } => ok += 1,
                Verdict::Rejected { by: "user", .. } => by_user += 1,
                v => panic!("{v:?}"),
            }
        }
        assert_eq!(ok, 52);
        assert_eq!(by_user, 148);
        // The user's rejections did not spend the tenant budget: another member still has 6.
        let other = (0..10)
            .filter(|_| e.check_request("t1", Some("b@x"), "198.51.100.2").allowed())
            .count();
        assert_eq!(other, 6);
        assert_eq!(
            e.check_request("t1", Some("a@x"), "10.2.3.4"),
            Verdict::Exempt
        );
        assert_eq!(
            e.check_public("/api/records", "198.51.100.1"),
            Verdict::Unlimited
        );
        assert_eq!(
            e.check_public("/api/webhooks/x", "10.0.0.1"),
            Verdict::Exempt
        );
        assert!(matches!(
            e.check_public("/api/webhooks/x", "198.51.100.1"),
            Verdict::Allowed { limit: 300, .. }
        ));
    }
}
