//! A scoped `full` plan (kn-dev spec p6/03 C18; amends spec p2/31 R2, R13, R24): a sandbox's copy
//! compares every in-tree item except the excluded types and setting keys, deletes and resets
//! within that, and binds the scope in the plan digest. The scope is server-set: only the
//! sandbox routes and the provision run make one, never the generic plan routes.

use std::collections::BTreeSet;

use core_metadata::config::Snapshot;
use core_metadata::graph::{Direction, NodeId};
use serde_json::{Map, Value, json};

use crate::tree::{Desired, Mode};

/// The setting-values config type.
const SETTING_VALUES: &str = "setting-values";

/// What a sandbox's copy leaves out (C10): every item of an excluded type, every
/// `setting-values` item of an excluded key, and every dependant of those.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scope {
    /// Config type names (`sandboxes.excluded-types`).
    pub excluded_types: BTreeSet<String>,
    /// Setting keys (`sandboxes.excluded-settings`).
    pub excluded_settings: BTreeSet<String>,
}

impl Scope {
    /// Whether the item `kind` with `content` is excluded itself (not through a dependency).
    pub fn matches(&self, kind: &str, content: &Map<String, Value>) -> bool {
        if self.excluded_types.contains(kind) {
            return true;
        }
        kind == SETTING_VALUES
            && content
                .get("key")
                .and_then(Value::as_str)
                .is_some_and(|key| self.excluded_settings.contains(key))
    }

    /// The items of `snapshot` the scope leaves out: those it matches and their dependants.
    pub fn excluded(&self, snapshot: &Snapshot) -> BTreeSet<NodeId> {
        let roots: Vec<&NodeId> = snapshot
            .items
            .values()
            .filter(|item| self.matches(&item.node.kind, &item.content))
            .map(|item| &item.node)
            .collect();
        let mut excluded: BTreeSet<NodeId> = roots.iter().map(|node| (*node).clone()).collect();
        for root in roots {
            excluded.extend(
                snapshot
                    .graph
                    .impact(root, Direction::Dependants, None)
                    .into_iter()
                    .map(|(node, _)| node),
            );
        }
        excluded
    }

    /// The desired tree of a sandbox's copy: `full`, without what the scope matches (the export
    /// left the excluded types out already; an excluded setting key travels and is dropped here).
    pub fn narrow(&self, desired: &mut Desired) {
        desired.mode = Mode::Full;
        desired.items.retain(|node, content| !self.matches(&node.kind, content));
    }

    /// The scope as the plan's attributes and digest carry it, sorted.
    pub fn json(&self) -> Value {
        json!({
            "excludedTypes": self.excluded_types,
            "excludedSettings": self.excluded_settings,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn scope() -> Scope {
        Scope {
            excluded_types: BTreeSet::from(["auth-methods".to_owned()]),
            excluded_settings: BTreeSet::from(["config.managed-by-git".to_owned()]),
        }
    }

    #[test]
    fn matches_types_and_setting_keys() {
        let scope = scope();
        assert!(scope.matches("auth-methods", &Map::new()));
        let setting = |key: &str| json!({"scope": "tenant", "key": key}).as_object().unwrap().clone();
        assert!(scope.matches("setting-values", &setting("config.managed-by-git")));
        assert!(!scope.matches("setting-values", &setting("ui.theme")));
        assert!(!scope.matches("flows", &setting("config.managed-by-git")));
    }

    #[test]
    fn narrow_makes_a_full_tree_without_the_matches() {
        let mut desired = Desired {
            items: [
                (NodeId::new("auth-methods", "password"), Map::new()),
                (
                    NodeId::new("setting-values", "tenant//config.managed-by-git"),
                    json!({"key": "config.managed-by-git"}).as_object().unwrap().clone(),
                ),
                (NodeId::new("flows", "a"), Map::new()),
            ]
            .into_iter()
            .collect(),
            mode: Mode::Merge,
            environment: "default".into(),
            tree_digest: String::new(),
            external: Vec::new(),
            deletes: BTreeSet::new(),
        };
        scope().narrow(&mut desired);
        assert_eq!(desired.mode, Mode::Full);
        assert_eq!(
            desired.items.keys().cloned().collect::<Vec<_>>(),
            vec![NodeId::new("flows", "a")]
        );
    }
}
