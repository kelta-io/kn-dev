//! The `migrate` step [`STEP`] (kn-dev spec p8/45 R20): a document's and a form's formats were a
//! language of their own (`{"style": "decimal", …}`); they are `value-format.v1` now, and a
//! boolean's two words are `labels` beside it. Every stored one is rewritten by the spec's table
//! ([`rewrite`]), in live `document_template` and `form_template` rows and in every
//! `form_template_revision.definition`.
//!
//! One labelled `PlatformTx` per tenant not `DECOMMISSIONED`, with the tenant's export guard. **It
//! writes directly**, and changes formats only: the pipeline would run the forms' save check, which
//! draws the form, and a migration has no renderer. So it makes no version. It sends the
//! `ConfigChanged` of each template it changed, and a package row the tenant had not changed keeps
//! reading as unchanged. No answer, signed file or digest is touched. A tenant that fails is rolled
//! back and named; the step fails once, after the others ran. Rerun, it writes nothing.

use std::collections::BTreeMap;
use std::sync::Arc;

use core_events::{ConfigChange, ConfigChanged, emit_platform_config_changed};
use core_metadata::provenance::content_hash;
use core_metadata::store::{self, Record, Tx};
use core_model::SystemCollectionRegistry;
use core_outbox::Emitter;
use kn_db::migrate::{Failures, Step};
use kn_db::{Db, PlatformTx, TenantScope};
use kn_nats::EventContext;
use kn_outbox::EventScope;
use kn_service::BoxError;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::retired_module_ui::{restamp, tenant_scopes};
use crate::form_documents::store as forms;

/// The step's name, in the report and in a failure.
pub const STEP: &str = "document-value-formats";

/// The label of each tenant's transaction.
const TX: &str = "migrate: document value formats";

const DOCUMENTS: &str = "document-templates";
const FORMS: &str = "form-templates";

/// A collection, the attributes that hold formats with their columns, and the statement that writes them.
type Template = (&'static str, &'static [(&'static str, &'static str)], &'static str);

const TEMPLATES: [Template; 2] = [
    (
        DOCUMENTS,
        &[
            ("fileName", "file_name"),
            ("header", "header"),
            ("footer", "footer"),
            ("firstPage", "first_page"),
            ("body", "body"),
        ],
        "UPDATE document_template SET file_name = $3, header = $4, footer = $5, first_page = $6, body = $7, \
         updated_at = now() WHERE tenant_id = $1 AND id = $2",
    ),
    (
        FORMS,
        &[("fileName", "file_name"), ("fields", "fields")],
        "UPDATE form_template SET file_name = $3, fields = $4, updated_at = now() WHERE tenant_id = $1 AND id = $2",
    ),
];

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
/// A tenant that could not be rewritten, or a wiring problem.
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
    let registry = crate::wiring::registry().map_err(|problems| one(&problems.join("; ")))?;
    let outbox = kn_outbox::Outbox::connect(db).await.map_err(|e| one(&e))?;
    let emitter = Emitter::new(outbox, || None);
    let mut failures = Failures::new();
    for scope in scopes {
        match tenant(db, &registry, &emitter, &scope).await {
            Ok(lines) => lines.iter().for_each(|(kind, id)| report(out, &scope, kind, *id)),
            Err(e) => failures.push(format!("{STEP}: tenant {}: {e}", scope.id())),
        }
    }
    failures.into_result()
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

/// One tenant, in one transaction: what was written, by collection and id.
async fn tenant(
    db: &Db,
    registry: &SystemCollectionRegistry,
    emitter: &Emitter,
    scope: &TenantScope,
) -> Result<Vec<(&'static str, Uuid)>, BoxError> {
    let t = scope.id();
    let mut tx: PlatformTx<'_> = db.begin_platform(TX).await?;
    let target = kn_db::ExportWriteTarget::existing(scope.clone(), kn_db::ExportGuardMode::RowExclusive);
    tx.export_write_guards(None, &[target]).await?;
    let mut lines = Vec::new();
    let mut pending = Vec::new();
    for (name, attributes, update) in TEMPLATES {
        let collection = registry.get(name).ok_or_else(|| format!("no collection {name}"))?;
        for row in store::list(&mut Tx::PlatformFor(&mut tx, t), collection).await? {
            let Some(changed) = rewritten(&row, attributes.iter().map(|(name, _)| *name)) else {
                continue;
            };
            let id = row
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| Uuid::parse_str(id).ok())
                .ok_or_else(|| format!("{name}: a row without an id"))?;
            let before = content_hash(collection, &row);
            let mut after = row;
            let fields: Vec<String> = changed.keys().cloned().collect();
            after.extend(changed);
            let mut query = sqlx::query(update).bind(t.as_uuid()).bind(id);
            for (attribute, _) in attributes {
                query = query.bind(after.get(*attribute).filter(|value| !value.is_null()).cloned());
            }
            query.execute(tx.conn()).await?;
            restamp(
                &mut tx,
                scope,
                collection,
                id,
                &before,
                &content_hash(collection, &after),
            )
            .await?;
            let event = ConfigChanged {
                collection: name.to_owned(),
                record_id: id,
                change: ConfigChange::Updated,
                version: None,
                changed_fields: fields,
                parents: BTreeMap::new(),
            };
            let context = EventContext::default();
            pending.push(emit_platform_config_changed(emitter, &mut tx, EventScope::Tenant(t), &context, event).await?);
            lines.push((name, id));
        }
    }
    for (id, definition) in forms::revision_definitions(&mut tx, t).await? {
        let Value::Object(definition) = definition else {
            continue;
        };
        if let Some(changed) = rewritten(&definition, ["fileName", "fields"].into_iter()) {
            let mut definition = definition;
            definition.extend(changed);
            forms::set_revision_definition(&mut tx, t, id, &Value::Object(definition)).await?;
            lines.push(("form-template-revisions", id));
        }
    }
    emitter.outbox().commit_platform(tx, pending).await?;
    Ok(lines)
}

/// Each of `attributes` of `row` that holds an old format, rewritten; `None` when none does.
fn rewritten<'a>(row: &Record, attributes: impl Iterator<Item = &'a str>) -> Option<Record> {
    let changed: Record = attributes
        .filter_map(|name| {
            let mut value = row.get(name)?.clone();
            rewrite(&mut value).then(|| (name.to_owned(), value))
        })
        .collect();
    (!changed.is_empty()).then_some(changed)
}

/// Rewrites every old format below `value`; whether there was one. A `format` is the only member
/// that held one, and an old one is told by its `style`, which `value-format.v1` has not.
pub(crate) fn rewrite(value: &mut Value) -> bool {
    match value {
        Value::Array(items) => items.iter_mut().fold(false, |any, item| rewrite(item) | any),
        Value::Object(node) => {
            let mut any = false;
            if let Some(Value::Object(old)) = node.get("format")
                && let Some(new) = converted(old)
            {
                any = true;
                match new {
                    Converted::Format(format) => node.insert("format".to_owned(), format),
                    Converted::Labels(labels) => {
                        node.remove("format");
                        node.insert("labels".to_owned(), labels)
                    }
                };
            }
            node.values_mut().fold(any, |any, item| rewrite(item) | any)
        }
        _ => false,
    }
}

enum Converted {
    Format(Value),
    Labels(Value),
}

/// The spec's table (§3, R20): `old` as a `value-format.v1`, or a boolean's words.
fn converted(old: &Map<String, Value>) -> Option<Converted> {
    let mut new = Map::new();
    let mut take = |from: &str, to: &str| {
        if let Some(value) = old.get(from) {
            new.insert(to.to_owned(), value.clone());
        }
    };
    let style = old.get("style")?.as_str()?;
    match style {
        "decimal" | "percent" => {
            take("minFractionDigits", "minDigits");
            take("maxFractionDigits", "digits");
            take("grouping", "grouping");
            // Today's formatter shows up to six digits; a `number` without `digits` shows three.
            let least = old.get("minFractionDigits").and_then(Value::as_u64).unwrap_or(0);
            new.entry("digits").or_insert_with(|| json!(least.max(6)));
            if style == "percent" {
                new.insert("kind".to_owned(), json!("percent"));
                new.insert("scale".to_owned(), json!("points"));
            } else {
                new.insert("kind".to_owned(), json!("number"));
            }
        }
        "currency" => {
            take("display", "currencyDisplay");
            take("currency", "currency");
            new.insert("kind".to_owned(), json!("currency"));
        }
        "date" | "datetime" => {
            take("length", "dateForm");
            new.insert("kind".to_owned(), json!(style));
            if style == "datetime" {
                new.insert("time".to_owned(), json!(true));
            }
        }
        "time" => {
            new.insert("kind".to_owned(), json!("datetime"));
            new.insert("dateForm".to_owned(), json!("time"));
        }
        "boolean" => {
            take("true", "true");
            take("false", "false");
            return Some(Converted::Labels(Value::Object(new)));
        }
        _ => return None,
    }
    Some(Converted::Format(Value::Object(new)))
}

#[cfg(test)]
mod tests;
