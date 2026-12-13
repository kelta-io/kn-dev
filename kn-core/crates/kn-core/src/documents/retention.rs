//! `core.documents.retention` (kn-dev spec p6/12 C28, spec p3/04 C1, C3, C4). It deletes, in
//! bounded batches of its own transactions, the documents generated longer ago than
//! `documents.retention.max-age-days` (`0` keeps every document), each with its usage and its
//! `document.deleted` (`reason: retention`, actor `system`); dry-run while
//! `documents.retention.dry-run` holds. It also deletes, never in dry-run, the `document_attempt`
//! rows older than an hour that no later generation pruned (Generate step 8). `matched` and
//! `deleted` count documents.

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
pub const RETENTION_TYPE: &str = "core.documents.retention";
/// The window, in days; `0` keeps every document.
pub(crate) const MAX_AGE_KEY: &str = "documents.retention.max-age-days";
/// Dry-run.
pub(crate) const DRY_RUN_KEY: &str = "documents.retention.dry-run";
/// One batch.
const BATCH: i64 = 200;
/// At most this many batches a run (the rest is the next run's: `remaining`).
const MAX_BATCHES: usize = 50;

/// The type's handler.
pub(crate) struct DocumentsRetention {
    db: Db,
    settings: Settings,
    emitter: Emitter,
}

impl DocumentsRetention {
    /// The handler over the process's database, settings and outbox.
    pub(crate) fn new(db: Db, settings: Settings, emitter: Emitter) -> Arc<Self> {
        Arc::new(Self { db, settings, emitter })
    }

    /// One tenant's run.
    pub(crate) async fn sweep(&self, tenant: &TenantScope) -> Result<TypeOutput, TypeFailure> {
        let transient = |e: &dyn std::fmt::Display| TypeFailure::Transient(format!("documents retention: {e}"));
        let view = match self.settings.tenant(tenant.id()).await {
            Ok(view) => view,
            Err(_) => self.settings.platform(),
        };
        let days = view.u64_or(MAX_AGE_KEY, 0).min(36_500);
        let dry_run = view.get_or(DRY_RUN_KEY, true);
        let cutoff = jiff::Timestamp::now()
            .checked_sub(jiff::SignedDuration::from_hours(i64::try_from(days).unwrap_or(0) * 24))
            .unwrap_or(jiff::Timestamp::MIN);
        // The attempts no generation pruned, never in dry-run.
        for _ in 0..MAX_BATCHES {
            let mut tx = self
                .db
                .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:documents/retention"))
                .await
                .map_err(|e| transient(&e))?;
            let pruned = store::prune_attempts(&mut tx, BATCH).await.map_err(|e| transient(&e))?;
            tx.commit().await.map_err(|e| transient(&e))?;
            if pruned < BATCH as u64 {
                break;
            }
        }
        let cutoff_micros = cutoff.as_microsecond();
        let (mut matched, mut deleted, mut remaining) = (0_u64, 0_u64, false);
        if days > 0 {
            if dry_run {
                let mut tx = self
                    .db
                    .begin_tenant_read(tenant, kn_db::NodeBinding::root("kn-core:documents/retention"))
                    .await
                    .map_err(|e| transient(&e))?;
                matched = store::count_older(&mut tx, cutoff_micros)
                    .await
                    .map_err(|e| transient(&e))?;
            } else {
                let queue = self
                    .emitter
                    .audit()
                    .ok_or_else(|| TypeFailure::Failed("documents retention needs the audit queue".into()))?;
                remaining = true;
                for _ in 0..MAX_BATCHES {
                    let mut tx = self
                        .db
                        .begin_tenant(tenant, kn_db::NodeBinding::root("kn-core:documents/retention"))
                        .await
                        .map_err(|e| transient(&e))?;
                    let gone = store::delete_older(&mut tx, cutoff_micros, BATCH)
                        .await
                        .map_err(|e| transient(&e))?;
                    let count = gone.len() as u64;
                    let freed: i64 = gone.iter().map(|g| g.4).sum();
                    store::add_usage(&mut tx, -freed).await.map_err(|e| transient(&e))?;
                    let mut pending = Vec::with_capacity(gone.len());
                    for (id, template, collection, record, _) in gone {
                        let event = AuditEvent::builder(events::DELETED)
                            .actor(AuditActor::system())
                            .target(Some(kn_audit::Target::new("document", id.to_string(), None)))
                            .details(&json!({
                                "template": template,
                                "collection": collection,
                                "record": record.to_string(),
                                "reason": "retention",
                            }))
                            .build()
                            .map_err(|e| transient(&e))?;
                        pending.push(
                            kn_audit::enqueue(queue, &mut tx, event)
                                .await
                                .map_err(|e| transient(&e))?,
                        );
                    }
                    self.emitter
                        .outbox()
                        .commit(tx, pending)
                        .await
                        .map_err(|e| transient(&e))?;
                    matched += count;
                    deleted += count;
                    if count < BATCH as u64 {
                        remaining = false;
                        break;
                    }
                }
            }
        }
        Ok(TypeOutput {
            output: json!({
                "dryRun": dry_run,
                "cutoff": cutoff.to_string(),
                "matched": matched,
                "deleted": deleted,
                "remaining": remaining,
            }),
            dry_run: Some(dry_run),
        })
    }
}

impl TypeHandler for DocumentsRetention {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        async move { self.sweep(run.tenant).await }.boxed()
    }
}
