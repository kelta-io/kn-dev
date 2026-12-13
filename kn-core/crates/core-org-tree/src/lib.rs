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
pub mod node_events;
mod nodes;
mod root;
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
        .delete_guard(TYPES, TYPE_IN_USE_HOOK, types);
    // Kn-dev spec p9/02: the assignments, after the node hooks (R6's guard after R13's).
    assignments::bind(builder)
}
