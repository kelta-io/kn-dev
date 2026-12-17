//! `core.snapshots.retention` (kn-dev spec p10/07 R20, R21, spec p3/04 C1, C3, C4). It deletes, in
//! bounded batches of its own root-bound transactions, the snapshots whose `retainUntil` is past
//! and that no `LOOKUP` field references, each with its `data-snapshot.deleted` audit event
//! (`reason: retention`, actor `system`, the digest and never content). Uncounted: no quota
//! event. `matched` and `deleted` count snapshots.

use std::sync::Arc;

use core_jobs::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};
use core_outbox::Emitter;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_audit::{Actor as AuditActor, AuditEvent};
use kn_db::{Db, TenantScope};
use kn_settings::Settings;
use serde_json::json;

use super::{events, store};

/// The job type.
pub const RETENTION_TYPE: &str = "core.snapshots.retention";
/// One batch.
const BATCH: i64 = 100;
/// At most this many batches a run (the rest is the next run's: `remaining`).
const MAX_BATCHES: usize = 50;

/// The type's handler.
pub(crate) struct SnapshotsRetention {
    db: Db,
    settings: Settings,
    emitter: Emitter,
}

impl SnapshotsRetention {
    /// The handler over the process's database, settings and outbox.
    pub(crate) fn new(db: Db, settings: Settings, emitter: Emitter) -> Arc<Self> {
        Arc::new(Self { db, settings, emitter })
    }

    /// One tenant's run.
    pub(crate) async fn sweep(&self, tenant: &TenantScope) -> Result<TypeOutput, TypeFailure> {
        let transient = |e: &dyn std::fmt::Display| TypeFailure::Transient(format!("snapshots retention: {e}"));
        let _ = &self.settings;
        let queue = self
            .emitter
            .audit()
            .ok_or_else(|| TypeFailure::Failed("snapshots retention needs the audit queue".into()))?;
        let cutoff = jiff::Timestamp::now();
        let (mut matched, mut deleted, mut remaining) = (0_u64, 0_u64, false);
        for batch in 0..MAX_BATCHES {
            let mut tx = self
                .db
                .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:data_snapshots/retention"))
                .await
                .map_err(|e| transient(&e))?;
            let due = store::expired(&mut tx, BATCH).await.map_err(|e| transient(&e))?;
            let count = due.len() as u64;
            matched += count;
            let mut pending = Vec::new();
            for (id, spec) in due {
                if store::held(&mut tx, id).await.map_err(|e| transient(&e))? {
                    continue;
                }
                let Some(snap) = store::by_id(&mut tx, id).await.map_err(|e| transient(&e))? else {
                    continue;
                };
                store::delete(&mut tx, id).await.map_err(|e| transient(&e))?;
                let event = AuditEvent::builder(events::DELETED)
                    .actor(AuditActor::system())
                    .target(Some(kn_audit::Target::new("data-snapshot", id.to_string(), None)))
                    .details(&json!({"spec": spec, "digest": snap.digest, "reason": "retention"}))
                    .build()
                    .map_err(|e| transient(&e))?;
                pending.push(
                    kn_audit::enqueue(queue, &mut tx, event)
                        .await
                        .map_err(|e| transient(&e))?,
                );
                deleted += 1;
            }
            self.emitter
                .outbox()
                .commit(tx, pending)
                .await
                .map_err(|e| transient(&e))?;
            if count < BATCH as u64 {
                break;
            }
            if batch + 1 == MAX_BATCHES {
                remaining = true;
            }
        }
        Ok(TypeOutput {
            output: json!({
                "dryRun": false,
                "cutoff": cutoff.to_string(),
                "matched": matched,
                "deleted": deleted,
                "remaining": remaining,
            }),
            dry_run: Some(false),
        })
    }
}

impl TypeHandler for SnapshotsRetention {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        async move { self.sweep(run.tenant).await }.boxed()
    }
}
