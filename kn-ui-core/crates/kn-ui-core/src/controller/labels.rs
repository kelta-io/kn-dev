//! The key labels of an `aggregate` answer (spec p2/43 R12, kn-dev spec p8/36 R37). Each group's
//! `label.<field>` is the key's display text: a picklist's option label, a reference's display
//! value (one list read per reference field), the copy of a boolean and of null, and any other key
//! as text. The bucketed field's label is [`crate::normalize`]'s.
//!
//! The answer waits for what its labels need (the read stays `Running`, its slot held), so a chart
//! never draws a key and then swaps it. A read that fails or is refused costs only its labels: the
//! keys show as they came.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use super::{Catalog, Controller, Env, Io, ReadOutcome, encode_component};
use crate::fields::{field_named, object_permission};
use crate::json::str_of;
use crate::normalize::{key_labels, option_labels, record_labels};

/// The most ids one label read names (the server's `query.filter.in-max-values`); a key past them
/// shows its id.
const MAX_IDS: usize = 200;

/// The grouped fields the keys of `spec` are labelled for: all but the bucketed one, which the
/// server puts first.
pub(super) fn fields_of(spec: &Value) -> Vec<String> {
    if str_of(spec, "kind") != Some("aggregate") {
        return Vec::new();
    }
    let bucketed = usize::from(!spec["timeBucket"].is_null());
    spec["groupBy"]
        .as_array()
        .into_iter()
        .flatten()
        .skip(bucketed)
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// The shared catalog key of one reference field's label read.
fn step_of(serial: u64, field: &str) -> String {
    format!("{}{serial}:{field}", super::LABELS)
}

/// The distinct text keys of `field`, in the answer's order.
fn ids_of(value: &Value, field: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    value["data"]["attributes"]["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|group| group["key"][field].as_str())
        .filter(|id| !id.is_empty() && seen.insert((*id).to_owned()))
        .take(MAX_IDS)
        .map(str::to_owned)
        .collect()
}

impl Controller {
    /// The definition an aggregate's labels need, asked for beside the read itself.
    pub(super) fn label_definition(&mut self, io: &mut Io, spec: &Value) {
        if let Some(collection) = str_of(spec, "collection").filter(|_| !fields_of(spec).is_empty())
        {
            let _ = self.collection_schema(io, "", collection);
        }
    }

    /// Runs in every reconcile: each held answer whose labels are known, or cannot be, settles.
    pub(super) fn sync_labels(&mut self, io: &mut Io, env: &Env<'_>) {
        let held: Vec<u64> = self
            .reads
            .iter()
            .filter(|read| read.held.is_some())
            .map(|read| read.serial)
            .collect();
        for serial in held {
            self.label_answer(io, env, serial);
        }
    }

    fn label_answer(&mut self, io: &mut Io, env: &Env<'_>, serial: u64) {
        let Some((spec, mut value)) = self
            .reads
            .iter()
            .find(|read| read.serial == serial)
            .and_then(|read| Some((read.spec.clone(), read.held.clone()?)))
        else {
            return;
        };
        let collection = str_of(&spec, "collection").unwrap_or_default().to_owned();
        let schema = match self.collection_schema(io, "", &collection) {
            Catalog::Pending => return,
            Catalog::Ready(schema) => schema,
            Catalog::Error(_) => Value::Null,
        };
        let fields = fields_of(&spec);
        let mut waiting = false;
        for name in &fields {
            let field = field_named(&schema, name).cloned().unwrap_or(Value::Null);
            let labels = match str_of(&field["reference"], "target") {
                Some(target) => {
                    match self.reference_labels(
                        io,
                        env,
                        &step_of(serial, name),
                        target,
                        &value,
                        name,
                    ) {
                        Some(labels) => labels,
                        None => {
                            waiting = true;
                            continue;
                        }
                    }
                }
                None => option_labels(&field),
            };
            key_labels(&mut value, name, &labels, &|key| {
                env.message(key, &Map::new())
            });
        }
        if waiting {
            return;
        }
        for name in &fields {
            self.catalogs.remove(&step_of(serial, name));
        }
        if let Some(read) = self.reads.iter_mut().find(|read| read.serial == serial) {
            read.held = None;
        }
        self.settle_read(io, serial, ReadOutcome::Ready { value, next: None });
    }

    /// The display values of `field`'s keys by id; `None` while they are read. One list request,
    /// under the caller's own read scope: an id it does not answer has no label.
    fn reference_labels(
        &mut self,
        io: &mut Io,
        env: &Env<'_>,
        step: &str,
        target: &str,
        value: &Value,
        field: &str,
    ) -> Option<BTreeMap<String, String>> {
        let ids = ids_of(value, field);
        if ids.is_empty() || !object_permission(env, target).read {
            return Some(BTreeMap::new());
        }
        let schema = match self.collection_schema(io, "", target) {
            Catalog::Pending => return None,
            Catalog::Ready(schema) => schema,
            Catalog::Error(_) => return Some(BTreeMap::new()),
        };
        let mut query = vec![
            ("filter[id][in]".to_owned(), ids.join(",")),
            ("page[size]".to_owned(), ids.len().to_string()),
        ];
        if let Some(display) = str_of(&schema, "displayField") {
            query.push((format!("fields[{target}]"), display.to_owned()));
        }
        let path = format!("/api/{}", encode_component(target));
        match self.catalog(io, "", step, path, query) {
            Catalog::Pending => None,
            Catalog::Error(_) => Some(BTreeMap::new()),
            Catalog::Ready(rows) => Some(record_labels(&rows, &schema)),
        }
    }
}
