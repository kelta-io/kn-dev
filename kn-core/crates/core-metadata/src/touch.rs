//! Touch events on record writes (kn-dev spec p10/19 R10, R11, R14). **Security path.**
//!
//! A write is a touch when (a) the writer's profile at the bound node has `touchMode` `writes` or
//! `reads-and-writes`, or (b) the tenant setting `audit.touch.ancestor-actor` is `true` and the
//! record's node is strictly below the writer's bound node. The condition is read in the write's own
//! transaction (rule 3: no registry), and the event is enqueued through the same `kn_audit` path as
//! any audited action, so it commits or rolls back with the write; a closed lane or the member limit
//! refuses the write (R14). The event names ids and field names, never a value.
//!
//! The hook `audit.touch.ancestor-actor`'s name in the binding snapshot is [`NAME`]; it is bound to
//! every collection ([`Touch::bind`]) and acts on user collections only.

use std::sync::Arc;

use core_model::Origin;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_audit::Target;
use kn_audit::details::TouchRecordWritten;
use kn_outbox::PendingReceipt;
use kn_settings::Settings;
use serde_json::Value;
use uuid::Uuid;

use crate::Actor;
use crate::error::WriteError;
use crate::hooks::{DeleteGuard, EffectHook, HookContext, HooksBuilder, StoredRead};
use crate::store::{Record, Tx};

/// The hook name in the binding snapshot.
pub const NAME: &str = "audit-touch";
/// The tenant setting of R11 (b).
pub const ANCESTOR_ACTOR: &str = "audit.touch.ancestor-actor";
/// The event type of a write.
pub const WRITTEN: &str = "touch.record-written";

/// The strongest `touchMode` among the writer's active assignments at the bound node.
const MODE: &str = "SELECT COALESCE(max(CASE p.touch_mode WHEN 'reads-and-writes' THEN 2 WHEN 'writes' THEN 1 ELSE 0 END), 0) \
     FROM org_assignment a JOIN profile p ON p.tenant_id = a.tenant_id AND p.id = a.profile_id \
     WHERE a.tenant_id = $1 AND a.user_id = $2 AND a.org_node_id = $3 AND a.status = 'ACTIVE'";

/// Whether `descendant` is strictly below `ancestor` in the org tree.
const BELOW: &str = "SELECT EXISTS (SELECT 1 FROM org_node_closure WHERE tenant_id = $1 AND ancestor_id = $2 \
     AND descendant_id = $3 AND depth > 0)";

/// The strongest `touchMode` of `user`'s active assignments at the transaction's bound node: 0
/// `none`, 1 `writes`, 2 `reads-and-writes`.
pub async fn mode_of(tx: &mut Tx<'_, '_>, user: Uuid) -> Result<i32, WriteError> {
    let Tx::Tenant(tx) = tx else {
        return Ok(0);
    };
    let tenant = tx.tenant().as_uuid();
    let bound = tx.node();
    Ok(sqlx::query_scalar(MODE)
        .bind(tenant)
        .bind(user)
        .bind(bound)
        .fetch_one(tx.conn())
        .await?)
}

/// `touch.flow-step` (R13): a person decided a step that waits for a person. Written when
/// `force` (the step's `touch` option) or the person's profile is marked `writes` or
/// `reads-and-writes`, in the transaction of the decision; `reason_present` is whether a comment
/// was given, never the comment itself (Q5). `None` when the decision is no touch.
#[allow(clippy::too_many_arguments)]
pub async fn flow_step(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    user: Uuid,
    force: bool,
    flow: &str,
    run: Uuid,
    step: &str,
    decision: Option<&str>,
    reason_present: bool,
) -> Result<Option<PendingReceipt>, WriteError> {
    if !force && mode_of(tx, user).await? < 1 {
        return Ok(None);
    }
    let queue = crate::audit::queue(context)?;
    let event = crate::audit::builder("touch.flow-step", context.actor, context.correlation_id, context.client)
        .target(Some(Target::flow_run(run.to_string())))
        .details(&kn_audit::details::TouchFlowStep {
            flow: flow.chars().take(100).collect(),
            run,
            step: step.chars().take(100).collect(),
            decision: decision.map(str::to_owned),
            reason_present: Some(reason_present),
        })
        .build()
        .map_err(crate::audit::refused)?;
    crate::audit::record(queue, tx, event).await.map(Some)
}

/// The touch hook of every user collection.
#[derive(Clone, Debug)]
pub struct Touch {
    settings: Settings,
}

impl Touch {
    /// Binds the touch hook to every collection.
    pub fn bind(builder: HooksBuilder, settings: &Settings) -> HooksBuilder {
        let touch = Arc::new(Self {
            settings: settings.clone(),
        });
        builder
            .effect_every(NAME, touch.clone())
            .delete_guard_every(NAME, touch)
    }

    /// Whether this write is a touch: `Some(node)` is the record's node.
    async fn marked(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        record: &Record,
    ) -> Result<Option<Uuid>, WriteError> {
        if context.collection.origin != Origin::User || context.in_cascade {
            return Ok(None);
        }
        let Actor::User { user_id, .. } = context.actor else {
            return Ok(None);
        };
        let Tx::Tenant(tx) = tx else {
            return Ok(None);
        };
        let tenant = tx.tenant();
        let bound = tx.node();
        let node = record
            .get(core_model::tree::ORG_NODE_FIELD)
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok());
        let mode: i32 = sqlx::query_scalar(MODE)
            .bind(tenant.as_uuid())
            .bind(user_id)
            .bind(bound)
            .fetch_one(tx.conn())
            .await?;
        let node = node.unwrap_or(bound);
        if mode >= 1 {
            return Ok(Some(node));
        }
        let ancestor = self
            .settings
            .tenant(tenant)
            .await
            .ok()
            .and_then(|view| view.get::<bool>(ANCESTOR_ACTOR).ok())
            .unwrap_or(false);
        if ancestor && node != bound {
            let below: bool = sqlx::query_scalar(BELOW)
                .bind(tenant.as_uuid())
                .bind(bound)
                .bind(node)
                .fetch_one(tx.conn())
                .await?;
            if below {
                return Ok(Some(node));
            }
        }
        Ok(None)
    }

    async fn emit(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        operation: &str,
        record: &Record,
        changed: Vec<String>,
        node: Uuid,
    ) -> Result<PendingReceipt, WriteError> {
        let id = record.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
        let queue = crate::audit::queue(context)?;
        let event = crate::audit::builder(WRITTEN, context.actor, context.correlation_id, context.client)
            .target(Some(Target::record(context.collection.name(), id.clone())))
            .details(&TouchRecordWritten {
                collection: context.collection.name().to_owned(),
                record_id: Uuid::parse_str(&id).map_err(|e| WriteError::Internal(e.to_string()))?,
                operation: operation.to_owned(),
                changed_fields: changed,
                org_node: node,
                run: None,
            })
            .build()
            .map_err(crate::audit::refused)?;
        crate::audit::record(queue, tx, event).await
    }
}

impl EffectHook for Touch {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let Some(node) = self.marked(&context, tx, stored).await? else {
                return Ok(Vec::new());
            };
            let (operation, changed) = match previous {
                Some(before) => (
                    "update",
                    crate::history::changed_fields(context.collection, before, stored),
                ),
                None => ("create", crate::history::created_fields(context.collection, stored)),
            };
            Ok(vec![self.emit(&context, tx, operation, stored, changed, node).await?])
        }
        .boxed()
    }
}

impl DeleteGuard for Touch {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        Box::pin(async { Ok(()) })
    }

    fn reads(&self, _collection: &core_model::Collection) -> Vec<StoredRead> {
        Vec::new()
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let Some(node) = self.marked(&context, tx, record).await? else {
                return Ok(Vec::new());
            };
            Ok(vec![self.emit(&context, tx, "delete", record, Vec::new(), node).await?])
        }
        .boxed()
    }
}
