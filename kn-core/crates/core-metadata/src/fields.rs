//! The `fields` rules of a user collection's fields (spec p1/07 §2, §3): R8–R13, R18, C6–C9,
//! C11, C15–C18, C23, and its column (DDL engine contract).
//!
//! - **defaults** (stage 6, create): a field on a system collection is refused (C15); the name
//!   rules (R8–R10); the type resolves to its canonical key (R11, R12); the column is set once
//!   (C6, C8); the derived reference attributes and the reference target (R18, C17, C18); a
//!   missing `fieldOrder` goes last.
//! - **normalize** (stage 6, update): an alias of the stored type is stored canonical; `indexed`
//!   follows `uniqueConstraint`; derived attributes refuse another value (C17).
//! - **validator** (stage 8): audit field rows refuse API writes (C16); name, type and
//!   reference target are immutable (C9); a duplicate name or a column clash is refused (C7).
//! - **effect** (stage 10b): the column and its key and indexes on create, the unique index on a
//!   `uniqueConstraint` change (C23), and the definition version.
//! - **delete guard**: audit field rows refuse API deletes (C16); stored values need
//!   confirmation (C11). **delete effect**: the column is dropped.

use std::sync::Arc;

use core_catalogs::{FieldTypeCatalog, FieldTypeEntry, Relationship};
use core_model::Collection;
use core_model::kernel::{COLLECTIONS, FIELD_TYPES, FIELDS};
use core_model::registry::RESERVED_FIELD_NAMES;
use core_model::spec::AUDIT_FIELDS;
use core_storage::naming::{MAX_IDENTIFIER_BYTES, column_name, is_system_column};
use core_storage::{PlanError, StorageError, UserField, definition, engine, plan};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::DdlOp;
use kn_outbox::PendingReceipt;
use serde_json::{Map, Value, json};

use crate::definitions::{
    COLUMN_NAME_CONFLICT, Config, DEFINITIONS, collection_row, flag, invalid, is_user_collection, storage_error,
    tenant_tx, text, uuid,
};
use crate::error::{FieldError, WriteError};
use crate::history;
use crate::hooks::{
    DefaultsHook, DeleteEffect, DeleteGuard, EffectHook, HookContext, NormalizeHook, StoredRead, Trigger, ValidatorHook,
};
use crate::messages::render;
use crate::protection;
use crate::store::{self, Record, Tx, on_conn};

/// The field rules, bound by [`crate::definitions::bind`].
#[derive(Debug)]
pub struct FieldRules {
    config: Arc<Config>,
}

impl FieldRules {
    /// Rules reading `config`.
    pub fn new(config: Arc<Config>) -> Self {
        Self { config }
    }
}

/// `^[a-zA-Z][a-zA-Z0-9_]*$` (R10).
fn name_matches(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The first problem with field name `value` (R8, R9, R10), on `field`. `reserved` applies R9
/// (API callers: the platform writes the audit fields).
pub fn name_error(value: Option<&Value>, field: &str, reserved: bool) -> Option<FieldError> {
    let name = match value {
        None | Some(Value::Null) => return Some(invalid(field, "Field name is required")),
        Some(Value::String(s)) if s.trim().is_empty() => return Some(invalid(field, "Field name is required")),
        Some(Value::String(s)) => s.as_str(),
        Some(_) => return None,
    };
    // Kn-dev spec p9/03 R16: the org tree's names, whoever writes.
    if core_model::tree::RESERVED_NAMES.contains(&name) {
        return Some(FieldError::new(
            field,
            "reserved",
            format!("Field name '{name}' is reserved and cannot be used"),
        ));
    }
    if reserved && RESERVED_FIELD_NAMES.contains(&name) {
        return Some(invalid(
            field,
            format!("Field name '{name}' is reserved and cannot be used"),
        ));
    }
    if !name_matches(name) {
        return Some(invalid(
            field,
            "Field name must start with a letter and contain only letters, numbers, and underscores",
        ));
    }
    None
}

/// The catalog entry of type `input` (a key or an alias, R12) that can be stored (R11): active,
/// with a column for its storage type.
pub fn resolve_type<'c>(catalog: &'c FieldTypeCatalog, input: &str) -> Option<&'c FieldTypeEntry> {
    catalog
        .resolve(input)
        .filter(|e| e.is_active() && (e.computed || plan::column_type(e).is_some()))
}

/// [`resolve_type`], or the error on `field`: an inactive entry takes no new field (spec p2/05 →
/// Tenant field types contract, item 5), anything else is unknown (R11).
pub fn resolve_new_type<'c>(
    catalog: &'c FieldTypeCatalog,
    input: &str,
    field: &str,
) -> Result<&'c FieldTypeEntry, Box<FieldError>> {
    match catalog.resolve(input) {
        Some(entry) if !entry.is_active() => Err(Box::new(invalid(
            field,
            format!("Field type '{}' is inactive", entry.key),
        ))),
        _ => resolve_type(catalog, input).ok_or_else(|| Box::new(type_error(input, field))),
    }
}

/// The catalog a tenant's fields resolve against: the registry's, with the tenant's own field
/// types (spec p2/05 → Tenant field types contract), read in the write's transaction.
pub async fn tenant_catalog(
    registry: &core_model::SystemCollectionRegistry,
    tx: &mut Tx<'_, '_>,
) -> Result<FieldTypeCatalog, WriteError> {
    let types = definition::tenant_field_types(tenant_tx(tx)?).await?;
    Ok(registry.catalog().with_tenant_entries(types))
}

/// The error of an unknown type `input` (R11), on `field`.
pub fn type_error(input: &str, field: &str) -> FieldError {
    invalid(field, format!("Invalid field type: '{input}'"))
}

/// The column of field `name` and, when it is longer than an identifier, its error (C6, C8),
/// boxed: a `FieldError` is large (its `meta` map).
pub fn column_of(name: &str, field: &str) -> Result<String, Box<FieldError>> {
    let column = column_name(name);
    if column.len() > MAX_IDENTIFIER_BYTES {
        return Err(Box::new(invalid(
            field,
            format!("Field name '{name}' is too long: its column '{column}' exceeds 63 bytes"),
        )));
    }
    Ok(column)
}

/// Whether `record` is an audit field row: one of the four names on its system column.
fn is_audit_row(record: &Record) -> bool {
    let name = text(record, "name").unwrap_or_default();
    AUDIT_FIELDS.contains(&name) && text(record, "columnName").is_some_and(is_system_column)
}

fn system_maintained(field: &str) -> FieldError {
    FieldError::new(
        field,
        "systemMaintained",
        render("systemMaintained", &[("field", field), ("collection", "fields")]),
    )
}

/// A derived attribute (C17): a sent value that differs from `expected` is refused for an API
/// caller; `expected` is stored.
fn derived(body: &mut Record, field: &str, expected: Value, api: bool, errors: &mut Vec<FieldError>) {
    if let Some(sent) = body.get(field)
        && !sent.is_null()
        && *sent != expected
        && api
    {
        errors.push(system_maintained(field));
    }
    body.insert(field.to_owned(), expected);
}

/// The field row as storage reads it.
fn user_field(record: &Record) -> UserField {
    UserField {
        id: uuid(record, "id").unwrap_or_default(),
        name: text(record, "name").unwrap_or_default().to_owned(),
        column: text(record, "columnName").unwrap_or_default().to_owned(),
        type_key: text(record, "fieldType").unwrap_or_default().to_owned(),
        unique: flag(record, "uniqueConstraint"),
        active: record.get("active").and_then(Value::as_bool).unwrap_or(true),
        required: flag(record, "required"),
        order: record
            .get("fieldOrder")
            .and_then(Value::as_i64)
            .and_then(|n| i32::try_from(n).ok()),
        reference_target: text(record, "referenceTarget").map(str::to_owned),
        attributes: core_storage::definition::FieldAttributes {
            encrypted: flag(record, protection::ENCRYPTED),
            // Kn-dev spec p10/04 R25: a scoped series repeats its numbers across scope values.
            auto_number: crate::auto_number::attribute(record),
            ..Default::default()
        },
    }
}

/// The answer of a field without a column plan.
fn plan_error(error: PlanError) -> WriteError {
    match error {
        PlanError::UnknownType(t) => WriteError::field(type_error(&t, "fieldType")),
        PlanError::NoTarget(_) => WriteError::field(invalid(
            "referenceTarget",
            "A reference field needs referenceTarget or referenceCollectionId",
        )),
        PlanError::NotATarget(t) => WriteError::field(invalid(
            "referenceTarget",
            format!("Collection '{t}' cannot be a reference target"),
        )),
    }
}

/// The parent `collections` row of a field row, when it is a user collection.
async fn user_parent(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    field: &Record,
) -> Result<Option<Record>, WriteError> {
    let Some(id) = uuid(field, "collectionId") else {
        return Ok(None);
    };
    Ok(collection_row(context, tx, id).await?.filter(is_user_collection))
}

impl FieldRules {
    /// R18, C17, C18: the target of a reference field, by name or by id, filled both ways.
    async fn reference(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        record: &mut Record,
        errors: &mut Vec<FieldError>,
    ) -> Result<(), WriteError> {
        let collections = context
            .registry
            .get(COLLECTIONS)
            .ok_or_else(|| WriteError::Internal("no collections collection".into()))?;
        let by_name = match text(record, "referenceTarget") {
            Some(name) => Some(
                store::find_by(tx, collections, "name", &json!(name))
                    .await?
                    .into_iter()
                    .next()
                    .ok_or_else(|| name.to_owned()),
            ),
            None => None,
        };
        let by_id = match uuid(record, "referenceCollectionId") {
            Some(id) => Some(collection_row(context, tx, id).await?.ok_or_else(|| id.to_string())),
            None => None,
        };
        let not_active = |target: &str| {
            invalid(
                "referenceTarget",
                format!("Reference target '{target}' is not an active collection"),
            )
        };
        let target = match (by_name, by_id) {
            (None, None) => {
                errors.push(invalid(
                    "referenceTarget",
                    "A reference field needs referenceTarget or referenceCollectionId",
                ));
                return Ok(());
            }
            (Some(Err(missing)), _) | (None, Some(Err(missing))) => {
                errors.push(not_active(&missing));
                return Ok(());
            }
            (Some(Ok(a)), Some(Ok(b))) if a.get("id") != b.get("id") => {
                errors.push(invalid(
                    "referenceTarget",
                    "referenceTarget and referenceCollectionId name different collections",
                ));
                return Ok(());
            }
            (Some(Ok(row)), _) | (None, Some(Ok(row))) => row,
        };
        let name = text(&target, "name").unwrap_or_default().to_owned();
        let active = target.get("active").and_then(Value::as_bool).unwrap_or(true);
        if !active || name == core_model::kernel::TENANTS {
            errors.push(not_active(&name));
            return Ok(());
        }
        if let Err(PlanError::NotATarget(t)) = plan::reference_target(context.registry, &name) {
            errors.push(invalid(
                "referenceTarget",
                format!("Collection '{t}' cannot be a reference target"),
            ));
            return Ok(());
        }
        record.insert("referenceTarget".into(), json!(name));
        record.insert(
            "referenceCollectionId".into(),
            target.get("id").cloned().unwrap_or(Value::Null),
        );
        Ok(())
    }
}

/// The pointer name of a field's inverse name (spec p2/03 → Inverse name contract).
const INVERSE_NAME: &str = "inverseName";

/// The attribute that makes a self lookup a tree (kn-dev spec p2/42 C4).
pub const HIERARCHICAL: &str = "hierarchical";

/// Kn-dev spec p2/42 C4: `hierarchical: true` only on a `LOOKUP` whose target is the field's own
/// collection `parent`. A `MASTER_DETAIL` is refused too: a tree's roots have no parent.
pub(crate) fn hierarchical_error(parent: &Record, after: &Record) -> Option<FieldError> {
    if !flag(after, HIERARCHICAL) {
        return None;
    }
    let lookup = text(after, "relationshipType") == Some(Relationship::Lookup.as_str());
    let own = uuid(after, "referenceCollectionId").is_some_and(|target| Some(target) == uuid(parent, "id"));
    (!(lookup && own)).then(|| {
        invalid(
            HIERARCHICAL,
            "hierarchical applies only to a LOOKUP field that references its own collection",
        )
    })
}

impl FieldRules {
    /// Spec p2/03 → Inverse name contract, items 2–5, for the field row `after` of the user
    /// collection `parent` (a create, or an update that sets or changes the name): only on a
    /// reference field, a relationship name (R9 reserved names and `links`, R10, C8), not on a
    /// reference to a system collection, and unique among the target's field names (active or
    /// not) and its other inverse names. The other direction: a new field may not take the name
    /// of an inverse name on its collection.
    async fn inverse_errors(
        &self,
        context: &HookContext<'_>,
        tx: &mut Tx<'_, '_>,
        parent: &Record,
        before: Option<&Record>,
        after: &Record,
    ) -> Result<Vec<FieldError>, WriteError> {
        let api = context.actor.is_api_caller();
        let tenant = tx
            .tenant()
            .ok_or_else(|| WriteError::Internal("a tenant transaction".into()))?;
        let mut errors = Vec::new();
        // The other direction (item 4): a new field named as an inverse name on its collection.
        if before.is_none()
            && let (Some(name), Some(collection_id)) = (text(after, "name"), uuid(parent, "id"))
        {
            let query = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM field WHERE tenant_id = $1 AND reference_collection_id = $2 \
                 AND inverse_name = $3)",
            )
            .bind(tenant.as_uuid())
            .bind(collection_id)
            .bind(name);
            if on_conn!(tx, |conn| query.fetch_one(conn).await)? {
                let collection = text(parent, "name").unwrap_or_default();
                errors.push(invalid(
                    "name",
                    format!("'{name}' is already a field or relationship of '{collection}'"),
                ));
            }
        }
        let inverse = match after.get(INVERSE_NAME) {
            None | Some(Value::Null) => return Ok(errors),
            Some(Value::String(s)) => s.clone(),
            Some(_) => {
                errors.push(invalid(INVERSE_NAME, "inverseName must be a string"));
                return Ok(errors);
            }
        };
        if before.is_some_and(|b| {
            b.get(INVERSE_NAME) == after.get(INVERSE_NAME)
                && b.get("referenceCollectionId") == after.get("referenceCollectionId")
        }) {
            return Ok(errors);
        }
        // Item 2.
        let Some(target_id) = uuid(after, "referenceCollectionId")
            .filter(|_| after.get("relationshipType").is_some_and(|v| !v.is_null()))
        else {
            errors.push(invalid(INVERSE_NAME, "inverseName applies only to a reference field"));
            return Ok(errors);
        };
        // Item 3: a relationship name, as a field name is (R9, R10, C8), and not `links`.
        if let Some(error) = name_error(after.get(INVERSE_NAME), INVERSE_NAME, api) {
            errors.push(error);
            return Ok(errors);
        }
        if inverse == "links" || RESERVED_FIELD_NAMES.contains(&inverse.as_str()) {
            errors.push(invalid(
                INVERSE_NAME,
                format!("Field name '{inverse}' is reserved and cannot be used"),
            ));
            return Ok(errors);
        }
        if let Err(error) = column_of(&inverse, INVERSE_NAME) {
            errors.push(*error);
            return Ok(errors);
        }
        // Item 5.
        let Some(target) = collection_row(context, tx, target_id).await? else {
            return Ok(errors);
        };
        let target_name = text(&target, "name").unwrap_or_default().to_owned();
        if !is_user_collection(&target) {
            errors.push(invalid(
                INVERSE_NAME,
                "inverseName is not supported on a reference to a system collection",
            ));
            return Ok(errors);
        }
        // Item 4: a field of the target (active or not; this field itself when it is a
        // self-reference), or another inverse name on the target.
        let own = uuid(after, "id");
        let query = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM field WHERE tenant_id = $1 AND collection_id = $2 AND name = $3) \
             OR EXISTS (SELECT 1 FROM field WHERE tenant_id = $1 AND reference_collection_id = $2 \
             AND inverse_name = $3 AND id IS DISTINCT FROM $4)",
        )
        .bind(tenant.as_uuid())
        .bind(target_id)
        .bind(&inverse)
        .bind(own);
        let taken = on_conn!(tx, |conn| query.fetch_one(conn).await)?;
        let self_named = uuid(parent, "id") == Some(target_id) && text(after, "name") == Some(inverse.as_str());
        if taken || self_named {
            errors.push(invalid(
                INVERSE_NAME,
                format!("'{inverse}' is already a field or relationship of '{target_name}'"),
            ));
        }
        Ok(errors)
    }
}

impl DefaultsHook for FieldRules {
    fn fill<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a mut Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let api = context.actor.is_api_caller();
            let Some(collection_id) = uuid(record, "collectionId") else {
                return Ok(());
            };
            let Some(parent) = collection_row(&context, tx, collection_id).await? else {
                return Ok(());
            };
            if !is_user_collection(&parent) {
                if api {
                    return Err(WriteError::Forbidden(format!(
                        "Collection '{}' is a system collection; its fields come from its package",
                        text(&parent, "name").unwrap_or_default()
                    )));
                }
                return Ok(());
            }
            // R8–R10.
            if let Some(error) = name_error(record.get("name"), "name", api) {
                return Err(WriteError::field(error));
            }
            let name = text(record, "name").unwrap_or_default().to_owned();
            let audit = !api && AUDIT_FIELDS.contains(&name.as_str());
            let mut errors = Vec::new();
            // Spec p2/21 R10.
            protection::fill(record);
            // R11, R12; spec p2/05: a tenant's own types too.
            let catalog = tenant_catalog(context.registry, tx).await?;
            let entry = match record.get("fieldType") {
                Some(Value::String(input)) => match resolve_new_type(&catalog, input, "fieldType") {
                    Ok(entry) => {
                        record.insert("fieldType".into(), json!(entry.key));
                        Some(entry)
                    }
                    Err(error) => {
                        errors.push(*error);
                        None
                    }
                },
                _ => None,
            };
            // Computed output has no physical column or physical identifier-length limit.
            if entry.is_some_and(|entry| entry.computed) {
                record.insert("columnName".into(), Value::Null);
            } else {
                match column_of(&name, "name") {
                    Ok(column) => {
                        record.insert("columnName".into(), json!(column));
                    }
                    Err(error) => errors.push(*error),
                }
            }
            // C17.
            if let Some(entry) = entry {
                let relationship = entry.relationship;
                derived(
                    record,
                    "relationshipType",
                    json!(relationship.map(Relationship::as_str)),
                    api,
                    &mut errors,
                );
                derived(
                    record,
                    "cascadeDelete",
                    json!(relationship == Some(Relationship::MasterDetail)),
                    api,
                    &mut errors,
                );
                let unique =
                    flag(record, "uniqueConstraint") || (entry.is_unique() && !crate::auto_number::scoped(record));
                derived(
                    record,
                    "indexed",
                    json!(unique || (relationship.is_some() && !audit)),
                    api,
                    &mut errors,
                );
                if relationship.is_some() {
                    self.reference(&context, tx, record, &mut errors).await?;
                    // Kn-dev spec p9/03 R29, C21: a child's readers are its master's.
                    if relationship == Some(Relationship::MasterDetail)
                        && errors.is_empty()
                        && let Some(target_id) = uuid(record, "referenceCollectionId")
                        && let Some(target) = collection_row(&context, tx, target_id).await?
                    {
                        let own = crate::tree_scope::tree_of(&parent);
                        let theirs = crate::tree_scope::tree_of(&target);
                        if !is_user_collection(&target) || own != theirs {
                            errors.push(FieldError::new(
                                "referenceCollectionId",
                                crate::tree_scope::TREE_SCOPE_MISMATCH,
                                "A master-detail field needs a target with the same treeScope and treeReads",
                            ));
                        }
                    }
                } else {
                    derived(record, "referenceTarget", Value::Null, api, &mut errors);
                    derived(record, "referenceCollectionId", Value::Null, api, &mut errors);
                }
            }
            if record.get("fieldOrder").is_none_or(Value::is_null) {
                let tenant = tx
                    .tenant()
                    .ok_or_else(|| WriteError::Internal("a tenant transaction".into()))?;
                let query = sqlx::query_scalar::<_, i32>(
                    "SELECT coalesce(max(field_order), -1) + 1 FROM field WHERE tenant_id = $1 AND collection_id = $2",
                )
                .bind(tenant.as_uuid())
                .bind(collection_id);
                let next: i32 = on_conn!(tx, |conn| query.fetch_one(conn).await)?;
                record.insert("fieldOrder".into(), json!(next));
            }
            if errors.is_empty() {
                Ok(())
            } else {
                Err(WriteError::Validation(errors))
            }
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        let parent = Trigger::Field("collectionId".into());
        let field_type = Trigger::Field("fieldType".into());
        // The refusal of a system parent echoes its name.
        let mut reads = StoredRead::each(
            &parent,
            COLLECTIONS,
            &[
                "systemCollection",
                "name",
                crate::tree_scope::SCOPE,
                crate::tree_scope::READS,
            ],
        );
        // The derived attributes come from the tenant's type.
        reads.extend(StoredRead::each(
            &field_type,
            FIELD_TYPES,
            &["key", "active", "computed", "storageType", "unique"],
        ));
        // The target by name or id: the other half and the refusals echo its name.
        for sent in ["referenceTarget", "referenceCollectionId"] {
            reads.extend(StoredRead::each(
                &Trigger::Field(sent.into()),
                COLLECTIONS,
                &[
                    "name",
                    "active",
                    "systemCollection",
                    crate::tree_scope::SCOPE,
                    crate::tree_scope::READS,
                ],
            ));
        }
        // An absent `fieldOrder` follows the collection's last.
        reads.push(StoredRead::new(Trigger::AnyCreate, FIELDS, "fieldOrder"));
        reads
    }
}

impl NormalizeHook for FieldRules {
    fn normalize<'a>(
        &'a self,
        context: HookContext<'a>,
        before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        let Some(before) = before else {
            return Ok(());
        };
        let api = context.actor.is_api_caller();
        let mut errors = Vec::new();
        // R12: re-sending the stored type by an alias is the stored type.
        if let Some(Value::String(input)) = body.get("fieldType")
            && let Some(entry) = context.registry.catalog().resolve(input)
            && Some(entry.key.as_str()) == text(before, "fieldType")
        {
            body.insert("fieldType".into(), json!(entry.key));
        }
        // C17: `indexed` follows `uniqueConstraint`; the relationship attributes follow the type.
        let reference = before.get("relationshipType").is_some_and(|v| !v.is_null());
        let entry_unique = text(before, "fieldType")
            .and_then(|key| context.registry.catalog().get(key))
            .is_some_and(FieldTypeEntry::is_unique);
        let unique = (entry_unique && !crate::auto_number::scoped(before))
            || match body.get("uniqueConstraint") {
                Some(Value::Bool(unique)) => *unique,
                _ => flag(before, "uniqueConstraint"),
            };
        let indexed = json!(unique || (reference && !is_audit_row(before)));
        if body.contains_key("uniqueConstraint") || body.contains_key("indexed") {
            derived(body, "indexed", indexed, api, &mut errors);
        }
        for field in ["relationshipType", "cascadeDelete"] {
            if let Some(sent) = body.get(field) {
                if !sent.is_null() && Some(sent) != before.get(field) && api {
                    errors.push(system_maintained(field));
                }
                body.remove(field);
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(WriteError::Validation(errors))
        }
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `indexed` is derived from the stored row: the sent one is compared with it, and a sent
        // `uniqueConstraint` stores it.
        let derives = ["fieldType", "relationshipType", "name", "columnName"];
        let mut reads = StoredRead::each(&Trigger::Field("uniqueConstraint".into()), FIELDS, &derives);
        reads.extend(StoredRead::each(&Trigger::Field("indexed".into()), FIELDS, &derives));
        reads.push(StoredRead::new(
            Trigger::Field("indexed".into()),
            FIELDS,
            "uniqueConstraint",
        ));
        // Each is compared with its stored value.
        for field in ["fieldType", "relationshipType", "cascadeDelete"] {
            reads.push(StoredRead::new(Trigger::Field(field.into()), FIELDS, field));
        }
        reads
    }
}

impl ValidatorHook for FieldRules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let api = context.actor.is_api_caller();
            let Some(parent) = user_parent(&context, tx, after).await? else {
                return Ok(Vec::new());
            };
            let collection = text(&parent, "name").unwrap_or_default().to_owned();
            let siblings = match before {
                Some(_) => Vec::new(),
                None => {
                    let tenant = tx
                        .tenant()
                        .ok_or_else(|| WriteError::Internal("a tenant transaction".into()))?;
                    let query = sqlx::query_as::<_, (String, Option<String>, String)>(
                        "SELECT name, column_name, type FROM field WHERE tenant_id = $1 AND collection_id = $2 \
                         ORDER BY name",
                    )
                    .bind(tenant.as_uuid())
                    .bind(uuid(&parent, "id"));
                    on_conn!(tx, |conn| query.fetch_all(conn).await)?
                }
            };
            let catalog = tenant_catalog(context.registry, tx).await?;
            let mut errors = row_problems(&RowInputs {
                catalog: &catalog,
                collection: &collection,
                api,
                siblings: &siblings,
                before,
                after,
            })?;
            // Spec p2/03 → Inverse name contract.
            if errors.is_empty() {
                errors.extend(self.inverse_errors(&context, tx, &parent, before, after).await?);
            }
            // Kn-dev spec p2/42 C4: a tree is a LOOKUP on the field's own collection.
            if let Some(error) = hierarchical_error(&parent, after) {
                errors.push(error);
            }
            // Kn-dev spec p2/48 R4: an existing range key keeps its lower bound required.
            if before.is_some_and(|stored| flag(stored, "required"))
                && !flag(after, "required")
                && let Some(name) = text(after, "name")
                && crate::range_keys::items(&parent).is_some_and(|items| items.iter().any(|item| item.from == name))
            {
                errors.push(FieldError::new(
                    "required",
                    crate::range_keys::FROM_REQUIRED,
                    format!("Field '{name}' must remain required while it is a range key's 'from'"),
                ));
            }
            // Kn-dev spec p10/04 R4, R33: a ledger's reserved names and personal data.
            if before.is_none() {
                errors.extend(crate::ledger::field_problems(&parent, after, !api));
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // The parent decides whether the rules run; C16's refusal echoes both names.
        let mut reads = StoredRead::each(
            &Trigger::Field("collectionId".into()),
            COLLECTIONS,
            &["systemCollection"],
        );
        reads.extend(StoredRead::each(
            &Trigger::AnyUpdate,
            COLLECTIONS,
            &["systemCollection", "name"],
        ));
        reads.extend(StoredRead::each(
            &Trigger::AnyUpdate,
            FIELDS,
            &["collectionId", "name", "columnName"],
        ));
        let required = Trigger::Field("required".into());
        reads.push(StoredRead::new(required.clone(), FIELDS, "required"));
        reads.push(StoredRead::new(required, COLLECTIONS, crate::range_keys::ATTRIBUTE));
        // C9 compares and echoes each.
        for field in ["name", "fieldType", "referenceTarget", "referenceCollectionId"] {
            reads.push(StoredRead::new(Trigger::Field(field.into()), FIELDS, field));
        }
        // C7: a create tests the columns of the collection's fields and echoes the other's name.
        reads.extend(StoredRead::each(
            &Trigger::AnyCreate,
            FIELDS,
            &["name", "columnName", "fieldType"],
        ));
        reads.extend(StoredRead::each(
            &Trigger::AnyCreate,
            FIELD_TYPES,
            &["key", "computed", "companions"],
        ));
        // Kn-dev spec p2/42 C4: `hierarchical` is judged on the merged row.
        reads.extend(StoredRead::each(
            &Trigger::Field(HIERARCHICAL.into()),
            FIELDS,
            &[
                HIERARCHICAL,
                "relationshipType",
                "referenceCollectionId",
                "collectionId",
            ],
        ));
        // Spec p2/21: the protection rules judge the merged row against its type.
        for trigger in [Trigger::AnyCreate, Trigger::AnyUpdate] {
            reads.extend(StoredRead::each(
                &trigger,
                FIELDS,
                &[
                    protection::ENCRYPTED,
                    protection::CLASSIFICATION,
                    "searchable",
                    "defaultValue",
                    "fieldType",
                ],
            ));
            reads.extend(StoredRead::each(&trigger, FIELDS, &protection::REFUSED));
            reads.extend(StoredRead::each(
                &trigger,
                FIELD_TYPES,
                &[
                    "key",
                    "computed",
                    "storageType",
                    "storageConfig",
                    "unique",
                    "relationship",
                    "companions",
                ],
            ));
        }
        // The inverse name contract, both directions.
        reads.extend(StoredRead::each(
            &Trigger::Field("name".into()),
            FIELDS,
            &[INVERSE_NAME, "referenceCollectionId"],
        ));
        reads.push(StoredRead::new(Trigger::Field("name".into()), COLLECTIONS, "name"));
        let inverse = Trigger::Field(INVERSE_NAME.into());
        reads.extend(StoredRead::each(
            &inverse,
            FIELDS,
            &[
                INVERSE_NAME,
                "referenceCollectionId",
                "relationshipType",
                "name",
                "collectionId",
            ],
        ));
        reads.extend(StoredRead::each(&inverse, COLLECTIONS, &["name", "systemCollection"]));
        reads
    }
}

/// What of `ops` runs now: under an apply, DDL on a shared `public` target waits for step 7.
pub(crate) fn public_later(context: &HookContext<'_>, ops: Vec<DdlOp>) -> Vec<DdlOp> {
    match context.pipeline.apply() {
        Some(apply) => apply.defer_public(ops),
        None => ops,
    }
}

impl EffectHook for FieldRules {
    fn after_write<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        previous: Option<&'a Record>,
        stored: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<PendingReceipt>, WriteError>> {
        async move {
            let Some(parent) = user_parent(&context, tx, stored).await? else {
                return Ok(Vec::new());
            };
            let table = text(&parent, "name").unwrap_or_default().to_owned();
            let collection_id =
                uuid(&parent, "id").ok_or_else(|| WriteError::Internal("a collection without an id".into()))?;
            let field = user_field(stored);
            let lock_timeout = self.config.lock_timeout.get();
            let catalog = tenant_catalog(context.registry, tx).await?;
            let tenant = tenant_tx(tx)?;
            match previous {
                None => {
                    let plans = plan::column_plans(context.registry, &catalog, &field).map_err(plan_error)?;
                    // Kn-dev spec p10/04 R5: a reference out of a ledger never nulls or cascades.
                    let plans = if crate::ledger::is_ledger(&parent) {
                        plan::restricted(plans)
                    } else {
                        plans
                    };
                    // Every column first, then the keys and indexes.
                    let (columns, objects): (Vec<DdlOp>, Vec<DdlOp>) = plans
                        .iter()
                        .flat_map(|p| plan::add_field(&table, p))
                        .partition(|op| matches!(op, DdlOp::AddColumn { .. }));
                    let ops: Vec<DdlOp> = columns.into_iter().chain(objects).collect();
                    let ops = public_later(&context, ops);
                    if !ops.is_empty() {
                        engine::apply(tenant, lock_timeout, &ops)
                            .await
                            .map_err(|e| match e {
                                // Named as the caller named it, not by its table.
                                StorageError::NotATarget(_) => {
                                    StorageError::NotATarget(field.reference_target.clone().unwrap_or_default())
                                }
                                other => other,
                            })
                            .map_err(|e| storage_error(e, &table, Some(&field.name)))?;
                    }
                    definition::bump_version(tenant, collection_id).await?;
                }
                Some(previous) => {
                    // Spec p2/05: an entry's `unique` keeps the index whatever the field says.
                    let entry_unique = catalog.get(&field.type_key).is_some_and(FieldTypeEntry::is_unique)
                        && !field
                            .attributes
                            .auto_number
                            .as_ref()
                            .is_some_and(|spec| spec.scope.is_some());
                    if flag(previous, "uniqueConstraint") != field.unique && !field.is_audit() && !entry_unique {
                        engine::apply(
                            tenant,
                            lock_timeout,
                            &[plan::set_unique(&table, &field.column, field.unique)],
                        )
                        .await
                        .map_err(|e| storage_error(e, &table, Some(&field.name)))?;
                    }
                    if !history::changed_fields(context.collection, previous, stored).is_empty() {
                        definition::bump_version(tenant, collection_id).await?;
                    }
                }
            }
            // Spec p2/32 §9.5: what stopped being indexable goes now; what became indexable, or
            // changed mode, is reindexed.
            let enqueue = crate::search_index::current(tenant, collection_id)
                .await?
                .is_some_and(|collection| {
                    let now = crate::search_index::mode_of(&collection, stored, &catalog);
                    let before = previous.and_then(|p| crate::search_index::mode_of(&collection, p, &catalog));
                    now.is_some() && now != before
                });
            crate::search_index::reconcile(tenant, collection_id, &catalog, enqueue).await?;
            Ok(Vec::new())
        }
        .boxed()
    }
}

impl DeleteGuard for FieldRules {
    fn check<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        record: &'a Record,
        confirmed: bool,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            let Some(parent) = user_parent(&context, tx, record).await? else {
                return Ok(());
            };
            let collection = text(&parent, "name").unwrap_or_default().to_owned();
            let name = text(record, "name").unwrap_or_default();
            let catalog = tenant_catalog(context.registry, tx).await?;
            // C16.
            if context.actor.is_api_caller() && is_audit_row(record) {
                return Err(WriteError::Forbidden(format!(
                    "Field '{name}' on collection '{collection}' is a system field and cannot be written through the API"
                )));
            }
            // A field a unique constraint names stays, confirmed or not: the reference guard
            // refuses it first (spec p2/08 G2, `unique-constraints.v1`).
            // A collection delete deletes its fields: it was confirmed (C12).
            if confirmed || *context.actor == DEFINITIONS || is_audit_row(record) {
                return Ok(());
            }
            // C11; spec p2/05: a value in the field's column or a companion's.
            let column = text(record, "columnName").unwrap_or_default();
            let columns = match text(record, "fieldType").and_then(|key| catalog.get(key)) {
                Some(entry) => plan::columns_of(entry, column),
                None => vec![column.to_owned()],
            };
            let records = engine::count(tenant_tx(tx)?, &collection, &columns).await?;
            if records > 0 {
                let mut meta = Map::new();
                meta.insert("records".into(), json!(records));
                return Err(WriteError::ConfirmationRequired {
                    detail: format!(
                        "Deleting field '{name}' would permanently destroy its values in {records} records. Retry \
                         with ?confirmDestructive=true to confirm."
                    ),
                    meta,
                });
            }
            Ok(())
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // C16's refusal and C11's count, which names the parent's table and the field's columns.
        let mut reads = StoredRead::each(
            &Trigger::Delete,
            FIELDS,
            &["collectionId", "name", "columnName", "fieldType"],
        );
        reads.extend(StoredRead::each(
            &Trigger::Delete,
            COLLECTIONS,
            &["systemCollection", "name"],
        ));
        reads.extend(StoredRead::each(
            &Trigger::Delete,
            FIELD_TYPES,
            &["key", "computed", "companions"],
        ));
        reads
    }
}

/// A user collection's audit field rows are the platform's (C16; spec p2/08 → Tree
/// membership): the same predicate as their `403`.
impl crate::hooks::OwnershipCheck for FieldRules {
    fn platform_owned(&self, record: &Record, _rows: &dyn crate::hooks::Rows) -> bool {
        is_audit_row(record)
    }
}

impl DeleteEffect for FieldRules {
    fn after_delete<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        deleted: &'a Record,
    ) -> BoxFuture<'a, Result<(), WriteError>> {
        async move {
            // A collection delete drops the whole table after its fields (C12).
            if *context.actor == DEFINITIONS {
                return Ok(());
            }
            let Some(parent) = user_parent(&context, tx, deleted).await? else {
                return Ok(());
            };
            let table = text(&parent, "name").unwrap_or_default().to_owned();
            let collection_id =
                uuid(&parent, "id").ok_or_else(|| WriteError::Internal("a collection without an id".into()))?;
            let field = user_field(deleted);
            let catalog = tenant_catalog(context.registry, tx).await?;
            let tenant = tenant_tx(tx)?;
            if !field.is_audit() {
                let ops = plan::drop_field_columns(&table, catalog.get(&field.type_key), &field.column);
                engine::apply(tenant, self.config.lock_timeout.get(), &public_later(&context, ops))
                    .await
                    .map_err(|e| storage_error(e, &table, Some(&field.name)))?;
                // Spec p2/30 → Protected fields: its values go from versions with its column.
                let suffixes = catalog.get(&field.type_key).map(|entry| entry.companions());
                let keys: Vec<String> = std::iter::once(field.id.to_string())
                    .chain(
                        suffixes
                            .into_iter()
                            .flatten()
                            .map(|companion| history::data::companion_key(field.id, &companion.suffix)),
                    )
                    .collect();
                history::data::remove_keys(tenant, collection_id, &keys).await?;
            }
            definition::bump_version(tenant, collection_id).await?;
            // Spec p2/32 §9.5: a deleted field's index rows go with it.
            crate::search_index::reconcile(tenant, collection_id, &catalog, false).await?;
            Ok(())
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests;

/// What [`row_problems`] reads.
pub(crate) struct RowInputs<'a> {
    /// The tenant's field types.
    pub catalog: &'a FieldTypeCatalog,
    /// The field's collection's name.
    pub collection: &'a str,
    /// The writer is an API caller.
    pub api: bool,
    /// On create, the collection's other fields: name, column and type.
    pub siblings: &'a [(String, Option<String>, String)],
    /// The stored row on update.
    pub before: Option<&'a Record>,
    /// The merged row.
    pub after: &'a Record,
}

/// The field rules of one `fields` write that read no other row (kn-dev spec p8/17 C3: the save's
/// hook and the plan share them): C16, C9, C7 and the columns, and spec p2/21's protection rules.
pub(crate) fn row_problems(inputs: &RowInputs<'_>) -> Result<Vec<FieldError>, WriteError> {
    let (api, before, after, catalog) = (inputs.api, inputs.before, inputs.after, inputs.catalog);
    let collection = inputs.collection;
    let mut errors = Vec::new();
    match before {
        Some(before) => {
            // C16.
            if api && is_audit_row(before) {
                return Err(WriteError::Forbidden(format!(
                    "Field '{}' on collection '{collection}' is a system field and cannot be written \
                     through the API",
                    text(before, "name").unwrap_or_default()
                )));
            }
            // C9.
            for (field, label) in [
                ("name", "name"),
                ("fieldType", "type"),
                ("referenceTarget", "reference target"),
                ("referenceCollectionId", "reference target"),
            ] {
                let stored = before.get(field).unwrap_or(&Value::Null);
                let now = after.get(field).unwrap_or(&Value::Null);
                if now != stored {
                    let shown = match stored {
                        Value::String(s) => s.clone(),
                        Value::Null => String::new(),
                        other => other.to_string(),
                    };
                    errors.push(FieldError::new(
                        field,
                        "immutable",
                        format!("Field {label} cannot be changed after creation (it is '{shown}')"),
                    ));
                }
            }
        }
        None => {
            // C7, and a duplicate name; spec p2/05: companion columns count both ways.
            let name = text(after, "name").unwrap_or_default();
            let column = text(after, "columnName").unwrap_or_default();
            let audit = !api && AUDIT_FIELDS.contains(&name) && is_system_column(column);
            let others = inputs.siblings;
            let columns = |key: &str, column: &str| match catalog.get(key) {
                Some(entry) => plan::columns_of(entry, column),
                None => vec![column.to_owned()],
            };
            let mine = columns(text(after, "fieldType").unwrap_or_default(), column);
            let used: Vec<(String, String)> = others
                .iter()
                .filter_map(|(other, c, key)| c.as_deref().map(|c| (other, c, key)))
                .flat_map(|(other, c, key)| columns(key, c).into_iter().map(move |c| (other.clone(), c)))
                .collect();
            let clash = |column: &str, by: String| {
                FieldError::new(
                    "name",
                    COLUMN_NAME_CONFLICT,
                    format!("Field '{name}' would use column '{column}', which {by} already uses; choose another name"),
                )
            };
            if others.iter().any(|(other, _, _)| other == name) {
                errors.push(FieldError::new("name", "unique", render("unique", &[])));
            } else if is_system_column(column) && !audit {
                errors.push(clash(column, "the platform".into()));
            } else if let Some(c) = mine.iter().skip(1).find(|c| is_system_column(c)) {
                errors.push(clash(c, "the platform".into()));
            } else if let Some((c, (other, _))) = mine
                .iter()
                .find_map(|c| used.iter().find(|(_, u)| u == c).map(|found| (c, found)))
            {
                errors.push(clash(c, format!("field '{other}'")));
            } else if let Some(c) = mine.iter().skip(1).find(|c| c.len() > MAX_IDENTIFIER_BYTES) {
                errors.push(invalid(
                    "name",
                    format!("Field name '{name}' is too long: its column '{c}' exceeds 63 bytes"),
                ));
            }
        }
    }
    // Spec p2/21 R9, R10, R13, R15.
    let entry = text(after, "fieldType").and_then(|key| catalog.get(key));
    errors.extend(protection::problems(entry, before, after));
    // Kn-dev spec p10/08 R1-R3: the erasure attributes.
    errors.extend(crate::erasure::field_problems(entry, after));
    // Kn-dev spec p10/11 R9: a `DEFINED_VALUES` field's config.
    errors.extend(crate::defined::config_problems(
        entry,
        after.get("fieldTypeConfig").filter(|v| !v.is_null()),
        inputs.siblings,
    ));
    Ok(errors)
}
