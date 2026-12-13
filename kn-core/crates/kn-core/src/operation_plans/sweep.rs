//! `core.operation-plans.sweep` (R12, R14): per tenant, in that tenant's `TenantTx` (rule 4),
//! `pending` plans past `expiresAt` become `expired` and `reserved` plans with no outcome after
//! `operations.plans.reservation-seconds` become `unknown`, each audited in the transaction that
//! moves it. A read already shows a lapsed `pending` plan as `expired`; the sweep makes it final
//! and writes its event.

use std::sync::Arc;

use core_jobs::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantScope;
use serde_json::json;

use super::audit::{Event, Who, record};
use super::{OperationPlans, PlanSettings, store};

/// The most plans one batch moves.
const BATCH: i64 = 200;
/// The most batches one run takes, per kind.
const BATCHES: usize = 10;

/// The job type's handler.
pub struct Sweep {
    state: OperationPlans,
}

impl Sweep {
    /// The handler over the plans' state.
    pub fn new(state: OperationPlans) -> Arc<Self> {
        Arc::new(Self { state })
    }

    /// One batch of `event`'s kind in its own transaction; how many plans moved.
    async fn batch(&self, tenant: &TenantScope, event: Event, seconds: i64) -> Result<usize, TypeFailure> {
        let transient = |e: &dyn std::fmt::Display| TypeFailure::Transient(format!("operation plans sweep: {e}"));
        let audit = self
            .state
            .audit()
            .map_err(|e| TypeFailure::Failed(e.code().to_owned()))?;
        let mut tx = self
            .state
            .db
            .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:operation_plans/sweep"))
            .await
            .map_err(|e| transient(&e))?;
        let plans = match event {
            Event::Expired => store::expire(&mut tx, BATCH).await,
            _ => store::abandon(&mut tx, seconds, BATCH).await,
        }
        .map_err(|e| transient(&e))?;
        let mut pending = Vec::with_capacity(plans.len());
        for plan in &plans {
            pending.push(
                record(audit, &mut tx, event, plan, Who::System, None, None)
                    .await
                    .map_err(|e| transient(&e.code()))?,
            );
        }
        self.state
            .emitter
            .outbox()
            .commit(tx, pending)
            .await
            .map_err(|e| transient(&e))?;
        Ok(plans.len())
    }

    /// Up to [`BATCHES`] batches of `event`'s kind; how many plans moved.
    async fn drain(&self, tenant: &TenantScope, event: Event, seconds: i64) -> Result<u64, TypeFailure> {
        let mut moved = 0_u64;
        for _ in 0..BATCHES {
            let n = self.batch(tenant, event, seconds).await?;
            moved += u64::try_from(n).unwrap_or(0);
            if i64::try_from(n).unwrap_or(0) < BATCH {
                break;
            }
        }
        Ok(moved)
    }
}

impl TypeHandler for Sweep {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        async move {
            let limits = PlanSettings::of(&self.state.settings, run.tenant.id()).await;
            let expired = self.drain(run.tenant, Event::Expired, 0).await?;
            let unknown = self
                .drain(run.tenant, Event::Unknown, limits.reservation_seconds)
                .await?;
            Ok(TypeOutput {
                output: json!({ "expired": expired, "unknown": unknown }),
                dry_run: None,
            })
        }
        .boxed()
    }
}
