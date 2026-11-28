//! What an apply shares with its pipeline writes (spec p2/31 R30, R33, R34). The coordinator
//! builds one [`ApplyContext`] from the plan it recomputed under its locks and rides it on a
//! [`Pipeline`](crate::pipeline::Pipeline) clone (`with_apply`), so the fresh `Request`s of G3
//! and grant cleanup inherit it. It is never read from a request body.
//!
//! - **Identity**: every history row of the apply carries `id` and `change_source = 'APPLY'`.
//! - **Key map**: `(type, key)` to row id, updated per step, so a guard reads it instead of a
//!   whole-tenant load per write and the work stays linear in steps.
//! - **Cascades**: each delete root's members, dependants first, as the plan listed them. The
//!   plan judged G2 and G5 against the desired graph (R19), so under apply G3 only replays them.
//! - **Definitions**: the setting definitions frozen under the catalog guard. A hook of an apply
//!   reads them, never the live registry (R30), so a definition change cannot reach an apply.
//! - **Public DDL**: the DDL of shared `public` targets the plan decided to run last (step 7).
//!   The effects queue it here and the coordinator runs it just before commit.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

use kn_db::{DdlOp, ReferenceTarget};
use uuid::Uuid;

use crate::config::PlatformRows;
use crate::graph::NodeId;

/// The setting definitions an apply froze under the catalog guard (spec p2/31 R30): the map
/// behind `ValueValidator`, the `setting-access` hook and the platform rows of config references.
pub trait FrozenDefinitions: PlatformRows + std::fmt::Debug {
    /// The frozen registry: definitions, tiers and platform values as they were at admission.
    fn registry(&self) -> Arc<kn_settings::Registry>;
}

/// The DDL of shared `public` targets a plan moved to step 7.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublicDdl {
    /// User tables whose `DropTable` runs last.
    pub tables: BTreeSet<String>,
    /// `(table, column)` pairs whose `DropColumn` runs last.
    pub columns: BTreeSet<(String, String)>,
}

impl PublicDdl {
    /// Whether `op` runs at step 7: any key to a shared `public` table, and the drops the plan
    /// named (a drop names no target, so only the plan can tell).
    pub fn holds(&self, op: &DdlOp) -> bool {
        match op {
            DdlOp::AddReference {
                target: ReferenceTarget::PublicTable(_),
                ..
            } => true,
            DdlOp::DropTable { table } => self.tables.contains(table),
            DdlOp::DropColumn { table, column } => self.columns.contains(&(table.clone(), column.clone())),
            _ => false,
        }
    }
}

#[derive(Debug, Default)]
struct Keys {
    ids: HashMap<NodeId, Uuid>,
    nodes: HashMap<(String, Uuid), NodeId>,
}

/// One apply's shared state.
#[derive(Debug)]
pub struct ApplyContext {
    id: Uuid,
    keys: Mutex<Keys>,
    cascades: BTreeMap<NodeId, Vec<NodeId>>,
    public: PublicDdl,
    queued: Mutex<Vec<DdlOp>>,
    definitions: Option<Arc<dyn FrozenDefinitions>>,
    package: Option<String>,
    direct_actions: BTreeSet<String>,
    readable_routes: BTreeMap<String, usize>,
}

impl ApplyContext {
    /// The context of apply `id`: `items` is the target's key map, `cascades` each delete root's
    /// members, dependants first, and `public` the plan's step 7.
    pub fn new(
        id: Uuid,
        items: impl IntoIterator<Item = (NodeId, Uuid)>,
        cascades: BTreeMap<NodeId, Vec<NodeId>>,
        public: PublicDdl,
    ) -> Self {
        let mut keys = Keys::default();
        for (node, row) in items {
            keys.nodes.insert((node.kind.clone(), row), node.clone());
            keys.ids.insert(node, row);
        }
        Self {
            id,
            keys: Mutex::new(keys),
            cascades,
            public,
            queued: Mutex::new(Vec::new()),
            definitions: None,
            package: None,
            direct_actions: BTreeSet::new(),
            readable_routes: BTreeMap::new(),
        }
    }

    /// The same context carrying the direct actions (tool keys, `<moduleId>.<key>`) of the module
    /// version this package apply installs (kn-dev spec p6/06 C15): the install row that records
    /// them is written after the package's rows, so a view of the package that invokes one is
    /// checked against these. Set only by the package coordinator, from the version's manifest.
    #[must_use]
    pub fn with_direct_actions(mut self, direct_actions: BTreeSet<String>) -> Self {
        self.direct_actions = direct_actions;
        self
    }

    /// The same context carrying the routes a view may read of the module version this package
    /// apply installs (kn-dev spec p4/16 G1): each `auth: required` `http` route with `GET`, by
    /// key, with the count of `*` segments of its path. The install's route rows are written after
    /// the package's rows, so a view of the package that reads one is checked against these. Set
    /// only by the package coordinator, from the version's `module-routes.json`.
    #[must_use]
    pub fn with_readable_routes(mut self, readable_routes: BTreeMap<String, usize>) -> Self {
        self.readable_routes = readable_routes;
        self
    }

    /// The readable routes of the version this apply installs; empty for any other apply.
    pub fn readable_routes(&self) -> &BTreeMap<String, usize> {
        &self.readable_routes
    }

    /// The direct actions of the version this apply installs; empty for any other apply.
    pub fn direct_actions(&self) -> &BTreeSet<String> {
        &self.direct_actions
    }

    /// The same context for the package apply of `package_key` (`module:<id>` for a module's
    /// install, kn-dev spec p4/03 C8). Set only by the package coordinator, never from a request.
    #[must_use]
    pub fn with_package(mut self, package_key: impl Into<String>) -> Self {
        self.package = Some(package_key.into());
        self
    }

    /// The package this apply writes, if it is a package apply.
    pub fn package(&self) -> Option<&str> {
        self.package.as_deref()
    }

    /// The module whose install this apply is (`module:<id>`'s `<id>`), if any: the one write that
    /// may create a name in that module's namespace (kn-dev spec p4/08 C13).
    pub fn module(&self) -> Option<&str> {
        self.package()?
            .strip_prefix(crate::flows::MODULE_OWNER_PREFIX)
            .filter(|id| !id.is_empty())
    }

    /// The same context reading `definitions`, the apply's frozen map.
    #[must_use]
    pub fn with_definitions(mut self, definitions: Arc<dyn FrozenDefinitions>) -> Self {
        self.definitions = Some(definitions);
        self
    }

    /// The frozen definitions, when the coordinator gave them.
    pub fn definitions(&self) -> Option<&dyn FrozenDefinitions> {
        self.definitions.as_deref()
    }

    /// The apply's id.
    pub fn id(&self) -> Uuid {
        self.id
    }

    fn keys(&self) -> MutexGuard<'_, Keys> {
        self.keys.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The row of `node`, if it exists now.
    pub fn id_of(&self, node: &NodeId) -> Option<Uuid> {
        self.keys().ids.get(node).copied()
    }

    /// The node of row `id` of `kind`, if it exists now.
    pub fn node_of(&self, kind: &str, id: Uuid) -> Option<NodeId> {
        self.keys().nodes.get(&(kind.to_owned(), id)).cloned()
    }

    /// `node` now exists as row `id`.
    pub fn stored(&self, node: NodeId, id: Uuid) {
        let mut keys = self.keys();
        keys.nodes.insert((node.kind.clone(), id), node.clone());
        keys.ids.insert(node, id);
    }

    /// Row `id` of `kind` is gone.
    pub fn removed(&self, kind: &str, id: Uuid) {
        let mut keys = self.keys();
        if let Some(node) = keys.nodes.remove(&(kind.to_owned(), id)) {
            keys.ids.remove(&node);
        }
    }

    /// The members still present of `root`'s cascade set, dependants first, with their rows.
    pub fn cascade_of(&self, root: &NodeId) -> Vec<(NodeId, Uuid)> {
        let keys = self.keys();
        self.cascades
            .get(root)
            .into_iter()
            .flatten()
            .filter_map(|n| keys.ids.get(n).map(|id| (n.clone(), *id)))
            .collect()
    }

    /// Splits `ops` into what runs now and queues the rest for step 7.
    pub fn defer_public(&self, ops: Vec<DdlOp>) -> Vec<DdlOp> {
        let (later, now): (Vec<DdlOp>, Vec<DdlOp>) = ops.into_iter().partition(|op| self.public.holds(op));
        self.queued
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend(later);
        now
    }

    /// The queued DDL, drops first (R16: inside step 7, drops run before adds), removing it.
    pub fn take_public(&self) -> Vec<DdlOp> {
        let mut ops = std::mem::take(&mut *self.queued.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        ops.sort_by_key(|op| !matches!(op, DdlOp::DropColumn { .. } | DdlOp::DropTable { .. }));
        ops
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn context(public: PublicDdl) -> ApplyContext {
        ApplyContext::new(Uuid::now_v7(), [], BTreeMap::new(), public)
    }

    #[test]
    fn every_public_key_and_only_the_named_drops_wait_for_step_7() {
        let public = PublicDdl {
            tables: BTreeSet::from(["orders".to_owned()]),
            columns: BTreeSet::from([("lines".to_owned(), "owner".to_owned())]),
        };
        let apply = context(public);
        let key = DdlOp::AddReference {
            table: "a".into(),
            column: "b".into(),
            target: ReferenceTarget::PublicTable("platform_user".into()),
            on_delete: kn_db::OnDelete::SetNull,
        };
        let drop_table = DdlOp::DropTable { table: "orders".into() };
        let other_table = DdlOp::DropTable { table: "other".into() };
        let drop_column = DdlOp::DropColumn {
            table: "lines".into(),
            column: "owner".into(),
        };
        let now = apply.defer_public(vec![
            key.clone(),
            other_table.clone(),
            drop_table.clone(),
            drop_column.clone(),
        ]);
        assert_eq!(now, vec![other_table]);
        assert_eq!(apply.take_public(), vec![drop_table, drop_column, key]);
        assert!(apply.take_public().is_empty());
    }

    #[test]
    fn a_removed_member_leaves_the_cascade() {
        let root = NodeId::new("collections", "a");
        let member = NodeId::new("fields", "a.b");
        let id = Uuid::now_v7();
        let apply = ApplyContext::new(
            Uuid::now_v7(),
            [(member.clone(), id)],
            BTreeMap::from([(root.clone(), vec![member.clone()])]),
            PublicDdl::default(),
        );
        assert_eq!(apply.cascade_of(&root), vec![(member.clone(), id)]);
        apply.removed("fields", id);
        assert!(apply.cascade_of(&root).is_empty());
        assert_eq!(apply.id_of(&member), None);
    }
}
