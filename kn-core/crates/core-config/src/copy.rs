//! A sandbox copy's principal rebinding (kn-dev spec p6/03 C11). Users never cross into a sandbox
//! (R16), so a copied value that is a user's email (`x-kn-principal-email`: `flows.runAs`,
//! `scheduled-jobs.runAs`, an approver's `user`) that names no `ACTIVE` user of the sandbox becomes
//! the owner's sandbox user's email, and the plan lists each one as `{type, key, path}`. Pure: the
//! coordinator reads the sandbox's active emails and the owner's in the copy's transaction.

use std::collections::{BTreeMap, BTreeSet};

use core_metadata::config::{ConfigTypes, PlatformRows, Snapshot};
use core_metadata::graph::NodeId;
use core_metadata::schema::{Annotation, Found};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::tree::Desired;

/// One rebound value (C11): the item and a JSON pointer into its form. No value.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Rebound {
    /// The config type.
    #[serde(rename = "type")]
    pub kind: String,
    /// The item's key.
    pub key: String,
    /// The pointer to the value.
    pub path: String,
}

/// Rebinds every marked value of `items` that names no email of `present` (compared
/// case-insensitively) to `owner`; `found` gives an item's annotations. Returns what changed,
/// sorted.
pub fn rebind_with(
    items: &mut BTreeMap<NodeId, Map<String, Value>>,
    found: impl Fn(&NodeId, &Map<String, Value>) -> Vec<Found>,
    present: &BTreeSet<String>,
    owner: &str,
) -> Vec<Rebound> {
    let mut rebound = Vec::new();
    for (node, content) in items.iter_mut() {
        let paths: Vec<String> = found(node, content)
            .into_iter()
            .filter(|f| f.annotation == Annotation::PrincipalEmail)
            .map(|f| f.path)
            .collect();
        for path in paths {
            let Some(slot) = pointer_mut(content, &path) else {
                continue;
            };
            let Some(email) = slot.as_str() else { continue };
            if present.contains(&email.to_lowercase()) || email.eq_ignore_ascii_case(owner) {
                continue;
            }
            *slot = Value::String(owner.to_owned());
            rebound.push(Rebound {
                kind: node.kind.clone(),
                key: node.key.clone(),
                path,
            });
        }
    }
    rebound.sort();
    rebound
}

/// [`rebind_with`] over a desired tree, walking each item with its type's schema.
pub fn rebind(
    desired: &mut Desired,
    types: &ConfigTypes,
    platform: &dyn PlatformRows,
    snapshot: &Snapshot,
    present: &BTreeSet<String>,
    owner: &str,
) -> Vec<Rebound> {
    let tree = desired.items.clone();
    rebind_with(
        &mut desired.items,
        |node, content| crate::tree::walk(types, platform, snapshot, &tree, &node.kind, content),
        present,
        owner,
    )
}

fn pointer_mut<'v>(content: &'v mut Map<String, Value>, pointer: &str) -> Option<&'v mut Value> {
    let trimmed = pointer.trim_start_matches('/');
    let (head, rest) = match trimmed.split_once('/') {
        Some((head, rest)) => (head, format!("/{rest}")),
        None => (trimmed, String::new()),
    };
    let top = content.get_mut(&head.replace("~1", "/").replace("~0", "~"))?;
    if rest.is_empty() {
        Some(top)
    } else {
        top.pointer_mut(&rest)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::json;

    use super::*;

    fn email_at(path: &str) -> Found {
        Found {
            path: path.to_owned(),
            annotation: Annotation::PrincipalEmail,
        }
    }

    fn items(entries: &[(&str, &str, Value)]) -> BTreeMap<NodeId, Map<String, Value>> {
        entries
            .iter()
            .map(|(kind, key, value)| (NodeId::new(kind, key), value.as_object().unwrap().clone()))
            .collect()
    }

    /// Only a marked value is rebound; an unmarked email-looking value stays.
    #[test]
    fn rebinding_only_touches_marked_values() {
        let mut tree = items(&[(
            "flows",
            "nightly",
            json!({"runAs": "ann@example.test", "note": "ann@example.test"}),
        )]);
        let rebound = rebind_with(
            &mut tree,
            |_, _| vec![email_at("/runAs")],
            &BTreeSet::new(),
            "owner@example.test",
        );
        let flow = &tree[&NodeId::new("flows", "nightly")];
        assert_eq!(flow["runAs"], "owner@example.test");
        assert_eq!(flow["note"], "ann@example.test");
        assert_eq!(
            rebound,
            vec![Rebound {
                kind: "flows".into(),
                key: "nightly".into(),
                path: "/runAs".into()
            }]
        );
    }

    /// A value naming an active user of the sandbox, or the owner, is kept and not listed.
    #[test]
    fn a_present_user_is_not_rebound() {
        let mut tree = items(&[
            ("flows", "a", json!({"runAs": "Bea@Example.test"})),
            ("scheduled-jobs", "b", json!({"runAs": "owner@example.test"})),
        ]);
        let present = BTreeSet::from(["bea@example.test".to_owned()]);
        let rebound = rebind_with(
            &mut tree,
            |_, _| vec![email_at("/runAs")],
            &present,
            "owner@example.test",
        );
        assert!(rebound.is_empty());
        assert_eq!(tree[&NodeId::new("flows", "a")]["runAs"], "Bea@Example.test");
    }

    /// A nested approver is named by its JSON pointer; the other approvers stay.
    #[test]
    fn a_nested_approver_is_named_by_pointer() {
        let mut tree = items(&[(
            "approval-processes",
            "discounts",
            json!({"steps": [{"name": "s", "approvers": [{"submitterManager": true}, {"user": "cy@example.test"}]}]}),
        )]);
        let rebound = rebind_with(
            &mut tree,
            |_, _| vec![email_at("/steps/0/approvers/1/user")],
            &BTreeSet::new(),
            "owner@example.test",
        );
        assert_eq!(rebound[0].path, "/steps/0/approvers/1/user");
        let process = &tree[&NodeId::new("approval-processes", "discounts")];
        assert_eq!(process["steps"][0]["approvers"][1]["user"], "owner@example.test");
        assert_eq!(process["steps"][0]["approvers"][0], json!({"submitterManager": true}));
    }
}
