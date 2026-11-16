//! Runs a plan's writes (spec p2/31 R33, R37): every item through the pipeline as the caller, in
//! the plan's order, and the convergence pass over what the writes left. The coordinator holds
//! the locks, decides consent and commits.

use std::collections::BTreeSet;

use core_catalogs::FieldTypeCatalog;
use core_metadata::apply::ApplyContext;
use core_metadata::config::{self, ConfigTypes, PlatformRows};
use core_metadata::error::WriteError;
use core_metadata::graph::NodeId;
use core_metadata::pipeline::{Pipeline, Request};
use core_metadata::provenance;
use core_metadata::store::{Record, Tx};
use core_model::Collection;
use core_model::kernel::{COLLECTIONS, FIELDS};
use core_model::spec::AUDIT_FIELDS;
use kn_outbox::PendingReceipt;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::plan::{Expected, Op, Plan};
use crate::resolve::desired_form;

/// Why an apply's writes did not finish.
#[derive(Debug, thiserror::Error)]
pub enum RunError {
    /// A pipeline stage refused.
    #[error(transparent)]
    Write(#[from] WriteError),
    /// `500 APPLY_NOT_CONVERGED`: an item differs from the plan after the writes.
    #[error("{0} did not converge")]
    NotConverged(NodeId),
}

fn collection_of<'t>(types: &'t ConfigTypes, node: &NodeId) -> Result<&'t Collection, WriteError> {
    types
        .collection(&node.kind)
        .ok_or_else(|| WriteError::Internal(format!("'{}' is not a config type", node.kind)))
}

/// `body` in stored form: a by-id reference takes the row id of the key the plan holds.
fn stored_form(collection: &Collection, apply: &ApplyContext, body: &Map<String, Value>) -> Result<Record, WriteError> {
    let mut record = Record::new();
    for (name, value) in body {
        let target = collection.field(name).and_then(|f| f.target());
        let value = match (target, value) {
            (Some(target), Value::String(key)) => {
                let id = apply
                    .id_of(&NodeId::new(target, key))
                    .ok_or_else(|| WriteError::Internal(format!("{target} '{key}' has no row")))?;
                Value::String(id.to_string())
            }
            _ => value.clone(),
        };
        record.insert(name.clone(), value);
    }
    Ok(record)
}

fn row_id(record: &Record) -> Result<Uuid, WriteError> {
    record
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| WriteError::Internal("a stored record without an id".into()))
}

/// A created collection's audit fields are the hook's rows: the key map learns them, so a tree
/// item or a reference finds them (R33).
async fn learn_audit_fields(
    types: &ConfigTypes,
    apply: &ApplyContext,
    tx: &mut Tx<'_, '_>,
    collection: &NodeId,
) -> Result<(), WriteError> {
    let fields = types
        .collection(FIELDS)
        .ok_or_else(|| WriteError::Internal("fields is not a config type".into()))?;
    let separator = types.separator(FIELDS);
    let parent = apply
        .id_of(collection)
        .ok_or_else(|| WriteError::Internal("a created collection has no id".into()))?;
    let rows = core_metadata::store::find_by(tx, fields, "collectionId", &Value::String(parent.to_string())).await?;
    for row in rows {
        let Some(name) = row
            .get("name")
            .and_then(Value::as_str)
            .filter(|n| AUDIT_FIELDS.contains(n))
        else {
            continue;
        };
        let key = format!("{}{separator}{name}", collection.key);
        apply.stored(NodeId::new(FIELDS, &key), row_id(&row)?);
    }
    Ok(())
}

/// Runs `plan.ops` on `pipeline`, which carries `apply`. Returns the events to commit with.
///
/// # Errors
/// The first stage that refuses; the coordinator rolls everything back (R36).
pub async fn writes(
    pipeline: &Pipeline,
    tx: &mut Tx<'_, '_>,
    request: &Request<'_>,
    types: &ConfigTypes,
    plan: &Plan,
    apply: &ApplyContext,
) -> Result<Vec<PendingReceipt>, WriteError> {
    writes_by(pipeline, tx, request, None, types, plan, apply).await
}

/// [`writes`] with a second writer (kn-dev spec p4/03 C7, C29): each op on a type of `host`'s set
/// runs with `host`'s request (a module package's read-only catalogs, as the module host), every
/// other op with `request` (the consenting admin). Both carry `apply`, so history reads `APPLY`.
///
/// # Errors
/// As [`writes`].
pub async fn writes_by(
    pipeline: &Pipeline,
    tx: &mut Tx<'_, '_>,
    user: &Request<'_>,
    host: Option<(&Request<'_>, &BTreeSet<String>)>,
    types: &ConfigTypes,
    plan: &Plan,
    apply: &ApplyContext,
) -> Result<Vec<PendingReceipt>, WriteError> {
    let writer = |node: &NodeId| match host {
        Some((request, kinds)) if kinds.contains(&node.kind) => request,
        _ => user,
    };
    let mut pending = Vec::new();
    let id_of = |node: &NodeId| {
        apply
            .id_of(node)
            .ok_or_else(|| WriteError::Internal(format!("{node} has no row")))
    };
    for op in &plan.ops {
        match op {
            Op::Create { node, body } => {
                let collection = collection_of(types, node)?;
                provenance::drop_provenance(tx, &node.kind, &node.key).await?;
                let record = stored_form(collection, apply, body)?;
                let written = pipeline.create(tx, writer(node), collection, record).await?;
                apply.stored(node.clone(), row_id(&written.record)?);
                pending.extend(written.pending);
                if node.kind == COLLECTIONS {
                    learn_audit_fields(types, apply, tx, node).await?;
                }
            }
            Op::Update { node, body } => {
                let collection = collection_of(types, node)?;
                let record = stored_form(collection, apply, body)?;
                let written = pipeline
                    .update(tx, writer(node), collection, id_of(node)?, record)
                    .await?;
                pending.extend(written.pending);
            }
            Op::Remove { node, destructive } => {
                let collection = collection_of(types, node)?;
                let written = pipeline
                    .delete(tx, writer(node), collection, id_of(node)?, *destructive)
                    .await?;
                pending.extend(written.pending);
            }
            Op::Reset {
                node,
                body,
                package,
                version,
            } => {
                let collection = collection_of(types, node)?;
                let id = id_of(node)?;
                let record = stored_form(collection, apply, body)?;
                let written = pipeline.update(tx, writer(node), collection, id, record).await?;
                let hash = provenance::content_hash(collection, &written.record);
                provenance::record_reset(tx, package, &node.kind, id, version, &hash).await?;
                pending.extend(written.pending);
            }
        }
    }
    Ok(pending)
}

/// R37: reads the live item form of every affected item in the same transaction and compares
/// it with what the plan expected, by R12's classes.
///
/// # Errors
/// [`RunError::NotConverged`] on the first difference.
pub async fn converge(
    tx: &mut Tx<'_, '_>,
    types: &ConfigTypes,
    pipeline: &Pipeline,
    platform: &dyn PlatformRows,
    catalog: &FieldTypeCatalog,
    expected: &Expected,
) -> Result<(), RunError> {
    let live = config::load(tx, types, pipeline.hooks(), platform).await?;
    for (node, file) in expected {
        let item = live.items.get(node);
        match (file, item) {
            (None, None) => {}
            (None, Some(_)) | (Some(_), None) => return Err(RunError::NotConverged(node.clone())),
            (Some(file), Some(item)) => {
                let collection = collection_of(types, node)?;
                if desired_form(collection, catalog, file, Some(&item.content)) != item.content {
                    return Err(RunError::NotConverged(node.clone()));
                }
            }
        }
    }
    Ok(())
}
