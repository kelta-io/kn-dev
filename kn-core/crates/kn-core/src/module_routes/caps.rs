//! The route proxy's caps (kn-dev spec p4/06 C17), per core replica, counted while a call or a
//! stream is open: how many at once, in all and per tenant, and how many request body bytes are
//! being read and held.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use kn_db::TenantId;

#[derive(Default)]
struct Counts {
    total: u64,
    tenants: HashMap<TenantId, u64>,
}

/// A count of open things, in all and per tenant.
#[derive(Default)]
pub(crate) struct Limiter {
    counts: Mutex<Counts>,
}

/// One open thing of a [`Limiter`], given back on drop.
pub(crate) struct Slot {
    limiter: Arc<Limiter>,
    tenant: TenantId,
}

impl Limiter {
    /// A slot for `tenant`, unless `total` are open in all or `per_tenant` for the tenant.
    pub(crate) fn take(self: &Arc<Self>, tenant: TenantId, total: u64, per_tenant: u64) -> Option<Slot> {
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        let held = counts.tenants.get(&tenant).copied().unwrap_or(0);
        if counts.total >= total || held >= per_tenant {
            return None;
        }
        counts.total += 1;
        counts.tenants.insert(tenant, held + 1);
        Some(Slot {
            limiter: self.clone(),
            tenant,
        })
    }

    /// How many are open.
    pub(crate) fn open(&self) -> u64 {
        self.counts.lock().unwrap_or_else(PoisonError::into_inner).total
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut counts = self.limiter.counts.lock().unwrap_or_else(PoisonError::into_inner);
        counts.total = counts.total.saturating_sub(1);
        if let Some(held) = counts.tenants.get_mut(&self.tenant) {
            *held = held.saturating_sub(1);
            if *held == 0 {
                counts.tenants.remove(&self.tenant);
            }
        }
    }
}

/// The request body bytes being read and held (`modules.routes.max-buffered-bytes`).
#[derive(Default)]
pub(crate) struct Budget {
    used: AtomicU64,
}

/// Bytes reserved from a [`Budget`], given back on drop.
pub(crate) struct Reservation {
    budget: Arc<Budget>,
    bytes: u64,
}

impl Budget {
    /// Reserves `bytes`, unless that passes `max`.
    pub(crate) fn reserve(self: &Arc<Self>, bytes: u64, max: u64) -> Option<Reservation> {
        let reserved = self
            .used
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes).filter(|next| *next <= max)
            })
            .is_ok();
        reserved.then(|| Reservation {
            budget: self.clone(),
            bytes,
        })
    }

    /// The bytes reserved now.
    #[cfg(test)]
    pub(crate) fn used(&self) -> u64 {
        self.used.load(Ordering::Acquire)
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.budget.used.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn tenant(n: u128) -> TenantId {
        TenantId::from_uuid(uuid::Uuid::from_u128(n)).unwrap()
    }

    #[test]
    fn slots_are_bounded_in_all_and_per_tenant() {
        let limiter = Arc::new(Limiter::default());
        let a1 = limiter.take(tenant(1), 3, 2).unwrap();
        let _a2 = limiter.take(tenant(1), 3, 2).unwrap();
        assert!(limiter.take(tenant(1), 3, 2).is_none(), "the tenant's cap");
        let _b1 = limiter.take(tenant(2), 3, 2).unwrap();
        assert!(limiter.take(tenant(3), 3, 2).is_none(), "the replica's cap");
        assert_eq!(limiter.open(), 3);
        drop(a1);
        assert!(limiter.take(tenant(3), 3, 2).is_some());
    }

    #[test]
    fn bytes_are_reserved_and_given_back() {
        let budget = Arc::new(Budget::default());
        let first = budget.reserve(600, 1000).unwrap();
        assert!(budget.reserve(500, 1000).is_none());
        let _second = budget.reserve(400, 1000).unwrap();
        assert_eq!(budget.used(), 1000);
        drop(first);
        assert_eq!(budget.used(), 400);
    }
}
