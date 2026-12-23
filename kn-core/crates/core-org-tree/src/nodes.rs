//! The `org-nodes` hooks (kn-dev spec p9/01 R9–R17, R22).
//!
//! Every write of a node first takes the tenant's tree lock: the pre-lock hook on an update or a
//! delete (before the pipeline locks the row), the first defaults hook on a create (stage 6,
//! before stage 7's reads, stage 8b's quota lock and the insert). Every read the checks make is
//! then of a tree no other node write can change until this one commits.

use core_metadata::hooks::{
    DefaultsHook, DeleteGuard, EffectHook, HookContext, NormalizeHook, PreLockHook, PreLocked, StoredRead, Trigger,
    ValidatorHook,
};
use core_metadata::store::{Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::Collection;
use futures::FutureExt;
use futures::future::BoxFuture;
use kn_audit::details::{
    OrgNodeCreated, OrgNodeDeleted, OrgNodeMoved, OrgNodeRetyped, OrgNodeStatusChanged, OrgNodeUpdated,
};
use kn_outbox::PendingReceipt;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::audit::{self, CREATED, DELETED, MOVED, RETYPED, STATUS_CHANGED, UPDATED};
use crate::closure;
use crate::{
    CHILD_TYPE_NOT_ALLOWED, MAX_DEPTH, MAX_DEPTH_DEFAULT, NODES, ORG_NODE_HAS_CHILDREN, ORG_NODE_ROOT, OrgTree,
    PARENT_TYPE_NOT_ALLOWED, ROOT_TYPE, ROOT_TYPE_RESERVED, TYPES,
};

const PARENT: &str = "parent";
const NODE_TYPE: &str = "nodeType";
const STATUS: &str = "status";
const SUSPENDED: &str = "SUSPENDED";
/// The attributes `org-node.updated` names when they change (R22), in this order.
const PLAIN: [&str; 3] = ["name", "description", "externalKey"];
/// The depth quota's label, as its setting definition's.
const DEPTH_LABEL: &str = "Org tree depth";

/// The hooks, over the tree's settings.
pub(crate) struct NodeHooks(pub(crate) OrgTree);

fn text<'r>(record: &'r Record, field: &str) -> Option<&'r str> {
    record.get(field).and_then(Value::as_str)
}

fn id_of(record: &Record, field: &str) -> Option<Uuid> {
    text(record, field).and_then(|id| Uuid::try_parse(id).ok())
}

fn record_id(record: &Record) -> Result<Uuid, WriteError> {
    id_of(record, "id").ok_or_else(|| WriteError::Internal("an org node without an id".into()))
}

/// The root is the one node without a parent (R6).
fn is_root(record: &Record) -> bool {
    record.get(PARENT).is_none_or(Value::is_null)
}

fn root_refused(what: &str) -> WriteError {
    WriteError::Conflict {
        code: ORG_NODE_ROOT,
        detail: format!("The root of the org tree cannot be {what}"),
        meta: Map::new(),
    }
}

fn required() -> FieldError {
    FieldError::new(PARENT, "required", "Every node but the root has a parent")
}

fn unknown_type(name: &str) -> FieldError {
    FieldError::new(
        NODE_TYPE,
        core_metadata::guards::references::REFERENCE,
        format!("'{name}' is not an org node type"),
    )
}

fn unknown_parent() -> FieldError {
    FieldError::new(
        PARENT,
        core_metadata::guards::references::REFERENCE,
        "The parent is not a node of this tenant",
    )
}

fn parent_type_not_allowed(field: &str, node_type: &str, parent_type: &str) -> FieldError {
    let mut meta = Map::new();
    meta.insert("parentType".into(), json!(parent_type));
    FieldError::new(
        field,
        PARENT_TYPE_NOT_ALLOWED,
        format!("A node of type '{node_type}' cannot sit under a node of type '{parent_type}'"),
    )
    .with_meta(meta)
}

impl NodeHooks {
    /// The tenant's tree lock, for `org-tree.lock-timeout-ms` (C3): past it, `DbError::LockTimeout`,
    /// `503 DATABASE_BUSY`.
    async fn lock(&self, tx: &mut Tx<'_, '_>) -> Result<(), WriteError> {
        let timeout = self.0.lock_timeout.get();
        match tx {
            Tx::Tenant(t) => t.lock_org_tree(timeout).await?,
            Tx::PlatformFor(t, tenant) => t.lock_org_tree(*tenant, timeout).await?,
            Tx::Platform(_) => {
                return Err(WriteError::Internal(
                    "an org node is written in its tenant's transaction".into(),
                ));
            }
        }
        Ok(())
    }

    /// The tenant's `quota.max-tree-depth`, read in the write's transaction.
    async fn max_depth(&self, tx: &mut Tx<'_, '_>) -> Result<i64, WriteError> {
        let view = core_settings::hooks::view_for_tx(&self.0.settings, tx).await?;
        Ok(view.get::<i64>(MAX_DEPTH).unwrap_or(MAX_DEPTH_DEFAULT))
    }

    /// R16: a node at `depth` (a move: its subtree's deepest node) within the cap.
    async fn depth_within(&self, tx: &mut Tx<'_, '_>, depth: i64) -> Result<(), WriteError> {
        let limit = self.max_depth(tx).await?;
        if depth > limit {
            return Err(core_metadata::quota::exceeded(
                MAX_DEPTH,
                DEPTH_LABEL,
                limit,
                depth,
                None,
            ));
        }
        Ok(())
    }

    /// R10 for a create of `after`.
    async fn judge_create(&self, tx: &mut Tx<'_, '_>, after: &Record) -> Result<Vec<FieldError>, WriteError> {
        let node_type = text(after, NODE_TYPE).unwrap_or_default().to_owned();
        if node_type == ROOT_TYPE {
            return Ok(vec![FieldError::new(
                NODE_TYPE,
                ROOT_TYPE_RESERVED,
                "Only the root has the type 'root'",
            )]);
        }
        let mut errors = Vec::new();
        let parent = id_of(after, PARENT);
        // Kn-dev spec p9/12 R26: no node is created under a frozen one.
        if let Some(parent) = parent {
            core_metadata::placement::refuse_frozen(tx, closure::tenant_of(tx)?, parent, None, false).await?;
        }
        if parent.is_none() {
            errors.push(required());
        }
        let allowed = closure::allowed_parents(tx, &node_type).await?;
        if allowed.is_none() {
            errors.push(unknown_type(&node_type));
        }
        let (Some(parent), Some(allowed)) = (parent, allowed) else {
            return Ok(errors);
        };
        let Some(placed) = closure::placed(tx, parent).await? else {
            return Ok(vec![unknown_parent()]);
        };
        if !allowed.contains(&placed.node_type) {
            return Ok(vec![parent_type_not_allowed(PARENT, &node_type, &placed.node_type)]);
        }
        self.depth_within(tx, placed.depth + 1).await?;
        Ok(Vec::new())
    }

    /// R11, R12 for an update of `before` into `after`.
    async fn judge_update(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        before: &Record,
        after: &Record,
    ) -> Result<Vec<FieldError>, WriteError> {
        // R9: the normalize hook refused every structural change of the root.
        if is_root(before) {
            return Ok(Vec::new());
        }
        let id = record_id(before)?;
        // Kn-dev spec p9/12 R24, R26: a frozen node takes no write; a status change names its
        // member. The trigger `kn_org_node_frozen` is the guarantee.
        let status_changed = after.get(STATUS) != before.get(STATUS);
        let pointer = status_changed.then_some("/data/attributes/status");
        core_metadata::placement::refuse_frozen(tx, closure::tenant_of(tx)?, id, pointer, false).await?;
        let moved = after.get(PARENT) != before.get(PARENT);
        let node_type = text(after, NODE_TYPE).unwrap_or_default().to_owned();
        let retyped = text(before, NODE_TYPE) != Some(node_type.as_str());
        if !moved && !retyped {
            return Ok(Vec::new());
        }
        let Some(parent) = id_of(after, PARENT) else {
            return Ok(vec![required()]);
        };
        if retyped && node_type == ROOT_TYPE {
            return Ok(vec![FieldError::new(
                NODE_TYPE,
                ROOT_TYPE_RESERVED,
                "Only the root has the type 'root'",
            )]);
        }
        // C7, C11: the closure probe, as stage 7's walk answers.
        if moved && closure::is_below(tx, id, parent).await? {
            return Err(WriteError::Rule(vec![FieldError::new(
                PARENT,
                core_metadata::hierarchy::HIERARCHY_CYCLE,
                "'parent' cannot be the node itself or one of its descendants: that would make a cycle",
            )]));
        }
        let Some(allowed) = closure::allowed_parents(tx, &node_type).await? else {
            return Ok(vec![unknown_type(&node_type)]);
        };
        let Some(placed) = closure::placed(tx, parent).await? else {
            return Ok(vec![unknown_parent()]);
        };
        if !allowed.contains(&placed.node_type) {
            let field = if moved { PARENT } else { NODE_TYPE };
            return Ok(vec![parent_type_not_allowed(field, &node_type, &placed.node_type)]);
        }
        if retyped && let Some(child) = closure::child_refusing(tx, id, &node_type).await? {
            let mut meta = Map::new();
            meta.insert("child".into(), json!(context.pipeline.wire_id(crate::NODES, child)));
            return Ok(vec![
                FieldError::new(
                    NODE_TYPE,
                    CHILD_TYPE_NOT_ALLOWED,
                    format!("A child's type does not allow a parent of type '{node_type}'"),
                )
                .with_meta(meta),
            ]);
        }
        if moved {
            let height = closure::subtree_height(tx, id).await?;
            self.depth_within(tx, placed.depth + 1 + height).await?;
        }
        Ok(Vec::new())
    }

    /// R22 for an update of `previous` into `stored`; C7's closure rewrite on a move.
    async fn updated(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        previous: &Record,
        stored: &Record,
    ) -> Result<Vec<PendingReceipt>, WriteError> {
        let id = record_id(stored)?;
        let mut pending = Vec::new();
        let moved = stored.get(PARENT) != previous.get(PARENT);
        let status_changed = text(previous, STATUS) != text(stored, STATUS);
        if moved {
            let (Some(old_parent), Some(new_parent)) = (id_of(previous, PARENT), id_of(stored, PARENT)) else {
                return Err(WriteError::Internal("an org node moved without a parent".into()));
            };
            let moved_nodes = closure::move_subtree(tx, id, new_parent).await?;
            let details = OrgNodeMoved {
                old_parent_id: old_parent,
                new_parent_id: new_parent,
                moved_nodes,
            };
            pending.push(audit::record(context, tx, MOVED, id, &details).await?);
        }
        if let (Some(old_type), Some(new_type)) = (text(previous, NODE_TYPE), text(stored, NODE_TYPE))
            && old_type != new_type
        {
            let details = OrgNodeRetyped {
                old_type: old_type.to_owned(),
                new_type: new_type.to_owned(),
            };
            pending.push(audit::record(context, tx, RETYPED, id, &details).await?);
        }
        if let (Some(old_status), Some(new_status)) = (text(previous, STATUS), text(stored, STATUS))
            && old_status != new_status
        {
            let details = OrgNodeStatusChanged {
                old_status: old_status.to_owned(),
                new_status: new_status.to_owned(),
            };
            pending.push(audit::record(context, tx, STATUS_CHANGED, id, &details).await?);
        }
        let fields: Vec<String> = PLAIN
            .iter()
            .filter(|field| stored.get(**field) != previous.get(**field))
            .map(|field| (*field).to_owned())
            .collect();
        if !fields.is_empty() {
            pending.push(audit::record(context, tx, UPDATED, id, &OrgNodeUpdated { fields }).await?);
        }
        if moved || status_changed {
            // Kn-dev spec p9/02 R30, R34, C7.
            let suspended = status_changed && text(stored, STATUS) == Some(SUSPENDED);
            pending.extend(crate::node_events::changed(context, tx, id, suspended, moved).await?);
        }
        Ok(pending)
    }
}

impl PreLockHook for NodeHooks {
    fn lock<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _id: Uuid,
    ) -> BoxFuture<'a, Result<Option<PreLocked>, WriteError>> {
        async move {
            self.lock(tx).await?;
            Ok(None)
        }
        .boxed()
    }
}

impl DefaultsHook for NodeHooks {
    fn fill<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _record: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move { self.lock(tx).await }.boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // It takes the lock and reads nothing.
        Vec::new()
    }
}

impl NormalizeHook for NodeHooks {
    fn normalize<'a>(
        &'a self,
        _context: HookContext<'a>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        if !before.is_some_and(is_root) {
            return Ok(());
        }
        if body.get(PARENT).is_some_and(|parent| !parent.is_null()) {
            return Err(root_refused("moved"));
        }
        if let Some(node_type) = body.get(NODE_TYPE)
            && node_type.as_str() != Some(ROOT_TYPE)
        {
            return Err(root_refused("retyped"));
        }
        if body.get(STATUS).and_then(Value::as_str) == Some(SUSPENDED) {
            return Err(root_refused("suspended"));
        }
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Whether the stored row is the root: its parent.
        vec![StoredRead::new(Trigger::AnyUpdate, NODES, PARENT)]
    }
}

impl ValidatorHook for NodeHooks {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            match before {
                None => self.judge_create(tx, after).await,
                Some(before) => self.judge_update(&context, tx, before, after).await,
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        let mut reads = StoredRead::each(&Trigger::AnyUpdate, NODES, &[PARENT, NODE_TYPE]);
        // The parent's type, and a child's on a retype.
        reads.push(StoredRead::new(Trigger::AnyCreate, NODES, NODE_TYPE));
        reads.push(StoredRead::new(Trigger::AnyCreate, TYPES, "allowedParents"));
        reads.push(StoredRead::new(Trigger::AnyUpdate, TYPES, "allowedParents"));
        reads
    }
}

impl EffectHook for NodeHooks {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            if let Some(previous) = previous {
                return self.updated(&context, tx, previous, stored).await;
            }
            let id = record_id(stored)?;
            let parent = id_of(stored, PARENT)
                .ok_or_else(|| WriteError::Internal("an org node was created without a parent".into()))?;
            closure::insert_node(tx, id, parent).await?;
            let details = OrgNodeCreated {
                parent_id: Some(parent),
                node_type: text(stored, NODE_TYPE).unwrap_or_default().to_owned(),
            };
            Ok(vec![audit::record(&context, tx, CREATED, id, &details).await?])
        }
        .boxed()
    }
}

impl DeleteGuard for NodeHooks {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        _confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if is_root(record) {
                return Err(root_refused("deleted"));
            }
            let children = closure::children(tx, record_id(record)?).await?;
            if children > 0 {
                let mut meta = Map::new();
                meta.insert("children".into(), json!(children));
                return Err(WriteError::Conflict {
                    code: ORG_NODE_HAS_CHILDREN,
                    detail: format!("The node has {children} children: only a leaf is deleted"),
                    meta,
                });
            }
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        vec![StoredRead::new(Trigger::Delete, NODES, PARENT)]
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let id = record_id(record)?;
            closure::delete_leaf(tx, id).await?;
            let parent = id_of(record, PARENT)
                .ok_or_else(|| WriteError::Internal("an org node without a parent was deleted".into()))?;
            let details = OrgNodeDeleted {
                parent_id: parent,
                node_type: text(record, NODE_TYPE).unwrap_or_default().to_owned(),
            };
            Ok(vec![audit::record(&context, tx, DELETED, id, &details).await?])
        }
        .boxed()
    }
}
