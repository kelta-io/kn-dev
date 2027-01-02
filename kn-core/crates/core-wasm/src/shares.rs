//! Who may run now (spec p4/11 → One call, step 1 and 2): the pool's slots, each tenant's share
//! of them, each tenant's fuel bucket, and the guest memory of the process and of each tenant.
//! All of it is per process.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;
use uuid::Uuid;

use crate::limits::Share;

/// A monotonic clock. Tests drive a manual one.
pub trait Clock: Send + Sync + 'static {
    /// The time since the clock started.
    fn now(&self) -> Duration;
}

/// The process's monotonic clock.
#[derive(Debug)]
pub struct SystemClock(std::time::Instant);

impl Default for SystemClock {
    fn default() -> Self {
        Self(std::time::Instant::now())
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
}

#[derive(Debug)]
struct Tenant {
    running: u64,
    /// Fuel in the bucket.
    fuel: u64,
    /// The bucket's size when it was last touched.
    capacity: u64,
    refilled: Duration,
    memory: usize,
}

#[derive(Debug, Default)]
struct Inner {
    in_use: u32,
    memory: usize,
    tenants: HashMap<Uuid, Tenant>,
}

pub(crate) struct Shares {
    slots: u32,
    /// The most slots one tenant holds, whatever its setting says.
    tenant_slots: u64,
    memory_limit: usize,
    clock: Arc<dyn Clock>,
    inner: Mutex<Inner>,
    changed: Notify,
}

/// Why a permit was not given in time: `busy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Busy;

impl Shares {
    /// The write hooks' share: one tenant holds at most three quarters of the slots.
    pub(crate) fn new(slots: u32, memory_limit: usize, clock: Arc<dyn Clock>) -> Arc<Self> {
        Self::with(slots, Share::of_pool(slots), memory_limit, clock)
    }

    /// The flow scripts' share (kn-dev spec p8/42 R14): one tenant holds at most half the slots.
    /// Their memory is bounded by the slots and each call's cap, so it has no budget of its own.
    pub(crate) fn halved(slots: u32, clock: Arc<dyn Clock>) -> Arc<Self> {
        Self::with(slots, u64::from(slots / 2).max(1), usize::MAX, clock)
    }

    fn with(slots: u32, tenant_slots: u64, memory_limit: usize, clock: Arc<dyn Clock>) -> Arc<Self> {
        Arc::new(Self {
            slots,
            tenant_slots,
            memory_limit,
            clock,
            inner: Mutex::default(),
            changed: Notify::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Instances running now.
    pub(crate) fn in_use(&self) -> u32 {
        self.lock().in_use
    }

    /// Guest memory in use now, in bytes.
    pub(crate) fn memory(&self) -> usize {
        self.lock().memory
    }

    /// One try: a pool slot, a slot of the tenant's share and the call's whole fuel. `Err` is how
    /// long until the tenant's bucket could hold the fuel, when fuel is what is missing.
    fn try_acquire(self: &Arc<Self>, share: &Share, fuel: u64) -> Result<Permit, Option<Duration>> {
        let now = self.clock.now();
        let mut inner = self.lock();
        if inner.in_use >= self.slots {
            return Err(None);
        }
        let rate = share.fuel_rate();
        // A bucket holds one second of the tenant's rate, or one call when a call needs more.
        let capacity = rate.max(fuel);
        let tenant = inner.tenants.entry(share.tenant).or_insert(Tenant {
            running: 0,
            fuel: capacity,
            capacity,
            refilled: now,
            memory: 0,
        });
        let elapsed = now.saturating_sub(tenant.refilled);
        let refill = u64::try_from(u128::from(rate) * elapsed.as_nanos() / 1_000_000_000).unwrap_or(u64::MAX);
        tenant.fuel = tenant.fuel.saturating_add(refill).min(capacity);
        tenant.capacity = capacity;
        tenant.refilled = now;
        if tenant.running >= share.concurrent(self.tenant_slots) {
            return Err(None);
        }
        if tenant.fuel < fuel {
            let missing = fuel - tenant.fuel;
            let nanos = u128::from(missing) * 1_000_000_000 / u128::from(rate);
            return Err(Some(
                Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX)).max(Duration::from_millis(1)),
            ));
        }
        tenant.fuel -= fuel;
        tenant.running += 1;
        inner.in_use += 1;
        Ok(Permit {
            shares: Arc::clone(self),
            tenant: share.tenant,
            tenant_memory_limit: share.memory_bytes(),
            fuel,
        })
    }

    /// Returns fuel a call did not use to its tenant's bucket.
    pub(crate) fn refund(&self, share: &Share, unused: u64) {
        {
            let mut inner = self.lock();
            let idle = inner.tenants.get_mut(&share.tenant).is_some_and(|tenant| {
                tenant.fuel = tenant.fuel.saturating_add(unused).min(tenant.capacity);
                tenant.running == 0 && tenant.memory == 0 && tenant.fuel >= tenant.capacity
            });
            if idle {
                inner.tenants.remove(&share.tenant);
            }
        }
        self.changed.notify_waiters();
    }

    /// Waits, at most the share's `slot-wait`, for a permit.
    pub(crate) async fn acquire(self: &Arc<Self>, share: &Share, fuel: u64) -> Result<Permit, Busy> {
        let deadline = tokio::time::Instant::now() + share.slot_wait();
        loop {
            let notified = self.changed.notified();
            let retry_in = match self.try_acquire(share, fuel) {
                Ok(permit) => return Ok(permit),
                Err(retry_in) => retry_in,
            };
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Err(Busy);
            }
            let wake = retry_in.map_or(deadline, |d| (now + d).min(deadline));
            tokio::select! {
                () = notified => {}
                () = tokio::time::sleep_until(wake) => {}
            }
        }
    }
}

/// One running call's hold on a pool slot and on a slot of its tenant's share. It is dropped
/// after the call's store, so the slot is free only when the instance is gone.
pub(crate) struct Permit {
    shares: Arc<Shares>,
    tenant: Uuid,
    tenant_memory_limit: usize,
    fuel: u64,
}

impl Permit {
    /// The call's fuel stays taken until [`Shares::refund`] returns what it did not use.
    pub(crate) fn keep_fuel(&mut self) {
        self.fuel = 0;
    }

    /// The call's account of guest memory: the store's data holds it.
    pub(crate) fn memory(&self) -> Memory {
        Memory {
            shares: Arc::clone(&self.shares),
            tenant: self.tenant,
            tenant_limit: self.tenant_memory_limit,
            held: 0,
        }
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        {
            let mut inner = self.shares.lock();
            inner.in_use = inner.in_use.saturating_sub(1);
            let fuel = self.fuel;
            let idle = inner.tenants.get_mut(&self.tenant).is_some_and(|tenant| {
                tenant.fuel = tenant.fuel.saturating_add(fuel).min(tenant.capacity);
                tenant.running = tenant.running.saturating_sub(1);
                tenant.running == 0 && tenant.memory == 0 && tenant.fuel >= tenant.capacity
            });
            // A tenant with nothing running and a full bucket needs no entry.
            if idle {
                inner.tenants.remove(&self.tenant);
            }
        }
        self.shares.changed.notify_waiters();
    }
}

/// The guest memory one store holds, counted against the process's budget and its tenant's share.
pub(crate) struct Memory {
    shares: Arc<Shares>,
    tenant: Uuid,
    tenant_limit: usize,
    held: usize,
}

impl Memory {
    /// Takes `delta` more bytes, unless the process's budget or the tenant's share is full.
    pub(crate) fn grow(&mut self, delta: usize) -> bool {
        let mut inner = self.shares.lock();
        let process = inner.memory.saturating_add(delta);
        if process > self.shares.memory_limit {
            return false;
        }
        let Some(tenant) = inner.tenants.get_mut(&self.tenant) else {
            return false;
        };
        let of_tenant = tenant.memory.saturating_add(delta);
        if of_tenant > self.tenant_limit {
            return false;
        }
        tenant.memory = of_tenant;
        inner.memory = process;
        self.held += delta;
        true
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        let mut inner = self.shares.lock();
        inner.memory = inner.memory.saturating_sub(self.held);
        if let Some(tenant) = inner.tenants.get_mut(&self.tenant) {
            tenant.memory = tenant.memory.saturating_sub(self.held);
        }
    }
}
