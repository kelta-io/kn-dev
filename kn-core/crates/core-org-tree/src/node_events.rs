//! What a node's status change or move ends (kn-dev spec p9/02 R30, R34, C7): the node write
//! stamps the node's cutoff when it becomes suspended or moves under an effectively suspended
//! node (the first by migration 0130's trigger, the second here), enqueues one
//! `kn.inval.org-node.<nodeId>` for either change, and, when it stamped a cutoff, the queue job
//! [`PAT_REVOKE_KIND`], which revokes the subtree's PATs in batches of [`BATCH`], one `TenantTx`
//! each, by cutoff, never by the current status.

use core_identity_data::pats;
use core_metadata::hooks::HookContext;
use core_metadata::store::Tx;
use core_metadata::{Actor, WriteError};
use core_outbox::{Emitter, Event};
use futures::future::BoxFuture;
use kn_db::{Db, TenantTx};
use kn_jobs::{GiveUp, Handler, Job, JobQueue, NewJob, Outcome};
use kn_nats::{CacheInvalidated, EventContext, event_types};
use kn_outbox::{EventScope, PartitionKey, PendingReceipt, Subject};
use serde_json::json;
use uuid::Uuid;

use crate::closure::failed;

/// The invalidation cache name of a node (`kn.inval.org-node.<nodeId>`, C7).
pub const ORG_NODE_CACHE: &str = "org-node";
/// The queue kind that revokes a suspended subtree's PATs (C7).
pub const PAT_REVOKE_KIND: &str = "org-node-pat-revoke";
/// The queue kind that ends a suspended subtree's unfinished flow runs and bulk jobs (kn-dev spec
/// p9/12 R17); kn-core runs it.
pub const END_WORK_KIND: &str = "core.org-node.end-work";
/// The PATs one job attempt revokes per transaction (C7).
pub const BATCH: i64 = 500;

/// The `kn.inval.org-node.<nodeId>` event of `node`, at `node` (kn-dev spec p9/06 R36).
pub fn node_inval(node: Uuid) -> Result<Event<CacheInvalidated>, WriteError> {
    let key = node.to_string();
    Ok(Event {
        subject: Subject::new(format!("kn.inval.{ORG_NODE_CACHE}.{key}"))
            .map_err(|e| WriteError::Internal(e.to_string()))?,
        key: PartitionKey::new([ORG_NODE_CACHE, key.as_str()]),
        event_type: event_types::CACHE_INVALIDATED,
        // Kn-dev spec p9/06 R36: an org node's event names that node.
        org_node: Some(node),
        payload: CacheInvalidated {
            cache: ORG_NODE_CACHE.to_owned(),
            key,
        },
    })
}

/// After node `node`'s status change (`suspended`: it became `SUSPENDED`) or move (`moved`):
/// stamps the cutoff of a move under an effectively suspended node, enqueues the node event and,
/// when the node now has a fresh cutoff, the PAT job. Returns the event's receipt.
pub(crate) async fn changed(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    node: Uuid,
    suspended: bool,
    moved: bool,
) -> Result<Vec<PendingReceipt>, WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("a node is a tenant's row".into()))?;
    let mut cutoff = suspended;
    if moved {
        // R34: a move under an effectively suspended node (its new ancestors') stamps the node's
        // own cutoff; the trigger keeps a later one.
        let query = sqlx::query_scalar::<_, bool>(
            "WITH stamped AS ( \
               UPDATE org_node SET access_cutoff_at = clock_timestamp() \
               WHERE tenant_id = $1 AND id = $2 AND EXISTS ( \
                 SELECT 1 FROM org_node_closure c \
                 JOIN org_node s ON s.tenant_id = c.tenant_id AND s.id = c.ancestor_id \
                 WHERE c.tenant_id = $1 AND c.descendant_id = $2 AND c.ancestor_id <> $2 \
                   AND s.status = 'SUSPENDED') \
               RETURNING 1) \
             SELECT EXISTS (SELECT 1 FROM stamped)",
        )
        .bind(tenant.as_uuid())
        .bind(node);
        let stamped = match tx {
            Tx::Tenant(t) => query.fetch_one(t.conn()).await,
            Tx::PlatformFor(t, _) | Tx::Platform(t) => query.fetch_one(t.conn()).await,
        }
        .map_err(failed("node cutoff"))?;
        cutoff |= stamped;
    }
    let events = EventContext {
        correlation_id: None,
        user_id: context.actor.stamp(tenant),
        org_node: None,
    };
    let event = node_inval(node)?;
    let pending = match tx {
        Tx::Tenant(t) => context.emitter.emit(t, &events, event).await?,
        Tx::PlatformFor(p, _) | Tx::Platform(p) => {
            context
                .emitter
                .emit_platform(p, EventScope::Tenant(tenant), &events, event)
                .await?
        }
    };
    if cutoff {
        let Tx::Tenant(t) = tx else {
            return Err(WriteError::Internal(
                "a node suspension outside a tenant transaction cannot queue its PAT job".into(),
            ));
        };
        // Kn-dev spec p9/06 R8: the revocation acts for no user.
        let system = kn_jobs::NodeContext::system(tenant, "org-node-pat-revoke");
        JobQueue::core()
            .enqueue(t, &system, new_job(node, context.actor.stamp(tenant)))
            .await
            .map_err(|e| WriteError::Internal(format!("enqueue {PAT_REVOKE_KIND}: {e}")))?;
        // Kn-dev spec p9/12 R17: the subtree's unfinished work ends at once, by the cutoff.
        let system = kn_jobs::NodeContext::system(tenant, "org-node-end-work");
        JobQueue::core()
            .enqueue(t, &system, end_work_job(node))
            .await
            .map_err(|e| WriteError::Internal(format!("enqueue {END_WORK_KIND}: {e}")))?;
    }
    Ok(vec![pending])
}

/// The job of node `node`, written by `actor` (stamped as the revoker).
pub fn new_job(node: Uuid, actor: Option<Uuid>) -> NewJob {
    NewJob::new(PAT_REVOKE_KIND, json!({ "nodeId": node, "actorId": actor }))
}

/// The end-work job of node `node` (kn-dev spec p9/12 R17).
pub fn end_work_job(node: Uuid) -> NewJob {
    NewJob::new(END_WORK_KIND, json!({ "nodeId": node }))
}

/// The handler of [`PAT_REVOKE_KIND`]: batches of [`BATCH`], each in its own `TenantTx` with its
/// markers and audits, until a batch revokes fewer; the last one completes the job.
pub struct PatRevoke {
    db: Db,
    emitter: Emitter,
}

impl std::fmt::Debug for PatRevoke {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PatRevoke").finish_non_exhaustive()
    }
}

type BoxError = Box<dyn std::error::Error + Send + Sync>;

impl PatRevoke {
    /// The handler over `db` and `emitter` (which carries the audit queue).
    pub fn new(db: Db, emitter: Emitter) -> Self {
        Self { db, emitter }
    }

    /// One attempt: every batch, then the job's completion.
    pub async fn attempt(&self, job: &Job) -> Result<(), BoxError> {
        let node = job
            .payload
            .get("nodeId")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok());
        let actor_id = job
            .payload
            .get("actorId")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok());
        let queue = self.emitter.audit().ok_or("the PAT job needs the audit queue")?;
        let audit = pats::Audit {
            queue,
            correlation_id: None,
            client: None,
        };
        loop {
            let mut tx = self
                .db
                .begin_tenant(&job.tenant, kn_db::NodeBinding::root("core-org-tree:node_events"))
                .await?;
            let Some(node) = node else {
                job.complete(&mut tx).await?;
                tx.commit().await?;
                return Ok(());
            };
            let actor = actor_of(&tx, actor_id);
            let (count, pending) =
                pats::revoke_under_node(&mut tx, self.emitter.outbox(), &audit, node, BATCH, &actor).await?;
            let last = i64::try_from(count).unwrap_or(BATCH) < BATCH;
            if last {
                job.complete(&mut tx).await?;
            }
            self.emitter.outbox().commit(tx, pending).await?;
            if last {
                return Ok(());
            }
        }
    }
}

/// The node writer as the revoker, or the system.
fn actor_of(tx: &TenantTx<'_>, actor: Option<Uuid>) -> Actor {
    actor.map_or(
        Actor::Platform(core_metadata::PlatformWriter::GRANT_CLEANUP),
        |user_id| Actor::User {
            tenant_id: tx.tenant(),
            user_id,
            via: None,
            credential: Default::default(),
        },
    )
}

impl Handler for PatRevoke {
    fn run<'a>(&'a self, job: &'a Job) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            match self.attempt(job).await {
                Ok(()) => Outcome::Done,
                Err(error) => {
                    tracing::warn!(job = %job.id, error = %error, "org-node PAT revoke: an attempt failed");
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
        // The edge refuses every PAT minted at or before the cutoff anyway (R34); the batches
        // that ran stay revoked.
        Box::pin(async move {
            tracing::warn!(job = %job.id, why = ?why, "org-node PAT revoke: the queue gave up");
            Ok(())
        })
    }
}
