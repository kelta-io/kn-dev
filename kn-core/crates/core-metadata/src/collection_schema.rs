//! `GET /api/collections/{name}/schema` (spec p1/07 → Schema endpoint contract, R23): today's
//! plain-JSON shape, active fields only, in field order, server-only fields left out. A user
//! collection's list starts with its four audit fields (C16).

use core_model::SystemCollectionRegistry;
use core_model::kernel::{COLLECTIONS, FIELDS};
use serde_json::{Map, Value, json};

use crate::error::WriteError;
use crate::store::{self, Record, Tx};

/// `404` code of an unknown or inactive collection.
pub const COLLECTION_NOT_FOUND: &str = "COLLECTION_NOT_FOUND";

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
    let mut out = Vec::new();
    for row in &rows {
        let field_name = row.get("name").and_then(Value::as_str).unwrap_or_default();
        if server_only(field_name) {
            continue;
        }
        let relationship = row.get("relationshipType").filter(|v| !v.is_null());
        let mut field = Map::new();
        field.insert("name".into(), json!(field_name));
        field.insert("type".into(), row.get("type").cloned().unwrap_or(Value::Null));
        field.insert(
            "required".into(),
            json!(row.get("required").and_then(Value::as_bool).unwrap_or(false)),
        );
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
        if let Some(values) = row
            .get("constraints")
            .and_then(|c| c.get("enumValues"))
            .filter(|v| !v.is_null())
        {
            field.insert("enum".into(), values.clone());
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
        "fields": out,
    })))
}
