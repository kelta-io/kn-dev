//! What the user typed and has not saved, kept across a rebuild of the view (kn-dev spec p2/46
//! R40a): a session that closes its tree keeps this, and the controller of its next admitted tree
//! takes it back. It holds the user's own input and the versions it was typed on, never a read
//! answer: the caller may no longer be allowed what the closed tree read. A write-only field's
//! value (a secret) is never in it.
//!
//! What counts as unsaved is `drawer.rs`'s rule (kn-dev spec p8/28 R8), plus an open composer or
//! timeline edit. A node takes its draft back once, and only for the same block, collection and
//! record, so another record's page never shows it.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::{Controller, Env, Io};
use crate::json::str_of;
use crate::models::{draft_grid, line_grid, record_composer, record_form};

const DETAIL: &str = "kn.record-detail";
const RELATED: &str = "kn.related-list";
const TIMELINE: &str = "kn.timeline";

/// One session's unsaved input.
#[derive(Debug, Clone, Default)]
pub(crate) struct Drafts {
    nodes: BTreeMap<String, NodeDraft>,
    /// The state entries that moved from their start: `(schema, value)` by name.
    state: BTreeMap<String, (Value, Value)>,
    dialogs: Vec<String>,
}

impl Drafts {
    pub(crate) fn is_empty(&self) -> bool {
        self.nodes.is_empty() && self.state.is_empty() && self.dialogs.is_empty()
    }
}

#[derive(Debug, Clone)]
pub(super) struct NodeDraft {
    /// The block's type, and the collection and record of it and of the records around it.
    of: Value,
    kept: Map<String, Value>,
}

/// A field no definition describes counts as one: a secret is never kept by mistake.
fn write_only(schema: Option<&Value>, field: &str) -> bool {
    schema
        .and_then(|schema| crate::fields::field_named(schema, field))
        .is_none_or(|field| field["writeOnly"] == Value::Bool(true))
}

/// A row draft without the write-only fields of `schema`, and of a stored row only what was typed;
/// `None` when nothing typed is left.
fn row_draft(draft: &Value, schema: Option<&Value>) -> Option<Value> {
    let mut draft = draft.clone();
    let dirty: Vec<Value> = draft["dirty"]
        .as_array()?
        .iter()
        .filter(|name| !write_only(schema, name.as_str().unwrap_or_default()))
        .cloned()
        .collect();
    if dirty.is_empty() {
        return None;
    }
    let new = draft["isNew"] == Value::Bool(true);
    if let Some(values) = draft["values"].as_object_mut() {
        values.retain(|name, _| {
            !write_only(schema, name) && (new || dirty.iter().any(|each| each == name.as_str()))
        });
    }
    draft["dirty"] = Value::Array(dirty);
    Some(draft)
}

impl Controller {
    /// What the view holds unsaved, with what a node has not taken back yet.
    pub(crate) fn take_drafts(&mut self) -> Drafts {
        let mut nodes = std::mem::take(&mut self.drafts);
        for node in self.block_nodes() {
            if let Some(kept) = self.draft_of(&node) {
                let of = self.draft_identity(&node);
                nodes.insert(node, NodeDraft { of, kept });
            }
        }
        let state = self
            .state
            .iter()
            .filter(|(name, value)| self.initial.get(*name) != Some(*value))
            .filter_map(|(name, value)| {
                let schema = self.state_schemas.get(name)?.clone();
                Some((name.clone(), (schema, value.clone())))
            })
            .collect();
        Drafts {
            nodes,
            state,
            dialogs: self.dialogs.iter().cloned().collect(),
        }
    }

    /// The next tree's controller takes the drafts of the one before: its state and dialogs now,
    /// each block's as it starts. A state entry whose schema changed keeps its new start.
    pub(crate) fn give_drafts(&mut self, drafts: Drafts) {
        for (name, (schema, value)) in drafts.state {
            if self.state_schemas.get(&name) == Some(&schema) {
                self.replace_state(&name, value);
            }
        }
        for node in drafts.dialogs {
            if self.nodes.contains_key(&node) && self.is_dialog_target(&node) {
                self.dialogs.insert(node);
            }
        }
        self.drafts = drafts.nodes;
    }

    /// The node's draft, taken once, when it is of the same block and record.
    pub(crate) fn take_draft(&mut self, node: &str) -> Option<Map<String, Value>> {
        let draft = self.drafts.remove(node)?;
        (draft.of == self.draft_identity(node)).then_some(draft.kept)
    }

    fn draft_identity(&self, node: &str) -> Value {
        let own = |node: &str| {
            let props = self.block_props(node);
            let part = |name: &str| {
                props
                    .and_then(|props| props.get(name))
                    .cloned()
                    .unwrap_or(Value::Null)
            };
            Value::Array(vec![part("collection"), part("id"), part("record")])
        };
        let around = self
            .ancestor(node, &[DETAIL, record_form::KEY])
            .map_or(Value::Null, |record| own(&record));
        Value::Array(vec![
            Value::from(self.type_of(node).unwrap_or_default()),
            own(node),
            around,
        ])
    }

    fn draft_of(&self, node: &str) -> Option<Map<String, Value>> {
        let collection = self
            .block_props(node)
            .and_then(|props| props.get("collection"))
            .and_then(Value::as_str);
        let schema = collection.and_then(|name| self.schema_of(name));
        let kept = |name: &str| self.local(node, name).cloned().unwrap_or(Value::Null);
        match self.type_of(node)? {
            record_form::KEY => self.form_draft(node, schema),
            DETAIL => {
                let editing = self.local(node, "editing").filter(|e| e.is_object())?;
                let field = str_of(editing, "field").unwrap_or_default();
                if editing["value"] == editing["original"] || write_only(schema, field) {
                    return None;
                }
                Some(Map::from_iter([
                    ("field".to_owned(), editing["field"].clone()),
                    ("value".to_owned(), editing["value"].clone()),
                    ("etag".to_owned(), kept("etag")),
                ]))
            }
            RELATED => {
                let open = self.local(node, "draft").filter(|draft| draft.is_object());
                let open = open.or_else(|| self.local(node, line_grid::RETURNING))?;
                let draft = row_draft(open, schema)?;
                Some(Map::from_iter([
                    ("draft".to_owned(), draft),
                    ("drafts".to_owned(), kept("drafts")),
                ]))
            }
            record_composer::KEY => {
                let draft = self.local(node, "draft")?;
                record_composer::typed(draft)
                    .then(|| Map::from_iter([("draft".to_owned(), draft.clone())]))
            }
            TIMELINE => {
                let edit = self.local(node, "edit").filter(|edit| edit.is_object())?;
                let mut edit = edit.clone();
                edit["busy"] = Value::Bool(false);
                Some(Map::from_iter([("edit".to_owned(), edit)]))
            }
            _ => None,
        }
    }

    /// A form's: the changed fields and the version they were typed on, and a create form's lines
    /// with the key its last send still holds.
    fn form_draft(&self, node: &str, schema: Option<&Value>) -> Option<Map<String, Value>> {
        let held = record_form::local_object(self, node, "values");
        let mut values = Map::new();
        let mut dirty = Vec::new();
        for name in record_form::local_strings(self, node, "dirty") {
            if let Some(value) = held.get(&name).filter(|_| !write_only(schema, &name)) {
                values.insert(name.clone(), value.clone());
                dirty.push(Value::from(name));
            }
        }
        let lines = !record_form::local_strings(self, node, "dirtyLines").is_empty();
        if dirty.is_empty() && !lines {
            return None;
        }
        let mut kept = Map::from_iter([
            ("values".to_owned(), Value::Object(values)),
            ("dirty".to_owned(), Value::Array(dirty)),
        ]);
        for name in ["etag", "idemKey"] {
            if let Some(value) = self.local(node, name).filter(|value| !value.is_null()) {
                kept.insert(name.to_owned(), value.clone());
            }
        }
        if lines {
            let secret = |list: &str, name: &str| {
                let schema = self
                    .block_props(list)
                    .or_else(|| self.node(list).and_then(|node| node["props"].as_object()))
                    .and_then(|props| props.get("collection"))
                    .and_then(Value::as_str)
                    .and_then(|name| self.schema_of(name));
                write_only(schema, name)
            };
            let locals = self.locals.get(node)?;
            kept.insert("lines".to_owned(), draft_grid::kept_lines(locals, secret));
        }
        Some(kept)
    }

    /// A block that started takes its draft back, but for one typed on a stored record: that waits
    /// for the fresh read (`record_form::reset_values`, `record_detail::answered`,
    /// `line_grid::give_draft`).
    pub(super) fn restore_block(&mut self, io: &mut Io, env: &Env<'_>, node: &str, key: &str) {
        if !matches!(key, RELATED | TIMELINE | record_composer::KEY) || env.read_only {
            return;
        }
        for (name, value) in self.take_draft(node).unwrap_or_default() {
            let stored_row = key == RELATED && value["isNew"] == Value::Bool(false);
            let name = if stored_row {
                line_grid::RETURNING
            } else {
                &name
            };
            self.set_local(io, node, name, value);
        }
    }
}
