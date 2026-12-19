//! Accepting a tree (spec p2/20 → Hydration; annex §4): the exact file set, then the closed
//! manifest, then every item hydrated back to its logical form.
//!
//! Hydration follows the manifest's plan and nothing else: it replaces exactly the listed
//! positions, once. A marker-shaped value the plan does not list stays ordinary data, and a value
//! a placeholder restores is never read again. The caller validates each hydrated item against
//! its schema and recomputes the plan; this crate knows no schema.

use std::collections::{BTreeMap, BTreeSet};

use core_model::canonical::{sha256_hex, to_canonical_pretty};
use serde_json::Value;

use crate::tree::{Annotation, AnnotationKind, ENV_MARKER, FILE_MARKER, MANIFEST_PATH, Manifest, TreeFile, within};
use crate::{FORMAT_VERSION, TreeError, digest, effective_schema_hash, path};

/// One item, as it was before export.
#[derive(Clone, Debug, PartialEq)]
pub struct Hydrated {
    /// The config type.
    pub kind: String,
    /// The natural key.
    pub key: String,
    /// The logical item form.
    pub content: Value,
}

/// A tree that passed every check.
#[derive(Clone, Debug, PartialEq)]
pub struct Verified {
    /// The manifest.
    pub manifest: Manifest,
    /// Every item, hydrated.
    pub items: Vec<Hydrated>,
}

const fn refuse<T>(rule: &'static str) -> Result<T, TreeError> {
    Err(TreeError::Invalid(rule))
}

/// Paths, order, case-fold uniqueness and file/directory collisions of the whole set.
fn check_paths(files: &[TreeFile]) -> Result<(), TreeError> {
    let mut folded = BTreeSet::new();
    let mut directories = BTreeSet::new();
    let mut last: Option<&str> = None;
    for file in files {
        path::check_relative(&file.path)?;
        if last.is_some_and(|before| before.as_bytes() >= file.path.as_bytes()) {
            return refuse("file paths are not strictly sorted");
        }
        last = Some(&file.path);
        if !folded.insert(file.path.to_ascii_lowercase()) {
            return refuse("two paths collide after case folding");
        }
        let mut at = file.path.as_str();
        while let Some((parent, _)) = at.rsplit_once('/') {
            directories.insert(parent.to_ascii_lowercase());
            at = parent;
        }
    }
    if folded.iter().any(|f| directories.contains(f)) {
        return refuse("a file path is also a directory");
    }
    Ok(())
}

fn exact_json(content: &str) -> Result<Value, TreeError> {
    let value: Value = serde_json::from_str(content).map_err(|_| TreeError::Invalid("a JSON file does not parse"))?;
    if to_canonical_pretty(&value) == content {
        Ok(value)
    } else {
        refuse("a JSON file is not canonical")
    }
}

fn strictly_sorted<K: Ord>(keys: impl Iterator<Item = K>) -> bool {
    let mut last = None;
    for key in keys {
        if last.as_ref().is_some_and(|before| *before >= key) {
            return false;
        }
        last = Some(key);
    }
    true
}

fn check_manifest(manifest: &Manifest) -> Result<(), TreeError> {
    if manifest.format_version != FORMAT_VERSION {
        return refuse("unknown format version");
    }
    path::check_label(&manifest.selection.environment)?;
    if !strictly_sorted(manifest.selection.exclude_types.iter())
        || !strictly_sorted(manifest.selection.roots.iter().flatten())
        || !strictly_sorted(manifest.external_requirements.iter())
        || !strictly_sorted(manifest.files.iter().map(|f| f.path.as_bytes()))
        || !strictly_sorted(manifest.items.iter().map(|i| (&i.kind, &i.key)))
        || !strictly_sorted(
            manifest
                .annotations
                .iter()
                .map(|a| (&a.kind, &a.key, &a.pointer, a.annotation)),
        )
    {
        return refuse("a manifest list is not sorted and unique");
    }
    for item in &manifest.items {
        if !manifest.types.contains_key(&item.kind) {
            return refuse("an item has no type record");
        }
        if path::parse_item(&item.file)? != (item.kind.clone(), item.key.clone()) {
            return refuse("an item file is not its canonical path");
        }
    }
    Ok(())
}

fn check_annotation(manifest: &Manifest, annotation: &Annotation) -> Result<(), TreeError> {
    let Some(schema) = manifest.types.get(&annotation.kind) else {
        return refuse("an annotation has no type record");
    };
    if !strictly_sorted(annotation.resolved_sources.iter()) {
        return refuse("a resolved source list is not sorted and unique");
    }
    if effective_schema_hash(&schema.schema_hash, &annotation.resolved_sources) != annotation.schema_hash {
        return refuse("an annotation's schema hash does not match its sources");
    }
    match (annotation.annotation, annotation.sidecar_path.as_deref()) {
        (AnnotationKind::Env, None) => Ok(()),
        (AnnotationKind::Sidecar, Some(file)) => {
            let extension =
                path::sidecar_extension(file).ok_or(TreeError::Invalid("a sidecar path is not canonical"))?;
            if path::sidecar(&annotation.kind, &annotation.key, &annotation.pointer, extension)? == file {
                Ok(())
            } else {
                refuse("a sidecar path is not bound to its annotation")
            }
        }
        _ => refuse("an annotation's sidecar path does not match its kind"),
    }
}

/// `{"<name>": "<value>"}` exactly.
fn is_marker(slot: &Value, name: &str, value: &str) -> bool {
    slot.as_object()
        .is_some_and(|m| m.len() == 1 && m.get(name).and_then(Value::as_str) == Some(value))
}

type OverlayEntries = BTreeMap<(String, String, String), Value>;

fn overlay_entries(
    manifest: &Manifest,
    by_path: &BTreeMap<&str, &str>,
) -> Result<(OverlayEntries, Option<String>), TreeError> {
    let overlay = path::environment(&manifest.selection.environment)?;
    let Some(content) = by_path.get(overlay.as_str()) else {
        return Ok((BTreeMap::new(), None));
    };
    let document = exact_json(content)?;
    let Some(entries) = document
        .as_object()
        .filter(|d| d.len() == 1)
        .and_then(|d| d.get("entries"))
        .and_then(Value::as_array)
    else {
        return refuse("an overlay is not closed");
    };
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
            return refuse("an overlay entry is not closed");
        };
        let tuple = (kind.to_owned(), key.to_owned(), pointer.to_owned());
        if found.insert(tuple, value.clone()).is_some() {
            return refuse("an overlay entry is duplicated");
        }
    }
    Ok((found, Some(overlay)))
}

/// Hydrates one item through its listed annotations.
fn hydrate(
    item: &crate::tree::ManifestItem,
    plan: &[&Annotation],
    by_path: &BTreeMap<&str, &str>,
    overlay: &mut OverlayEntries,
    used: &mut BTreeSet<String>,
) -> Result<Hydrated, TreeError> {
    let Some(content) = by_path.get(item.file.as_str()) else {
        return refuse("an item file is missing");
    };
    used.insert(item.file.clone());
    let mut logical = exact_json(content)?;
    let environments: Vec<&&Annotation> = plan.iter().filter(|a| a.annotation == AnnotationKind::Env).collect();
    for (i, outer) in environments.iter().enumerate() {
        if environments[i + 1..]
            .iter()
            .any(|other| within(&outer.pointer, &other.pointer))
        {
            return refuse("environment annotations overlap");
        }
    }
    for annotation in environments {
        let slot = logical
            .pointer_mut(&annotation.pointer)
            .ok_or(TreeError::Invalid("an environment position does not exist"))?;
        if !is_marker(slot, ENV_MARKER, &annotation.pointer) {
            return refuse("an environment position holds no exact placeholder");
        }
        let tuple = (
            annotation.kind.clone(),
            annotation.key.clone(),
            annotation.pointer.clone(),
        );
        let Some(value) = overlay.remove(&tuple) else {
            return refuse("an overlay entry is missing");
        };
        *slot = value;
    }
    for annotation in plan.iter().filter(|a| a.annotation == AnnotationKind::Sidecar) {
        let Some(file) = annotation.sidecar_path.as_deref() else {
            return refuse("a sidecar annotation has no path");
        };
        let Some(text) = by_path.get(file) else {
            return refuse("a sidecar file is missing");
        };
        if !used.insert(file.to_owned()) {
            return refuse("a sidecar file is used twice");
        }
        let slot = logical
            .pointer_mut(&annotation.pointer)
            .ok_or(TreeError::Invalid("a sidecar position does not exist"))?;
        if !is_marker(slot, FILE_MARKER, file) {
            return refuse("a sidecar position holds no exact placeholder");
        }
        *slot = Value::String((*text).to_owned());
    }
    Ok(Hydrated {
        kind: item.kind.clone(),
        key: item.key.clone(),
        content: logical,
    })
}

/// Checks `files` against `expected_digest` and hydrates every item, before anything is written.
pub fn verify(files: &[TreeFile], expected_digest: &str) -> Result<Verified, TreeError> {
    check_paths(files)?;
    if digest::file_set(files.iter().map(|f| (f.path.as_str(), f.content.as_bytes())))? != expected_digest {
        return refuse("the digest does not match the files");
    }
    let by_path: BTreeMap<&str, &str> = files.iter().map(|f| (f.path.as_str(), f.content.as_str())).collect();
    let Some(text) = by_path.get(MANIFEST_PATH) else {
        return refuse("the manifest is missing");
    };
    let value = exact_json(text)?;
    let manifest: Manifest =
        serde_json::from_value(value).map_err(|_| TreeError::Invalid("the manifest is not closed"))?;
    check_manifest(&manifest)?;
    let listed: BTreeMap<&str, (u64, &str)> = manifest
        .files
        .iter()
        .map(|f| (f.path.as_str(), (f.bytes, f.sha256.as_str())))
        .collect();
    if listed.len() + 1 != files.len() {
        return refuse("the inventory does not list exactly the data files");
    }
    for file in files.iter().filter(|f| f.path != MANIFEST_PATH) {
        let Some((bytes, sha256)) = listed.get(file.path.as_str()) else {
            return refuse("a data file is not in the inventory");
        };
        if u64::try_from(file.content.len()).ok() != Some(*bytes) || sha256_hex(file.content.as_bytes()) != *sha256 {
            return refuse("a data file does not match its record");
        }
    }
    for annotation in &manifest.annotations {
        check_annotation(&manifest, annotation)?;
    }
    let (mut overlay, overlay_file) = overlay_entries(&manifest, &by_path)?;
    let mut used: BTreeSet<String> = overlay_file.into_iter().collect();
    let mut plans: BTreeMap<(&str, &str), Vec<&Annotation>> = BTreeMap::new();
    for annotation in &manifest.annotations {
        plans
            .entry((annotation.kind.as_str(), annotation.key.as_str()))
            .or_default()
            .push(annotation);
    }
    let mut items = Vec::with_capacity(manifest.items.len());
    for item in &manifest.items {
        let plan = plans
            .remove(&(item.kind.as_str(), item.key.as_str()))
            .unwrap_or_default();
        items.push(hydrate(item, &plan, &by_path, &mut overlay, &mut used)?);
    }
    if !plans.is_empty() {
        return refuse("an annotation names no selected item");
    }
    if !overlay.is_empty() {
        return refuse("an overlay entry has no annotation");
    }
    if used.len() + 1 != files.len() {
        return refuse("a data file is referenced by nothing");
    }
    Ok(Verified { manifest, items })
}
