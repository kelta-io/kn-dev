//! An assignment's extra nodes (kn-dev spec p10/10 Part B, **security path**: they widen what a
//! binding reads and writes): the `org-assignment-nodes` hooks.
//!
//! - the validator [`RULES_HOOK`] (R11): the assignment is live, the node is a node of the tenant,
//!   not the assignment's own and not already inside its subtree (`400 nodeAlreadyReached`), the
//!   writer reaches it themselves (`400 orgNodeNotInReach`), and an assignment names at most
//!   `org-tree.assignment-nodes.max` of them;
//! - the pre-store hook [`SITE_HOOK`]: a row sits at its assignment's node (R10);
//! - the effect and delete guard [`EVENTS_HOOK`] (R16, R19): the security audit events and the
//!   principal invalidation, so a binding re-reads its reach on the next request;
//! - [`node_dependants`], the `org-nodes` delete guard's answer for the rows that name a node (R17).
//!
//! The reach itself is in the database (kn-db `policy::extras_expression`), read per request, never
//! carried in a token (R16): nothing here caches it.

use std::sync::Arc;

use core_metadata::hooks::{
    DeleteGuard, EffectHook, HookContext, HooksBuilder, PreStoreHook, StoredRead, Trigger, ValidatorHook,
};
use core_metadata::store::{Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::Collection;
use futures::FutureExt;
use futures::future::BoxFuture;
use kn_audit::Target;
use kn_outbox::PendingReceipt;
use kn_settings::Settings;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::assignments::Writer;
use crate::closure::{failed, tenant_of};

macro_rules! run {
    ($tx:expr, $query:expr, $fetch:ident) => {
        match $tx {
            Tx::Tenant(t) => $query.$fetch(t.conn()).await,
            Tx::PlatformFor(t, _) | Tx::Platform(t) => $query.$fetch(t.conn()).await,
        }
    };
}

/// The collection (a `kind: data` system collection, `treeScope: node`, `treeReads: down`).
pub const EXTRAS: &str = "org-assignment-nodes";
/// The validator (R11).
pub const RULES_HOOK: &str = "org-assignment-node-rules";
/// The pre-store hook that places a row at its assignment's node (R10).
pub const SITE_HOOK: &str = "org-assignment-node-site";
/// The effect and delete guard that audit and invalidate (R16, R19).
pub const EVENTS_HOOK: &str = "org-assignment-node-events";
/// `org-tree.assignment-nodes.max` (R11).
pub const MAX_PER_ASSIGNMENT: &str = "org-tree.assignment-nodes.max";
const DEFAULT_MAX: u64 = 5000;

/// `400` at `node`: the row would add nothing, the node is the assignment's own or inside its
/// subtree already (R11).
pub const NODE_ALREADY_REACHED: &str = "nodeAlreadyReached";
/// `400` at `node`: the writer does not reach the node themselves (R11), as a record's placement
/// answers it (kn-dev spec p9/03 R24).
pub const NOT_IN_REACH: &str = core_metadata::placement::NOT_IN_REACH;

const IN_USE_TYPE: &str = EXTRAS;
const CREATED: &str = "org-assignment-node.created";
const UPDATED: &str = "org-assignment-node.updated";
const DELETED: &str = "org-assignment-node.deleted";
const TARGET: &str = "org-assignment-node";

/// The hooks: they read the write's transaction and the tenant's setting.
#[derive(Clone)]
pub(crate) struct ExtraHooks {
    settings: Settings,
}

/// Binds the extra-node hooks (R10, R11, R16, R19).
pub(crate) fn bind(builder: HooksBuilder, settings: Settings) -> HooksBuilder {
    let hooks = Arc::new(ExtraHooks { settings });
    builder
        .validator(EXTRAS, RULES_HOOK, hooks.clone())
        .pre_store(EXTRAS, SITE_HOOK, hooks.clone())
        .effect(EXTRAS, EVENTS_HOOK, hooks.clone())
        .delete_guard(EXTRAS, EVENTS_HOOK, hooks)
}

fn uuid_of(record: &Record, name: &str) -> Option<Uuid> {
    record.get(name)?.as_str().and_then(|s| Uuid::parse_str(s).ok())
}

fn access_of(record: &Record) -> &str {
    record.get("access").and_then(Value::as_str).unwrap_or("read")
}

/// The node the write's transaction is bound to; the tenant's id at the root.
fn bound_node(tx: &Tx<'_, '_>) -> Option<(Uuid, Uuid)> {
    match tx {
        Tx::Tenant(t) => Some((t.tenant().as_uuid(), t.node())),
        Tx::PlatformFor(_, tenant) => Some((tenant.as_uuid(), tenant.as_uuid())),
        Tx::Platform(_) => None,
    }
}

impl ExtraHooks {
    async fn limit(&self, tx: &Tx<'_, '_>) -> u64 {
        let view = match tx.tenant() {
            Some(tenant) => match self.settings.tenant(tenant).await {
                Ok(view) => view,
                Err(_) => self.settings.platform(),
            },
            None => self.settings.platform(),
        };
        view.u64_or(MAX_PER_ASSIGNMENT, DEFAULT_MAX)
    }
}

/// An assignment as R11 reads it: its node, and whether it and its user are live.
async fn assignment(tx: &mut Tx<'_, '_>, id: Uuid) -> Result<Option<(Uuid, bool)>, WriteError> {
    let tenant = tenant_of(tx)?;
    let query = sqlx::query_as::<_, (Uuid, String, String)>(
        "SELECT a.org_node_id, a.status, u.status FROM org_assignment a \
         JOIN platform_user u ON u.tenant_id = a.tenant_id AND u.id = a.user_id \
         WHERE a.tenant_id = $1 AND a.id = $2",
    )
    .bind(tenant)
    .bind(id);
    let row = run!(tx, query, fetch_optional).map_err(failed("assignment node read"))?;
    Ok(row.map(|(node, status, user)| (node, status == "ACTIVE" && user == "ACTIVE")))
}

async fn assignment_user(tx: &mut Tx<'_, '_>, id: Uuid) -> Result<Option<Uuid>, WriteError> {
    let tenant = tenant_of(tx)?;
    let query = sqlx::query_scalar::<_, Uuid>("SELECT user_id FROM org_assignment WHERE tenant_id = $1 AND id = $2")
        .bind(tenant)
        .bind(id);
    run!(tx, query, fetch_optional).map_err(failed("assignment user read"))
}

/// Whether `descendant` is in `ancestor`'s subtree (the node itself included).
async fn below(tx: &mut Tx<'_, '_>, ancestor: Uuid, descendant: Uuid) -> Result<bool, WriteError> {
    let tenant = tenant_of(tx)?;
    let query = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM org_node_closure WHERE tenant_id = $1 AND ancestor_id = $2 AND descendant_id = $3)",
    )
    .bind(tenant)
    .bind(ancestor)
    .bind(descendant);
    run!(tx, query, fetch_one).map_err(failed("assignment node closure probe"))
}

fn reference(field: &str, message: &str) -> FieldError {
    FieldError::new(field, "reference", message)
}

/// R11's checks of a create, or the reach re-check of an update.
async fn rules(
    hooks: &ExtraHooks,
    tx: &mut Tx<'_, '_>,
    before: Option<&Record>,
    after: &Record,
) -> Result<Vec<FieldError>, WriteError> {
    let mut errors = Vec::new();
    let (Some(assignment_id), Some(node)) = (uuid_of(after, "assignment"), uuid_of(after, "node")) else {
        return Ok(errors);
    };
    let tenant = tenant_of(tx)?;
    let found = assignment(tx, assignment_id).await?;
    match found {
        Some((_, true)) => {}
        _ if before.is_some() => {}
        _ => {
            errors.push(reference(
                "assignment",
                "The assignment is not a live assignment of this tenant",
            ));
            return Ok(errors);
        }
    }
    let exists = {
        let query =
            sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM org_node WHERE tenant_id = $1 AND id = $2)")
                .bind(tenant)
                .bind(node);
        run!(tx, query, fetch_one).map_err(failed("assignment node existence"))?
    };
    if !exists {
        errors.push(reference("node", "The node is not a node of this tenant"));
        return Ok(errors);
    }
    if let Some((own, _)) = found
        && before.is_none()
        && below(tx, own, node).await?
    {
        errors.push(FieldError::new(
            "node",
            NODE_ALREADY_REACHED,
            "The node is the assignment's own or inside its subtree: the row would add nothing",
        ));
        return Ok(errors);
    }
    // Nobody grants what they cannot reach: a writer below the root reaches the node through
    // their own binding (kn-dev spec p9/03 R24).
    if let Some((tenant_id, bound)) = bound_node(tx)
        && bound != tenant_id
        && !below(tx, bound, node).await?
    {
        errors.push(FieldError::new(
            "node",
            NOT_IN_REACH,
            "The node is not within the reach of your sign-in",
        ));
    }
    if before.is_none() {
        let max = hooks.limit(tx).await;
        let query = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM org_assignment_node WHERE tenant_id = $1 AND assignment_id = $2",
        )
        .bind(tenant)
        .bind(assignment_id);
        let held = run!(tx, query, fetch_one).map_err(failed("assignment node count"))?;
        if u64::try_from(held).unwrap_or(u64::MAX) >= max {
            errors.push(FieldError::new(
                "assignment",
                "maxItems",
                format!("An assignment names at most {max} extra nodes"),
            ));
        }
    }
    Ok(errors)
}

impl ValidatorHook for ExtraHooks {
    fn validate<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move { rules(self, tx, before, after).await }.boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::AnyUpdate, EXTRAS, &["assignment", "node", "access"])
    }
}

impl PreStoreHook for ExtraHooks {
    fn before_store<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            if before.is_some() {
                return Ok(Vec::new());
            }
            let Some(id) = uuid_of(body, "assignment") else {
                return Ok(Vec::new());
            };
            if let Some((node, _)) = assignment(tx, id).await? {
                body.insert("orgNode".to_owned(), json!(node));
            }
            Ok(Vec::new())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        vec![StoredRead::new(
            Trigger::Field("assignment".into()),
            EXTRAS,
            "assignment",
        )]
    }
}

/// What an audit event of a row names: ids and the access, never a name.
fn details(row: &Record, extra: Map<String, Value>) -> Value {
    let mut details = Map::from_iter([
        (
            "assignment".to_owned(),
            row.get("assignment").cloned().unwrap_or(Value::Null),
        ),
        ("node".to_owned(), row.get("node").cloned().unwrap_or(Value::Null)),
        ("access".to_owned(), json!(access_of(row))),
    ]);
    details.extend(extra);
    Value::Object(details)
}

async fn audit(
    writer: &Writer<'_>,
    tx: &mut Tx<'_, '_>,
    event_type: &str,
    row: &Record,
    extra: Map<String, Value>,
) -> Result<Vec<PendingReceipt>, WriteError> {
    let user = match uuid_of(row, "assignment") {
        Some(assignment_id) => assignment_user(tx, assignment_id).await?,
        None => None,
    };
    let id = uuid_of(row, "id").map(|id| id.to_string()).unwrap_or_default();
    let event = core_metadata::audit::builder(event_type, writer.actor, writer.correlation_id, writer.client)
        .user(user)
        .target(Some(Target::new(TARGET, id, None)))
        .details(&details(row, extra))
        .build()
        .map_err(core_metadata::audit::refused)?;
    let mut pending = vec![core_metadata::audit::record(writer.queue, tx, event).await?];
    // R16: the principal cache entry of the user is dropped in the write's transaction.
    if let Some(user) = user {
        pending.push(writer.inval(tx, user).await?);
    }
    Ok(pending)
}

impl EffectHook for ExtraHooks {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let writer = Writer::of(&context)?;
            let Some(previous) = previous else {
                return audit(&writer, tx, CREATED, stored, Map::new()).await;
            };
            let changed: Vec<&str> = ["access", "source", "expiresAt"]
                .into_iter()
                .filter(|field| previous.get(*field) != stored.get(*field))
                .collect();
            if changed.is_empty() {
                return Ok(Vec::new());
            }
            audit(
                &writer,
                tx,
                UPDATED,
                stored,
                Map::from_iter([("fields".to_owned(), json!(changed))]),
            )
            .await
        }
        .boxed()
    }
}

impl DeleteGuard for ExtraHooks {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async { Ok(()) }.boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        StoredRead::each(&Trigger::Delete, EXTRAS, &["assignment", "node", "access"])
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let writer = Writer::of(&context)?;
            audit(&writer, tx, DELETED, record, Map::new()).await
        }
        .boxed()
    }
}

/// The rows that name `node` (R17): the first `limit` ids as `meta.dependants` entries, and the
/// count. Read as the deleter's binding; a row at a node the deleter cannot read still blocks the
/// delete through its foreign key.
///
/// # Errors
/// A database error.
pub(crate) async fn node_dependants(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    node: Uuid,
    limit: i64,
) -> Result<(Vec<Value>, i64), WriteError> {
    let tenant = tenant_of(tx)?;
    let query =
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM org_assignment_node WHERE tenant_id = $1 AND node_id = $2")
            .bind(tenant)
            .bind(node);
    let count = run!(tx, query, fetch_one).map_err(failed("assignment node count"))?;
    if count == 0 || limit <= 0 {
        return Ok((Vec::new(), count));
    }
    let query = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM org_assignment_node WHERE tenant_id = $1 AND node_id = $2 ORDER BY id LIMIT $3",
    )
    .bind(tenant)
    .bind(node)
    .bind(limit);
    let ids = run!(tx, query, fetch_all).map_err(failed("assignment node ids"))?;
    Ok((
        ids.iter()
            .map(|id| json!({"type": IN_USE_TYPE, "key": context.pipeline.wire_id(IN_USE_TYPE, id), "path": "/node"}))
            .collect(),
        count,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kn-dev spec p10/10 R19: an event names ids and the access, never a name, and the access
    /// defaults to `read` as the column does.
    #[test]
    fn audit_details_name_ids_and_the_access() {
        let assignment = Uuid::now_v7();
        let node = Uuid::now_v7();
        let row = Record::from_iter([
            ("id".to_owned(), json!(Uuid::now_v7())),
            ("assignment".to_owned(), json!(assignment)),
            ("node".to_owned(), json!(node)),
        ]);
        let details = details(&row, Map::from_iter([("fields".to_owned(), json!(["access"]))]));
        assert_eq!(
            details,
            json!({"assignment": assignment, "node": node, "access": "read", "fields": ["access"]})
        );
        let keys: Vec<&str> = details.as_object().unwrap().keys().map(String::as_str).collect();
        assert!(keys.iter().all(|k| !k.contains("name") && !k.contains("source")));
    }
}
