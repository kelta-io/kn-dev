//! The job queue: the same queue mechanism as the outbox, with a lease instead of a
//! transaction hold, a due time, retries with exponential backoff and a dead letter.

use std::future::Future;
use std::time::Duration;

use kn_db::queue::{self, Claimed, Hold, NewItem, QueueOrder, QueueTable};
use kn_db::{Db, TenantTx, begin_platform};
use uuid::Uuid;

use crate::error::{Error, Result};

/// Exponential backoff: `base * 2^(attempt-1)`, capped, with +-`jitter` (0.0..1.0) spread.
#[derive(Clone, Copy, Debug)]
pub struct Backoff {
    pub base: Duration,
    pub cap: Duration,
    pub jitter: f64,
}

impl Backoff {
    pub fn delay(&self, attempt: i32) -> Duration {
        let exp = u32::try_from(attempt.saturating_sub(1).clamp(0, 30)).unwrap_or(0);
        let raw = self.base.saturating_mul(1u32 << exp).min(self.cap);
        if self.jitter <= 0.0 {
            return raw;
        }
        let spread = 1.0 + self.jitter * (fastrand::f64() * 2.0 - 1.0);
        raw.mul_f64(spread.max(0.0))
    }
}

/// The job queue.
#[derive(Clone)]
pub struct Jobs {
    table: QueueTable,
}

impl Jobs {
    pub fn new(table: QueueTable) -> Result<Self> {
        if table.order() != QueueOrder::Scheduled {
            return Err(Error::Config("the job queue is a scheduled queue".into()));
        }
        Ok(Self { table })
    }

    pub fn table(&self) -> &QueueTable {
        &self.table
    }

    /// Enqueues a job in the caller's tenant transaction (atomic with the write that wants it).
    pub async fn enqueue(
        &self,
        tx: &mut TenantTx,
        kind: &str,
        payload: &[u8],
        max_attempts: i32,
        delay: Option<Duration>,
    ) -> Result<(i64, Uuid)> {
        let id = Uuid::now_v7();
        let item = NewItem {
            id,
            partition: 0,
            kind,
            payload,
            max_attempts,
            delay,
        };
        Ok((queue::enqueue(tx, &self.table, &item, None).await?, id))
    }

    /// Completes `job` inside the handler's tenant transaction. `Err(LeaseLost)` = another
    /// worker owns it now; the handler must return the error so its transaction rolls back.
    pub async fn complete_in(&self, tx: &mut TenantTx, job: &Claimed) -> Result<()> {
        if queue::complete_in_tenant(tx, &self.table, job).await? {
            Ok(())
        } else {
            Err(Error::LeaseLost { seq: job.seq })
        }
    }
}

/// What happened to one claimed job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Retried { attempt: i32, delay: Duration },
    DeadLettered { attempt: i32 },
    /// The lease expired under us; someone else has the job.
    LeaseLost,
}

#[derive(Clone, Debug)]
pub struct WorkerConfig {
    pub lease: Duration,
    pub batch: i64,
    pub backoff: Backoff,
}

/// One job worker. A job handler gets the claimed item and must finish it with
/// [`Jobs::complete_in`] inside its own `TenantTx` (so effects and completion are atomic), or
/// return an error (retry / dead letter).
pub struct Worker {
    db: Db,
    jobs: Jobs,
    owner: Uuid,
    cfg: WorkerConfig,
}

impl Worker {
    pub fn new(db: Db, jobs: Jobs, cfg: WorkerConfig) -> Self {
        Self {
            db,
            jobs,
            owner: Uuid::now_v7(),
            cfg,
        }
    }

    pub fn owner(&self) -> Uuid {
        self.owner
    }

    /// Claims due jobs under a lease (one short transaction).
    pub async fn claim(&self) -> Result<Vec<Claimed>> {
        let mut tx = begin_platform(&self.db).await?;
        let items = queue::claim(
            &mut tx,
            self.jobs.table(),
            None,
            self.cfg.batch,
            Hold::Lease {
                owner: self.owner,
                duration: self.cfg.lease,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(items)
    }

    /// Claims one batch and runs `handler` on each job, with the lease as the enforced
    /// timeout (rule 8). Returns the outcomes in claim order.
    pub async fn run_once<H, F>(&self, handler: H) -> Result<Vec<(i64, Outcome)>>
    where
        H: Fn(Db, Jobs, Claimed) -> F,
        F: Future<Output = Result<()>>,
    {
        let items = self.claim().await?;
        let mut out = Vec::with_capacity(items.len());
        for job in items {
            let seq = job.seq;
            // Over budget already (the lease kept expiring: a job that kills its worker).
            if job.max_attempts > 0 && job.attempts > job.max_attempts {
                let outcome = self.finish_failed(&job, "lease expired on every attempt").await?;
                out.push((seq, outcome));
                continue;
            }
            let run = tokio::time::timeout(
                self.cfg.lease,
                handler(self.db.clone(), self.jobs.clone(), job.clone()),
            )
            .await;
            let outcome = match run {
                Ok(Ok(())) => Outcome::Completed,
                Ok(Err(Error::LeaseLost { .. })) => Outcome::LeaseLost,
                Ok(Err(e)) => self.finish_failed(&job, &e.to_string()).await?,
                Err(_) => self.finish_failed(&job, "handler timed out").await?,
            };
            out.push((seq, outcome));
        }
        Ok(out)
    }

    async fn finish_failed(&self, job: &Claimed, error: &str) -> Result<Outcome> {
        let mut tx = begin_platform(&self.db).await?;
        let attempt = job.attempts;
        let outcome = if job.max_attempts > 0 && attempt >= job.max_attempts {
            if queue::dead_letter(&mut tx, self.jobs.table(), job, error).await? {
                Outcome::DeadLettered { attempt }
            } else {
                Outcome::LeaseLost
            }
        } else {
            let delay = self.cfg.backoff.delay(attempt);
            if queue::retry(&mut tx, self.jobs.table(), job, error, delay).await? {
                Outcome::Retried { attempt, delay }
            } else {
                Outcome::LeaseLost
            }
        };
        tx.commit().await?;
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_and_caps() {
        let b = Backoff {
            base: Duration::from_millis(100),
            cap: Duration::from_secs(1),
            jitter: 0.0,
        };
        let d: Vec<_> = (1..=6).map(|a| b.delay(a).as_millis()).collect();
        assert_eq!(d, vec![100, 200, 400, 800, 1000, 1000]);
        let j = Backoff { jitter: 0.2, ..b };
        for _ in 0..100 {
            let ms = j.delay(2).as_millis();
            assert!((160..=240).contains(&ms), "{ms}");
        }
    }
}
