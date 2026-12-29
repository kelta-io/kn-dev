//! What a generation reads for a template (kn-dev spec p6/12 C13, C15): the include paths and
//! sparse fieldsets of the one snapshot read, the fields each node uses (C11's check before the
//! read), every path from the root (the snapshot's shape) and the fields used (C15, stored with
//! the document for C24).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use super::{End, Model, PathUse, Start, Use, Walked, resolve};

/// One path of the template, from the root record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanPath {
    /// The node's pointer in the item (`/body/0/content/1`).
    pub node: String,
    /// The segments from the root record: a table's cell path follows its source's.
    pub segments: Vec<String>,
}

/// A template's read plan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReadPlan {
    /// The root collection.
    pub root: String,
    /// The include paths (JSON:API `include`), each a dotted chain of relationship names.
    pub include: BTreeSet<String>,
    /// The sparse fieldsets: each collection's attributes and relationships the template reads.
    pub fieldsets: BTreeMap<String, BTreeSet<String>>,
    /// Each node's `(collection, field)` reads, in walk order: the first hidden one names its
    /// node (C11, Generate step 4).
    pub uses: Vec<(String, Vec<(String, String)>)>,
    /// Every path from the root, in walk order.
    pub paths: Vec<PlanPath>,
    /// The fields used (C15).
    pub used: BTreeSet<(String, String)>,
}

impl ReadPlan {
    /// Every collection the template reads: the root, every hop's target and every row's.
    pub fn collections(&self) -> BTreeSet<String> {
        let mut names: BTreeSet<String> = self.used.iter().map(|(c, _)| c.clone()).collect();
        names.insert(self.root.clone());
        names
    }
}

/// The node a path value's pointer belongs to: the pointer without its last member, or the
/// setting for a `locale`/`timeZone` field source.
fn node_of(pointer: &str) -> String {
    let trimmed = pointer.rsplit_once('/').map_or(pointer, |(node, _)| node);
    format!("/{trimmed}")
}

/// The read plan of a template `item` that passed the save check against `model`; `None` when
/// its root collection is not in `model`. A path that no longer resolves is left out: the
/// caller runs the save check first and answers `DOCUMENT_TEMPLATE_STALE` (Generate step 3).
pub fn read_plan(model: &Model, item: &Map<String, Value>) -> Option<ReadPlan> {
    let root_name = item.get("collection").and_then(Value::as_str)?;
    let display = item.get("fileName").is_none_or(Value::is_null);
    plan_of(model, root_name, &Walked::of(item).paths, display)
}

/// [`read_plan`] of `walked`, the paths something reads from a record of `root_name`; with
/// `display`, the root's display field too (C15's default name).
pub(crate) fn plan_of(model: &Model, root_name: &str, walked: &[PathUse], display: bool) -> Option<ReadPlan> {
    let root = model.get(root_name)?;
    let mut plan = ReadPlan {
        root: root_name.to_owned(),
        ..ReadPlan::default()
    };
    plan.fieldsets.entry(root_name.to_owned()).or_default();
    let add_field = |plan: &mut ReadPlan, collection: &str, field: &str| {
        plan.fieldsets
            .entry(collection.to_owned())
            .or_default()
            .insert(field.to_owned());
    };
    // Each table's source: its segments and its row collection.
    let mut rows: BTreeMap<String, (Vec<String>, &core_model::Collection)> = BTreeMap::new();
    let mut ordered: Vec<_> = walked.iter().filter(|p| p.used == Use::Source).collect();
    ordered.extend(walked.iter().filter(|p| p.used != Use::Source));
    for used in ordered {
        let (start, prefix) = match &used.start {
            Start::Root => (root, Vec::new()),
            Start::Row(source) => match rows.get(source) {
                Some((prefix, child)) => (*child, prefix.clone()),
                None => continue,
            },
        };
        let Ok(resolved) = resolve(model, start, &used.path) else {
            continue;
        };
        let node = node_of(&used.pointer);
        let mut segments = prefix.clone();
        segments.extend(used.path.split('.').map(str::to_owned));
        // Include paths: every hop chain from the root.
        let mut chain = prefix.clone();
        for hop in &resolved.hops {
            chain.push(hop.clone());
            plan.include.insert(chain.join("."));
        }
        if let End::ToMany(child) = resolved.end {
            rows.insert(used.pointer.clone(), (segments.clone(), child));
        }
        // Fieldsets: each level's relationship name and the end field (with its companions).
        let mut collection = start;
        for segment in used.path.split('.') {
            add_field(&mut plan, collection.name(), segment);
            if let Some(field) = collection.own_field(segment) {
                for companion in collection.companions_of(field.name()) {
                    add_field(&mut plan, collection.name(), companion.name());
                    plan.used
                        .insert((collection.name().to_owned(), companion.name().to_owned()));
                }
                match field.target().and_then(|t| model.get(t)) {
                    Some(next) if field.relationship().is_some() => collection = next,
                    _ => break,
                }
            } else if let Some(relation) = model.to_many(collection.name(), segment) {
                match model.get(&relation.child) {
                    Some(child) => collection = child,
                    None => break,
                }
            } else {
                break;
            }
        }
        plan.used.extend(resolved.fields.iter().cloned());
        plan.uses.push((node.clone(), resolved.fields.clone()));
        if used.used != Use::Source {
            plan.paths.push(PlanPath { node, segments });
        }
    }
    // C15: the default name shows the root's display field.
    if display
        && let Some(display) = root.spec.display_field.as_deref()
        && root.own_field(display).is_some()
    {
        add_field(&mut plan, root_name, display);
        plan.used.insert((root_name.to_owned(), display.to_owned()));
        plan.uses
            .push(("/fileName".to_owned(), vec![(root_name.to_owned(), display.to_owned())]));
        plan.paths.push(PlanPath {
            node: "/fileName".to_owned(),
            segments: vec![display.to_owned()],
        });
    }
    Some(plan)
}

#[cfg(test)]
mod tests;
