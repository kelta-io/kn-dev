//! One replica's slice of a distributed GCRA limit, on `governor`.
//!
//! governor fixes a limiter's quota at construction, but a replica's share of a tenant budget
//! changes every sync tick. Rebuilding the limiter would reset its state (a fresh, full burst
//! every second). Instead the quota is the **whole** limit in fine-grained cells (`K` cells per
//! request) and a request costs `ceil(K / share)` cells:
//!
//! * sustained rate = `rate * K / cost` = `rate * share` requests/s;
//! * burst capacity in requests = `burst * K / cost` = `burst * share`, so the burst splits with
//!   the share too and N replicas never hold N full bursts;
//! * changing the share changes only the cost; the GCRA state (TAT) survives.
//!
//! **Capacity conservation (the "burst guard").** A share change moves the *refill rate*
//! between replicas; it must not create or destroy saved requests. Without it, cells a replica
//! saved at a small share would buy many more requests once its share grows (an idle replica
//! that becomes busy would get a burst the tenant as a whole does not have), and a share drop
//! would shrink saved requests. With a noisy share (a small tenant has ~1 req/s per replica)
//! the drops land on full buckets and the rises on empty ones, so capacity leaked one way:
//! -4..-10 % for a 5.78/s tenant. So every share change keeps the replica's saved request
//! count, `cells' = cells * old / new`, capped at the bucket. A drop needs *more* cells, which
//! governor cannot add, so the limiter is rebuilt full and drained to the target under a write
//! lock (once per sync tick at most).
//!
//! **No lockout.** governor only consumes cells on a positive decision, so a client hammering
//! past its limit does not push its own reset further out (the 2026-07-11 Redis TTL-refresh
//! lockout cannot happen here). Covered by `rejections_do_not_extend_the_wait`.

use std::num::NonZeroU32;
use std::sync::RwLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use governor::clock::{Clock, DefaultClock};
use governor::middleware::StateInformationMiddleware;
use governor::state::{InMemoryState, NotKeyed};
use governor::{Quota, RateLimiter};

use super::policy::Limit;

type Inner<C> = RateLimiter<NotKeyed, InMemoryState, C, StateInformationMiddleware>;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Decision {
    pub allowed: bool,
    /// Requests left in this replica's share of the burst (X-RateLimit-Remaining).
    pub remaining: u64,
    /// When a rejected request could next succeed (Retry-After), zero when allowed.
    pub retry_after: Duration,
}

pub struct ShareLimiter<C: Clock + Clone = DefaultClock> {
    inner: RwLock<Inner<C>>,
    quota: Quota,
    clock: C,
    limit: Limit,
    cells_per_request: u32,
    burst_cells: u32,
    cost: AtomicU32,
    /// f64 bits of the current share.
    share: AtomicU64,
    /// Requests seen since the last sync tick (demand, accepted or not).
    pub offered: AtomicU64,
    pub accepted: AtomicU64,
    burst_guard: bool,
}

fn cells_per_request(burst: u64) -> u32 {
    // Keep burst * K inside u32 (governor's burst size) with headroom.
    ((u32::MAX as u64 / 2) / burst.max(1)).clamp(1, 1000) as u32
}

/// Cells currently available (costs one cell, i.e. 1/K of a request at share 1).
fn available_cells<C: Clock>(inner: &Inner<C>) -> u32 {
    match inner.check_n(NonZeroU32::MIN) {
        Ok(Ok(snap)) => snap.remaining_burst_capacity(),
        _ => 0,
    }
}

fn consume_cells<C: Clock>(inner: &Inner<C>, n: u32) {
    if let Some(n) = NonZeroU32::new(n) {
        let _ = inner.check_n(n);
    }
}

impl ShareLimiter<DefaultClock> {
    pub fn new(limit: Limit, share: f64, burst_guard: bool) -> Self {
        Self::with_clock(limit, share, burst_guard, DefaultClock::default())
    }
}

impl<C: Clock + Clone> ShareLimiter<C> {
    pub fn with_clock(limit: Limit, share: f64, burst_guard: bool, clock: C) -> Self {
        let k = cells_per_request(limit.burst);
        let burst_cells = (limit.burst * k as u64) as u32;
        let cells_per_window = limit.per_window as u128 * k as u128;
        let period_ns = (limit.window.as_nanos() / cells_per_window).max(1) as u64;
        let quota = Quota::with_period(Duration::from_nanos(period_ns))
            .unwrap_or_else(|| Quota::per_second(NonZeroU32::MIN))
            .allow_burst(NonZeroU32::new(burst_cells).unwrap_or(NonZeroU32::MIN));
        let me = Self {
            inner: RwLock::new(Self::fresh(quota, &clock)),
            quota,
            clock,
            limit,
            cells_per_request: k,
            burst_cells,
            cost: AtomicU32::new(k),
            share: AtomicU64::new(1.0f64.to_bits()),
            offered: AtomicU64::new(0),
            accepted: AtomicU64::new(0),
            burst_guard,
        };
        me.store_share(share);
        me
    }

    fn fresh(quota: Quota, clock: &C) -> Inner<C> {
        RateLimiter::direct_with_clock(quota, clock.clone())
            .with_middleware::<StateInformationMiddleware>()
    }

    pub fn limit(&self) -> Limit {
        self.limit
    }

    pub fn share(&self) -> f64 {
        f64::from_bits(self.share.load(Ordering::Acquire))
    }

    /// Smallest share at which one request still fits in the burst.
    pub fn min_share(&self) -> f64 {
        self.cells_per_request as f64 / self.burst_cells as f64
    }

    fn cost_for(&self, share: f64) -> u32 {
        let c = (self.cells_per_request as f64 / share.max(1e-9)).ceil();
        c.clamp(1.0, self.burst_cells as f64) as u32
    }

    fn store_share(&self, share: f64) {
        let share = share.clamp(self.min_share(), 1.0);
        self.share.store(share.to_bits(), Ordering::Release);
        self.cost.store(self.cost_for(share), Ordering::Release);
    }

    pub fn set_share(&self, share: f64) {
        let old = self.share();
        let new = share.clamp(self.min_share(), 1.0);
        if !self.burst_guard || (new - old).abs() <= f64::EPSILON * old {
            self.store_share(new);
            return;
        }
        // Keep the saved request count: cells * old/new buy as many requests at the new cost.
        let mut g = self.inner.write().unwrap_or_else(|e| e.into_inner());
        let avail = available_cells(&g);
        let want = (avail as f64 * old / new)
            .min(self.burst_cells as f64)
            .floor() as u32;
        if want < avail {
            consume_cells(&g, avail - want);
        } else if want > avail {
            let fresh = Self::fresh(self.quota, &self.clock);
            consume_cells(&fresh, self.burst_cells - want);
            *g = fresh;
        }
        // Under the write lock, so no check sees the new cells with the old cost.
        self.store_share(new);
    }

    /// Empties the bucket: for a limiter created while peers report the key busy (their
    /// buckets are drained, so this replica's fresh full bucket would be a burst nobody has).
    pub fn drain(&self) {
        let g = self.inner.read().unwrap_or_else(|e| e.into_inner());
        consume_cells(&g, available_cells(&g));
    }

    pub fn check(&self) -> Decision {
        self.offered.fetch_add(1, Ordering::Relaxed);
        let g = self.inner.read().unwrap_or_else(|e| e.into_inner());
        let cost = self.cost.load(Ordering::Acquire);
        let n = NonZeroU32::new(cost).unwrap_or(NonZeroU32::MIN);
        match g.check_n(n) {
            Ok(Ok(snap)) => {
                self.accepted.fetch_add(1, Ordering::Relaxed);
                Decision {
                    allowed: true,
                    remaining: (snap.remaining_burst_capacity() / cost) as u64,
                    retry_after: Duration::ZERO,
                }
            }
            Ok(Err(not_until)) => Decision {
                allowed: false,
                remaining: 0,
                retry_after: not_until.wait_time_from(g.clock().now()),
            },
            // The share is too small for one request to ever fit: wait for the next sync.
            Err(_) => Decision {
                allowed: false,
                remaining: 0,
                retry_after: Duration::from_secs(1),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ratelimit::policy::{BurstPolicy, TENANT_WINDOW};
    use governor::clock::FakeRelativeClock;

    fn run(
        l: &ShareLimiter<FakeRelativeClock>,
        clock: &FakeRelativeClock,
        secs: u64,
        offered_per_s: u64,
    ) -> u64 {
        let step = Duration::from_nanos(1_000_000_000 / offered_per_s);
        let mut ok = 0;
        for _ in 0..secs * offered_per_s {
            if l.check().allowed {
                ok += 1;
            }
            clock.advance(step);
        }
        ok
    }

    #[test]
    fn sustained_rate_is_share_times_rate() {
        // 30 000 per 5 min = 100/s; burst 10 s = 1000.
        let limit = Limit::new(30_000, TENANT_WINDOW, BurstPolicy::Seconds(10.0));
        for share in [1.0, 0.7, 0.2, 0.1] {
            let clock = FakeRelativeClock::default();
            let l = ShareLimiter::with_clock(limit, share, true, clock.clone());
            let _ = run(&l, &clock, 30, 400); // spend the burst
            let ok = run(&l, &clock, 60, 400) as f64;
            let want = 100.0 * share * 60.0;
            assert!(
                (ok - want).abs() / want < 0.01,
                "share {share}: {ok} vs {want}"
            );
        }
    }

    #[test]
    fn burst_splits_with_share() {
        let limit = Limit::new(1735, TENANT_WINDOW, BurstPolicy::Window);
        let clock = FakeRelativeClock::default();
        let l = ShareLimiter::with_clock(limit, 1.0 / 3.0, true, clock.clone());
        let mut ok = 0;
        for _ in 0..5000 {
            if l.check().allowed {
                ok += 1;
            }
        }
        assert!((ok as i64 - 578).abs() <= 1, "{ok}");
    }

    #[test]
    fn share_change_keeps_state_and_guard_blocks_saved_burst() {
        let limit = Limit::new(30_000, TENANT_WINDOW, BurstPolicy::Seconds(10.0));
        let clock = FakeRelativeClock::default();
        // An idle replica at a 5 % share has a full bucket (50 requests' worth).
        let l = ShareLimiter::with_clock(limit, 0.05, true, clock.clone());
        l.set_share(0.7);
        let mut ok = 0;
        for _ in 0..2000 {
            if l.check().allowed {
                ok += 1;
            }
        }
        // Guard on: still ~50 requests of burst, not 700.
        assert!(ok <= 52, "guarded burst {ok}");
        let clock2 = FakeRelativeClock::default();
        let l2 = ShareLimiter::with_clock(limit, 0.05, false, clock2);
        l2.set_share(0.7);
        let ok2 = (0..2000).filter(|_| l2.check().allowed).count();
        assert!(ok2 >= 690, "unguarded burst {ok2}");
    }

    #[test]
    fn share_drop_keeps_saved_requests_and_jitter_is_neutral() {
        // 30 000 per 5 min, burst 1000. At share 0.5 the bucket holds 500 requests.
        let limit = Limit::new(30_000, TENANT_WINDOW, BurstPolicy::Seconds(10.0));
        let spend = |l: &ShareLimiter<FakeRelativeClock>, n: usize| {
            (0..n).filter(|_| l.check().allowed).count()
        };
        let clock = FakeRelativeClock::default();
        let l = ShareLimiter::with_clock(limit, 0.5, true, clock.clone());
        assert_eq!(spend(&l, 400), 400); // 100 requests saved
        l.set_share(0.25);
        // Conserved: still ~100 (without conservation the drop would leave 50).
        let left = spend(&l, 1000);
        assert!((98..=101).contains(&left), "after drop {left}");
        // A drop below the saved count is capped at the new burst slice (0.05 * 1000 = 50).
        let l = ShareLimiter::with_clock(limit, 0.5, true, clock.clone());
        assert_eq!(spend(&l, 300), 300); // 200 saved
        l.set_share(0.05);
        let left = spend(&l, 1000);
        assert!((49..=51).contains(&left), "capped {left}");
        // Down-up cycles of a noisy share neither create nor destroy saved requests.
        let l = ShareLimiter::with_clock(limit, 0.4, true, clock.clone());
        assert_eq!(spend(&l, 300), 300); // 100 saved
        for _ in 0..50 {
            l.set_share(0.3);
            l.set_share(0.45);
            l.set_share(0.4);
        }
        let left = spend(&l, 1000);
        assert!((95..=101).contains(&left), "after jitter {left}");
    }

    #[test]
    fn rejections_do_not_extend_the_wait() {
        // The Redis-era lockout: a window whose TTL is refreshed by every request never resets.
        let limit = Limit::new(1735, TENANT_WINDOW, BurstPolicy::Seconds(10.0));
        let clock = FakeRelativeClock::default();
        let l = ShareLimiter::with_clock(limit, 1.0, true, clock.clone());
        // Hammer at 100x the rate for 10 minutes: the accepted rate stays at the budget.
        let ok = run(&l, &clock, 600, 578) as f64;
        let want = 1735.0 * 2.0 + 58.0; // two windows + the initial burst
        assert!((ok - want).abs() / want < 0.01, "{ok} vs {want}");
        // Stop hammering: the next request after one emission interval passes.
        let d = l.check();
        clock.advance(d.retry_after.max(Duration::from_millis(1)));
        assert!(l.check().allowed);
    }

    #[test]
    fn retry_after_is_the_real_wait() {
        let limit = Limit::new(60, Duration::from_secs(60), BurstPolicy::Seconds(1.0)); // 1/s, burst 1
        let clock = FakeRelativeClock::default();
        let l = ShareLimiter::with_clock(limit, 1.0, true, clock.clone());
        assert!(l.check().allowed);
        clock.advance(Duration::from_millis(300));
        let d = l.check();
        assert!(!d.allowed);
        assert!(
            (d.retry_after.as_millis() as i64 - 700).abs() <= 2,
            "{:?}",
            d.retry_after
        );
    }

    #[test]
    fn drain_empties_the_bucket() {
        let limit = Limit::new(30_000, TENANT_WINDOW, BurstPolicy::Seconds(10.0));
        let clock = FakeRelativeClock::default();
        let l = ShareLimiter::with_clock(limit, 0.5, true, clock);
        l.drain();
        assert!(!l.check().allowed);
    }
}
