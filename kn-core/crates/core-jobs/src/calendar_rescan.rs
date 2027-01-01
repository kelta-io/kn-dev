//! The `core.calendar.rescan` queue job (kn-dev spec p10/20 R24): after a write to a calendar,
//! its rules or its days, recompute `nextRunAt` for the active scheduled jobs that follow that
//! calendar or a descendant, in batches, one `TenantTx` each. A rescan that loses a race leaves a
//! stale `nextRunAt` for at most one tick: the scheduler checks the calendar again at the slot's
//! due time, which is the authority.

use std::sync::Arc;

use core_calendars::Limits;
use core_calendars::rescan::KIND;
use futures::future::BoxFuture;
use kn_db::{Db, NodeBinding, TenantTx};
use kn_jobs::{GiveUp, Handler, Job, Outcome};
use kn_settings::Settings;
use uuid::Uuid;

use crate::clock::Clocked;
use crate::scheduler::Jobs;

/// The queue kind of the rescan.
pub const RESCAN_KIND: &str = KIND;

/// The handler of [`RESCAN_KIND`].
pub struct Rescan {
    db: Db,
    settings: Settings,
    tables: Vec<Arc<dyn Clocked>>,
}

impl Rescan {
    /// The handler over `db`.
    pub fn new(db: Db, settings: Settings) -> Self {
        let jobs = Jobs::new(settings.clone(), crate::engine::queue());
        Self {
            db,
            settings,
            tables: vec![Arc::new(jobs)],
        }
    }

    /// The same, over `table` too (kn-dev spec p11/06 R5).
    #[must_use]
    pub fn with_table(mut self, table: Arc<dyn Clocked>) -> Self {
        self.tables.push(table);
        self
    }

    async fn attempt(&self, job: &Job) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let Some(calendar) = job
            .payload
            .get("calendar")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok())
        else {
            return Ok(());
        };
        let begin = || {
            let binding = NodeBinding::root("core-jobs:calendar-rescan");
            self.db.begin_tenant(&job.tenant, binding)
        };
        for table in &self.tables {
            let mut after = Some(Uuid::nil());
            while let Some(from) = after {
                let mut tx = begin().await?;
                let limits = Limits::of(&self.settings, tx.tenant()).await;
                after = table.rescan(&mut tx, limits, calendar, from).await?;
                tx.commit().await?;
            }
        }
        let mut tx = begin().await?;
        job.complete(&mut tx).await?;
        tx.commit().await?;
        Ok(())
    }
}

impl Handler for Rescan {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            match self.attempt(job).await {
                Ok(()) => Outcome::Done,
                Err(error) => {
                    tracing::warn!(job = %job.id, error = %error, "calendar rescan: an attempt failed");
                    Outcome::Retry("INTERNAL_ERROR".to_owned())
                }
            }
        })
    }

    fn give_up<'a, 'db: 'a>(
        &'a self,
        job: &'a Job,
        _tx: &'a mut TenantTx<'db>,
        why: GiveUp,
    ) -> BoxFuture<'a, kn_jobs::Result<()>> {
        // The scheduler corrects each slot at its due time anyway (R24).
        Box::pin(async move {
            tracing::warn!(job = %job.id, why = ?why, "calendar rescan: the queue gave up");
            Ok(())
        })
    }
}
