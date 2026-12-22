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
//! - **delete guard**: records need confirmation (C12). A referenced collection is refused and
//!   its field rows are deleted through the pipeline by spec p2/08's reference guards (G2, G3),
//!   which replace C13 and this guard's own `prepare`.
//! - **delete effect**: the table is dropped (R20).

use std::sync::Arc;

use core_model::Collection;
use core_model::kernel::{COLLECTIONS, FIELD_TYPES, FIELDS};
use core_model::spec::{FieldSpec, audit_fields};
use core_storage::{definition, engine, plan};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_outbox::PendingReceipt;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::actor::PlatformWriter;
use crate::definitions::{
    Config, RESERVED_COLLECTION_NAME, invalid, is_user_collection, storage_error, tenant_tx, text, uuid,
};
use crate::error::{FieldError, WriteError};
use crate::history;
use crate::hooks::{
    DeleteEffect, DeleteGuard, EffectHook, HookContext, NormalizeHook, StoredRead, Trigger, ValidatorHook,
};
use crate::messages::render;
use crate::pipeline::Request;
use crate::store::{Record, Tx};
use crate::tree_scope;
use crate::{ledger, range_keys, related_lists, unique_constraints};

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

    /// `metadata.range-keys.max-per-collection` for the transaction's tenant (kn-dev spec p2/48 R2).
    async fn range_key_limit(&self, tx: &Tx<'_, '_>) -> Result<u64, WriteError> {
        let tenant = tx
            .tenant()
            .ok_or_else(|| WriteError::Internal("a collection write needs a tenant".to_owned()))?;
        let view = self
            .config
            .settings
            .tenant(tenant)
            .await
            .map_err(|_| WriteError::Internal("range key settings unavailable".to_owned()))?;
        Ok(view.u64_or(range_keys::MAX_PER_COLLECTION, range_keys::DEFAULT_MAX_PER_COLLECTION))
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
    // A collection name is a member name in `/api/me/permissions`' maps, so the JSON:API members
    // `links` and `relationships` cannot be collection names (spec p2/40 D7, C17).
    if matches!(name, "links" | "relationships") {
        return Some(invalid(
            field,
            format!("Collection name '{name}' is reserved and cannot be used"),
        ));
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
        range_keys::normalize(is_user_collection(before.unwrap_or(body)), api, before.is_none(), body)?;
        ledger::normalize(is_user_collection(before.unwrap_or(body)), api, body)?;
        related_lists::normalize(is_user_collection(before.unwrap_or(body)), api, before.is_none(), body)?;
        // Kn-dev spec p9/03 R13, R14. A system collection's settings are checked for an API
        // caller only: the package loader writes them.
        let user = is_user_collection(before.unwrap_or(body));
        if user || api {
            tree_scope::normalize(user, before, body, &mut errors);
        }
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

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // The row's kind decides which rules run. `name` is compared and echoed; `path` and
        // `currentVersion` are compared with the sent value.
        let mut reads = StoredRead::each(
            &Trigger::Field(unique_constraints::ATTRIBUTE.into()),
            COLLECTIONS,
            &["systemCollection"],
        );
        reads.extend(StoredRead::each(
            &Trigger::Field("inNewMenu".into()),
            COLLECTIONS,
            &["systemCollection"],
        ));
        reads.extend(StoredRead::each(
            &Trigger::Field(range_keys::ATTRIBUTE.into()),
            COLLECTIONS,
            &["systemCollection"],
        ));
        reads.extend(StoredRead::each(
            &Trigger::Field(ledger::ATTRIBUTE.into()),
            COLLECTIONS,
            &["systemCollection"],
        ));
        for attribute in [related_lists::RELATED_LISTS, related_lists::KEY_FIELDS] {
            reads.extend(StoredRead::each(
                &Trigger::Field(attribute.into()),
                COLLECTIONS,
                &["systemCollection"],
            ));
        }
        for field in ["name", "path", "currentVersion"] {
            reads.extend(StoredRead::each(
                &Trigger::Field(field.into()),
                COLLECTIONS,
                &["systemCollection", field],
            ));
        }
        for field in [tree_scope::SCOPE, tree_scope::READS] {
            reads.extend(StoredRead::each(
                &Trigger::Field(field.into()),
                COLLECTIONS,
                &["systemCollection", tree_scope::SCOPE, tree_scope::READS],
            ));
        }
        reads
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
                // Kn-dev spec p8/27 R10: a system collection cannot be in the New menu.
                return Ok(if after.get("inNewMenu") == Some(&Value::Bool(true)) {
                    vec![FieldError::new(
                        "inNewMenu",
                        "systemCollection",
                        "A system collection is not offered in the New menu",
                    )]
                } else {
                    Vec::new()
                });
            }
            // Spec p2/05 → Unique constraints contract.
            let mut errors = Vec::new();
            if before.map(unique_constraints::items) != Some(unique_constraints::items(after)) {
                let catalog = crate::fields::tenant_catalog(context.registry, tx).await?;
                let name = text(after, "name").unwrap_or_default().to_owned();
                errors = unique_constraints::problems(tx, &catalog, uuid(after, "id"), &name, after).await?;
            }
            // Kn-dev spec p2/48.
            if before.map(range_keys::items) != Some(range_keys::items(after)) {
                let catalog = crate::fields::tenant_catalog(context.registry, tx).await?;
                let name = text(after, "name").unwrap_or_default().to_owned();
                let limit = self.range_key_limit(tx).await?;
                errors.extend(range_keys::problems(tx, &catalog, uuid(after, "id"), &name, after, limit).await?);
            }
            // Kn-dev spec p8/23 R2, R8.
            let changed = |attribute: &str| before.map(|b| b.get(attribute)) != Some(after.get(attribute));
            let (lists, keys) = (
                changed(related_lists::RELATED_LISTS),
                changed(related_lists::KEY_FIELDS),
            );
            if lists || keys {
                errors.extend(related_lists::problems(tx, context.registry, after, lists, keys).await?);
                // Kn-dev spec p8/24 R19: once the lists' own shape holds.
                if lists && errors.is_empty() {
                    let name = text(after, "name").unwrap_or_default().to_owned();
                    errors
                        .extend(related_lists::when_problems(&self.config.settings, &context, tx, &name, after).await?);
                }
            }
            // Kn-dev spec p10/04 R1.
            if before.map(|b| b.get(ledger::ATTRIBUTE)) != Some(after.get(ledger::ATTRIBUTE)) {
                let name = text(after, "name").unwrap_or_default().to_owned();
                errors.extend(ledger::problems(tx, uuid(after, "id"), &name, before, after).await?);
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
            } else if field.as_ref().and_then(|f| text(f, "fieldType")) == Some("MONEY") {
                // Kn-dev spec p10/03 R9.
                errors.push(FieldError::new(
                    "displayFieldId",
                    "moneyKey",
                    "A MONEY field cannot be the display field: a name is text",
                ));
            } else if field.as_ref().is_some_and(crate::protection::is_protected) {
                // Spec p2/21 R13.
                errors.push(invalid(
                    "displayFieldId",
                    "A protected field cannot be the display field",
                ));
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        let unique = Trigger::Field(unique_constraints::ATTRIBUTE.into());
        let display = Trigger::Field("displayFieldId".into());
        // Spec p2/21 R13: the refusal reads the candidate's protection.
        let protected = StoredRead::each(
            &display,
            FIELDS,
            &[
                crate::protection::ENCRYPTED,
                crate::protection::CLASSIFICATION,
                "fieldType",
            ],
        );
        let mut reads = StoredRead::each(
            &unique,
            COLLECTIONS,
            &["systemCollection", "name", unique_constraints::ATTRIBUTE],
        );
        reads.extend(protected);
        // Kn-dev spec p8/23 R2, R8: the related lists and key fields read the collections and
        // fields they name.
        for attribute in [related_lists::RELATED_LISTS, related_lists::KEY_FIELDS] {
            let trigger = Trigger::Field(attribute.into());
            reads.extend(StoredRead::each(&trigger, COLLECTIONS, &["systemCollection", "name"]));
            reads.extend(StoredRead::each(
                &trigger,
                FIELDS,
                &[
                    "collectionId",
                    "name",
                    "active",
                    "fieldType",
                    "relationshipType",
                    "referenceTarget",
                    "systemMaintained",
                    // Kn-dev spec p8/24 R19: `visibleWhen` compiles over the parent's fields.
                    "columnName",
                    "formula",
                    crate::protection::ENCRYPTED,
                    crate::protection::CLASSIFICATION,
                ],
            ));
        }
        // Kn-dev spec p2/48: the range keys' checks read the same.
        let range = Trigger::Field(range_keys::ATTRIBUTE.into());
        reads.extend(StoredRead::each(
            &range,
            COLLECTIONS,
            &["systemCollection", "name", range_keys::ATTRIBUTE],
        ));
        reads.extend(StoredRead::each(
            &range,
            FIELDS,
            &[
                "collectionId",
                "name",
                "fieldType",
                "columnName",
                "required",
                crate::protection::ENCRYPTED,
                crate::protection::CLASSIFICATION,
            ],
        ));
        reads.extend(StoredRead::each(&range, FIELD_TYPES, &["key", "storageType"]));
        // Kn-dev spec p10/04: the ledger's checks read the same fields and the collection's seal rules.
        let ledger_trigger = Trigger::Field(ledger::ATTRIBUTE.into());
        reads.extend(StoredRead::each(
            &ledger_trigger,
            COLLECTIONS,
            &["systemCollection", "name", ledger::ATTRIBUTE],
        ));
        reads.extend(StoredRead::each(
            &ledger_trigger,
            FIELDS,
            &[
                "collectionId",
                "name",
                "fieldType",
                "required",
                "money",
                crate::protection::CLASSIFICATION,
            ],
        ));
        reads.extend(StoredRead::each(&ledger_trigger, "seal-rules", &["collectionId"]));
        reads.extend(StoredRead::each(
            &unique,
            FIELDS,
            &[
                "collectionId",
                "name",
                "fieldType",
                "columnName",
                "required",
                crate::protection::ENCRYPTED,
                crate::protection::CLASSIFICATION,
            ],
        ));
        reads.extend(StoredRead::each(&unique, FIELD_TYPES, &["key", "storageType"]));
        reads.extend(StoredRead::each(
            &display,
            COLLECTIONS,
            &["systemCollection", "displayFieldId"],
        ));
        reads.push(StoredRead::new(display, FIELDS, "collectionId"));
        reads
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
        json!(spec.reference.as_ref().map(|r| r.target().to_owned())),
    );
    row.insert(
        "relationshipName".into(),
        json!(spec.reference.as_ref().and_then(|r| r.relationship_name.clone())),
    );
    row.insert("fieldOrder".into(), json!(order));
    row.insert("systemMaintained".into(), json!(true));
    row
}

/// `active` of a `collections` record, `true` when absent.
fn flag_or_true(record: &Record) -> bool {
    record.get("active").and_then(Value::as_bool).unwrap_or(true)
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
                        let tree = tree_scope::tree_of(stored);
                        engine::apply(tenant, self.config.lock_timeout.get(), &plan::create_table(&name, tree))
                            .await
                            .map_err(|e| storage_error(e, &name, None))?;
                        definition::mark_created(tenant, id).await?;
                    }
                    let fields = context
                        .registry
                        .get(FIELDS)
                        .ok_or_else(|| WriteError::Internal("no fields collection".into()))?;
                    let request = Request::platform(PlatformWriter::DEFINITIONS, context.correlation_id, None);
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
                    range_keys::apply(tx, context.registry, lock_timeout, id, &name, None, stored).await?;
                    pending.extend(
                        ledger::apply(&context, tx, context.registry, lock_timeout, id, &name, None, stored).await?,
                    );
                    Ok(pending)
                }
                Some(previous) => {
                    let lock_timeout = self.config.lock_timeout.get();
                    tree_scope::apply(tx, lock_timeout, &name, previous, stored).await?;
                    unique_constraints::apply(tx, context.registry, lock_timeout, id, &name, Some(previous), stored)
                        .await?;
                    range_keys::apply(tx, context.registry, lock_timeout, id, &name, Some(previous), stored).await?;
                    let ledger_pending = ledger::apply(
                        &context,
                        tx,
                        context.registry,
                        lock_timeout,
                        id,
                        &name,
                        Some(previous),
                        stored,
                    )
                    .await?;
                    if !history::changed_fields(context.collection, previous, stored).is_empty() {
                        definition::bump_version(tenant_tx(tx)?, id).await?;
                    }
                    // Spec p2/32 §9.5: a display field moved or a reactivation enqueues; a
                    // deactivation purges the collection.
                    let reactivated = previous.get("active") == Some(&Value::Bool(false)) && flag_or_true(stored);
                    let display_moved = previous.get("displayFieldId") != stored.get("displayFieldId");
                    let catalog = crate::fields::tenant_catalog(context.registry, tx).await?;
                    crate::search_index::reconcile(tenant_tx(tx)?, id, &catalog, reactivated || display_moved).await?;
                    Ok(ledger_pending)
                }
            }
        }
        .boxed()
    }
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
            let name = text(record, "name").unwrap_or_default();
            // C12. (C13 is spec p2/08's G2, a reference guard of every config type; the nested
            // field deletes are its G3.)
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

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // The answer's count is of the rows of the table `name` names.
        StoredRead::each(&Trigger::Delete, COLLECTIONS, &["systemCollection", "name"])
    }
}

impl DeleteEffect for CollectionRules {
    fn after_delete<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        deleted: &'a Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            if !is_user_collection(deleted) {
                return Ok(());
            }
            let name = text(deleted, "name").unwrap_or_default().to_owned();
            let id = uuid(deleted, "id").ok_or_else(|| WriteError::Internal("a collection without an id".into()))?;
            let tenant = tenant_tx(tx)?;
            let ops = crate::fields::public_later(&context, vec![plan::drop_table(&name)]);
            engine::apply(tenant, self.config.lock_timeout.get(), &ops)
                .await
                .map_err(|e| storage_error(e, &name, None))?;
            // Spec p2/32 §9.5: its index rows, failed records, coverage and jobs.
            core_storage::search::purge_collection(tenant, id).await?;
            // Spec p2/30 R8: no foreign key does this, and the drop's lock waited for writers.
            history::data::remove_collection(tenant, id).await
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests;
