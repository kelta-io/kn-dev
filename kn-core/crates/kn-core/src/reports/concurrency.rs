//! The report runs at once, per person and per tenant, in this process (kn-dev spec p11/01 R41).
//!
//! A run over either limit waits, first in, first out, for up to `reports.concurrency.wait-ms`; a
//! waiter whose own limit is full does not hold up the others of its tenant. A [`Place`] frees
//! itself when it is dropped, so a cancelled request, a refused one and a finished one are alike.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::http::StatusCode;
use core_api::error::ApiError;
use kn_db::TenantId;
use kn_settings::View;
use tokio::sync::oneshot;
use uuid::Uuid;

const PER_USER: &str = "reports.concurrency.per-user";
const PER_TENANT: &str = "reports.concurrency.per-tenant";
const WAIT: &str = "reports.concurrency.wait-ms";
/// What a refused run is told to wait, in seconds.
const RETRY_AFTER: u32 = 2;

/// The limits a run is admitted under.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// `reports.concurrency.per-user`.
    pub per_user: u64,
    /// `reports.concurrency.per-tenant`.
    pub per_tenant: u64,
    /// `reports.concurrency.wait-ms`.
    pub wait: Duration,
}

impl Limits {
    pub(super) fn of(view: &View) -> Self {
        Self {
            per_user: view.u64_or(PER_USER, 2),
            per_tenant: view.u64_or(PER_TENANT, 4),
            wait: view.millis_or(WAIT, Duration::from_millis(2000)),
        }
    }
}

/// One tenant's runs, and the runs waiting for a place, oldest first.
#[derive(Debug, Default)]
struct Line {
    running: u64,
    by_user: HashMap<Uuid, u64>,
    /// The limits the last admission read; a release hands places over under them.
    per_user: u64,
    per_tenant: u64,
    /// A waiter's place is granted by sending on its channel, already counted.
    waiting: VecDeque<(Uuid, oneshot::Sender<()>)>,
}

impl Line {
    fn admits(&self, user: Uuid) -> bool {
        self.running < self.per_tenant && self.by_user.get(&user).copied().unwrap_or(0) < self.per_user
    }

    fn take(&mut self, user: Uuid) {
        self.running += 1;
        *self.by_user.entry(user).or_default() += 1;
    }

    fn free(&mut self, user: Uuid) {
        self.running = self.running.saturating_sub(1);
        if let Some(count) = self.by_user.get_mut(&user) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.by_user.remove(&user);
            }
        }
    }

    /// Hands each free place to the oldest waiter it fits; a waiter that left is dropped.
    fn hand_over(&mut self) {
        let mut still = VecDeque::with_capacity(self.waiting.len());
        for (user, waiter) in std::mem::take(&mut self.waiting) {
            if !self.admits(user) {
                still.push_back((user, waiter));
            } else if waiter.send(()).is_ok() {
                self.take(user);
            }
        }
        still.retain(|(_, waiter)| !waiter.is_closed());
        self.waiting = still;
    }
}

type Lines = Arc<Mutex<HashMap<TenantId, Line>>>;

/// The runs of this process.
#[derive(Clone, Debug, Default)]
pub struct Runs {
    lines: Lines,
}

/// One admitted run's place.
#[derive(Debug)]
pub struct Place {
    lines: Lines,
    tenant: TenantId,
    user: Uuid,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(line) = lines.get_mut(&self.tenant) {
            line.free(self.user);
            line.hand_over();
            if line.running == 0 && line.waiting.is_empty() {
                lines.remove(&self.tenant);
            }
        }
    }
}

/// A run in the line. Dropped, it leaves it; a place handed to it as it left goes to the next.
struct Waiter {
    receiver: oneshot::Receiver<()>,
    place: Option<Place>,
}

impl Waiter {
    /// The place, when one is handed over within `wait`.
    async fn wait(mut self, wait: Duration) -> Option<Place> {
        let granted = matches!(tokio::time::timeout(wait, &mut self.receiver).await, Ok(Ok(())));
        if granted || self.late() {
            self.place.take()
        } else {
            None
        }
    }

    /// Closes the channel; `true` when a place was sent before it closed.
    fn late(&mut self) -> bool {
        self.receiver.close();
        self.receiver.try_recv().is_ok()
    }
}

impl Drop for Waiter {
    fn drop(&mut self) {
        let granted = self.late();
        // A place never granted was never counted, so it must not free one.
        if let Some(place) = self.place.take()
            && !granted
        {
            place.forget();
        }
    }
}

impl Place {
    fn forget(self) {
        let mut place = std::mem::ManuallyDrop::new(self);
        // Only the handle to the lines owns anything.
        drop(std::mem::take(&mut place.lines));
    }
}

pub(super) fn busy() -> ApiError {
    ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "REPORT_BUSY",
        "Too many reports are running. Try again in a moment.",
    )
    .with_retry_after(RETRY_AFTER)
}

impl Runs {
    /// A place for `user`'s run, at once or within the wait; else `429 REPORT_BUSY`.
    pub async fn enter(&self, tenant: TenantId, user: Uuid, limits: &Limits) -> Result<Place, ApiError> {
        let place = Place {
            lines: self.lines.clone(),
            tenant,
            user,
        };
        let waiter = {
            let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
            let line = lines.entry(tenant).or_default();
            line.per_user = limits.per_user;
            line.per_tenant = limits.per_tenant;
            // A raised limit first lets waiters in.
            line.hand_over();
            if line.admits(user) {
                line.take(user);
                return Ok(place);
            }
            let (sender, receiver) = oneshot::channel();
            line.waiting.push_back((user, sender));
            Waiter {
                receiver,
                place: Some(place),
            }
        };
        waiter.wait(limits.wait).await.ok_or_else(busy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(per_user: u64, per_tenant: u64, wait: u64) -> Limits {
        Limits {
            per_user,
            per_tenant,
            wait: Duration::from_millis(wait),
        }
    }

    fn idle(runs: &Runs) -> bool {
        runs.lines.lock().unwrap().values().all(|line| line.running == 0)
    }

    #[tokio::test(start_paused = true)]
    async fn waits_then_429() {
        let runs = Runs::default();
        let tenant = TenantId::generate();
        let (ann, bo) = (Uuid::now_v7(), Uuid::now_v7());
        let limits = limits(1, 2, 500);
        let first = runs.enter(tenant, ann, &limits).await.unwrap();

        // Ann's second waits its time, then is told when to come back.
        let started = tokio::time::Instant::now();
        let refused = runs.enter(tenant, ann, &limits).await.unwrap_err();
        assert_eq!(started.elapsed(), Duration::from_millis(500));
        assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(refused.code(), "REPORT_BUSY");
        assert_eq!(refused.retry_after_seconds(), Some(RETRY_AFTER));

        // While Ann waits for her own limit, Bo's run goes ahead; the tenant is then full.
        let waiting = {
            let runs = runs.clone();
            tokio::spawn(async move { runs.enter(tenant, ann, &limits).await })
        };
        tokio::task::yield_now().await;
        let second = runs.enter(tenant, bo, &limits).await.unwrap();
        assert!(runs.enter(tenant, Uuid::now_v7(), &limits).await.is_err());
        // Another tenant has its own places.
        drop(runs.enter(TenantId::generate(), ann, &limits).await.unwrap());
        assert!(waiting.await.unwrap().is_err());

        // A freed place goes to who waits.
        let waiting = {
            let runs = runs.clone();
            tokio::spawn(async move { runs.enter(tenant, ann, &limits).await })
        };
        tokio::task::yield_now().await;
        drop(first);
        let third = waiting.await.unwrap().unwrap();
        drop((second, third));
        assert!(idle(&runs));
    }

    #[tokio::test(start_paused = true)]
    async fn cancel_frees() {
        let runs = Runs::default();
        let tenant = TenantId::generate();
        let user = Uuid::now_v7();
        let limits = limits(1, 1, 60_000);

        // A run cancelled in its work.
        let running = {
            let runs = runs.clone();
            tokio::spawn(async move {
                let _place = runs.enter(tenant, user, &limits).await.unwrap();
                std::future::pending::<()>().await;
            })
        };
        tokio::task::yield_now().await;
        assert!(!idle(&runs));
        // One cancelled in the line, before and after a place was handed to it.
        let waiting = {
            let runs = runs.clone();
            tokio::spawn(async move { runs.enter(tenant, user, &limits).await.map(drop) })
        };
        tokio::task::yield_now().await;
        waiting.abort();
        assert!(waiting.await.unwrap_err().is_cancelled());
        let mut late = Box::pin(runs.enter(tenant, user, &limits));
        assert!(futures::poll!(&mut late).is_pending());
        running.abort();
        assert!(running.await.unwrap_err().is_cancelled());
        drop(late);
        assert!(idle(&runs));
        drop(runs.enter(tenant, user, &limits).await.unwrap());
        assert!(runs.lines.lock().unwrap().is_empty());
    }
}
