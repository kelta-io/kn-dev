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
use crate::form_documents;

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

/// What one sweep of unsigned forms did.
#[derive(Clone, Copy, Debug, Default)]
struct Swept {
    matched: u64,
    deleted: u64,
    remaining: bool,
}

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
        let forms = self.drafts(tenant, &view, dry_run).await?;
        if days > 0 {
            // Kn-dev spec p6/17 R33: a signed form of a held record stays.
            let mut tx = self
                .db
                .begin_tenant_read(tenant, kn_db::NodeBinding::root("kn-core:documents/retention"))
                .await
                .map_err(|e| transient(&e))?;
            let set = core_metadata::erasure::held_set(&mut core_metadata::store::Tx::Tenant(&mut tx), &self.settings)
                .await
                .map_err(|e| TypeFailure::Transient(format!("documents retention: {e:?}")))?;
            drop(tx);
            let held = store::Held {
                collections: &set.collections,
                records: &set.records,
            };
            if dry_run {
                let mut tx = self
                    .db
                    .begin_tenant_read(tenant, kn_db::NodeBinding::root("kn-core:documents/retention"))
                    .await
                    .map_err(|e| transient(&e))?;
                matched = store::count_older(&mut tx, cutoff_micros, held)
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
                    let ids = store::older(&mut tx, cutoff_micros, held, BATCH)
                        .await
                        .map_err(|e| transient(&e))?;
                    let signed = form_documents::store::of_documents(&mut tx, &ids)
                        .await
                        .map_err(|e| transient(&e))?;
                    let gone = store::delete_all(&mut tx, &ids).await.map_err(|e| transient(&e))?;
                    let count = gone.len() as u64;
                    let freed: i64 = gone.iter().map(|g| g.4).sum();
                    store::add_usage(&mut tx, -freed).await.map_err(|e| transient(&e))?;
                    let mut pending = form_documents::cascade::audit(queue, &mut tx, "retention", None, signed)
                        .await
                        .map_err(|e| transient(&e))?;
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
                "remaining": remaining || forms.remaining,
                "formDrafts": {"matched": forms.matched, "deleted": forms.deleted},
            }),
            dry_run: Some(dry_run),
        })
    }

    /// Kn-dev spec p6/17 R34: the unsigned forms untouched for `documents.forms.draft-max-age-days`
    /// (`0` keeps them), each with its `form-document.deleted`.
    async fn drafts(
        &self,
        tenant: &TenantScope,
        view: &kn_settings::View,
        dry_run: bool,
    ) -> Result<Swept, TypeFailure> {
        let transient = |e: &dyn std::fmt::Display| TypeFailure::Transient(format!("documents retention: {e}"));
        let mut swept = Swept::default();
        let days = view.u64_or(core_documents::forms::DRAFT_MAX_AGE_DAYS, 0).min(3650);
        if days == 0 {
            return Ok(swept);
        }
        let cutoff = jiff::Timestamp::now()
            .checked_sub(jiff::SignedDuration::from_hours(i64::try_from(days).unwrap_or(0) * 24))
            .unwrap_or(jiff::Timestamp::MIN)
            .as_microsecond();
        let binding = || kn_db::NodeBinding::root("kn-core:documents/retention");
        if dry_run {
            let mut tx = self
                .db
                .begin_tenant_read(tenant, binding())
                .await
                .map_err(|e| transient(&e))?;
            swept.matched = form_documents::store::count_untouched(&mut tx, cutoff)
                .await
                .map_err(|e| transient(&e))?;
            return Ok(swept);
        }
        let queue = self
            .emitter
            .audit()
            .ok_or_else(|| TypeFailure::Failed("documents retention needs the audit queue".into()))?;
        for _ in 0..MAX_BATCHES {
            let mut tx = self
                .db
                .begin_tenant(tenant, binding())
                .await
                .map_err(|e| transient(&e))?;
            let gone = form_documents::store::delete_untouched(&mut tx, cutoff, BATCH)
                .await
                .map_err(|e| transient(&e))?;
            let count = gone.len() as u64;
            let pending = form_documents::cascade::audit(queue, &mut tx, "retention", None, gone)
                .await
                .map_err(|e| transient(&e))?;
            self.emitter
                .outbox()
                .commit(tx, pending)
                .await
                .map_err(|e| transient(&e))?;
            swept.matched += count;
            swept.deleted += count;
            swept.remaining = count == BATCH as u64;
            if !swept.remaining {
                break;
            }
        }
        Ok(swept)
    }
}

impl TypeHandler for DocumentsRetention {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        async move { self.sweep(run.tenant).await }.boxed()
    }
}
