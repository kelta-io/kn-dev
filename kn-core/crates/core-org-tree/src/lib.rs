//! The org tree (kn-dev spec p9/01, **security path**): every tenant's tree of typed nodes, its
//! closure table and the one writer of its root.
//!
//! - [`create_root`] writes a tenant's root (R7): at provisioning, and from the migrate step
//!   `create-org-tree-roots` for a tenant that has none (R8). Nothing else inserts a root.
//! - [`bind`] binds the hooks of `org-nodes` and `org-node-types` (R9–R17, R22):
//!   - `org-nodes` pre-lock `org-tree-lock` (update, delete) and the first defaults hook
//!     `org-tree-lock` (create) take the tenant's tree lock (kn-db `lock_org_tree`, C3) before any
//!     node row is locked or read, for `org-tree.lock-timeout-ms`;
//!   - the normalize hook `org-node-root` and the delete guard `org-node-root` refuse a change of
//!     the root (`409 ORG_NODE_ROOT`) before any other error of the write (R9);
//!   - the validator `org-node-tree` judges a create, move and retype under the lock: the parent,
//!     the types (read `FOR SHARE`), the cycle probe and the depth cap (R10–R12, R16);
//!   - the effect `org-node-closure` writes the closure rows of a create and a move (C7) and the
//!     audit events (R22); the delete guard's `prepare` deletes a leaf's closure rows (R13);
//!   - `org-node-types`: the validator `org-node-type-parents` (R2) and the delete guard
//!     `org-node-type-in-use` (R3).
//! - [`effectively_suspended`] is R14's predicate.
//!
//! Nothing here caches the tree or the types (C5): every read is in the write's transaction.

pub mod assignments;
mod audit;
mod closure;
pub mod extras;
pub mod hop;
pub mod lifecycle;
pub mod node_events;
mod nodes;
mod records;
mod root;
pub mod templates;
mod types;

#[cfg(test)]
mod scans;

use std::sync::Arc;
use std::time::Duration;

use core_metadata::hooks::HooksBuilder;
use kn_config::Live;
use kn_settings::Settings;

pub use closure::effectively_suspended;
pub use root::{RootAudit, create_root, has_root};

/// The node collection (C4: `kind: data`).
pub const NODES: &str = "org-nodes";
/// The node type collection (a config type).
pub const TYPES: &str = "org-node-types";
/// The root's type (R1, C1), seeded by core's package.
pub const ROOT_TYPE: &str = "root";

/// `quota.max-org-nodes` (R15): a `count` quota, run by stage 8b.
pub const MAX_NODES: &str = "quota.max-org-nodes";
/// `quota.max-tree-depth` (R16, C8): checked by the validator under the lock.
pub const MAX_DEPTH: &str = "quota.max-tree-depth";
/// `quota.max-tree-depth`'s seeded default.
pub const MAX_DEPTH_DEFAULT: i64 = 8;
/// `org-tree.lock-timeout-ms` (C3): how long a node write waits for the tree lock.
pub const LOCK_TIMEOUT_KEY: &str = "org-tree.lock-timeout-ms";
/// `org-tree.lock-timeout-ms`'s seeded default.
pub const LOCK_TIMEOUT_DEFAULT: Duration = Duration::from_millis(2000);

/// `409`: a write that would delete, move, retype or suspend the root (R9).
pub const ORG_NODE_ROOT: &str = "ORG_NODE_ROOT";
/// `409`: a delete of a node that has a child (R13).
pub const ORG_NODE_HAS_CHILDREN: &str = "ORG_NODE_HAS_CHILDREN";
/// `400` at `nodeType`: a node other than the root takes the type `root` (R10, R12).
pub const ROOT_TYPE_RESERVED: &str = "rootTypeReserved";
/// `400` at `allowedParents`: the type `root` lists a parent (R2).
pub const ROOT_TYPE_HAS_NO_PARENTS: &str = "rootTypeHasNoParents";
/// `400`: the parent's type is not one the node's type allows (R10–R12).
pub const PARENT_TYPE_NOT_ALLOWED: &str = "parentTypeNotAllowed";
/// `400` at `nodeType`: a child's type does not allow the node's new type (R12).
pub const CHILD_TYPE_NOT_ALLOWED: &str = "childTypeNotAllowed";

/// The hook that takes the tree lock: the `org-nodes` pre-lock hook and first defaults hook (R17).
pub const LOCK_HOOK: &str = "org-tree-lock";
/// The `org-nodes` normalize hook and first delete guard that keep the root fixed (R9).
pub const ROOT_HOOK: &str = "org-node-root";
/// The `org-nodes` validator (R10–R12, R16).
pub const TREE_HOOK: &str = "org-node-tree";
/// The `org-nodes` effect that keeps the closure and audits (C7, R22).
pub const CLOSURE_HOOK: &str = "org-node-closure";
/// The `org-node-types` validator (R2).
pub const PARENTS_HOOK: &str = "org-node-type-parents";
/// The `org-node-types` delete guard (R3).
pub const TYPE_IN_USE_HOOK: &str = "org-node-type-in-use";

/// The org tree's hooks, with what they read: the tenant settings and the lock's wait.
#[derive(Clone)]
pub struct OrgTree {
    settings: Settings,
    lock_timeout: Live<Duration>,
}

impl OrgTree {
    /// The hooks over `settings`; `lock_timeout` is `org-tree.lock-timeout-ms`, read per write.
    pub fn new(settings: Settings, lock_timeout: Live<Duration>) -> Self {
        Self { settings, lock_timeout }
    }
}

/// Binds the org tree's hooks (R17's order: the lock first on every node write).
pub fn bind(builder: HooksBuilder, tree: &OrgTree) -> HooksBuilder {
    let nodes = Arc::new(nodes::NodeHooks(tree.clone()));
    let types = Arc::new(types::TypeHooks);
    let builder = builder
        .pre_lock(NODES, LOCK_HOOK, nodes.clone())
        .defaults(NODES, LOCK_HOOK, nodes.clone())
        .normalize(NODES, ROOT_HOOK, nodes.clone())
        .validator(NODES, TREE_HOOK, nodes.clone())
        .effect(NODES, CLOSURE_HOOK, nodes.clone())
        .delete_guard(NODES, ROOT_HOOK, nodes)
        .validator(TYPES, PARENTS_HOOK, types.clone())
        .delete_guard(TYPES, TYPE_IN_USE_HOOK, types)
        // Kn-dev spec p9/12 R2–R5: a template's save checks.
        .validator(
            templates::TEMPLATES,
            templates::CHECKS_HOOK,
            Arc::new(templates::TemplateHooks(tree.clone())),
        );
    // Kn-dev spec p9/02: the assignments, after the node hooks (R6's guard after R13's).
    let builder = assignments::bind(builder);
    // Kn-dev spec p10/10: an assignment's extra nodes.
    extras::bind(builder, tree.settings.clone())
}

/// `org-tree.reach-array-max` (kn-dev spec p9/03 R20, spike 00 A2): the most nodes a reach is
/// sent as an array; above it, the closure subquery.
pub const REACH_ARRAY_MAX_KEY: &str = "org-tree.reach-array-max";
/// `org-tree.reach-array-max`'s seeded default (K).
pub const REACH_ARRAY_MAX_DEFAULT: u64 = 2048;

/// A binding's reach (kn-dev spec p9/03 R20; p10/10 R12: plus its assignment's live extra
/// nodes), read in its own transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reach {
    /// The root: every node, no condition.
    All,
    /// At most K nodes: the bound node's subtree, with `up` its ancestors too.
    Nodes(Vec<uuid::Uuid>),
    /// More than K: the subquery of the bound node, with `assignment` (kn-dev spec p10/10 R15)
    /// the bound assignment whose live extra nodes' subtrees join it.
    Subtree {
        /// The bound node.
        node: uuid::Uuid,
        /// `down-and-up`.
        up: bool,
        /// The bound assignment, when it has live extra nodes.
        assignment: Option<uuid::Uuid>,
    },
}

/// The reach of `tx`'s binding (kn-dev spec p9/03 R20): `All` at the root, else the subtree's
/// ids (and with `up` the ancestors', at most `quota.max-tree-depth` of them), read with
/// `LIMIT max + 1`, or `Subtree` past `max`.
pub async fn reach(tx: &mut kn_db::TenantTx<'_>, up: bool, max: u64) -> Result<Reach, kn_db::DbError> {
    if tx.is_root() {
        return Ok(Reach::All);
    }
    let tenant = tx.tenant().as_uuid();
    let node = tx.node();
    let limit = i64::try_from(max.saturating_add(1)).unwrap_or(i64::MAX);
    let mut ids: Vec<uuid::Uuid> = sqlx::query_scalar(
        "SELECT c.descendant_id FROM public.org_node_closure c \
         WHERE c.tenant_id = $1 AND c.ancestor_id = $2 ORDER BY c.descendant_id LIMIT $3",
    )
    .bind(tenant)
    .bind(node)
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    if up {
        let ancestors: Vec<uuid::Uuid> = sqlx::query_scalar(
            "SELECT c.ancestor_id FROM public.org_node_closure c \
             WHERE c.tenant_id = $1 AND c.descendant_id = $2 AND c.ancestor_id <> $2",
        )
        .bind(tenant)
        .bind(node)
        .fetch_all(tx.conn())
        .await?;
        ids.extend(ancestors);
    }
    // Kn-dev spec p10/10 R12: the subtrees of the bound assignment's live extra nodes. The
    // `up` reads stay the bound node's own.
    let assignment = tx.assignment();
    if let Some(assignment) = assignment {
        let select = kn_db::policy::extras_subquery("$1", "$2", false);
        let extras: Vec<uuid::Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "{select} ORDER BY c.descendant_id LIMIT $3"
        )))
        .bind(tenant)
        .bind(assignment)
        .bind(limit)
        .fetch_all(tx.conn())
        .await?;
        if !extras.is_empty() {
            ids.extend(extras);
            return Ok(classify_with(ids, node, up, max, Some(assignment)));
        }
    }
    Ok(classify(ids, node, up, max))
}

/// The closure rows between events' nodes and their realtime targets' nodes (kn-dev spec p9/05
/// R19): `(ancestor, descendant)` pairs, read in one statement per delivery batch and tenant.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReachPairs(std::collections::HashSet<(uuid::Uuid, uuid::Uuid)>);

impl ReachPairs {
    /// The pairs read.
    pub fn new(pairs: impl IntoIterator<Item = (uuid::Uuid, uuid::Uuid)>) -> Self {
        Self(pairs.into_iter().collect())
    }

    /// Adds the pairs another probe read (a binding the batch's probe did not cover).
    pub fn extend(&mut self, other: Self) {
        self.0.extend(other.0);
    }

    /// Whether a binding at `target` reaches a row at `node`: `node` in `target`'s subtree (the
    /// closure holds `(n, n)`, so its own node too), or with `up` one of its ancestors.
    pub fn reaches(&self, target: uuid::Uuid, node: uuid::Uuid, up: bool) -> bool {
        self.0.contains(&(target, node)) || (up && self.0.contains(&(node, target)))
    }
}

/// Kn-dev spec p9/05 R19's probe: one statement reads the closure rows between `targets` (the
/// distinct nodes the non-root targets of an event, or of a delivery batch's events, are bound
/// to) and `events` (those events' images' nodes), both ways, by primary-key and
/// descendant-index probes. At most `2 × targets × events` rows. Whether a pair is read does not
/// depend on the others, so one statement answers a batch as each event's own would. It reads
/// the closure as it is in `tx`'s snapshot, never a held reach (p9/03 C19).
///
/// # Errors
/// The statement's error (a timeout included): the caller delivers nothing for the event.
pub async fn reach_pairs(
    tx: &mut kn_db::TenantTx<'_>,
    targets: &[uuid::Uuid],
    events: &[uuid::Uuid],
) -> Result<ReachPairs, kn_db::DbError> {
    if targets.is_empty() || events.is_empty() {
        return Ok(ReachPairs::default());
    }
    let tenant = tx.tenant().as_uuid();
    let rows: Vec<(uuid::Uuid, uuid::Uuid)> = sqlx::query_as(
        "SELECT c.ancestor_id, c.descendant_id FROM public.org_node_closure c \
         WHERE c.tenant_id = $1 AND ((c.ancestor_id = ANY($2) AND c.descendant_id = ANY($3)) \
         OR (c.ancestor_id = ANY($3) AND c.descendant_id = ANY($2)))",
    )
    .bind(tenant)
    .bind(targets)
    .bind(events)
    .fetch_all(tx.conn())
    .await?;
    Ok(ReachPairs::new(rows))
}

/// The reach `ids` (the subtree read with `LIMIT max + 1`, with `up` the ancestors too) make
/// for a binding at `node` (kn-dev spec p9/03 R20): the sorted ids while at most `max`, past it
/// the closure subquery of `node`.
pub fn classify(ids: Vec<uuid::Uuid>, node: uuid::Uuid, up: bool, max: u64) -> Reach {
    classify_with(ids, node, up, max, None)
}

/// [`classify`] for a binding whose assignment (`assignment`) has live extra nodes, whose subtrees
/// `ids` holds too (kn-dev spec p10/10 R15): the union of at most `max` nodes, or the subquery of
/// the bound node with the extras' branch.
pub fn classify_with(
    mut ids: Vec<uuid::Uuid>,
    node: uuid::Uuid,
    up: bool,
    max: u64,
    assignment: Option<uuid::Uuid>,
) -> Reach {
    ids.sort_unstable();
    ids.dedup();
    if u64::try_from(ids.len()).unwrap_or(u64::MAX) > max {
        return Reach::Subtree { node, up, assignment };
    }
    Reach::Nodes(ids)
}
