//! Test support: the golden dump of today's 95 system collection definitions
//! (`tests/fixtures/reference-definitions.json`, generated once at the reference SHA by a
//! throwaway Java program over `SystemCollectionDefinitions.all()`), and the dump's shape of a
//! resolved collection.

#![allow(clippy::unwrap_used)]

use std::sync::OnceLock;

use serde_json::{Map, Value, json};

use crate::registry::Collection;
use crate::spec::Tenancy;

/// The dump: one object per reference collection.
pub(crate) fn dump() -> &'static [Value] {
    static DUMP: OnceLock<Vec<Value>> = OnceLock::new();
    DUMP.get_or_init(|| {
        serde_json::from_str(include_str!("../../../tests/fixtures/reference-definitions.json")).unwrap()
    })
}

/// Keys the comparison leaves out: table and column names are kn's own (R23), and today's
/// tenancy flags become `tenancy` (C26).
const NOT_COMPARED: [&str; 3] = ["tableName", "tenantScoped", "sharesSystemRows"];

/// The reference definition of `name`, without the keys kn names differently.
pub(crate) fn reference(name: &str) -> Value {
    let mut collection = dump().iter().find(|c| c["name"] == name).unwrap().clone();
    let map = collection.as_object_mut().unwrap();
    for key in NOT_COMPARED {
        map.remove(key);
    }
    for field in map["fields"].as_array_mut().unwrap() {
        field.as_object_mut().unwrap().remove("columnName");
    }
    collection
}

/// A resolved collection in the dump's shape, without the keys [`reference`] drops.
pub(crate) fn reference_shape(collection: &Collection) -> Value {
    let spec = &collection.spec;
    let mut immutable = spec.immutable_fields.clone();
    immutable.sort();
    let fields: Vec<Value> = collection
        .fields
        .iter()
        .map(|f| {
            let rules = &f.spec.validation;
            json!({
                "name": f.spec.name,
                "type": f.spec.type_key,
                "nullable": !f.required,
                "immutable": f.spec.immutable,
                "unique": f.spec.unique,
                "defaultValue": f.spec.default,
                "validationRules": rules.as_ref().map(|r| json!({
                    "minValue": r.min_value,
                    "maxValue": r.max_value,
                    "minLength": r.min_length,
                    "maxLength": r.max_length,
                    "pattern": r.pattern,
                })),
                "enumValues": f.spec.enum_values,
                "reference": f.spec.reference.as_ref().map(|r| json!({
                    "targetCollection": r.target(),
                    "targetField": "id",
                    "cascadeDelete": f.relationship() == Some(core_catalogs::Relationship::MasterDetail),
                    "relationshipType": f.relationship().map(|r| r.as_str()),
                    "relationshipName": r.relationship_name,
                })),
                "fieldTypeConfig": f.spec.type_config,
                "picklist": f.spec.picklist,
                "trackHistory": false,
                "description": f.spec.description,
                "serverOnly": f.spec.server_only,
                "systemMaintained": f.spec.system_maintained,
            })
        })
        .collect();
    let mut out = Map::new();
    out.insert("name".into(), json!(spec.name));
    out.insert("displayName".into(), json!(spec.display_name));
    out.insert("description".into(), json!(spec.description));
    out.insert("readOnly".into(), json!(spec.read_only));
    out.insert("selfScoped".into(), json!(spec.tenancy == Tenancy::SelfScoped));
    out.insert("immutableFields".into(), json!(immutable));
    out.insert("displayFieldName".into(), json!(spec.display_field));
    out.insert("ownerField".into(), json!(spec.owner.as_ref().map(|o| &o.field)));
    out.insert(
        "ownerScope".into(),
        json!(spec.owner.as_ref().map_or("NONE".to_owned(), |o| {
            serde_json::to_value(o.scope).unwrap().as_str().unwrap().to_owned()
        })),
    );
    out.insert(
        "ownerScopeReads".into(),
        json!(spec.owner.as_ref().is_none_or(|o| o.scope_reads)),
    );
    out.insert("fields".into(), Value::Array(fields));
    Value::Object(out)
}
