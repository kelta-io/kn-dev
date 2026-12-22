//! The per-reader attributes of jobs and results (spec p6/09 C22), core-api record extensions
//! on every answer: the owner sees what they wrote; another reader gets `fileName` `null`, no
//! column or error entry that names a field hidden from them on the job's collection, no
//! `rule` unless they may read `validation-rules`, and `recordId` `null` for a record outside
//! their read scope (one read per page). `runId`, the run a flow row launched, is the owner's.

use std::collections::{BTreeMap, BTreeSet};

use core_api::error::ApiError;
use core_api::extension::{Computed, Reader, RecordExtension};
use core_metadata::collection_schema::InputAttribute;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::store;

/// The rules' collection: a reader who may read it sees a failed rule's name.
const VALIDATION_RULES: &str = "validation-rules";

fn internal(e: &sqlx::Error) -> ApiError {
    ApiError::internal(e)
}

/// Whether `pointer` (`/<column>`) names a field in `hidden`.
fn hides_pointer(hidden: &BTreeSet<String>, pointer: Option<&str>) -> bool {
    pointer
        .and_then(|p| p.strip_prefix('/'))
        .map(|p| p.split('/').next().unwrap_or(p))
        .is_some_and(|field| hidden.contains(field))
}

/// A non-owner's view of a result's errors.
pub(crate) fn errors_for(errors: &Value, hidden: &BTreeSet<String>, rules: bool) -> Value {
    let entries = errors.as_array().cloned().unwrap_or_default();
    Value::Array(
        entries
            .into_iter()
            .filter(|e| !hides_pointer(hidden, e.get("pointer").and_then(Value::as_str)))
            .map(|mut e| {
                if !rules && let Some(object) = e.as_object_mut() {
                    object.remove("rule");
                }
                e
            })
            .collect(),
    )
}

/// A non-owner's view of the columns.
pub(crate) fn columns_for(columns: &Value, hidden: &BTreeSet<String>) -> Value {
    Value::Array(
        columns
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|c| c.as_str().is_none_or(|c| !hidden.contains(c)))
            .collect(),
    )
}

/// The hidden fields of each collection, read once per answer; `None` (no read) hides all.
async fn hidden_of(
    reader: &dyn Reader,
    tx: &mut TenantTx<'_>,
    collections: Vec<String>,
) -> Result<BTreeMap<String, Option<BTreeSet<String>>>, ApiError> {
    let mut out = BTreeMap::new();
    for collection in collections {
        if let std::collections::btree_map::Entry::Vacant(entry) = out.entry(collection) {
            let hidden = reader.hidden(tx, entry.key()).await?;
            entry.insert(hidden);
        }
    }
    Ok(out)
}

/// A create's `file` (C5, C18): served as a write-only input, so `kn.file-input` in the seeded
/// `core.bulk-jobs.new` form has a field to set. The create route reads it; no row stores it, so
/// no answer, history entry or event carries it.
pub(crate) const FILE_INPUT: InputAttribute = InputAttribute {
    name: "file",
    display_name: "File",
    description: "The rows to write: the file's name, media type and bytes in standard base64 (C5).",
    required: true,
};

/// `bulk-jobs`: `fileName` and `columns`.
pub(crate) struct JobsExtension;

impl RecordExtension for JobsExtension {
    fn input_only(&self) -> &'static [&'static str] {
        &[]
    }

    fn served_inputs(&self) -> &'static [InputAttribute] {
        &[FILE_INPUT]
    }

    fn computed<'a>(&'a self, tx: &'a mut TenantTx<'_>, ids: &'a [Uuid]) -> BoxFuture<'a, Result<Computed, ApiError>> {
        self.computed_for(tx, ids, &core_api::extension::Withholding)
    }

    fn computed_for<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        ids: &'a [Uuid],
        reader: &'a dyn Reader,
    ) -> BoxFuture<'a, Result<Computed, ApiError>> {
        Box::pin(async move {
            let rows = store::file_columns(tx, ids).await.map_err(|e| internal(&e))?;
            let collections: Vec<String> = rows.iter().map(|r| r.4.clone()).collect();
            let hidden = hidden_of(reader, tx, collections).await?;
            let mut computed = Computed::new();
            for id in ids {
                computed.insert(
                    *id,
                    Map::from_iter([("fileName".into(), Value::Null), ("columns".into(), json!([]))]),
                );
            }
            for (id, owner, file_name, columns, collection) in rows {
                let attributes = if owner.is_some() && owner == reader.user() {
                    Map::from_iter([("fileName".into(), json!(file_name)), ("columns".into(), columns)])
                } else {
                    let columns = match hidden.get(&collection).cloned().flatten() {
                        Some(hidden) => columns_for(&columns, &hidden),
                        None => json!([]),
                    };
                    Map::from_iter([("fileName".into(), Value::Null), ("columns".into(), columns)])
                };
                computed.insert(id, attributes);
            }
            Ok(computed)
        })
    }
}

/// `bulk-job-results`: `recordId` and `errors`.
pub(crate) struct ResultsExtension;

impl RecordExtension for ResultsExtension {
    fn input_only(&self) -> &'static [&'static str] {
        &[]
    }

    fn computed<'a>(&'a self, tx: &'a mut TenantTx<'_>, ids: &'a [Uuid]) -> BoxFuture<'a, Result<Computed, ApiError>> {
        self.computed_for(tx, ids, &core_api::extension::Withholding)
    }

    fn computed_for<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        ids: &'a [Uuid],
        reader: &'a dyn Reader,
    ) -> BoxFuture<'a, Result<Computed, ApiError>> {
        Box::pin(async move {
            let rows = store::result_values(tx, ids).await.map_err(|e| internal(&e))?;
            let collections: Vec<String> = rows.iter().map(|r| r.4.clone()).collect();
            let hidden = hidden_of(reader, tx, collections).await?;
            let rules = reader.hidden(tx, VALIDATION_RULES).await?.is_some();
            // One read per collection of the records non-owners would see.
            let mut asked: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
            for (_, owner, record, _, collection, _) in &rows {
                if let Some(record) = record
                    && !(owner.is_some() && *owner == reader.user())
                {
                    asked.entry(collection.clone()).or_default().push(*record);
                }
            }
            let mut readable: BTreeMap<String, BTreeSet<Uuid>> = BTreeMap::new();
            for (collection, records) in &asked {
                readable.insert(collection.clone(), reader.readable(tx, collection, records).await?);
            }
            let mut computed = Computed::new();
            for id in ids {
                computed.insert(
                    *id,
                    Map::from_iter([
                        ("recordId".into(), Value::Null),
                        ("errors".into(), json!([])),
                        ("runId".into(), Value::Null),
                    ]),
                );
            }
            for (id, owner, record, errors, collection, run) in rows {
                // Kn-dev spec p10/09 R27: the record's id is served as its collection's wire id.
                let record_wire = match record {
                    Some(r) => Some(reader.wire_id(tx, &collection, r).await?),
                    None => None,
                };
                // Kn-dev spec p8/26 R19: the run a flow row launched is the owner's to see.
                let run_wire = match run {
                    Some(r) if owner.is_some() && owner == reader.user() => {
                        Some(reader.wire_id(tx, "flow-runs", r).await?)
                    }
                    _ => None,
                };
                let run_id = run_wire.map_or(Value::Null, Value::String);
                let attributes = if owner.is_some() && owner == reader.user() {
                    Map::from_iter([
                        (
                            "recordId".into(),
                            record_wire.clone().map_or(Value::Null, Value::String),
                        ),
                        ("errors".into(), errors),
                        ("runId".into(), run_id),
                    ])
                } else {
                    let visible = record.filter(|r| readable.get(&collection).is_some_and(|set| set.contains(r)));
                    let errors = match hidden.get(&collection).cloned().flatten() {
                        Some(hidden) => errors_for(&errors, &hidden, rules),
                        None => json!([]),
                    };
                    Map::from_iter([
                        (
                            "recordId".into(),
                            record_wire
                                .filter(|_| visible.is_some())
                                .map_or(Value::Null, Value::String),
                        ),
                        ("errors".into(), errors),
                        ("runId".into(), Value::Null),
                    ])
                };
                computed.insert(id, attributes);
            }
            Ok(computed)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// C18: the served definition of `bulk-jobs` lists `file` as a write-only `JSON` input, which
    /// `kn.file-input` writes; the create route reads and checks it (C5), so the record entry
    /// takes nothing out.
    #[test]
    fn jobs_serve_file_as_a_write_only_input() {
        let jobs = JobsExtension;
        assert!(jobs.input_only().is_empty());
        let [file] = jobs.served_inputs() else {
            panic!("one input")
        };
        assert_eq!(file.name, "file");
        assert!(file.required);
        let mut attributes = json!({"fields": [], "schema": {"type": "object", "properties": {}}});
        core_metadata::collection_schema::serve_inputs(&mut attributes, jobs.served_inputs());
        assert_eq!(attributes["fields"][0]["writeOnly"], true);
        assert_eq!(attributes["fields"][0]["type"], "JSON");
        let property = &attributes["schema"]["properties"]["file"];
        assert_eq!(property["writeOnly"], true);
        assert_eq!(property["x-kn-field-type"], "JSON");
        assert_eq!(property["x-kn-order"], 0);
        assert!(attributes["schema"].get("required").is_none());
        assert!(ResultsExtension.served_inputs().is_empty());
    }

    #[test]
    fn a_non_owner_loses_hidden_fields_and_rules() {
        let hidden = BTreeSet::from(["salary".to_owned()]);
        let errors = json!([
            {"code": "required", "pointer": "/salary"},
            {"code": "ruleFailed", "pointer": "/name", "rule": "r1"},
            {"code": "NOT_FOUND", "pointer": null},
        ]);
        assert_eq!(
            errors_for(&errors, &hidden, false),
            json!([{"code": "ruleFailed", "pointer": "/name"}, {"code": "NOT_FOUND", "pointer": null}])
        );
        assert_eq!(
            errors_for(&errors, &hidden, true)[0],
            json!({"code": "ruleFailed", "pointer": "/name", "rule": "r1"})
        );
        assert_eq!(
            columns_for(&json!(["id", "salary", "name"]), &hidden),
            json!(["id", "name"])
        );
    }
}
