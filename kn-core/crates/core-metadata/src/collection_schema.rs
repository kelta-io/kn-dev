//! `GET /api/collections/{name}/schema` (spec p1/07 → Schema endpoint contract, R23): today's
//! plain-JSON shape, active fields only, in field order, server-only fields left out. A user
//! collection's list starts with its four audit fields (C16). Spec p1/11 adds what the shell's
//! catalog blocks need in the same call (kn-protocol `collection-schema.v1`): the collection's
//! `readOnly` and `displayField`, and per field its label, `unique`, `immutable` and the
//! client-side checks of its `constraints`. Spec p2/08 C12 adds the collection's `kind` and
//! `tenancy` (a user collection: `data`, `tenant`). Spec p2/05: `unique` includes the field type's own
//! `unique`; companions are columns, not fields, so the list leaves them out.

use core_model::SystemCollectionRegistry;
use core_model::kernel::{COLLECTIONS, FIELDS};
use core_model::spec::{Kind, Tenancy};
use serde_json::{Map, Value, json};

use crate::error::WriteError;
use crate::store::{self, Record, Tx};

/// `404` code of an unknown or inactive collection.
pub const COLLECTION_NOT_FOUND: &str = "COLLECTION_NOT_FOUND";

/// The `constraints` keys the client checks, and the name each has in the schema.
const CHECKS: [(&str, &str); 5] = [
    ("minLength", "minLength"),
    ("maxLength", "maxLength"),
    ("pattern", "pattern"),
    ("minValue", "minimum"),
    ("maxValue", "maximum"),
];

fn active(record: &Record) -> bool {
    record.get("active").and_then(Value::as_bool).unwrap_or(true)
}

/// The schema of collection `name`; `None` when no active collection has that name.
pub async fn schema(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    name: &str,
) -> Result<Option<Value>, WriteError> {
    let collections = registry
        .get(COLLECTIONS)
        .ok_or_else(|| WriteError::Internal("no collections collection".into()))?;
    let fields = registry
        .get(FIELDS)
        .ok_or_else(|| WriteError::Internal("no fields collection".into()))?;
    let Some(collection) = store::find_by(tx, collections, "name", &json!(name))
        .await?
        .into_iter()
        .find(active)
    else {
        return Ok(None);
    };
    let system = collection
        .get("systemCollection")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let id = collection.get("id").cloned().unwrap_or(Value::Null);
    let mut rows: Vec<Record> = store::find_by(tx, fields, "collectionId", &id)
        .await?
        .into_iter()
        .filter(active)
        .collect();
    // A system collection's flags come from its definition (the package writes no
    // `displayFieldId`); a user collection is never read-only, and its display field is the active
    // field its `displayFieldId` names.
    let definition = registry.get(name).filter(|_| system);
    let read_only = definition.is_some_and(|c| c.spec.read_only);
    // Spec p2/08 C12: a user collection holds tenant data.
    let kind = definition.map_or(Kind::Data, |c| c.spec.kind).as_str();
    let tenancy = serde_json::to_value(definition.map_or(Tenancy::Tenant, |c| c.spec.tenancy))
        .map_err(|e| WriteError::Internal(format!("tenancy: {e}")))?;
    let display_field = match definition {
        Some(c) => c.spec.display_field.clone().map(Value::String),
        None => collection
            .get("displayFieldId")
            .filter(|v| !v.is_null())
            .and_then(|target| {
                rows.iter()
                    .find(|r| r.get("id") == Some(target))
                    .and_then(|r| r.get("name").cloned())
            }),
    }
    .unwrap_or(Value::Null);
    let order = |r: &Record| r.get("fieldOrder").and_then(Value::as_i64).unwrap_or(i64::MAX);
    rows.sort_by(|a, b| {
        order(a).cmp(&order(b)).then_with(|| {
            a.get("name")
                .map(Value::to_string)
                .cmp(&b.get("name").map(Value::to_string))
        })
    });
    let server_only = |field: &str| {
        system
            && registry
                .get(name)
                .and_then(|c| c.field(field))
                .is_some_and(|f| f.spec.server_only)
    };
    // Spec p2/05: an entry's `unique` (an `EXTERNAL_ID` field) is a unique index too.
    let tenant_catalog = match tx.tenant() {
        Some(_) => Some(crate::fields::tenant_catalog(registry, tx).await?),
        None => None,
    };
    let catalog = tenant_catalog.as_ref().unwrap_or_else(|| registry.catalog());
    let mut out = Vec::new();
    for row in &rows {
        let field_name = row.get("name").and_then(Value::as_str).unwrap_or_default();
        if server_only(field_name) {
            continue;
        }
        let relationship = row.get("relationshipType").filter(|v| !v.is_null());
        let flag = |key: &str| json!(row.get(key).and_then(Value::as_bool).unwrap_or(false));
        let mut field = Map::new();
        field.insert("name".into(), json!(field_name));
        field.insert(
            "displayName".into(),
            row.get("displayName").cloned().unwrap_or(Value::Null),
        );
        field.insert("type".into(), row.get("fieldType").cloned().unwrap_or(Value::Null));
        field.insert("required".into(), flag("required"));
        let entry_unique = row
            .get("fieldType")
            .and_then(Value::as_str)
            .and_then(|key| catalog.get(key))
            .is_some_and(|entry| entry.is_unique());
        field.insert(
            "unique".into(),
            json!(entry_unique || row.get("uniqueConstraint").and_then(Value::as_bool).unwrap_or(false)),
        );
        field.insert("immutable".into(), flag("immutable"));
        field.insert("isRelationship".into(), json!(relationship.is_some()));
        field.insert(
            "description".into(),
            row.get("description").cloned().unwrap_or(Value::Null),
        );
        field.insert(
            "systemMaintained".into(),
            json!(row.get("systemMaintained").and_then(Value::as_bool).unwrap_or(false)),
        );
        if let Some(default) = row.get("defaultValue").filter(|v| !v.is_null()) {
            field.insert("default".into(), default.clone());
        }
        let constraints = row.get("constraints").and_then(Value::as_object);
        if let Some(values) = constraints.and_then(|c| c.get("enumValues")).filter(|v| !v.is_null()) {
            field.insert("enum".into(), values.clone());
        }
        for (key, out_key) in CHECKS {
            if let Some(value) = constraints.and_then(|c| c.get(key)).filter(|v| !v.is_null()) {
                field.insert(out_key.into(), value.clone());
            }
        }
        if let Some(relationship) = relationship {
            field.insert(
                "reference".into(),
                json!({
                    "target": row.get("referenceTarget").cloned().unwrap_or(Value::Null),
                    "targetField": "id",
                    "relationshipType": relationship,
                    "relationshipName": row.get("relationshipName").cloned().unwrap_or(Value::Null),
                }),
            );
        }
        out.push(Value::Object(field));
    }
    Ok(Some(json!({
        "name": name,
        "displayName": collection.get("displayName").cloned().unwrap_or(Value::Null),
        "systemCollection": system,
        "readOnly": read_only,
        "displayField": display_field,
        "kind": kind,
        "tenancy": tenancy,
        "fields": out,
    })))
}
