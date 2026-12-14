//! Kn-dev spec p9/12 R37, R54: an export's end.
//!
//! - [`erase_in`]: the parts deleted, `exportErasedAt` stamped, `org-node.export-erased`
//!   audited, in the caller's transaction. The ledger stops answering at once (record access
//!   reads only a live export's ledger, R36).
//! - [`drain`]: the ledger `org_node_purged_record` of an erased export deleted in batches of
//!   `retention.batch-size`, each batch its own transaction with one `records.erased` event per
//!   collection and at most [`MAX_IDS`] ids (kn-protocol `records-erased.v1`): kn-files deletes
//!   those parents' attachments (R47).
//! - [`ExportExpiry`]: the job type `core.org-node.export-expiry` (hourly, no dry-run): it
//!   cancels an offboarding left `EXPORTED` or `EXPORT_FAILED` past
//!   `org-tree.offboarding.unconfirmed-days` (`errorCode` `UNCONFIRMED`), erases every export past
//!   `exportExpiresAt`, drains every erased export's ledger, and enqueues again a scheduled or
//!   running purge whose job is gone.

use std::collections::BTreeMap;
use std::sync::Arc;

use core_api::RecordsState;
use core_authz::RecordGate;
use core_jobs::run::{TypeFailure, TypeHandler, TypeOutput, TypeRun};
use core_metadata::store::Tx;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_audit::Target as AuditTarget;
use kn_audit::details::{OrgNodeExportErased, OrgNodeOffboardingCancelled};
use kn_db::{NodeBinding, TenantScope, TenantTx};
use kn_nats::EventContext;
use kn_outbox::{PartitionKey, PendingReceipt, Subject};
use serde_json::json;
use uuid::Uuid;

use super::OFFBOARDINGS;

/// The job type.
pub const EXPIRY_TYPE: &str = "core.org-node.export-expiry";
/// The event type of a batch of erased records (R54).
pub const RECORDS_ERASED: &str = "records.erased";
/// A `records.erased` event names at most this many ids.
pub const MAX_IDS: usize = 500;
/// R37's settings.
pub const UNCONFIRMED_DAYS_KEY: &str = "org-tree.offboarding.unconfirmed-days";
/// R37's settings.
pub const RETENTION_DAYS_KEY: &str = "org-tree.offboarding.export-retention-days";
/// The root binding of the job and the drain.
pub const LABEL: &str = "kn-core:org_lifecycle/erase";
const ERASED: &str = "org-node.export-erased";
/// At most this many batches a run per tenant (the rest is the next run's).
const MAX_BATCHES: usize = 100;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Why an export is erased (`org-node.export-erased`'s `reason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// Past `exportExpiresAt`.
    Expired,
    /// The requester's `DELETE`.
    Requested,
}

impl Reason {
    fn as_str(self) -> &'static str {
        match self {
            Reason::Expired => "expired",
            Reason::Requested => "requested",
        }
    }
}

const STAMP: &str = "UPDATE org_node_offboarding SET export_erased_at = now(), updated_at = now() \
     WHERE tenant_id = $1 AND id = $2 AND export_erased_at IS NULL RETURNING org_node_id";
const DELETE_PARTS: &str = "DELETE FROM org_node_export_part WHERE tenant_id = $1 AND offboarding_id = $2";
const LEDGER_COUNT: &str =
    "SELECT count(*)::bigint FROM org_node_purged_record WHERE tenant_id = $1 AND offboarding_id = $2";
const TAKE: &str = "DELETE FROM org_node_purged_record p USING ( \
         SELECT collection, record_id FROM org_node_purged_record \
         WHERE tenant_id = $1 AND offboarding_id = $2 ORDER BY collection, record_id LIMIT $3 \
     ) b WHERE p.tenant_id = $1 AND p.offboarding_id = $2 AND p.collection = b.collection \
       AND p.record_id = b.record_id RETURNING p.collection, p.record_id";
const UNCONFIRMED: &str = "SELECT id FROM org_node_offboarding WHERE tenant_id = $1 \
     AND status IN ('EXPORTED', 'EXPORT_FAILED') \
     AND coalesce(export_ready_at, updated_at) < now() - make_interval(days => $2) ORDER BY id LIMIT 100";
const EXPIRED: &str = "SELECT id FROM org_node_offboarding WHERE tenant_id = $1 AND status = 'PURGED' \
     AND export_erased_at IS NULL \
     AND coalesce(export_expires_at, purged_at + make_interval(days => $2)) < now() ORDER BY id LIMIT 100";
const ERASED_WITH_LEDGER: &str = "SELECT DISTINCT o.id FROM org_node_offboarding o \
     JOIN org_node_purged_record p ON p.tenant_id = o.tenant_id AND p.offboarding_id = o.id \
     WHERE o.tenant_id = $1 AND o.export_erased_at IS NOT NULL LIMIT 100";
/// R40: a scheduled or running purge whose job is gone (its retries spent, or a stop between a
/// step's commit and the next job's enqueue) is enqueued again; it resumes at its cursor.
const STALLED: &str = "SELECT o.id FROM org_node_offboarding o WHERE o.tenant_id = $1 \
     AND o.status IN ('PURGE_SCHEDULED', 'PURGING') AND NOT EXISTS (SELECT 1 FROM job_queue q \
       WHERE q.tenant_id = o.tenant_id AND q.kind = 'core.org-node.purge' \
         AND q.payload ->> 'offboardingId' = o.id::text) ORDER BY o.id LIMIT 100";
const MARK_UNCONFIRMED: &str = "UPDATE org_node_offboarding SET error_code = 'UNCONFIRMED' \
     WHERE tenant_id = $1 AND id = $2 AND status = 'CANCELLED'";

/// R37 in `tx`: the parts deleted, the row stamped, the audit enqueued. `actor` is the
/// requester's (with the request's correlation), else the system's. Nothing when already erased.
pub async fn erase_in(
    records: &RecordsState<RecordGate>,
    tx: &mut TenantTx<'_>,
    id: Uuid,
    reason: Reason,
    actor: Option<(&core_metadata::Actor, &str)>,
) -> Result<Vec<PendingReceipt>, BoxError> {
    let tenant = tx.tenant().as_uuid();
    let node: Option<Uuid> = sqlx::query_scalar(STAMP)
        .bind(tenant)
        .bind(id)
        .fetch_optional(tx.conn())
        .await?;
    let Some(node) = node else {
        return Ok(Vec::new());
    };
    let parts = sqlx::query(DELETE_PARTS)
        .bind(tenant)
        .bind(id)
        .execute(tx.conn())
        .await?
        .rows_affected();
    let held: i64 = sqlx::query_scalar(LEDGER_COUNT)
        .bind(tenant)
        .bind(id)
        .fetch_one(tx.conn())
        .await?;
    let details = OrgNodeExportErased {
        org_node: node,
        reason: reason.as_str().to_owned(),
        parts,
        records: u64::try_from(held).unwrap_or_default(),
    };
    let target = Some(AuditTarget::new(OFFBOARDINGS, id.to_string(), None));
    let audit = records
        .engine()
        .pipeline()
        .emitter()
        .audit()
        .ok_or("an export erasure needs the audit queue")?;
    let receipt = match actor {
        Some((actor, correlation)) => {
            let event = core_metadata::audit::builder(ERASED, actor, Some(correlation), None)
                .target(target)
                .details(&details)
                .build()?;
            core_metadata::audit::record(audit, &mut Tx::Tenant(tx), event).await?
        }
        None => {
            let event = kn_audit::AuditEvent::builder(ERASED)
                .actor(kn_audit::Actor::system())
                .target(target)
                .details(&details)
                .build()?;
            kn_audit::enqueue(audit, tx, event).await?
        }
    };
    Ok(vec![receipt])
}

/// The ids of one batch, grouped by collection, each group cut into events of at most
/// [`MAX_IDS`] ids.
pub fn batches(rows: Vec<(String, Uuid)>) -> Vec<(String, Vec<Uuid>)> {
    let mut by: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
    for (collection, id) in rows {
        by.entry(collection).or_default().push(id);
    }
    by.into_iter()
        .flat_map(|(collection, ids)| {
            ids.chunks(MAX_IDS)
                .map(|chunk| (collection.clone(), chunk.to_vec()))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn batch_size(records: &RecordsState<RecordGate>, view: &kn_settings::View) -> i64 {
    let _ = records;
    i64::try_from(view.u64_or(core_jobs::retention::BATCH_SIZE_KEY, 1000).clamp(1, 10_000)).unwrap_or(1000)
}

/// One batch of `id`'s ledger in `tx`: deleted, with its `records.erased` events. How many rows.
pub async fn drain_batch(
    records: &RecordsState<RecordGate>,
    tx: &mut TenantTx<'_>,
    id: Uuid,
    size: i64,
) -> Result<(usize, Vec<PendingReceipt>), BoxError> {
    let tenant = tx.tenant();
    let rows: Vec<(String, Uuid)> = sqlx::query_as(TAKE)
        .bind(tenant.as_uuid())
        .bind(id)
        .bind(size)
        .fetch_all(tx.conn())
        .await?;
    let taken = rows.len();
    let emitter = records.engine().pipeline().emitter();
    let mut pending = Vec::new();
    for (collection, ids) in batches(rows) {
        let event = core_outbox::Event {
            subject: Subject::new(format!("kelta.record.erased.{tenant}.{collection}"))?,
            key: PartitionKey::new([tenant.to_string(), collection.clone(), id.to_string()]),
            event_type: RECORDS_ERASED,
            org_node: None,
            payload: json!({"collection": collection, "ids": ids, "offboarding": id}),
        };
        pending.push(emitter.emit(tx, &EventContext::default(), event).await?);
    }
    Ok((taken, pending))
}

/// `id`'s ledger drained, batch by batch, each its own transaction bound at the root.
pub async fn drain(records: &RecordsState<RecordGate>, tenant: &TenantScope, id: Uuid) -> Result<u64, BoxError> {
    let view = match records.settings().tenant(tenant.id()).await {
        Ok(view) => view,
        Err(_) => records.settings().platform(),
    };
    let size = batch_size(records, &view);
    let mut drained = 0_u64;
    for _ in 0..MAX_BATCHES {
        let mut tx = records
            .db()
            .begin_tenant(tenant, NodeBinding::root("kn-core:org_lifecycle/erase"))
            .await?;
        let (taken, pending) = drain_batch(records, &mut tx, id, size).await?;
        records
            .engine()
            .pipeline()
            .emitter()
            .outbox()
            .commit(tx, pending)
            .await?;
        drained += taken as u64;
        if i64::try_from(taken).unwrap_or(i64::MAX) < size {
            break;
        }
    }
    Ok(drained)
}

/// The job type `core.org-node.export-expiry` (R37).
pub struct ExportExpiry {
    records: RecordsState<RecordGate>,
}

impl ExportExpiry {
    /// The handler over the record routes' state.
    pub fn new(records: RecordsState<RecordGate>) -> Arc<Self> {
        Arc::new(Self { records })
    }

    /// One tenant's run: the unconfirmed cancelled, the expired erased, the ledgers drained.
    pub async fn sweep(&self, tenant: &TenantScope) -> Result<TypeOutput, BoxError> {
        let records = &self.records;
        let view = match records.settings().tenant(tenant.id()).await {
            Ok(view) => view,
            Err(_) => records.settings().platform(),
        };
        let unconfirmed_days = i32::try_from(view.u64_or(UNCONFIRMED_DAYS_KEY, 30).clamp(1, 90)).unwrap_or(30);
        let retention_days = i32::try_from(view.u64_or(RETENTION_DAYS_KEY, 30).clamp(1, 90)).unwrap_or(30);
        let lock = records
            .settings()
            .platform()
            .millis_or(core_org_tree::LOCK_TIMEOUT_KEY, core_org_tree::LOCK_TIMEOUT_DEFAULT);
        let tenant_id = tenant.id().as_uuid();
        let ids = |sql: &'static str, days: Option<i32>| async move {
            let mut tx = records
                .db()
                .begin_tenant_read(tenant, NodeBinding::root("kn-core:org_lifecycle/erase"))
                .await?;
            let mut query = sqlx::query_scalar::<_, Uuid>(sql).bind(tenant_id);
            if let Some(days) = days {
                query = query.bind(days);
            }
            let ids = query.fetch_all(tx.conn()).await?;
            tx.commit().await?;
            Ok::<_, BoxError>(ids)
        };
        let mut cancelled = 0_u64;
        for id in ids(UNCONFIRMED, Some(unconfirmed_days)).await? {
            let mut tx = records
                .db()
                .begin_tenant(tenant, NodeBinding::root("kn-core:org_lifecycle/erase"))
                .await?;
            let done = match core_org_tree::lifecycle::cancel(&mut tx, id, lock).await {
                Ok(done) => done,
                // R57: another step moved it first.
                Err(
                    core_org_tree::lifecycle::Refusal::Transition { .. } | core_org_tree::lifecycle::Refusal::NotFound,
                ) => {
                    continue;
                }
                Err(core_org_tree::lifecycle::Refusal::Db(e)) => return Err(Box::new(e)),
                Err(other) => return Err(format!("{other:?}").into()),
            };
            sqlx::query(MARK_UNCONFIRMED)
                .bind(tenant_id)
                .bind(id)
                .execute(tx.conn())
                .await?;
            let audit = records
                .engine()
                .pipeline()
                .emitter()
                .audit()
                .ok_or("the export expiry needs the audit queue")?;
            let event = kn_audit::AuditEvent::builder(super::offboardings::CANCELLED)
                .actor(kn_audit::Actor::system())
                .target(Some(AuditTarget::new(OFFBOARDINGS, id.to_string(), None)))
                .details(&OrgNodeOffboardingCancelled {
                    org_node: done.node,
                    from_status: done.from,
                    reason: "unconfirmed".to_owned(),
                })
                .build()?;
            let pending = vec![kn_audit::enqueue(audit, &mut tx, event).await?];
            records
                .engine()
                .pipeline()
                .emitter()
                .outbox()
                .commit(tx, pending)
                .await?;
            cancelled += 1;
        }
        let mut erased = 0_u64;
        for id in ids(EXPIRED, Some(retention_days)).await? {
            let mut tx = records
                .db()
                .begin_tenant(tenant, NodeBinding::root("kn-core:org_lifecycle/erase"))
                .await?;
            let pending = erase_in(records, &mut tx, id, Reason::Expired, None).await?;
            let any = !pending.is_empty();
            records
                .engine()
                .pipeline()
                .emitter()
                .outbox()
                .commit(tx, pending)
                .await?;
            if any {
                erased += 1;
            }
        }
        let mut drained = 0_u64;
        for id in ids(ERASED_WITH_LEDGER, None).await? {
            drained += drain(records, tenant, id).await?;
        }
        let mut resumed = 0_u64;
        for id in ids(STALLED, None).await? {
            let mut tx = records
                .db()
                .begin_tenant(tenant, NodeBinding::root("kn-core:org_lifecycle/erase"))
                .await?;
            super::purge::enqueue(&mut tx, id, std::time::Duration::ZERO).await?;
            tx.commit().await?;
            tracing::warn!(offboarding = %id, "org-node purge: its job was gone; enqueued again");
            resumed += 1;
        }
        Ok(TypeOutput {
            output: json!({"cancelled": cancelled, "erased": erased, "drained": drained, "resumed": resumed}),
            dry_run: None,
        })
    }
}

impl TypeHandler for ExportExpiry {
    fn run<'a>(&'a self, run: TypeRun<'a>) -> BoxFuture<'a, Result<TypeOutput, TypeFailure>> {
        async move {
            self.sweep(run.tenant)
                .await
                .map_err(|e| TypeFailure::Transient(format!("org-node export expiry: {e}")))
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batches_group_by_collection_and_cap_ids() {
        let a = (0..1201).map(|_| ("a".to_owned(), Uuid::now_v7()));
        let b = (0..3).map(|_| ("b".to_owned(), Uuid::now_v7()));
        let out = batches(a.chain(b).collect());
        let sizes: Vec<(&str, usize)> = out.iter().map(|(c, ids)| (c.as_str(), ids.len())).collect();
        assert_eq!(sizes, vec![("a", 500), ("a", 500), ("a", 201), ("b", 3)]);
    }
}
