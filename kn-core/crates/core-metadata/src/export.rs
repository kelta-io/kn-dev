//! The reader of a configuration export (spec p2/20 and its snapshot annex): every config row of
//! the tenant, bounded and strict, then the directed selection and the inputs of the portable
//! tree. Where [`crate::config::load`] skips a row it cannot key, an export refuses: it never
//! writes a UUID where a natural key belongs and never leaves an item out.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use core_config_tree::{Closure, ItemInput, ItemRef, ResolvedSource, SidecarInput, TypeSchema};
use core_model::canonical::to_canonical_string;
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::config::{self, ConfigTypes, Item, PlatformRows, Snapshot};
use crate::error::WriteError;
use crate::graph::{Direction, Graph, NodeId};
use crate::hooks::Hooks;
use crate::schema::{self, Annotation, Found, Ref};
use crate::store::{self, Tx};

/// `export.max-items`.
pub const MAX_ITEMS: &str = "export.max-items";
/// `export.max-graph-edges`.
pub const MAX_GRAPH_EDGES: &str = "export.max-graph-edges";
/// `export.max-schema-nodes`.
pub const MAX_SCHEMA_NODES: &str = "export.max-schema-nodes";
/// `export.max-schema-depth`.
pub const MAX_SCHEMA_DEPTH: &str = "export.max-schema-depth";

/// The bounds of the read, from the frozen `export.*` values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    /// `export.max-items`.
    pub items: usize,
    /// `export.max-graph-edges`.
    pub graph_edges: usize,
    /// `export.max-schema-nodes`.
    pub schema_nodes: usize,
    /// `export.max-schema-depth`.
    pub schema_depth: usize,
}

/// Why an export stopped.
#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    /// A limit was passed: nothing is truncated.
    #[error("the export passes {0}")]
    Limit(&'static str),
    /// A key or a reference does not resolve.
    #[error("{0}")]
    Unresolved(String),
    /// An existing root that is not in the tree.
    #[error("{}/{} is not in the tenant's tree", .0.kind, .0.key)]
    NotExportable(ItemRef),
    /// An unknown root.
    #[error("{}/{} not found", .0.kind, .0.key)]
    RootNotFound(ItemRef),
    /// The read failed.
    #[error(transparent)]
    Write(#[from] WriteError),
}

/// Every config row of the tenant in one snapshot, as `tx` reads it.
///
/// # Errors
/// [`ExportError::Limit`] past a bound; [`ExportError::Unresolved`] when a row has no natural key
/// or shares one, so it could not be an item.
pub async fn load(
    tx: &mut Tx<'_, '_>,
    types: &ConfigTypes,
    hooks: &Hooks,
    platform: &dyn PlatformRows,
    bounds: Bounds,
) -> Result<Snapshot, ExportError> {
    let mut rows = BTreeMap::new();
    let mut read = 0_usize;
    for t in types.iter() {
        if let Some(collection) = types.collection(&t.name) {
            let remaining = bounds.items.saturating_sub(read);
            let found = store::list_at_most(tx, collection, remaining.saturating_add(1)).await?;
            if found.len() > remaining {
                return Err(ExportError::Limit(MAX_ITEMS));
            }
            read += found.len();
            rows.insert(t.name.clone(), found);
        }
    }
    let provenance = config::provenance_at_most(tx, bounds.items).await?;
    let provenance = provenance.ok_or(ExportError::Limit(MAX_ITEMS))?;
    let snapshot = config::build(types, hooks, platform, rows, &provenance);
    if snapshot.items.len() != read {
        return Err(ExportError::Unresolved(format!(
            "{} of {read} config rows have no unique natural key",
            read - snapshot.items.len()
        )));
    }
    if snapshot.graph.edges().len() > bounds.graph_edges {
        return Err(ExportError::Limit(MAX_GRAPH_EDGES));
    }
    Ok(snapshot)
}

/// The items of an explicit or whole selection, with `excludes` taken out last. `None` roots is
/// the whole tree, `Some(&[])` nothing; a closure walks only through the tree's items.
///
/// # Errors
/// [`ExportError::RootNotFound`] and [`ExportError::NotExportable`].
pub fn select(
    snapshot: &Snapshot,
    roots: Option<&[ItemRef]>,
    closure: Closure,
    excludes: &BTreeSet<String>,
) -> Result<BTreeSet<NodeId>, ExportError> {
    let in_tree = |node: &NodeId| snapshot.items.get(node).is_some_and(|item| item.in_tree);
    let mut selected: BTreeSet<NodeId> = match roots {
        None => snapshot.items.keys().filter(|n| in_tree(n)).cloned().collect(),
        Some(roots) => {
            let mut nodes = BTreeSet::new();
            for root in roots {
                let node = NodeId::new(&root.kind, &root.key);
                if !snapshot.items.contains_key(&node) {
                    return Err(ExportError::RootNotFound(root.clone()));
                }
                if !in_tree(&node) {
                    return Err(ExportError::NotExportable(root.clone()));
                }
                nodes.insert(node);
            }
            let tree = snapshot.graph.retain(&in_tree);
            match closure {
                Closure::Exact => nodes,
                Closure::Dependencies => reach(&tree, nodes, Direction::Dependencies),
                Closure::Dependants => reach(&tree, nodes, Direction::Dependants),
                Closure::DependantsWithDependencies => {
                    let frozen = reach(&tree, nodes, Direction::Dependants);
                    reach(&tree, frozen, Direction::Dependencies)
                }
            }
        }
    };
    selected.retain(|node| !excludes.contains(&node.kind));
    Ok(selected)
}

fn reach(graph: &Graph, from: BTreeSet<NodeId>, direction: Direction) -> BTreeSet<NodeId> {
    let mut all = from.clone();
    for node in &from {
        all.extend(graph.impact(node, direction, None).into_iter().map(|(n, _)| n));
    }
    all
}

/// What `selected` needs and does not carry: every target of a selected item's reference outside
/// the selection, platform rows included.
///
/// # Errors
/// [`ExportError::Unresolved`] on a reference whose target does not exist.
pub fn external_requirements(
    snapshot: &Snapshot,
    selected: &BTreeSet<NodeId>,
) -> Result<BTreeSet<ItemRef>, ExportError> {
    let mut external = BTreeSet::new();
    for edge in snapshot.graph.edges().iter().filter(|e| selected.contains(&e.from)) {
        if edge.missing {
            return Err(ExportError::Unresolved(format!(
                "{}/{} references {}/{}, which does not exist",
                edge.from.kind, edge.from.key, edge.to.kind, edge.to.key
            )));
        }
        if edge.platform || !selected.contains(&edge.to) {
            external.insert(ItemRef {
                kind: edge.to.kind.clone(),
                key: edge.to.key.clone(),
            });
        }
    }
    Ok(external)
}

/// One resolution of an item's walk.
struct Resolution {
    source: ResolvedSource,
    nodes: usize,
    depth: usize,
}

/// The tree's inputs: the type table and one [`ItemInput`] per selected item, with each item's
/// `x-kn-schema-from` closure resolved from this snapshot and `platform` alone.
///
/// # Errors
/// [`ExportError::Unresolved`] when a schema does not resolve, [`ExportError::Limit`] past a
/// schema bound.
pub fn inputs(
    types: &ConfigTypes,
    platform: &dyn PlatformRows,
    snapshot: &Snapshot,
    selected: &BTreeSet<NodeId>,
    bounds: Bounds,
) -> Result<(BTreeMap<String, TypeSchema>, Vec<ItemInput>), ExportError> {
    let mut table = BTreeMap::new();
    let mut items = Vec::with_capacity(selected.len());
    let mut nodes = 0_usize;
    for node in selected {
        let item = snapshot
            .items
            .get(node)
            .ok_or_else(|| ExportError::Unresolved(format!("{}/{} is not an item", node.kind, node.key)))?;
        let t = types
            .get(&node.kind)
            .ok_or_else(|| ExportError::Unresolved(format!("{} is not a config type", node.kind)))?;
        table.entry(t.name.clone()).or_insert_with(|| TypeSchema {
            schema_id: t.schema_id.clone(),
            schema_hash: t.schema_hash.clone(),
        });
        let (found, resolved) = resolved_walk(types, platform, snapshot, item)?;
        let mut sources = Vec::with_capacity(resolved.len());
        for resolution in resolved {
            nodes = nodes.saturating_add(resolution.nodes);
            if nodes > bounds.schema_nodes {
                return Err(ExportError::Limit(MAX_SCHEMA_NODES));
            }
            if resolution.depth > bounds.schema_depth {
                return Err(ExportError::Limit(MAX_SCHEMA_DEPTH));
            }
            sources.push(resolution.source);
        }
        sources.sort();
        sources.dedup();
        let mut env = Vec::new();
        let mut sidecars = Vec::new();
        for found in found {
            match found.annotation {
                Annotation::Env => env.push(found.path),
                Annotation::Sidecar(extension) => sidecars.push(SidecarInput {
                    pointer: found.path,
                    extension,
                }),
                Annotation::Ref { .. }
                | Annotation::SchemaFrom(_)
                | Annotation::SecretBinding { .. }
                | Annotation::PrincipalEmail
                | Annotation::Icon(_) => {}
            }
        }
        items.push(ItemInput {
            kind: node.kind.clone(),
            key: node.key.clone(),
            content: item.content.clone(),
            env,
            sidecars,
            type_schema_hash: t.schema_hash.clone(),
            resolved_sources: sources,
        });
    }
    Ok((table, items))
}

/// Walks `item` again, recording what each `x-kn-schema-from` resolved to. A schema that does not
/// resolve would leave its value unwalked, so its annotations unknown: that refuses.
fn resolved_walk(
    types: &ConfigTypes,
    platform: &dyn PlatformRows,
    snapshot: &Snapshot,
    item: &Item,
) -> Result<(Vec<Found>, Vec<Resolution>), ExportError> {
    let recorded: RefCell<Vec<Resolution>> = RefCell::new(Vec::new());
    let failed: RefCell<Option<String>> = RefCell::new(None);
    let source = |reference: &Ref, value: &str, pointer: &str| -> Option<Value> {
        let resolved = resolve(platform, snapshot, reference, value).and_then(|(key, row)| {
            let schema = config::schema_at(&row, pointer)?;
            Some((key, row, schema))
        });
        let Some((key, row, schema)) = resolved else {
            failed.borrow_mut().get_or_insert_with(|| {
                format!(
                    "{}/{}: no schema at {pointer} of {}/{value}",
                    item.node.kind, item.node.key, reference.target
                )
            });
            return None;
        };
        let (nodes, depth) = extent(&schema);
        recorded.borrow_mut().push(Resolution {
            source: ResolvedSource {
                kind: reference.target.clone(),
                key,
                pointer: pointer.to_owned(),
                schema_hash: schema::schema_hash(&schema),
                content_hash: hex(&Sha256::digest(to_canonical_string(&row).as_bytes())),
            },
            nodes,
            depth,
        });
        Some(schema)
    };
    let found = config::walk(types, &item.node.kind, &item.content, &source);
    match failed.into_inner() {
        Some(problem) => Err(ExportError::Unresolved(problem)),
        None => Ok((found, recorded.into_inner())),
    }
}

/// The source of `reference`'s `value`: its key and its logical form.
fn resolve(platform: &dyn PlatformRows, snapshot: &Snapshot, reference: &Ref, value: &str) -> Option<(String, Value)> {
    if reference.platform {
        return platform
            .row(&reference.target, value)
            .map(|row| (value.to_owned(), row));
    }
    let key = if reference.by_id {
        snapshot.key_of(&reference.target, value)?.to_owned()
    } else {
        value.to_owned()
    };
    let item = snapshot.items.get(&NodeId::new(&reference.target, &key))?;
    Some((key, Value::Object(item.content.clone())))
}

/// The nodes and the depth of `value`.
fn extent(value: &Value) -> (usize, usize) {
    let mut nodes = 0;
    let mut deepest = 0;
    let mut pending = vec![(value, 1_usize)];
    while let Some((value, depth)) = pending.pop() {
        nodes += 1;
        deepest = deepest.max(depth);
        match value {
            Value::Array(values) => pending.extend(values.iter().map(|v| (v, depth + 1))),
            Value::Object(values) => pending.extend(values.values().map(|v| (v, depth + 1))),
            _ => {}
        }
    }
    (nodes, deepest)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests;
