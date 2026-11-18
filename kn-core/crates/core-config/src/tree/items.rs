//! The items form of a plan or apply request (kn-dev spec p5/20 C1–C3): item forms named by their
//! type, and natural keys to delete, in place of a tree's files.
//!
//! [`derive`] places each item where spec p2/20's codec puts it and turns a literal value at an
//! `x-kn-env` position into a placeholder and an entry of the request environment's overlay, so the
//! result is an authored `merge` tree that [`super::hydrate`] reads like any other. [`deletes`]
//! checks the named deletes against the snapshot. Problems carry pointers into the request
//! (`/data/attributes/items/<n>…`, `/data/attributes/deletes/<n>`), since the client sent no file.

use std::collections::{BTreeMap, BTreeSet};

use core_config_tree::{TreeFile, path};
use core_metadata::config::{self, ConfigTypes, PlatformRows, Snapshot};
use core_metadata::graph::NodeId;
use core_metadata::natural_key::natural_key;
use core_metadata::schema::Annotation;
use core_model::canonical::to_canonical_pretty;
use serde_json::{Map, Value, json};

use super::{ENV_MARKER, FILE_MARKER, Received, pointer_value, receive, replace_at, walk};
use crate::plan::{PlanError, is_audit_row};

const TREE_INVALID: &str = "TREE_INVALID";
const NOT_WRITABLE: &str = "ITEM_NOT_WRITABLE";

/// One member of `items`: `{configType, content}`.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemEntry {
    /// The config type the client names.
    pub config_type: String,
    /// The item form, as sent: checked to be an object here.
    pub content: Value,
}

/// One member of `deletes`: kn-protocol's `ItemReference`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeleteEntry {
    /// The config type.
    pub kind: String,
    /// The natural key.
    pub key: String,
}

/// The tree an items request stands for: its files, received, in item order (file `n` is item
/// `n`; the overlay, when there is one, is last).
#[derive(Clone, Debug)]
pub struct Derived {
    /// The authored tree.
    pub received: Received,
    /// How many item entries the request held.
    pub items: usize,
}

fn item_pointer(index: usize) -> String {
    format!("/data/attributes/items/{index}")
}

fn delete_pointer(index: usize) -> String {
    format!("/data/attributes/deletes/{index}")
}

fn refused(code: &'static str, problems: Vec<(String, String)>) -> PlanError {
    PlanError::Items { code, problems }
}

/// Whether `value` is a `$knEnv` or `$knFile` placeholder object.
fn is_placeholder(value: &Value) -> bool {
    value.as_object().is_some_and(|object| {
        object.len() == 1 && (object.contains_key(ENV_MARKER) || object.contains_key(FILE_MARKER))
    })
}

/// C2: the authored `merge` tree of `entries` for `environment`.
///
/// # Errors
/// [`PlanError::Items`] (`TREE_INVALID`): an unknown type, a content that is not an object or has
/// no natural key, two entries with one key (at the second), a placeholder at an annotated
/// position. [`PlanError::Payload`] for an environment that is not a label.
pub fn derive(
    entries: &[ItemEntry],
    environment: &str,
    types: &ConfigTypes,
    platform: &dyn PlatformRows,
    snapshot: &Snapshot,
) -> Result<Derived, PlanError> {
    let overlay_path =
        path::environment(environment).map_err(|_| PlanError::Payload("The environment is not a label".into()))?;
    let mut problems = Vec::new();
    let mut items: BTreeMap<NodeId, Map<String, Value>> = BTreeMap::new();
    let mut order: Vec<NodeId> = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let Some(collection) = types.collection(&entry.config_type) else {
            problems.push((
                format!("{}/configType", item_pointer(index)),
                format!("'{}' is not a config type", entry.config_type),
            ));
            continue;
        };
        let Value::Object(content) = &entry.content else {
            problems.push((
                format!("{}/content", item_pointer(index)),
                "the content is not an object".into(),
            ));
            continue;
        };
        let Some(key) = natural_key(collection, content, &mut |_, value| value.as_str().map(str::to_owned)) else {
            problems.push((
                format!("{}/content", item_pointer(index)),
                "the content has no natural key".into(),
            ));
            continue;
        };
        let node = NodeId::new(&entry.config_type, &key);
        if items.contains_key(&node) {
            problems.push((item_pointer(index), format!("{node} is named twice")));
            continue;
        }
        items.insert(node.clone(), content.clone());
        order.push(node);
    }
    if !problems.is_empty() {
        return Err(refused(TREE_INVALID, problems));
    }
    // Environment positions take a placeholder and an overlay entry; no annotated position may
    // hold a placeholder, since the items form has no sidecar or overlay file.
    let mut overlay: Vec<Value> = Vec::new();
    let mut bases: Vec<Map<String, Value>> = Vec::with_capacity(order.len());
    for (index, node) in order.iter().enumerate() {
        let content = items.get(node).cloned().unwrap_or_default();
        let mut base = content.clone();
        for found in walk(types, platform, snapshot, &items, &node.kind, &content) {
            let annotated = matches!(found.annotation, Annotation::Env | Annotation::Sidecar(_));
            let Some(value) = pointer_value(&content, &found.path).filter(|_| annotated) else {
                continue;
            };
            if is_placeholder(value) {
                problems.push((
                    format!("{}/content{}", item_pointer(index), found.path),
                    "the items form holds no placeholder".into(),
                ));
                continue;
            }
            if found.annotation == Annotation::Env {
                overlay.push(json!({"type": node.kind, "key": node.key, "pointer": found.path, "value": value}));
                replace_at(&mut base, &found.path, json!({ ENV_MARKER: found.path }));
            }
        }
        bases.push(base);
    }
    if !problems.is_empty() {
        return Err(refused(TREE_INVALID, problems));
    }
    let mut files = Vec::with_capacity(order.len() + 1);
    for (index, (node, base)) in order.iter().zip(bases).enumerate() {
        let file = path::item(&node.kind, &node.key).map_err(|e| {
            refused(
                TREE_INVALID,
                vec![(format!("{}/content", item_pointer(index)), e.to_string())],
            )
        })?;
        files.push(TreeFile {
            path: file,
            content: to_canonical_pretty(&Value::Object(base)),
        });
    }
    if !overlay.is_empty() {
        overlay.sort_by(|a, b| entry_order(a).cmp(&entry_order(b)));
        files.push(TreeFile {
            path: overlay_path,
            content: to_canonical_pretty(&json!({ "entries": overlay })),
        });
    }
    let received = receive(files).map_err(|e| relocate(e, entries.len()))?;
    Ok(Derived {
        received,
        items: entries.len(),
    })
}

fn entry_order(entry: &Value) -> (&str, &str, &str) {
    let text = |name: &str| entry.get(name).and_then(Value::as_str).unwrap_or_default();
    (text("type"), text("key"), text("pointer"))
}

/// A file tree's `TREE_INVALID` of a derived tree, moved to the item it came from: file `n` is
/// item `n`, and the overlay (past the items) is the items as a whole.
pub fn relocate(error: PlanError, items: usize) -> PlanError {
    match error {
        PlanError::TreeInvalid(problems) => refused(
            TREE_INVALID,
            problems
                .into_iter()
                .map(|(index, detail)| {
                    let pointer = if index < items {
                        format!("{}/content", item_pointer(index))
                    } else {
                        "/data/attributes/items".to_owned()
                    };
                    (pointer, detail)
                })
                .collect(),
        ),
        other => other,
    }
}

/// C3: the named deletes, each an in-tree tenant item a `full` plan omitting it would delete.
///
/// # Errors
/// [`PlanError::Items`]: `TREE_INVALID` for a delete naming no item, an item also written, a type
/// that is not a config type or a second delete of one item; then `ITEM_NOT_WRITABLE` for a
/// package row, a platform row, a personal row, a collection's audit field or a read-only type's
/// row.
pub fn deletes(
    refs: &[DeleteEntry],
    written: &BTreeMap<NodeId, Map<String, Value>>,
    types: &ConfigTypes,
    snapshot: &Snapshot,
) -> Result<BTreeSet<NodeId>, PlanError> {
    let mut invalid = Vec::new();
    let mut unwritable = Vec::new();
    let mut named = BTreeSet::new();
    for (index, entry) in refs.iter().enumerate() {
        let node = NodeId::new(&entry.kind, &entry.key);
        let Some(collection) = types.collection(&entry.kind) else {
            invalid.push((delete_pointer(index), format!("'{}' is not a config type", entry.kind)));
            continue;
        };
        if written.contains_key(&node) {
            invalid.push((delete_pointer(index), format!("{node} is also an item of the request")));
            continue;
        }
        if !named.insert(node.clone()) {
            invalid.push((delete_pointer(index), format!("{node} is named twice")));
            continue;
        }
        let Some(item) = snapshot.items.get(&node) else {
            invalid.push((delete_pointer(index), format!("{node} names no item")));
            continue;
        };
        let packaged = item.provenance != config::TENANT;
        if collection.spec.read_only || packaged || item.personal || !item.in_tree || is_audit_row(item) {
            let why = if packaged {
                format!("{node} is not the tenant's own: reset it instead")
            } else {
                format!("{node} cannot be deleted")
            };
            unwritable.push((delete_pointer(index), why));
        }
    }
    if !invalid.is_empty() {
        return Err(refused(TREE_INVALID, invalid));
    }
    if !unwritable.is_empty() {
        return Err(refused(NOT_WRITABLE, unwritable));
    }
    Ok(named)
}

/// Every item a derived tree holds, by node: what [`deletes`] checks against.
pub fn written(derived: &[ItemEntry], types: &ConfigTypes) -> BTreeMap<NodeId, Map<String, Value>> {
    derived
        .iter()
        .filter_map(|entry| {
            let collection = types.collection(&entry.config_type)?;
            let content = entry.content.as_object()?;
            let key = natural_key(collection, content, &mut |_, value| value.as_str().map(str::to_owned))?;
            Some((NodeId::new(&entry.config_type, &key), content.clone()))
        })
        .collect()
}

#[cfg(test)]
mod tests;
