//! The `migrate` step [`STEP`] (kn-dev spec p8/14 C2): an icon member that names no icon of the
//! set (R3) was stored before the write check (R4) existed, so each one is removed. The members are
//! the ones a config type's schema marks `x-kn-icon` (`core_metadata::icons::icon_attributes`:
//! routes, menus and their items, setup categories, hierarchy levels, collections, field and global
//! picklist values), found by the walker, so no table or member is named here.
//!
//! One labelled `PlatformTx` per tenant not `DECOMMISSIONED`, with the tenant's export guard;
//! every write goes through the pipeline as `Actor::Platform("migrate")`, an ordinary config write
//! in History with its `ConfigChanged` through the outbox. A top-level member becomes null; a
//! member inside a JSON value (a menu item's, a level's, a picklist value's) leaves its object. A
//! package row the tenant had not changed keeps reading as unchanged: its provenance hash moves to
//! the cleaned content. A tenant that fails is rolled back and named; the step fails once, after
//! the others ran. Rerun, it writes nothing.

use std::collections::BTreeMap;

use core_metadata::config::ConfigTypes;
use core_metadata::provenance::content_hash;
use core_metadata::schema::{Annotation, Found};
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Pipeline, PlatformWriter, Request};
use kn_db::migrate::{Failures, Step};
use kn_db::{Db, PlatformTx, TenantScope};
use kn_service::BoxError;
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

use super::retired_module_ui::{described, pipeline, restamp, tenant_scopes};

/// The step's name, in the report and in a failure.
pub const STEP: &str = "clear-unknown-icons";

/// The label of each tenant's transaction.
const TX: &str = "migrate: clear unknown icons";

/// The step: [`run`] with the report on `out`.
pub fn step(out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    Step::new(STEP, move |db| {
        let out = out.clone();
        Box::pin(async move { run(db, &*out).await })
    })
}

/// Every tenant not `DECOMMISSIONED`, each in its own labelled `PlatformTx`.
///
/// # Errors
/// A tenant that could not be cleaned, or a wiring problem.
pub(super) async fn run(db: &Db, out: &(dyn Fn(&str) + Send + Sync)) -> Result<(), Failures> {
    let one = |e: &dyn std::fmt::Display| {
        let mut failures = Failures::new();
        failures.push(format!("{STEP}: {e}"));
        failures
    };
    let scopes = tenant_scopes(db).await?;
    if scopes.is_empty() {
        return Ok(());
    }
    let pipeline = pipeline(db).await.map_err(|e| one(&e))?;
    let attributes = core_metadata::icons::icon_attributes(pipeline.registry());
    let types = ConfigTypes::new(pipeline.registry_arc());
    let mut failures = Failures::new();
    for scope in scopes {
        if let Err(problems) = tenant(db, &pipeline, &types, &attributes, &scope, out).await {
            for problem in problems {
                failures.push(format!("{STEP}: tenant {}: {problem}", scope.id()));
            }
        }
    }
    failures.into_result()
}

/// The attributes of `row` that change: each attribute holding an unknown icon, cleaned (`found`
/// is the walk of the row). `None` when every icon is of the set.
pub(crate) fn cleaned(row: &Record, found: &[Found]) -> Option<Record> {
    let mut body = Record::new();
    for f in found {
        let Annotation::Icon(name) = &f.annotation else {
            continue;
        };
        if core_metadata::icons::is_valid(name) {
            continue;
        }
        let mut segments = f.path.trim_start_matches('/').split('/').map(unescape);
        let Some(attribute) = segments.next() else { continue };
        let rest: Vec<String> = segments.collect();
        if rest.is_empty() {
            body.insert(attribute, Value::Null);
            continue;
        }
        let value = body
            .entry(attribute.clone())
            .or_insert_with(|| row.get(&attribute).cloned().unwrap_or(Value::Null));
        remove(value, &rest);
    }
    (!body.is_empty()).then_some(body)
}

fn unescape(segment: &str) -> String {
    segment.replace("~1", "/").replace("~0", "~")
}

/// Removes the member at `path` (segments below `value`) from its object.
fn remove(value: &mut Value, path: &[String]) {
    let Some((last, parents)) = path.split_last() else {
        return;
    };
    let mut at = value;
    for segment in parents {
        at = match at {
            Value::Object(map) => match map.get_mut(segment) {
                Some(next) => next,
                None => return,
            },
            Value::Array(items) => match segment.parse::<usize>().ok().and_then(|i| items.get_mut(i)) {
                Some(next) => next,
                None => return,
            },
            _ => return,
        };
    }
    if let Value::Object(map) = at {
        map.remove(last);
    }
}

fn report(out: &(dyn Fn(&str) + Send + Sync), scope: &TenantScope, collection: &str, id: Uuid) {
    let line = json!({
        "kind": "item",
        "step": STEP,
        "tenant": scope.id().as_uuid(),
        "collection": collection,
        "id": id,
        "action": "updated",
    });
    out(&line.to_string());
}

/// The platform transaction labelled [`TX`] that writes one tenant's rows, with its export guard
/// and the UI-input fence: the rows mix UI inputs (routes, setup categories) with compiler inputs
/// (collections, fields), and every writer takes export, then UI input, then metadata (spec p2/29
/// §8), so the fence comes before the first write.
async fn begin<'db>(db: &'db Db, scope: &TenantScope) -> Result<PlatformTx<'db>, BoxError> {
    let mut tx = db.begin_platform(TX).await?;
    let target = kn_db::ExportWriteTarget::existing(scope.clone(), kn_db::ExportGuardMode::RowExclusive);
    tx.export_write_guards(None, &[target]).await?;
    tx.ui_input_shared().await?;
    Ok(tx)
}

/// One tenant: every row of each type that marks an icon member, cleaned, committed together.
async fn tenant(
    db: &Db,
    pipeline: &Pipeline,
    types: &ConfigTypes,
    attributes: &BTreeMap<String, Vec<String>>,
    scope: &TenantScope,
    out: &(dyn Fn(&str) + Send + Sync),
) -> Result<(), Vec<String>> {
    let text = |e: &dyn std::fmt::Display| vec![e.to_string()];
    let registry = pipeline.registry();
    let request = Request::platform(PlatformWriter::MIGRATE, None, None);
    let mut tx = begin(db, scope).await.map_err(|e| text(&e))?;
    let t = scope.id();
    let mut pending = Vec::new();
    let mut lines = Vec::new();
    for kind in attributes.keys() {
        let Some(collection) = registry.get(kind) else { continue };
        let rows = store::list(&mut Tx::PlatformFor(&mut tx, t), collection)
            .await
            .map_err(|e| text(&e))?;
        for row in rows {
            let source = |_: &core_metadata::schema::Ref, _: &str, _: &str| None;
            let found = core_metadata::config::walk(types, kind, &row, &source);
            let Some(body) = cleaned(&row, &found) else { continue };
            let id = row
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| Uuid::parse_str(id).ok())
                .ok_or_else(|| vec![format!("{kind}: a row without an id")])?;
            let before = content_hash(collection, &row);
            let written = pipeline
                .update(&mut Tx::PlatformFor(&mut tx, t), &request, collection, id, body)
                .await
                .map_err(|e| vec![format!("{kind} {id}: {}", described(&e))])?;
            restamp(
                &mut tx,
                scope,
                collection,
                id,
                &before,
                &content_hash(collection, &written.record),
            )
            .await
            .map_err(|e| text(&e))?;
            pending.extend(written.pending);
            lines.push((kind.clone(), id));
        }
    }
    pipeline
        .emitter()
        .outbox()
        .commit_platform(tx, pending)
        .await
        .map_err(|e| text(&e))?;
    for (collection, id) in lines {
        report(out, scope, &collection, id);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
