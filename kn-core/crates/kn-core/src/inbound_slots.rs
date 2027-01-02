//! How many of a tenant's inbound deliveries this replica reads and verifies at once: the webhook
//! receiver ([`crate::webhooks`], spec p3/14 C8) and the connector receiver
//! ([`crate::connectors::receiver`], kn-dev spec p10/16 R21) each keep one [`Slots`]. A slot is taken
//! before the body is read, so a slow upload holds it and a flood to one tenant stops at its own
//! bound.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use kn_db::TenantId;

/// The deliveries in flight, by tenant.
#[derive(Clone, Debug, Default)]
pub(crate) struct Slots(Arc<Mutex<HashMap<TenantId, u64>>>);

/// One slot, freed on drop.
#[derive(Debug)]
pub(crate) struct Slot {
    slots: Slots,
    tenant: TenantId,
}

impl Slots {
    /// A slot of `tenant`, `None` when `cap` are taken.
    pub(crate) fn take(&self, tenant: TenantId, cap: u64) -> Option<Slot> {
        let mut counts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let count = counts.get(&tenant).copied().unwrap_or(0);
        if count >= cap {
            return None;
        }
        counts.insert(tenant, count + 1);
        Some(Slot {
            slots: self.clone(),
            tenant,
        })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut counts = self.slots.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = counts.get_mut(&self.tenant) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                counts.remove(&self.tenant);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tenant_stops_at_its_own_bound() {
        let slots = Slots::default();
        let (a, b) = (TenantId::generate(), TenantId::generate());
        let (one, two) = (slots.take(a, 2), slots.take(a, 2));
        assert!(one.is_some() && two.is_some());
        assert!(slots.take(a, 2).is_none(), "the tenant's bound");
        assert!(slots.take(b, 2).is_some(), "another tenant has its own");
        drop(one);
        assert!(slots.take(a, 2).is_some(), "a slot is freed on drop");
        drop(two);
        assert!(slots.0.lock().unwrap().is_empty(), "nothing is kept for an idle tenant");
    }
}
