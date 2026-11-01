//! Today's rate-limit semantics, as data and pure functions (reference: kelta-gateway
//! `RateLimitFilter`, `GatewayCacheManager#getRateLimitForTenant`, `IpRateLimitFilter`,
//! `RateLimitExemptionService`; kelta-auth `PortalPublicRateLimitFilter`).
//!
//! * Tenant window: `max(1, (apiCallsPerDay / 288) * 5)` requests per **5 minutes** (default
//!   100 000/day -> 1 735). Note the `* 5`: the window allows five times the tenant's average
//!   daily pace; the class Javadoc's "/ 1440 per minute" is stale.
//! * Per-user window: `max(1, round(tenantWindow * user_share))`, share default 0.9, checked
//!   **before** the tenant window; a share >= 1 (or a user budget >= the tenant's) skips it.
//!   Keyed on the principal's username (email for both JWTs and PATs).
//! * Per-IP windows for unauthenticated path prefixes, `<prefix>=<per-minute>`, longest prefix
//!   wins, each prefix its own bucket per client IP, 60 s window.
//! * Exempt CIDRs bypass the IP and the tenant/user windows; a bare address is a single host.
//! * Every limiter fails open when its store is unreachable.
//!
//! Kelta Next keeps the budgets and keys and changes the algorithm: fixed window -> GCRA with
//! `rate = budget / window` and a configurable burst (see [`BurstPolicy`]).

use std::net::IpAddr;
use std::time::Duration;

use ipnet::IpNet;

pub const TENANT_WINDOW: Duration = Duration::from_secs(300);
pub const WINDOWS_PER_DAY: u64 = 288;
pub const DEFAULT_API_CALLS_PER_DAY: u64 = 100_000;
pub const DEFAULT_USER_SHARE: f64 = 0.9;
pub const IP_WINDOW: Duration = Duration::from_secs(60);
pub const DEFAULT_IP_BUDGET: u64 = 100;

/// Today's gateway default for `kelta.gateway.rate-limit.ip-paths`.
pub const DEFAULT_IP_PATHS: &str = "/actuator/health=100,/api/modules/webhooks=300,/api/modules/.well-known=120,\
/api/webhooks=300,/api/webhooks/mail=600,/api/webhooks/ses=600";

/// The tenant window budget, exactly as `GatewayCacheManager#getRateLimitForTenant` computes it
/// (integer division first).
pub fn tenant_window_budget(api_calls_per_day: u64) -> u64 {
    ((api_calls_per_day / WINDOWS_PER_DAY) * 5).max(1)
}

/// `RateLimitFilter.checkPerUser`: `None` when the user window would not be tighter than the
/// tenant's (nothing to enforce). An out-of-range share falls back to the default.
pub fn user_window_budget(tenant_budget: u64, user_share: f64) -> Option<u64> {
    let share = if user_share <= 0.0 || user_share > 1.0 {
        DEFAULT_USER_SHARE
    } else {
        user_share
    };
    let b = ((tenant_budget as f64 * share).round() as u64).max(1);
    (b < tenant_budget).then_some(b)
}

/// How much of a window may be spent at once.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BurstPolicy {
    /// The whole window budget, like today's fixed window right after it resets (and, like
    /// today's boundary case, up to ~2x the budget across one window length).
    Window,
    /// `seconds` worth of the sustained rate.
    Seconds(f64),
}

/// A GCRA limit: `per_window` requests per `window`, with a burst.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limit {
    pub per_window: u64,
    pub window: Duration,
    pub burst: u64,
}

impl Limit {
    pub fn new(per_window: u64, window: Duration, burst: BurstPolicy) -> Self {
        let burst = match burst {
            BurstPolicy::Window => per_window,
            BurstPolicy::Seconds(s) => {
                ((per_window as f64 * s / window.as_secs_f64()).round() as u64).clamp(1, per_window)
            }
        };
        Self {
            per_window,
            window,
            burst,
        }
    }

    pub fn rate_per_sec(&self) -> f64 {
        self.per_window as f64 / self.window.as_secs_f64()
    }

    pub fn per_minute(&self) -> f64 {
        self.rate_per_sec() * 60.0
    }
}

/// `<prefix>=<per-minute>` entries, longest prefix first (today's `parsePathBudgets`): blank and
/// unparsable budgets fall back to 100, non-positive budgets drop the entry.
#[derive(Debug, Clone, Default)]
pub struct IpPathBudgets {
    entries: Vec<(String, u64)>,
}

impl IpPathBudgets {
    pub fn parse(spec: &str) -> Self {
        let mut entries: Vec<(String, u64)> = Vec::new();
        for raw in spec.split(',').map(str::trim).filter(|e| !e.is_empty()) {
            let (path, limit) = match raw.split_once('=') {
                Some((p, l)) => (
                    p.trim(),
                    l.trim().parse::<i64>().unwrap_or(DEFAULT_IP_BUDGET as i64),
                ),
                None => (raw, DEFAULT_IP_BUDGET as i64),
            };
            if path.is_empty() || limit <= 0 {
                continue;
            }
            entries.retain(|(p, _)| p != path);
            entries.push((path.to_owned(), limit as u64));
        }
        entries.sort_by_key(|e| std::cmp::Reverse(e.0.len()));
        Self { entries }
    }

    /// The most specific configured prefix of `path` and its per-minute budget.
    pub fn matching(&self, path: &str) -> Option<(&str, u64)> {
        self.entries
            .iter()
            .find(|(p, _)| path.starts_with(p.as_str()))
            .map(|(p, l)| (p.as_str(), *l))
    }
}

/// `RateLimitExemptionService`: CIDRs or bare hosts; invalid entries are skipped.
#[derive(Debug, Clone, Default)]
pub struct ExemptCidrs {
    nets: Vec<IpNet>,
}

impl ExemptCidrs {
    pub fn parse(spec: &str) -> Self {
        let nets = spec
            .split(',')
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .filter_map(|e| {
                e.parse::<IpNet>()
                    .ok()
                    .or_else(|| e.parse::<IpAddr>().ok().map(IpNet::from))
            })
            .collect();
        Self { nets }
    }

    pub fn is_exempt(&self, ip: &str) -> bool {
        // IPv4-mapped IPv6 (::ffff:a.b.c.d) is compared as IPv4, like `normalizeIp`.
        let Ok(addr) = ip.trim().parse::<IpAddr>() else {
            return false;
        };
        let addr = match addr {
            IpAddr::V6(v6) => v6
                .to_ipv4_mapped()
                .map(IpAddr::V4)
                .unwrap_or(IpAddr::V6(v6)),
            v4 => v4,
        };
        self.nets.iter().any(|n| n.contains(&addr))
    }

    pub fn len(&self) -> usize {
        self.nets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nets.is_empty()
    }
}

pub fn tenant_key(tenant: &str) -> String {
    format!("t:{tenant}")
}

pub fn user_key(tenant: &str, username: &str) -> String {
    format!("u:{tenant}:{username}")
}

pub fn ip_key(prefix: &str, ip: &str) -> String {
    format!("ip:{prefix}:{ip}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tenant_budget_matches_gateway_cache_manager() {
        assert_eq!(tenant_window_budget(100_000), 1735); // (100000/288)=347 * 5
        assert_eq!(tenant_window_budget(1_728_000), 30_000);
        assert_eq!(tenant_window_budget(10), 1); // floored at 1
    }

    #[test]
    fn user_budget_rounds_and_skips_when_not_tighter() {
        assert_eq!(user_window_budget(1735, 0.9), Some(1562)); // round(1561.5)
        assert_eq!(user_window_budget(1735, 1.0), None);
        assert_eq!(user_window_budget(1, 0.9), None); // max(1, 1) == tenant budget
        assert_eq!(user_window_budget(1735, 7.0), Some(1562)); // out of range -> default
        assert_eq!(user_window_budget(1735, 0.0), Some(1562));
    }

    #[test]
    fn ip_paths_longest_prefix_and_bad_entries() {
        let b = IpPathBudgets::parse(DEFAULT_IP_PATHS);
        assert_eq!(
            b.matching("/api/webhooks/mail/inbound"),
            Some(("/api/webhooks/mail", 600))
        );
        assert_eq!(
            b.matching("/api/webhooks/flow-1"),
            Some(("/api/webhooks", 300))
        );
        assert_eq!(
            b.matching("/api/modules/webhooks/t/m"),
            Some(("/api/modules/webhooks", 300))
        );
        assert_eq!(b.matching("/api/records"), None);
        let b = IpPathBudgets::parse(" /a=abc, /b=0, /c=-5, /d , ,=5");
        assert_eq!(b.matching("/a/x"), Some(("/a", 100)));
        assert_eq!(b.matching("/b"), None);
        assert_eq!(b.matching("/c"), None);
        assert_eq!(b.matching("/d"), Some(("/d", 100)));
    }

    #[test]
    fn exempt_cidrs() {
        let e = ExemptCidrs::parse("10.0.0.0/8, 192.0.2.7, 2001:db8::/32, nonsense, 300.1.1.1");
        assert_eq!(e.len(), 3);
        assert!(e.is_exempt("10.1.2.3"));
        assert!(e.is_exempt("192.0.2.7"));
        assert!(!e.is_exempt("192.0.2.8"));
        assert!(e.is_exempt("2001:db8::1"));
        assert!(e.is_exempt("::ffff:10.9.9.9"));
        assert!(!e.is_exempt("not-an-ip"));
        assert!(ExemptCidrs::parse("").is_empty());
    }

    #[test]
    fn burst_policies() {
        let l = Limit::new(1735, TENANT_WINDOW, BurstPolicy::Window);
        assert_eq!(l.burst, 1735);
        let l = Limit::new(1735, TENANT_WINDOW, BurstPolicy::Seconds(10.0));
        assert_eq!(l.burst, 58); // 5.78/s * 10 s
        assert!((l.per_minute() - 347.0).abs() < 1e-9);
    }
}
