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
use kn_audit::details::{Coalescing, TouchRecordRead, TouchRecordWritten};
use kn_audit::{AuditEvent, AuditQueue, Target};
use kn_db::TenantTx;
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

/// The event type of a read (R12).
pub const READ: &str = "touch.record-read";
/// The tenant setting of R12: the coalescing window, in seconds.
pub const READ_WINDOW: &str = "audit.touch.read-window-seconds";
/// The window's bounds and default.
pub const READ_WINDOW_BOUNDS: (u64, u64, u64) = (10, 86_400, 600);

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

/// `touchMode` `reads-and-writes` (R12).
pub const READS_AND_WRITES: i32 = 2;

/// [`mode_of`] over a tenant transaction.
pub async fn tenant_mode_of(tx: &mut TenantTx<'_>, user: Uuid) -> Result<i32, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let bound = tx.node();
    sqlx::query_scalar(MODE)
        .bind(tenant)
        .bind(user)
        .bind(bound)
        .fetch_one(tx.conn())
        .await
}

/// A record get by a person whose profile is marked `reads-and-writes` (R12): what the read
/// carries to the touch written after its transaction committed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadTouch {
    /// The reader.
    pub user: Uuid,
    /// The record read.
    pub record: Uuid,
    /// The record's node (the reader's bound node for a record with none).
    pub node: Uuid,
}

const WINDOW_OPEN: &str = "INSERT INTO audit_touch_window \
     (id, tenant_id, actor_id, collection, record_id, window_id, first_event_id, org_node_id, window_ends_at) \
     VALUES ($1, $2, $3, $4, $5, $1, $6, $7, now() + make_interval(secs => $8)) \
     ON CONFLICT (tenant_id, actor_id, collection, record_id) DO UPDATE \
     SET repeats = audit_touch_window.repeats + 1 \
     WHERE audit_touch_window.window_ends_at > now() \
     RETURNING (xmax = 0) AS opened, \
     to_char(window_ends_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')";

/// One open window.
#[derive(Debug, sqlx::FromRow)]
struct Window {
    id: Uuid,
    actor_id: Uuid,
    collection: String,
    record_id: Uuid,
    window_id: Uuid,
    first_event_id: Uuid,
    org_node_id: Uuid,
    ends: String,
    repeats: i64,
}

macro_rules! window_select {
    ($tail:literal) => {
        concat!(
            "SELECT id, actor_id, collection, record_id, window_id, first_event_id, org_node_id, \
             to_char(window_ends_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS ends, repeats \
             FROM audit_touch_window ",
            $tail
        )
    };
}

const STALE: &str = window_select!(
    "WHERE tenant_id = $1 AND actor_id = $2 AND collection = $3 AND record_id = $4 \
     AND window_ends_at <= now() FOR UPDATE"
);
const DUE: &str = window_select!(
    "WHERE tenant_id = $1 AND window_ends_at <= now() ORDER BY window_ends_at LIMIT $2 \
     FOR UPDATE SKIP LOCKED"
);

fn read_details(
    collection: &str,
    record: Uuid,
    node: Uuid,
    coalescing: Coalescing,
    repeats: Option<u64>,
) -> TouchRecordRead {
    TouchRecordRead {
        collection: collection.to_owned(),
        record_id: record,
        org_node: node,
        coalescing: Some(coalescing),
        repeats,
    }
}

fn record_target(collection: &str, record: Uuid) -> Target {
    Target::record(collection, record.to_string())
}

/// The closed event of `window`: always written, `repeats` `0` included (p2/11's window shape).
async fn close(queue: &AuditQueue, tx: &mut TenantTx<'_>, window: &Window) -> Result<PendingReceipt, WriteError> {
    let details = read_details(
        &window.collection,
        window.record_id,
        window.org_node_id,
        Coalescing::closed(window.window_id, window.ends.clone(), window.first_event_id, false),
        Some(u64::try_from(window.repeats).unwrap_or(0)),
    );
    let event = AuditEvent::builder(READ)
        .actor(kn_audit::Actor::user(window.actor_id))
        .user(Some(window.actor_id))
        .target(Some(record_target(&window.collection, window.record_id)))
        .details(&details)
        .build()
        .map_err(crate::audit::refused)?;
    kn_audit::enqueue(queue, tx, event).await.map_err(crate::audit::refused)
}

/// **The one record-read touch** (R12): the first read of `(actor, collection, record)` in a
/// window of `seconds` writes a `touch.record-read` (phase `first`) and opens the window; the reads
/// after it only count (`repeats`); the first read after the deadline writes the old window's
/// closed event (with its `repeats`) and opens a new one. Everything is in `tx`, which commits or
/// rolls back with the caller's own audit commit. The reader's own audited action: a closed lane or
/// the member limit refuses it.
#[allow(clippy::too_many_arguments)]
pub async fn record_read(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    actor: &Actor,
    read: ReadTouch,
    collection: &str,
    correlation: Option<&str>,
    client: Option<&kn_audit::Client>,
    seconds: u64,
) -> Result<Vec<PendingReceipt>, WriteError> {
    let tenant = tx.tenant().as_uuid();
    let mut pending = Vec::new();
    // An elapsed window closes first, so the insert below opens the next one.
    let stale: Option<Window> = sqlx::query_as(STALE)
        .bind(tenant)
        .bind(read.user)
        .bind(collection)
        .bind(read.record)
        .fetch_optional(tx.conn())
        .await?;
    if let Some(stale) = stale {
        pending.push(close(queue, tx, &stale).await?);
        sqlx::query("DELETE FROM audit_touch_window WHERE tenant_id = $1 AND id = $2")
            .bind(tenant)
            .bind(stale.id)
            .execute(tx.conn())
            .await?;
    }
    let window = Uuid::now_v7();
    let first = Uuid::now_v7();
    let seconds = f64::from(u32::try_from(seconds).unwrap_or(u32::MAX));
    let opened: Option<(bool, String)> = sqlx::query_as(WINDOW_OPEN)
        .bind(window)
        .bind(tenant)
        .bind(read.user)
        .bind(collection)
        .bind(read.record)
        .bind(first)
        .bind(read.node)
        .bind(seconds)
        .fetch_optional(tx.conn())
        .await?;
    if let Some((true, ends)) = opened {
        let details = read_details(
            collection,
            read.record,
            read.node,
            Coalescing::first(window, ends, false),
            None,
        );
        let event = crate::audit::builder(READ, actor, correlation, client)
            .id(first)
            .user(Some(read.user))
            .target(Some(record_target(collection, read.record)))
            .details(&details)
            .build()
            .map_err(crate::audit::refused)?;
        pending.push(
            kn_audit::enqueue(queue, tx, event)
                .await
                .map_err(crate::audit::refused)?,
        );
    }
    Ok(pending)
}

/// Closes up to `limit` windows past their deadline in `tx`'s tenant, one `closed` event each, and
/// removes them; how many (the sweep of `core.audit.seal`, so a window closes within a minute).
pub async fn close_due(
    queue: &AuditQueue,
    tx: &mut TenantTx<'_>,
    limit: i64,
) -> Result<Vec<PendingReceipt>, WriteError> {
    let tenant = tx.tenant().as_uuid();
    let due: Vec<Window> = sqlx::query_as(DUE)
        .bind(tenant)
        .bind(limit)
        .fetch_all(tx.conn())
        .await?;
    let mut pending = Vec::with_capacity(due.len());
    for window in &due {
        pending.push(close(queue, tx, window).await?);
        sqlx::query("DELETE FROM audit_touch_window WHERE tenant_id = $1 AND id = $2")
            .bind(tenant)
            .bind(window.id)
            .execute(tx.conn())
            .await?;
    }
    Ok(pending)
}
