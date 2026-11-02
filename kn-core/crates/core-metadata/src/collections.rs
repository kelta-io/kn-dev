//! The `collections` rules of a user collection (spec p1/07 §2, §3): R1–R7, C8, C10, C12–C14,
//! C16, C19, C22, and its table (DDL engine contract).
//!
//! - **normalize** (stage 6): the name rules (R1, R2, C8, R6) on create, before the generic
//!   checks so their detail wins; the name is immutable (R5, C10); `path` and `currentVersion`
//!   are platform-set (R3, C19); `uniqueConstraints` `null` is `[]`, and a system collection takes
//!   none (spec p2/05).
//! - **validator** (stage 8): `displayFieldId` names a field of this collection (C22); the
//!   `uniqueConstraints` items name usable fields (spec p2/05, [`unique_constraints`]).
//! - **effect** (stage 10b): on create, the table, then the four audit field rows through the
//!   pipeline (C16); on update, the definition version (C19); on both, the unique keys' indexes
//!   (spec p2/05).
//! - **delete guard**: a referenced collection is refused (C13); records need confirmation
//!   (C12); then `prepare` deletes its field rows through the pipeline.
//! - **delete effect**: the table is dropped (R20).

use std::sync::Arc;

use core_model::kernel::FIELDS;
use core_model::spec::{FieldSpec, audit_fields};
use core_storage::{definition, engine, plan};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_outbox::PendingReceipt;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::definitions::{
    COLLECTION_REFERENCED, Config, DEFINITIONS, RESERVED_COLLECTION_NAME, invalid, is_user_collection, storage_error,
    tenant_tx, text, uuid,
};
use crate::error::{FieldError, WriteError};
use crate::history;
use crate::hooks::{DeleteEffect, DeleteGuard, EffectHook, HookContext, NormalizeHook, ValidatorHook};
use crate::messages::render;
use crate::pipeline::Request;
use crate::store::{Record, Tx, on_conn};
use crate::unique_constraints;

/// The longest collection name: a Postgres identifier (C8).
pub const MAX_NAME_BYTES: usize = 63;

/// The collection rules, bound by [`crate::definitions::bind`].
#[derive(Debug)]
pub struct CollectionRules {
    config: Arc<Config>,
}

impl CollectionRules {
    /// Rules reading `config`.
    pub fn new(config: Arc<Config>) -> Self {
        Self { config }
    }

    /// Whether `name` is reserved: a system collection served to the tenant, or a first path
    /// segment of a core `/api/` route that is not a collection route (C14).
    fn reserved(&self, context: &HookContext<'_>, name: &str) -> bool {
        self.config.reserved_segments.contains(name) || context.registry.get(name).is_some()
    }
}

/// `^[a-z][a-z0-9_-]*$` (R2).
fn name_matches(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// The first problem with collection name `value` (R1, R2, C8, R6), on `field`.
pub fn name_error(value: Option<&Value>, field: &str, reserved: &dyn Fn(&str) -> bool) -> Option<FieldError> {
    let name = match value {
        None | Some(Value::Null) => return Some(invalid(field, "Collection name is required")),
        Some(Value::String(s)) if s.trim().is_empty() => return Some(invalid(field, "Collection name is required")),
        Some(Value::String(s)) => s.as_str(),
        // Not a string: the generic type check reports it.
        Some(_) => return None,
    };
    if !name_matches(name) {
        return Some(invalid(
            field,
            "Collection name must start with a lowercase letter and contain only lowercase letters, numbers, \
             underscores, and hyphens",
        ));
    }
    if name.len() > MAX_NAME_BYTES {
        return Some(invalid(field, "Collection name must be at most 63 characters"));
    }
    if reserved(name) {
        return Some(FieldError::new(
            field,
            RESERVED_COLLECTION_NAME,
            format!("Collection name '{name}' is reserved by the platform API (/api/{name}); choose another name"),
        ));
    }
    None
}

fn system_maintained(field: &str) -> FieldError {
    FieldError::new(
        field,
        "systemMaintained",
        render("systemMaintained", &[("field", field), ("collection", "collections")]),
    )
}

/// A platform-set value (R3, C19): absent or equal to `expected` is accepted (and stored as
/// `expected`); another value from an API caller is refused.
fn platform_set(body: &mut Record, field: &str, expected: Value, api: bool, errors: &mut Vec<FieldError>) {
    let same = |sent: &Value| match (sent, &expected) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (a, b) => a == b,
    };
    match body.get(field) {
        Some(sent) if !sent.is_null() && !same(sent) && api => errors.push(system_maintained(field)),
        Some(sent) if !sent.is_null() && !same(sent) => {}
        _ => {
            body.insert(field.to_owned(), expected);
        }
    }
}

impl NormalizeHook for CollectionRules {
    fn normalize<'a>(
        &'a self,
        context: HookContext<'a>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        let api = context.actor.is_api_caller();
        let mut errors = Vec::new();
        unique_constraints::normalize(is_user_collection(before.unwrap_or(body)), api, before.is_none(), body)?;
        match before {
            None => {
                if !is_user_collection(body) {
                    return Ok(());
                }
                if let Some(error) = name_error(body.get("name"), "name", &|n| self.reserved(&context, n)) {
                    return Err(WriteError::field(error));
                }
                let name = text(body, "name").unwrap_or_default().to_owned();
                platform_set(body, "path", json!(format!("/api/{name}")), api, &mut errors);
                platform_set(body, "currentVersion", json!(1), api, &mut errors);
            }
            Some(before) => {
                if !is_user_collection(before) {
                    return Ok(());
                }
                let stored = text(before, "name").unwrap_or_default();
                if let Some(sent) = body.get("name").filter(|v| !v.is_null())
                    && sent.as_str() != Some(stored)
                {
                    errors.push(FieldError::new(
                        "name",
                        "immutable",
                        format!(
                            "Collection name cannot be changed after creation (it is '{stored}'); change the display \
                             name instead"
                        ),
                    ));
                }
                for field in ["path", "currentVersion"] {
                    let expected = before.get(field).cloned().unwrap_or(Value::Null);
                    let mut probe = body.clone();
                    platform_set(&mut probe, field, expected, api, &mut errors);
                    body.remove(field);
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(WriteError::Validation(errors))
        }
    }
}

impl ValidatorHook for CollectionRules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            if !is_user_collection(before.unwrap_or(after)) {
                return Ok(Vec::new());
            }
            // Spec p2/05 → Unique constraints contract.
            let mut errors = Vec::new();
            if before.map(unique_constraints::items) != Some(unique_constraints::items(after)) {
                let catalog = crate::fields::tenant_catalog(context.registry, tx).await?;
                let name = text(after, "name").unwrap_or_default().to_owned();
                errors = unique_constraints::problems(tx, &catalog, uuid(after, "id"), &name, after).await?;
            }
            // C22.
            let Some(display) = uuid(after, "displayFieldId") else {
                return Ok(errors);
            };
            if before.and_then(|b| uuid(b, "displayFieldId")) == Some(display) {
                return Ok(errors);
            }
            let wrong = || {
                vec![invalid(
                    "displayFieldId",
                    "Display field must be a field of this collection",
                )]
            };
            let Some(id) = uuid(after, "id") else {
                errors.extend(wrong());
                return Ok(errors);
            };
            let fields = context
                .registry
                .get(FIELDS)
                .ok_or_else(|| WriteError::Internal("no fields collection".into()))?;
            let field = crate::store::find(tx, fields, display, false).await?;
            if field.as_ref().and_then(|f| uuid(f, "collectionId")) != Some(id) {
                errors.extend(wrong());
            }
            Ok(errors)
        }
        .boxed()
    }
}

/// The `fields` row of audit field `spec` at `order` of collection `collection_id` (C16): the
/// field rules fill its column, type and reference attributes.
fn audit_row(collection_id: Uuid, order: usize, spec: &FieldSpec) -> Record {
    let mut row = Record::new();
    row.insert("collectionId".into(), json!(collection_id.to_string()));
    row.insert("name".into(), json!(spec.name));
    row.insert("displayName".into(), json!(spec.label()));
    row.insert("fieldType".into(), json!(spec.type_key));
    row.insert("description".into(), json!(spec.description));
    row.insert(
        "referenceTarget".into(),
        json!(spec.reference.as_ref().map(|r| r.collection.clone())),
    );
    row.insert(
        "relationshipName".into(),
        json!(spec.reference.as_ref().and_then(|r| r.relationship_name.clone())),
    );
    row.insert("fieldOrder".into(), json!(order));
    row.insert("systemMaintained".into(), json!(true));
    row
}

impl EffectHook for CollectionRules {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            if !is_user_collection(stored) {
                return Ok(Vec::new());
            }
            let id = uuid(stored, "id").ok_or_else(|| WriteError::Internal("a collection without an id".into()))?;
            let name = text(stored, "name").unwrap_or_default().to_owned();
            match previous {
                None => {
                    {
                        let tenant = tenant_tx(tx)?;
                        engine::apply(tenant, self.config.lock_timeout.get(), &plan::create_table(&name))
                            .await
                            .map_err(|e| storage_error(e, &name, None))?;
                        definition::mark_created(tenant, id).await?;
                    }
                    let fields = context
                        .registry
                        .get(FIELDS)
                        .ok_or_else(|| WriteError::Internal("no fields collection".into()))?;
                    let request = Request {
                        actor: &DEFINITIONS,
                        correlation_id: context.correlation_id,
                    };
                    let mut pending = Vec::new();
                    for (order, spec) in audit_fields().iter().enumerate() {
                        let written = context
                            .pipeline
                            .create(tx, &request, fields, audit_row(id, order, spec))
                            .await?;
                        pending.extend(written.pending);
                    }
                    let lock_timeout = self.config.lock_timeout.get();
                    unique_constraints::apply(tx, context.registry, lock_timeout, id, &name, None, stored).await?;
                    Ok(pending)
                }
                Some(previous) => {
                    let lock_timeout = self.config.lock_timeout.get();
                    unique_constraints::apply(tx, context.registry, lock_timeout, id, &name, Some(previous), stored)
                        .await?;
                    if !history::changed_fields(context.collection, previous, stored).is_empty() {
                        definition::bump_version(tenant_tx(tx)?, id).await?;
                    }
                    Ok(Vec::new())
                }
            }
        }
        .boxed()
    }
}

/// The other collections' fields that reference collection `id` (named `name`): (field id,
/// collection name, field name).
async fn referencing(tx: &mut Tx<'_, '_>, id: Uuid, name: &str) -> Result<Vec<(Uuid, String, String)>, WriteError> {
    let tenant = tx
        .tenant()
        .ok_or_else(|| WriteError::Internal("a tenant transaction".into()))?;
    let query = sqlx::query_as::<_, (Uuid, String, String)>(
        "SELECT f.id, c.name, f.name FROM field f \
         JOIN collection c ON c.tenant_id = f.tenant_id AND c.id = f.collection_id \
         WHERE f.tenant_id = $1 AND f.collection_id <> $2 \
           AND (f.reference_collection_id = $2 OR f.reference_target = $3) \
         ORDER BY c.name, f.name",
    )
    .bind(tenant.as_uuid())
    .bind(id)
    .bind(name);
    Ok(on_conn!(tx, |conn| query.fetch_all(conn).await)?)
}

impl DeleteGuard for CollectionRules {
    fn check<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if !is_user_collection(record) {
                return Ok(());
            }
            let id = uuid(record, "id").ok_or_else(|| WriteError::Internal("a collection without an id".into()))?;
            let name = text(record, "name").unwrap_or_default();
            // C13.
            let referencing = referencing(tx, id, name).await?;
            if !referencing.is_empty() {
                let list: Vec<String> = referencing.iter().map(|(_, c, f)| format!("{c}.{f}")).collect();
                let mut meta = Map::new();
                meta.insert(
                    "fields".into(),
                    json!(referencing.iter().map(|(id, _, _)| id.to_string()).collect::<Vec<_>>()),
                );
                return Err(WriteError::Conflict {
                    code: COLLECTION_REFERENCED,
                    detail: format!(
                        "Collection '{name}' is referenced by {}; delete or change those fields first",
                        list.join(", ")
                    ),
                    meta,
                });
            }
            // C12.
            if !confirmed {
                let records = engine::count(tenant_tx(tx)?, name, &[]).await?;
                if records > 0 {
                    let mut meta = Map::new();
                    meta.insert("records".into(), json!(records));
                    return Err(WriteError::ConfirmationRequired {
                        detail: format!(
                            "Deleting this collection would permanently destroy {records} records. Retry with \
                             ?confirmDestructive=true to confirm."
                        ),
                        meta,
                    });
                }
            }
            Ok(())
        }
        .boxed()
    }

    fn prepare<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            if !is_user_collection(record) {
                return Ok(Vec::new());
            }
            let id = uuid(record, "id").ok_or_else(|| WriteError::Internal("a collection without an id".into()))?;
            let tenant = tx
                .tenant()
                .ok_or_else(|| WriteError::Internal("a tenant transaction".into()))?;
            let query = sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM field WHERE tenant_id = $1 AND collection_id = $2 \
                 ORDER BY field_order DESC NULLS FIRST, name DESC",
            )
            .bind(tenant.as_uuid())
            .bind(id);
            let ids: Vec<Uuid> = on_conn!(tx, |conn| query.fetch_all(conn).await)?;
            let fields = context
                .registry
                .get(FIELDS)
                .ok_or_else(|| WriteError::Internal("no fields collection".into()))?;
            let request = Request {
                actor: &DEFINITIONS,
                correlation_id: context.correlation_id,
            };
            let mut pending = Vec::new();
            for field in ids {
                let written = context.pipeline.delete(tx, &request, fields, field, true).await?;
                pending.extend(written.pending);
            }
            Ok(pending)
        }
        .boxed()
    }
}

impl DeleteEffect for CollectionRules {
    fn after_delete<'a>(
        &'a self,
        _context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        deleted: &'a Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if !is_user_collection(deleted) {
                return Ok(());
            }
            let name = text(deleted, "name").unwrap_or_default().to_owned();
            engine::apply(
                tenant_tx(tx)?,
                self.config.lock_timeout.get(),
                &[plan::drop_table(&name)],
            )
            .await
            .map_err(|e| storage_error(e, &name, None))
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests;
