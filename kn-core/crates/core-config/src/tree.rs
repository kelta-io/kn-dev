//! Accepting a tree (spec p2/31 R1–R6). [`receive`] is what may run before any lock: path rules
//! and the file count, no type schema. [`hydrate`] runs under the snapshot or the apply's guards,
//! so schema-from sources are read from what those guards hold still, never from a registry.
//!
//! A tree is **sealed** when it holds `config-tree.json`, and is then checked exactly as p2/20
//! requires. It is **authored** otherwise, and the engine derives the inventory from the item
//! files and the annotation plan from the target's schemas, never from the files. The seal is
//! integrity, not authority: consent rests on the plan.

use std::collections::{BTreeMap, BTreeSet};

use core_config_tree::{MANIFEST_PATH, TreeFile, digest, path, verify};
use core_metadata::config::{self, ConfigTypes, PlatformRows, Snapshot};
use core_metadata::graph::NodeId;
use core_metadata::natural_key::natural_key;
use core_metadata::schema::{Annotation, Found};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::plan::PlanError;

const ENV_MARKER: &str = "$knEnv";
const FILE_MARKER: &str = "$knFile";
const ENVIRONMENTS: &str = "environments/";
const SIDECARS: &str = "sidecars/";

/// `full` or `merge` (R2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// The tree is the tenant's whole configuration: what it lacks is deleted or reset.
    Full,
    /// The tree updates what it names and leaves the rest.
    Merge,
}

impl Mode {
    /// The wire value.
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Full => "full",
            Mode::Merge => "merge",
        }
    }
}

/// A file set that passed the checks that need no data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Received {
    /// The files, in path-byte order, each with its index in the request.
    files: Vec<(usize, TreeFile)>,
    /// p2/20's framing over the files sent.
    pub digest: String,
}

impl Received {
    /// Whether the tree holds a manifest.
    pub fn sealed(&self) -> bool {
        self.files.iter().any(|(_, f)| f.path == MANIFEST_PATH)
    }

    /// How many files it holds.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// The paths sent.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.iter().map(|(_, f)| f.path.as_str())
    }

    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// R45: a tree over a bound is refused before anything reads it, and a tree over an export
    /// bound could not be exported back.
    ///
    /// # Errors
    /// [`PlanError::Limit`], naming the bound.
    pub fn check(&self, limits: &TreeLimits) -> Result<(), PlanError> {
        if self.files.len() > limits.apply_files {
            return Err(PlanError::Limit("config.apply.max-files"));
        }
        if self.files.len() > limits.export_files {
            return Err(PlanError::Limit("export.max-files"));
        }
        let bytes = self.files.iter().try_fold(0_usize, |total, (_, file)| {
            total
                .checked_add(file.path.len())?
                .checked_add(file.content.len())
                .filter(|sum| *sum <= limits.export_content_bytes)
        });
        bytes.map_or(Err(PlanError::Limit("export.max-content-bytes")), |_| Ok(()))
    }
}

/// The bounds a received tree passes (R45).
#[derive(Clone, Copy, Debug)]
pub struct TreeLimits {
    /// `config.apply.max-files`.
    pub apply_files: usize,
    /// `export.max-files`.
    pub export_files: usize,
    /// `export.max-content-bytes`.
    pub export_content_bytes: usize,
}

/// A tree, hydrated: every item's logical form, by `(type, key)`.
#[derive(Clone, Debug, PartialEq)]
pub struct Desired {
    /// The items.
    pub items: BTreeMap<NodeId, Map<String, Value>>,
    /// The effective mode.
    pub mode: Mode,
    /// The overlay used.
    pub environment: String,
    /// The tree's digest.
    pub tree_digest: String,
    /// What a sealed tree says it needs and does not hold.
    pub external: Vec<NodeId>,
    /// A `merge` request's explicit deletes (kn-dev spec p5/20 C3): in-tree tenant items the
    /// items form names, each checked by [`items::deletes`]. Empty for every file tree.
    pub deletes: BTreeSet<NodeId>,
}

fn file_problem(index: usize, detail: impl Into<String>) -> (usize, String) {
    (index, detail.into())
}

/// Path rules, sort, collisions and the digest (R3). Only the file representation is read.
///
/// # Errors
/// [`PlanError::TreeInvalid`], every problem on its file.
pub fn receive(files: Vec<TreeFile>) -> Result<Received, PlanError> {
    let mut problems = Vec::new();
    let mut indexed: Vec<(usize, TreeFile)> = files.into_iter().enumerate().collect();
    indexed.sort_by(|a, b| a.1.path.as_bytes().cmp(b.1.path.as_bytes()));
    let mut folded: BTreeMap<String, usize> = BTreeMap::new();
    let mut directories = BTreeSet::new();
    for (index, file) in &indexed {
        if let Err(error) = path::check_relative(&file.path) {
            problems.push(file_problem(*index, error.to_string()));
            continue;
        }
        if folded.insert(file.path.to_ascii_lowercase(), *index).is_some() {
            problems.push(file_problem(*index, "two paths collide after case folding"));
        }
        let mut at = file.path.as_str();
        while let Some((parent, _)) = at.rsplit_once('/') {
            directories.insert(parent.to_ascii_lowercase());
            at = parent;
        }
    }
    for (path, index) in &folded {
        if directories.contains(path) {
            problems.push(file_problem(*index, "a file path is also a directory"));
        }
    }
    if !problems.is_empty() {
        return Err(PlanError::TreeInvalid(problems));
    }
    let digest = digest::file_set(indexed.iter().map(|(_, f)| (f.path.as_str(), f.content.as_bytes())))
        .map_err(|e| PlanError::TreeInvalid(vec![file_problem(0, e.to_string())]))?;
    Ok(Received { files: indexed, digest })
}

/// The mode a sealed selection derives (R2): no roots and no excluded types is `full`.
fn sealed_mode(selection: &core_config_tree::Selection) -> Mode {
    if selection.roots.is_none() && selection.exclude_types.is_empty() {
        Mode::Full
    } else {
        Mode::Merge
    }
}

/// Hydrates `received` for `environment` (R1, R4, R5, R6), validates each item against its type
/// schema and checks a sealed tree's plan against the target's. `snapshot` and `platform` are the
/// guarded reads schema-from sources come from.
///
/// # Errors
/// Each refusal of R1 to R6.
pub fn hydrate(
    received: &Received,
    environment: &str,
    mode: Option<Mode>,
    types: &ConfigTypes,
    platform: &dyn PlatformRows,
    snapshot: &Snapshot,
) -> Result<Desired, PlanError> {
    if received.sealed() {
        sealed(received, environment, mode, types, platform, snapshot)
    } else {
        authored(received, environment, mode, types, platform, snapshot)
    }
}

/// The walk of `content`: an `x-kn-schema-from` source is a tree item, then a target item, then
/// a platform row.
pub(crate) fn walk(
    types: &ConfigTypes,
    platform: &dyn PlatformRows,
    snapshot: &Snapshot,
    tree: &BTreeMap<NodeId, Map<String, Value>>,
    kind: &str,
    content: &Map<String, Value>,
) -> Vec<Found> {
    let item = |target: &str, value: &str, by_id: bool| -> Option<Value> {
        let key = if by_id {
            snapshot.key_of(target, value).unwrap_or(value).to_owned()
        } else {
            value.to_owned()
        };
        let node = NodeId::new(target, &key);
        tree.get(&node)
            .cloned()
            .or_else(|| snapshot.items.get(&node).map(|i| i.content.clone()))
            .map(Value::Object)
    };
    let source = config::source(platform, &item);
    config::walk(types, kind, content, &source)
}

fn sealed(
    received: &Received,
    environment: &str,
    mode: Option<Mode>,
    types: &ConfigTypes,
    platform: &dyn PlatformRows,
    snapshot: &Snapshot,
) -> Result<Desired, PlanError> {
    let files: Vec<TreeFile> = received.files.iter().map(|(_, f)| f.clone()).collect();
    let invalid = |detail: String| PlanError::TreeInvalid(vec![file_problem(0, detail)]);
    let verified = verify(&files, &received.digest).map_err(|e| invalid(e.to_string()))?;
    let manifest = &verified.manifest;
    if manifest.selection.environment != environment {
        return Err(PlanError::Payload(
            "A sealed tree holds only its own environment's overlay".into(),
        ));
    }
    let derived = sealed_mode(&manifest.selection);
    if mode.is_some_and(|m| m != derived) {
        return Err(PlanError::Payload(
            "The mode disagrees with the tree's selection".into(),
        ));
    }
    for (kind, schema) in &manifest.types {
        match types.get(kind) {
            Some(t) if t.schema_hash == schema.schema_hash => {}
            Some(_) => return Err(invalid(format!("the schema of {kind} differs from the target's"))),
            None => return Err(invalid(format!("'{kind}' is not a config type"))),
        }
    }
    let mut items = BTreeMap::new();
    for item in verified.items {
        let Value::Object(content) = item.content else {
            return Err(invalid(format!("{}/{} is not an object", item.kind, item.key)));
        };
        items.insert(NodeId::new(&item.kind, &item.key), content);
    }
    for (node, content) in &items {
        let found = walk(types, platform, snapshot, &items, &node.kind, content);
        let mut expected: BTreeSet<(&str, core_config_tree::AnnotationKind)> = BTreeSet::new();
        for f in &found {
            match &f.annotation {
                Annotation::Env => {
                    expected.insert((&f.path, core_config_tree::AnnotationKind::Env));
                }
                Annotation::Sidecar(_) => {
                    expected.insert((&f.path, core_config_tree::AnnotationKind::Sidecar));
                }
                _ => {}
            }
        }
        let listed: BTreeSet<(&str, core_config_tree::AnnotationKind)> = manifest
            .annotations
            .iter()
            .filter(|a| a.kind == node.kind && a.key == node.key)
            .map(|a| (a.pointer.as_str(), a.annotation))
            .collect();
        if expected != listed {
            return Err(invalid(format!(
                "the annotation plan of {node} differs from the target's schema"
            )));
        }
    }
    check_items(&items, types, platform, snapshot, &mut |node| {
        manifest
            .items
            .iter()
            .find(|item| item.kind == node.kind && item.key == node.key)
            .map_or(0, |item| file_index(received, &item.file))
    })?;
    Ok(Desired {
        items,
        mode: derived,
        environment: environment.to_owned(),
        tree_digest: received.digest.clone(),
        external: manifest
            .external_requirements
            .iter()
            .map(|r| NodeId::new(&r.kind, &r.key))
            .collect(),
        deletes: BTreeSet::new(),
    })
}

fn file_index(received: &Received, path: &str) -> usize {
    received
        .files
        .iter()
        .find(|(_, f)| f.path == path)
        .map_or(0, |(index, _)| *index)
}

/// `{"<marker>": "<value>"}` exactly: the value.
fn marker<'v>(value: &'v Value, name: &str) -> Option<&'v str> {
    let object = value.as_object().filter(|m| m.len() == 1)?;
    object.get(name)?.as_str()
}

type OverlayEntries = BTreeMap<(String, String, String), Value>;

fn overlay_of(file: &TreeFile, index: usize) -> Result<OverlayEntries, PlanError> {
    let refused = |detail: &str| PlanError::TreeInvalid(vec![file_problem(index, detail)]);
    let document: Value = serde_json::from_str(&file.content).map_err(|_| refused("an overlay does not parse"))?;
    let entries = document
        .as_object()
        .filter(|d| d.len() == 1)
        .and_then(|d| d.get("entries"))
        .and_then(Value::as_array)
        .ok_or_else(|| refused("an overlay is not closed"))?;
    let mut found = BTreeMap::new();
    for entry in entries {
        let closed = entry.as_object().filter(|e| e.len() == 4);
        let text = |name: &str| closed.and_then(|e| e.get(name)).and_then(Value::as_str);
        let (Some(kind), Some(key), Some(pointer), Some(value)) = (
            text("type"),
            text("key"),
            text("pointer"),
            closed.and_then(|e| e.get("value")),
        ) else {
            return Err(refused("an overlay entry is not closed"));
        };
        let tuple = (kind.to_owned(), key.to_owned(), pointer.to_owned());
        if found.insert(tuple, value.clone()).is_some() {
            return Err(refused("an overlay entry is duplicated"));
        }
    }
    Ok(found)
}

fn authored(
    received: &Received,
    environment: &str,
    mode: Option<Mode>,
    types: &ConfigTypes,
    platform: &dyn PlatformRows,
    snapshot: &Snapshot,
) -> Result<Desired, PlanError> {
    let Some(mode) = mode else {
        return Err(PlanError::Payload("An authored tree must name its mode".into()));
    };
    let overlay_path =
        path::environment(environment).map_err(|_| PlanError::Payload("The environment is not a label".into()))?;
    let mut problems = Vec::new();
    let mut items: BTreeMap<NodeId, Map<String, Value>> = BTreeMap::new();
    let mut indexes: BTreeMap<NodeId, usize> = BTreeMap::new();
    let mut sidecars: BTreeMap<&str, (usize, &str)> = BTreeMap::new();
    let mut overlay = OverlayEntries::new();
    for (index, file) in &received.files {
        if file.path == overlay_path {
            overlay = overlay_of(file, *index)?;
        } else if file.path.starts_with(ENVIRONMENTS) {
            // Another environment's overlay: R4 uses one, and the CLI sends only that one.
            continue;
        } else if file.path.starts_with(SIDECARS) {
            if path::sidecar_extension(&file.path).is_none() {
                problems.push(file_problem(*index, "a sidecar path is not canonical"));
            }
            sidecars.insert(&file.path, (*index, &file.content));
        } else {
            match path::parse_item(&file.path) {
                Err(error) => problems.push(file_problem(*index, error.to_string())),
                Ok((kind, key)) if types.get(&kind).is_none() => {
                    problems.push(file_problem(*index, format!("'{kind}' is not a config type")));
                    let _ = key;
                }
                Ok((kind, key)) => match serde_json::from_str::<Value>(&file.content) {
                    Ok(Value::Object(content)) => {
                        let node = NodeId::new(&kind, &key);
                        if indexes.insert(node.clone(), *index).is_some() {
                            problems.push(file_problem(*index, "an item key is duplicated"));
                        }
                        items.insert(node, content);
                    }
                    _ => problems.push(file_problem(*index, "an item file is not a JSON object")),
                },
            }
        }
    }
    if !problems.is_empty() {
        return Err(PlanError::TreeInvalid(problems));
    }
    if mode == Mode::Full && items.is_empty() {
        return Err(PlanError::TreeEmpty);
    }
    let nodes: Vec<NodeId> = items.keys().cloned().collect();
    // Environment positions first: a value a placeholder restores is never read for one again.
    for node in &nodes {
        let content = items.get(node).cloned().unwrap_or_default();
        let found = walk(types, platform, snapshot, &items, &node.kind, &content);
        for f in found.iter().filter(|f| f.annotation == Annotation::Env) {
            let slot = content
                .get(attribute_of(&f.path))
                .map(|_| pointer_value(&content, &f.path));
            match slot.flatten().and_then(|v| marker(v, ENV_MARKER)) {
                Some(pointer) if pointer == f.path => {
                    let tuple = (node.kind.clone(), node.key.clone(), f.path.clone());
                    let Some(value) = overlay.remove(&tuple) else {
                        return Err(PlanError::OverlayMismatch {
                            node: node.clone(),
                            pointer: f.path.clone(),
                        });
                    };
                    if let Some(item) = items.get_mut(node) {
                        replace_at(item, &f.path, value);
                    }
                }
                Some(_) => {
                    return Err(PlanError::OverlayMismatch {
                        node: node.clone(),
                        pointer: f.path.clone(),
                    });
                }
                None => {
                    return Err(PlanError::EnvValueInBase {
                        node: node.clone(),
                        pointer: f.path.clone(),
                    });
                }
            }
        }
    }
    if let Some((kind, key, pointer)) = overlay.keys().next() {
        return Err(PlanError::OverlayMismatch {
            node: NodeId::new(kind, key),
            pointer: pointer.clone(),
        });
    }
    let mut used = BTreeSet::new();
    for node in &nodes {
        let content = items.get(node).cloned().unwrap_or_default();
        let found = walk(types, platform, snapshot, &items, &node.kind, &content);
        for f in &found {
            let Annotation::Sidecar(extension) = &f.annotation else {
                continue;
            };
            let Some(file) = pointer_value(&content, &f.path).and_then(|v| marker(v, FILE_MARKER)) else {
                continue;
            };
            let index = indexes.get(node).copied().unwrap_or(0);
            let derived = path::sidecar(&node.kind, &node.key, &f.path, extension)
                .map_err(|e| PlanError::TreeInvalid(vec![file_problem(index, e.to_string())]))?;
            if derived != file {
                return Err(PlanError::TreeInvalid(vec![file_problem(
                    index,
                    "a sidecar placeholder does not name its derived path",
                )]));
            }
            let Some((_, text)) = sidecars.get(file) else {
                return Err(PlanError::TreeInvalid(vec![file_problem(
                    index,
                    "a sidecar file is missing",
                )]));
            };
            used.insert(file.to_owned());
            if let Some(item) = items.get_mut(node) {
                replace_at(item, &f.path, Value::String((*text).to_owned()));
            }
        }
    }
    let unused: Vec<(usize, String)> = sidecars
        .iter()
        .filter(|(path, _)| !used.contains(**path))
        .map(|(_, (index, _))| file_problem(*index, "a sidecar file is referenced by nothing"))
        .collect();
    if !unused.is_empty() {
        return Err(PlanError::TreeInvalid(unused));
    }
    check_items(&items, types, platform, snapshot, &mut |node| {
        indexes.get(node).copied().unwrap_or(0)
    })?;
    Ok(Desired {
        items,
        mode,
        environment: environment.to_owned(),
        tree_digest: received.digest.clone(),
        external: Vec::new(),
        deletes: BTreeSet::new(),
    })
}

fn attribute_of(pointer: &str) -> &str {
    pointer.trim_start_matches('/').split('/').next().unwrap_or_default()
}

pub(crate) fn pointer_value<'v>(content: &'v Map<String, Value>, pointer: &str) -> Option<&'v Value> {
    let (head, rest) = match pointer.trim_start_matches('/').split_once('/') {
        Some((head, rest)) => (head, format!("/{rest}")),
        None => (pointer.trim_start_matches('/'), String::new()),
    };
    let top = content.get(&unescape(head))?;
    if rest.is_empty() { Some(top) } else { top.pointer(&rest) }
}

fn unescape(token: &str) -> String {
    token.replace("~1", "/").replace("~0", "~")
}

fn replace_at(content: &mut Map<String, Value>, pointer: &str, value: Value) {
    let (head, rest) = match pointer.trim_start_matches('/').split_once('/') {
        Some((head, rest)) => (head, format!("/{rest}")),
        None => (pointer.trim_start_matches('/'), String::new()),
    };
    let head = unescape(head);
    if rest.is_empty() {
        content.insert(head, value);
    } else if let Some(slot) = content.get_mut(&head).and_then(|top| top.pointer_mut(&rest)) {
        *slot = value;
    }
}

/// R5 and R6 of every hydrated item: its schema, then its key.
fn check_items(
    items: &BTreeMap<NodeId, Map<String, Value>>,
    types: &ConfigTypes,
    platform: &dyn PlatformRows,
    snapshot: &Snapshot,
    index: &mut dyn FnMut(&NodeId) -> usize,
) -> Result<(), PlanError> {
    let mut problems = Vec::new();
    for (node, content) in items {
        let Some(collection) = types.collection(&node.kind) else {
            problems.push(file_problem(
                index(node),
                format!("'{}' is not a config type", node.kind),
            ));
            continue;
        };
        let key = natural_key(collection, content, &mut |_, value| value.as_str().map(str::to_owned));
        if key.as_deref() != Some(node.key.as_str()) {
            problems.push(file_problem(
                index(node),
                "the path's key is not the item's natural key",
            ));
            continue;
        }
        let found = walk(types, platform, snapshot, items, &node.kind, content);
        drop(found);
        if !config::valid_item(types, &node.kind, content) {
            problems.push(file_problem(
                index(node),
                format!("{node} does not match the type's schema"),
            ));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(PlanError::TreeInvalid(problems))
    }
}

pub mod items;
#[cfg(test)]
mod tests;
