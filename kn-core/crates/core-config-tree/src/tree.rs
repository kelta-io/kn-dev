//! Building a tree (spec p2/20 → Proposed version 1 tree): the base item files, the environment
//! overlay, the sidecars and the canonical manifest.
//!
//! The order is fixed: environment subtrees leave the item first, then sidecars leave whatever
//! holds them, the base or an overlay value. Annotations come from the logical value, so a
//! placeholder can never select a schema branch.

use std::collections::{BTreeMap, BTreeSet};

use core_model::canonical::{content_hash, sha256_hex, to_canonical_pretty};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{TreeError, digest, path};

/// `config-tree.json`.
pub const MANIFEST_PATH: &str = "config-tree.json";
/// The format version.
pub const FORMAT_VERSION: u32 = 1;

/// `$knEnv`.
pub(crate) const ENV_MARKER: &str = "$knEnv";
/// `$knFile`.
pub(crate) const FILE_MARKER: &str = "$knFile";

/// A `(type, key)` reference.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemRef {
    /// The config type.
    #[serde(rename = "type")]
    pub kind: String,
    /// The natural key, whole.
    pub key: String,
}

/// How an explicit selection grows from its roots.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Closure {
    /// The roots only.
    #[default]
    Exact,
    /// The roots and everything they depend on.
    Dependencies,
    /// The roots and everything that depends on them.
    Dependants,
    /// The reverse closure, frozen, then its forward closure; never reverse again.
    DependantsWithDependencies,
}

/// The effective selection, as the manifest records it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Selection {
    /// The effective closure.
    pub closure: Closure,
    /// The overlay's label.
    pub environment: String,
    /// The excluded types, sorted.
    pub exclude_types: Vec<String>,
    /// The roots, sorted; absent for a whole tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roots: Option<Vec<ItemRef>>,
}

/// A type's static schema identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TypeSchema {
    /// The schema's `$id`.
    pub schema_id: String,
    /// Its static hash.
    pub schema_hash: String,
}

/// One entry of a resolved `x-kn-schema-from` closure.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolvedSource {
    /// The source's type.
    #[serde(rename = "type")]
    pub kind: String,
    /// The source's key.
    pub key: String,
    /// The schema's pointer in the source.
    pub pointer: String,
    /// The hash of the resolved schema.
    pub schema_hash: String,
    /// The hash of the source's canonical logical JSON.
    pub content_hash: String,
}

/// One effective annotation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Annotation {
    /// The item's type.
    #[serde(rename = "type")]
    pub kind: String,
    /// The item's key.
    pub key: String,
    /// The position, in the logical item.
    pub pointer: String,
    /// `env` or `sidecar`.
    #[serde(rename = "kind")]
    pub annotation: AnnotationKind,
    /// [`effective_schema_hash`], never the static type hash.
    pub schema_hash: String,
    /// The item's whole resolved closure.
    pub resolved_sources: Vec<ResolvedSource>,
    /// The sidecar file, for a sidecar annotation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidecar_path: Option<String>,
}

/// What an annotation moves out of the base item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnnotationKind {
    /// An environment subtree.
    Env,
    /// A long authored string.
    Sidecar,
}

/// One manifest item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestItem {
    /// The config type.
    #[serde(rename = "type")]
    pub kind: String,
    /// The natural key.
    pub key: String,
    /// The item file.
    pub file: String,
}

/// One data file of the manifest's inventory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileRecord {
    /// The path.
    pub path: String,
    /// The UTF-8 byte count.
    pub bytes: u64,
    /// The lower-case hex SHA-256 of the bytes.
    pub sha256: String,
}

/// `config-tree.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    /// [`FORMAT_VERSION`].
    pub format_version: u32,
    /// The effective selection.
    pub selection: Selection,
    /// The selected items' types.
    pub types: BTreeMap<String, TypeSchema>,
    /// The items, sorted by `(type, key)`.
    pub items: Vec<ManifestItem>,
    /// What the items need that the tree does not hold, sorted.
    pub external_requirements: Vec<ItemRef>,
    /// Every data file, sorted; never the manifest itself.
    pub files: Vec<FileRecord>,
    /// The effective plan, sorted by `(type, key, pointer, kind)`.
    pub annotations: Vec<Annotation>,
}

/// One file: a path and exact UTF-8 text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeFile {
    /// The relative path.
    pub path: String,
    /// The exact text.
    pub content: String,
}

/// A complete tree, sorted by path, manifest included.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tree {
    /// The files.
    pub files: Vec<TreeFile>,
    /// The aggregate digest, lower-case hex.
    pub digest: String,
}

/// A declared sidecar of an item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidecarInput {
    /// The string's position in the logical item.
    pub pointer: String,
    /// The file extension.
    pub extension: String,
}

/// One selected item.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemInput {
    /// The config type.
    pub kind: String,
    /// The natural key.
    pub key: String,
    /// The logical item form.
    pub content: Map<String, Value>,
    /// Every `x-kn-env` position the walker found, nested ones included.
    pub env: Vec<String>,
    /// Every sidecar position the walker found.
    pub sidecars: Vec<SidecarInput>,
    /// The type's static schema hash.
    pub type_schema_hash: String,
    /// The item's resolved `x-kn-schema-from` closure.
    pub resolved_sources: Vec<ResolvedSource>,
}

/// The bounds [`build`] enforces while it writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// `export.max-files`.
    pub files: usize,
    /// `export.max-content-bytes`.
    pub content_bytes: usize,
}

/// The hash an annotation carries: the canonical compact `{typeSchemaHash, resolvedSources}`.
pub fn effective_schema_hash(type_schema_hash: &str, sources: &[ResolvedSource]) -> String {
    content_hash(&json!({"typeSchemaHash": type_schema_hash, "resolvedSources": sources}))
}

/// `pointer` lies under `outer`, or is `outer`.
pub(crate) fn within(outer: &str, pointer: &str) -> bool {
    pointer == outer || pointer.strip_prefix(outer).is_some_and(|rest| rest.starts_with('/'))
}

/// The outermost of `pointers`, sorted, with no duplicate.
fn outermost(pointers: &[String]) -> Vec<String> {
    let sorted: BTreeSet<&String> = pointers.iter().collect();
    let mut kept: Vec<String> = Vec::new();
    for pointer in sorted {
        if !kept.iter().any(|outer| within(outer, pointer)) {
            kept.push(pointer.clone());
        }
    }
    kept
}

fn marker(name: &str, value: &str) -> Value {
    let mut map = Map::new();
    map.insert(name.to_owned(), Value::String(value.to_owned()));
    Value::Object(map)
}

/// The base and overlay entries of one item, and its sidecar texts by path.
struct Split {
    base: Value,
    entries: Vec<(String, Value)>,
    sidecars: Vec<(String, String, String)>,
}

fn split(item: &ItemInput) -> Result<Split, TreeError> {
    let mut base = Value::Object(item.content.clone());
    let mut entries = Vec::new();
    for pointer in outermost(&item.env) {
        let slot = base
            .pointer_mut(&pointer)
            .ok_or(TreeError::Invalid("an environment position does not exist"))?;
        let original = std::mem::replace(slot, marker(ENV_MARKER, &pointer));
        entries.push((pointer, original));
    }
    let mut sidecars = Vec::new();
    let mut declared: Vec<&SidecarInput> = item.sidecars.iter().collect();
    declared.sort_by(|a, b| a.pointer.cmp(&b.pointer));
    declared.dedup_by(|a, b| a.pointer == b.pointer);
    for sidecar in declared {
        let inside = entries.iter_mut().find(|(outer, _)| within(outer, &sidecar.pointer));
        let slot = match inside {
            Some((outer, value)) => value.pointer_mut(&sidecar.pointer[outer.len()..]),
            None => base.pointer_mut(&sidecar.pointer),
        }
        .ok_or(TreeError::Invalid("a sidecar position does not exist"))?;
        let Value::String(text) = slot else {
            return Err(TreeError::Invalid("a sidecar position is not a string"));
        };
        let text = text.clone();
        let file = path::sidecar(&item.kind, &item.key, &sidecar.pointer, &sidecar.extension)?;
        *slot = marker(FILE_MARKER, &file);
        sidecars.push((sidecar.pointer.clone(), file, text));
    }
    Ok(Split {
        base,
        entries,
        sidecars,
    })
}

/// Accumulates the data files, checking uniqueness and the limits as it goes.
struct Files {
    by_path: BTreeMap<String, String>,
    bytes: usize,
    limits: Limits,
}

impl Files {
    fn add(&mut self, path: String, content: String) -> Result<(), TreeError> {
        self.bytes = self
            .bytes
            .checked_add(content.len())
            .ok_or(TreeError::Limit("export.max-content-bytes"))?;
        if self.bytes > self.limits.content_bytes {
            return Err(TreeError::Limit("export.max-content-bytes"));
        }
        // The manifest is a file too.
        if self.by_path.len() + 1 >= self.limits.files {
            return Err(TreeError::Limit("export.max-files"));
        }
        if self.by_path.insert(path, content).is_some() {
            return Err(TreeError::Invalid("two files share a path"));
        }
        Ok(())
    }
}

/// Builds the tree of `items`. `items` and `external` may be in any order; the result does not
/// depend on it.
pub fn build(
    selection: Selection,
    types: BTreeMap<String, TypeSchema>,
    items: Vec<ItemInput>,
    external: BTreeSet<ItemRef>,
    limits: Limits,
) -> Result<Tree, TreeError> {
    let overlay_path = path::environment(&selection.environment)?;
    let mut files = Files {
        by_path: BTreeMap::new(),
        bytes: 0,
        limits,
    };
    let mut manifest_items = Vec::with_capacity(items.len());
    let mut annotations = Vec::new();
    let mut overlay: Vec<Value> = Vec::new();
    for item in &items {
        let file = path::item(&item.kind, &item.key)?;
        let parts = split(item)?;
        let mut sources = item.resolved_sources.clone();
        sources.sort();
        sources.dedup();
        let schema_hash = effective_schema_hash(&item.type_schema_hash, &sources);
        for (pointer, value) in parts.entries {
            annotations.push(Annotation {
                kind: item.kind.clone(),
                key: item.key.clone(),
                pointer: pointer.clone(),
                annotation: AnnotationKind::Env,
                schema_hash: schema_hash.clone(),
                resolved_sources: sources.clone(),
                sidecar_path: None,
            });
            overlay.push(json!({"type": item.kind, "key": item.key, "pointer": pointer, "value": value}));
        }
        for (pointer, sidecar, text) in parts.sidecars {
            annotations.push(Annotation {
                kind: item.kind.clone(),
                key: item.key.clone(),
                pointer,
                annotation: AnnotationKind::Sidecar,
                schema_hash: schema_hash.clone(),
                resolved_sources: sources.clone(),
                sidecar_path: Some(sidecar.clone()),
            });
            files.add(sidecar, text)?;
        }
        files.add(file.clone(), to_canonical_pretty(&parts.base))?;
        manifest_items.push(ManifestItem {
            kind: item.kind.clone(),
            key: item.key.clone(),
            file,
        });
    }
    if !overlay.is_empty() {
        overlay.sort_by(|a, b| entry_order(a).cmp(&entry_order(b)));
        files.add(overlay_path, to_canonical_pretty(&json!({"entries": overlay})))?;
    }
    manifest_items.sort_by(|a, b| (&a.kind, &a.key).cmp(&(&b.kind, &b.key)));
    annotations
        .sort_by(|a, b| (&a.kind, &a.key, &a.pointer, a.annotation).cmp(&(&b.kind, &b.key, &b.pointer, b.annotation)));
    let records = files
        .by_path
        .iter()
        .map(|(path, content)| {
            Ok(FileRecord {
                path: path.clone(),
                bytes: u64::try_from(content.len()).map_err(|_| TreeError::Limit("export.max-content-bytes"))?,
                sha256: sha256_hex(content.as_bytes()),
            })
        })
        .collect::<Result<Vec<_>, TreeError>>()?;
    let manifest = Manifest {
        format_version: FORMAT_VERSION,
        selection,
        types,
        items: manifest_items,
        external_requirements: external.into_iter().collect(),
        files: records,
        annotations,
    };
    let value = serde_json::to_value(&manifest).map_err(|_| TreeError::Invalid("the manifest does not serialize"))?;
    let text = to_canonical_pretty(&value);
    let mut by_path = std::mem::take(&mut files.by_path);
    let total = files.bytes.checked_add(text.len());
    if total.is_none_or(|t| t > limits.content_bytes) {
        return Err(TreeError::Limit("export.max-content-bytes"));
    }
    by_path.insert(MANIFEST_PATH.to_owned(), text);
    let digest = digest::file_set(by_path.iter().map(|(p, c)| (p.as_str(), c.as_bytes())))?;
    Ok(Tree {
        files: by_path
            .into_iter()
            .map(|(path, content)| TreeFile { path, content })
            .collect(),
        digest,
    })
}

fn entry_order(entry: &Value) -> (&str, &str, &str) {
    let text = |name: &str| entry.get(name).and_then(Value::as_str).unwrap_or_default();
    (text("type"), text("key"), text("pointer"))
}
