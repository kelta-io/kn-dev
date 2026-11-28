//! `GET /api/collections/{name}/schema` (spec p1/07 → Schema endpoint contract, R23): today's
//! plain-JSON shape, active fields only, in field order, server-only fields left out. A user
//! collection's list starts with its four audit fields (C16). Spec p1/11 adds what the shell's
//! catalog blocks need in the same call (kn-protocol `collection-schema.v1`): the collection's
//! `readOnly` and `displayField`, and per field its label, `unique`, `immutable` and the
//! client-side checks of its `constraints`. Spec p2/08 C12 adds the collection's `kind` and
//! `tenancy` (a user collection: `data`, `tenant`). Spec p2/05: `unique` includes the field type's own
//! `unique`; companions are columns, not fields, so the list leaves them out.
//!
//! Spec p2/10 K1: `schema`, the collection's JSON Schema written by spec p2/08's generator
//! ([`crate::schema::collection_schema`]; a config type's is its config type schema, K3), and
//! `schemaHash`, the SHA-256 of its canonical compact form. [`all`] is every active collection's,
//! sorted by name (K5).

use std::collections::BTreeMap;

use core_catalogs::FieldTypeCatalog;
use core_model::kernel::{COLLECTIONS, FIELDS};
use core_model::spec::{Kind, Tenancy};
use core_model::{Collection, SystemCollectionRegistry};
use core_storage::definition::{self, UserCollection};
use serde_json::{Map, Value, json};

use crate::config::CORE_PACKAGE;
use crate::definitions::tenant_tx;
use crate::error::WriteError;
use crate::schema;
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

/// The `collections` and `fields` collections of `registry`.
fn kernel(registry: &SystemCollectionRegistry) -> Result<(&Collection, &Collection), WriteError> {
    let collections = registry
        .get(COLLECTIONS)
        .ok_or_else(|| WriteError::Internal("no collections collection".into()))?;
    let fields = registry
        .get(FIELDS)
        .ok_or_else(|| WriteError::Internal("no fields collection".into()))?;
    Ok((collections, fields))
}

/// The field-type catalog the transaction's tenant resolves against (spec p2/05).
async fn catalog_of(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
) -> Result<Option<FieldTypeCatalog>, WriteError> {
    match tx.tenant() {
        Some(_) => Ok(Some(crate::fields::tenant_catalog(registry, tx).await?)),
        None => Ok(None),
    }
}

/// The attributes of collection `name`; `None` when no active collection has that name.
pub async fn schema(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    name: &str,
) -> Result<Option<Value>, WriteError> {
    Ok(get(tx, registry, name).await?.map(|definition| definition.attributes))
}

/// The active collection's schema and the metadata rows used to construct it.
pub async fn get(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    name: &str,
) -> Result<Option<Definition>, WriteError> {
    definition_where(tx, registry, name, active).await
}

/// The attributes of collection `name` whether or not it is active: what defining a collection
/// answers, since a definition may create it inactive. `None` only when no collection has that name.
pub async fn schema_of_defined(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    name: &str,
) -> Result<Option<Value>, WriteError> {
    Ok(definition_where(tx, registry, name, |_| true)
        .await?
        .map(|definition| definition.attributes))
}

/// One reverse reference of a collection (spec p2/34 R2).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RelatedList {
    /// The child collection.
    pub collection: String,
    /// Its label.
    pub display_name: String,
    /// The child's reference field.
    pub field: String,
}

/// Every active `LOOKUP` or `MASTER_DETAIL` field of a user collection that targets `name`, by
/// collection, then field. A system-maintained field (the audit fields) is no related list. The
/// caller's access is core-authz's to apply.
pub async fn related_lists(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    name: &str,
) -> Result<Vec<RelatedList>, WriteError> {
    let (collections, fields) = kernel(registry)?;
    let rows = store::find_by(tx, fields, "referenceTarget", &json!(name)).await?;
    let mut related = Vec::new();
    for row in rows.iter().filter(|row| active(row)) {
        let flag = |key: &str| row.get(key).and_then(Value::as_bool).unwrap_or(false);
        if flag("systemMaintained") || row.get("relationshipType").is_none_or(Value::is_null) {
            continue;
        }
        let id = row
            .get("collectionId")
            .and_then(Value::as_str)
            .and_then(|id| uuid::Uuid::parse_str(id).ok());
        let Some(id) = id else { continue };
        let child = store::find(tx, collections, id, false).await?;
        let Some(child) = child.filter(|child| active(child) && !is_system(child)) else {
            continue;
        };
        related.push(RelatedList {
            collection: name_of(&child).to_owned(),
            display_name: child
                .get("displayName")
                .and_then(Value::as_str)
                .unwrap_or_else(|| name_of(&child))
                .to_owned(),
            field: row.get("name").and_then(Value::as_str).unwrap_or_default().to_owned(),
        });
    }
    related.sort_by(|a, b| (&a.collection, &a.field).cmp(&(&b.collection, &b.field)));
    Ok(related)
}

async fn definition_where(
    tx: &mut Tx<'_, '_>,
    registry: &SystemCollectionRegistry,
    name: &str,
    keep: fn(&Record) -> bool,
) -> Result<Option<Definition>, WriteError> {
    let (collections, fields) = kernel(registry)?;
    let Some(collection) = store::find_by(tx, collections, "name", &json!(name))
        .await?
        .into_iter()
        .find(keep)
    else {
        return Ok(None);
    };
    let id = collection.get("id").cloned().unwrap_or(Value::Null);
    let rows: Vec<Record> = store::find_by(tx, fields, "collectionId", &id).await?;
    let tenant_catalog = catalog_of(tx, registry).await?;
    let user = if is_system(&collection) {
        None
    } else {
        definition::load_by_name(tenant_tx(tx)?, name, false).await?
    };
    build(registry, tenant_catalog.as_ref(), &collection, rows, user.as_ref()).map(Some)
}

/// One collection's definition: its attributes, its `collections` row and its served `fields`
/// rows in field order (the order of the attributes' `fields`).
#[derive(Clone, Debug)]
pub struct Definition {
    /// The `collection-definitions` attributes (collection-schema.v1).
    pub attributes: Value,
    /// The `collections` row.
    pub collection: Record,
    /// The served `fields` rows, in field order.
    pub fields: Vec<Record>,
}

/// What one caller's view of a definition leaves out (spec p2/24 D2).
#[derive(Clone, Debug, Default)]
pub struct DefinitionView {
    /// Field names hidden from the caller.
    pub hidden: std::collections::BTreeSet<String>,
    /// Field names shown as `readOnly: true`.
    pub read_only: std::collections::BTreeSet<String>,
    /// The caller has no read on the collection: its client rules are not for them.
    pub unreadable: bool,
}

/// `value` without `hidden` names under any `properties` or in any `required` list, and without
/// the mapping of a picklist they control.
fn without_names(value: &mut Value, hidden: &std::collections::BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            if let Some(Value::Object(properties)) = map.get_mut("properties") {
                properties.retain(|name, _| !hidden.contains(name));
            }
            if let Some(Value::Array(required)) = map.get_mut("required") {
                required.retain(|name| name.as_str().is_none_or(|name| !hidden.contains(name)));
            }
            if let Some(Value::Object(dependency)) = map.get_mut("x-kn-picklist").and_then(|p| p.get_mut("dependency"))
                && dependency
                    .get("field")
                    .and_then(Value::as_str)
                    .is_some_and(|controller| hidden.contains(controller))
            {
                dependency.remove("mapping");
            }
            map.values_mut().for_each(|value| without_names(value, hidden));
        }
        Value::Array(items) => items.iter_mut().for_each(|value| without_names(value, hidden)),
        _ => {}
    }
}

/// Whether a client rule reads and points only at what the caller can see (spec p2/26 C7). A field
/// a computed source reads is covered: that field's own visibility follows its closure.
fn shows_rule(rule: &Value, hidden: &std::collections::BTreeSet<String>) -> bool {
    let reads = rule
        .get("errorConditionFormula")
        .and_then(Value::as_str)
        .and_then(crate::rules::field_refs);
    let points = rule.get("errorField").and_then(Value::as_str);
    reads.is_some_and(|reads| reads.is_disjoint(hidden)) && points.is_none_or(|field| !hidden.contains(field))
}

/// The `collection-definitions` attributes as `view` shows them: hidden names leave `fields`,
/// `schema` and its `required` list, a dependent picklist's mapping leaves with a hidden
/// controller, and `schemaHash` is computed over that view (p2/10).
pub fn project(attributes: &mut Value, view: &DefinitionView) {
    if let Some(Value::Array(rules)) = attributes.get_mut("validationRules") {
        rules.retain(|rule| !view.unreadable && shows_rule(rule, &view.hidden));
    }
    if let Some(Value::Array(fields)) = attributes.get_mut("fields") {
        let hidden = |field: &Value| {
            field
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| view.hidden.contains(name))
        };
        fields.retain(|field| !hidden(field));
        for field in fields.iter_mut() {
            let name = field.get("name").and_then(Value::as_str).unwrap_or_default().to_owned();
            let controller = field.pointer("/picklist/dependency/field").and_then(Value::as_str);
            if controller.is_some_and(|controller| view.hidden.contains(controller))
                && let Some(Value::Object(dependency)) = field.pointer_mut("/picklist/dependency")
            {
                dependency.remove("mapping");
            }
            if view.read_only.contains(&name)
                && let Value::Object(field) = field
            {
                field.insert("readOnly".to_owned(), json!(true));
            }
        }
    }
    if let Some(schema) = attributes.get_mut("schema") {
        without_names(schema, &view.hidden);
        let hash = schema::schema_hash(schema);
        attributes["schemaHash"] = json!(hash);
    }
}

impl Definition {
    /// The collection's name.
    pub fn name(&self) -> &str {
        name_of(&self.collection)
    }
}

/// The rows every definition of a tenant is built from, read once. Reading them is cheap; building
/// a definition (its schema, its hash, each field's operators) is not, so a caller that serves
/// part of the list builds only that part with [`Definitions::build`].
#[derive(Debug)]
pub struct Definitions {
    /// The active `collections` rows, by name (code point; spec p2/10 K5).
    rows: Vec<Record>,
    /// Every `fields` row, by the id of its collection.
    by_collection: BTreeMap<String, Vec<Record>>,
    tenant_catalog: Option<FieldTypeCatalog>,
    users: BTreeMap<String, UserCollection>,
}

impl Definitions {
    /// The names of the active collections, in order (code point; spec p2/10 K5).
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.rows.iter().map(name_of)
    }

    /// The definition of the active collection `name`; `None` when there is none.
    pub fn build(&self, registry: &SystemCollectionRegistry, name: &str) -> Result<Option<Definition>, WriteError> {
        let Ok(at) = self.rows.binary_search_by(|row| name_of(row).cmp(name)) else {
            return Ok(None);
        };
        let collection = &self.rows[at];
        let id = collection.get("id").and_then(Value::as_str).unwrap_or_default();
        let fields = self.by_collection.get(id).cloned().unwrap_or_default();
        build(
            registry,
            self.tenant_catalog.as_ref(),
            collection,
            fields,
            self.users.get(name),
        )
        .map(Some)
    }
}

/// The rows of every active collection of the transaction's tenant, sorted by name. Three reads:
/// the collections, the fields and the user definitions.
pub async fn definitions(tx: &mut Tx<'_, '_>, registry: &SystemCollectionRegistry) -> Result<Definitions, WriteError> {
    let (collections, fields) = kernel(registry)?;
    let mut rows: Vec<Record> = store::list(tx, collections).await?.into_iter().filter(active).collect();
    rows.sort_by(|a, b| name_of(a).cmp(name_of(b)));
    let mut by_collection: BTreeMap<String, Vec<Record>> = BTreeMap::new();
    for field in store::list(tx, fields).await? {
        if let Some(id) = field.get("collectionId").and_then(Value::as_str) {
            by_collection.entry(id.to_owned()).or_default().push(field);
        }
    }
    let tenant_catalog = catalog_of(tx, registry).await?;
    let users: BTreeMap<String, UserCollection> = definition::load_all(tenant_tx(tx)?)
        .await?
        .into_iter()
        .map(|c| (c.name.clone(), c))
        .collect();
    Ok(Definitions {
        rows,
        by_collection,
        tenant_catalog,
        users,
    })
}

/// The attributes of every active collection of the transaction's tenant, sorted by name (code
/// point; spec p2/10 K5). A caller that serves part of them uses [`definitions`].
pub async fn all(tx: &mut Tx<'_, '_>, registry: &SystemCollectionRegistry) -> Result<Vec<Definition>, WriteError> {
    let read = definitions(tx, registry).await?;
    read.names()
        .map(str::to_owned)
        .collect::<Vec<_>>()
        .iter()
        .filter_map(|name| read.build(registry, name).transpose())
        .collect()
}

fn name_of(record: &Record) -> &str {
    record.get("name").and_then(Value::as_str).unwrap_or_default()
}

fn is_system(record: &Record) -> bool {
    record.get("systemCollection").and_then(Value::as_bool).unwrap_or(false)
}

/// The JSON Schema of collection `name` (spec p2/10 K1–K3): a system collection's from its
/// definition (a config type's is its config type schema), a user collection's from its
/// resolved definition `user`.
fn json_schema(
    registry: &SystemCollectionRegistry,
    name: &str,
    system: bool,
    user: Option<&UserCollection>,
) -> Result<Value, WriteError> {
    if system {
        let collection = registry
            .get(name)
            .ok_or_else(|| WriteError::Internal(format!("system collection {name} is not in the registry")))?;
        return Ok(if schema::is_config_type(collection) {
            schema::config_type_schema(collection, CORE_PACKAGE)
        } else {
            schema::collection_schema(collection, None)
        });
    }
    let user = user.ok_or_else(|| WriteError::Internal(format!("user collection {name} has no definition")))?;
    let collection = user
        .resolve(registry)
        .map_err(|problems| WriteError::Internal(format!("{name}: {}", problems.join("; "))))?;
    Ok(schema::collection_schema(&collection, None))
}

/// The active rules `user` sends to forms (spec p2/26 C7), in name order. [`project`] leaves out
/// what a caller may not read.
fn client_rules(user: Option<&UserCollection>) -> Vec<Value> {
    let rules = user.map_or(&[][..], |user| &user.rules);
    rules
        .iter()
        .filter(|rule| rule.enforce_on_client)
        .map(|rule| {
            let mut item = json!({
                "name": rule.name,
                "errorConditionFormula": rule.expression,
                "errorMessage": rule.message,
                "evaluateOn": rule.evaluate_on.as_str(),
                "severity": rule.severity.as_str(),
            });
            if let Some(field) = &rule.field {
                item["errorField"] = json!(field);
            }
            item
        })
        .collect()
}

/// The attributes of the active collection row `collection`, from its field rows `rows` (any
/// order, inactive ones included) and, for a user collection, its definition `user`.
fn build(
    registry: &SystemCollectionRegistry,
    tenant_catalog: Option<&FieldTypeCatalog>,
    collection: &Record,
    rows: Vec<Record>,
    user: Option<&UserCollection>,
) -> Result<Definition, WriteError> {
    let name = name_of(collection);
    let system = is_system(collection);
    let mut rows: Vec<Record> = rows.into_iter().filter(active).collect();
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
    let catalog = tenant_catalog.unwrap_or_else(|| registry.catalog());
    let mut out = Vec::new();
    let mut served = Vec::new();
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
        let entry = row
            .get("fieldType")
            .and_then(Value::as_str)
            .and_then(|key| catalog.get(key));
        let encrypted = row.get("encrypted").and_then(Value::as_bool).unwrap_or(false);
        let classification = row.get("classification").filter(|v| !v.is_null());
        if encrypted {
            field.insert("encrypted".into(), json!(true));
        }
        if let Some(classification) = classification {
            field.insert("classification".into(), classification.clone());
        }
        // Spec p2/21 R11: a secret is written, never read.
        if classification.and_then(Value::as_str) == Some("secret") {
            field.insert("writeOnly".into(), json!(true));
        }
        if encrypted {
            field.insert("operators".into(), json!([]));
        } else if let Some(entry) = entry {
            let operators: Vec<Value> = core_catalogs::filter::Operator::ALL.into_iter()
                .filter(|op| entry.storage_type.is_some_and(|storage| op.applies_to_field(storage, entry.storage_config.as_ref().is_some_and(|c| c.many), entry.codec)))
                .map(|op| json!({"name":op.as_str(),"operand":op.operand(entry.storage_config.as_ref().is_some_and(|c| c.many))})).collect();
            field.insert("operators".into(), json!(operators));
        }
        // Kn-dev spec p2/42 C4: a hierarchical self lookup takes the tree operators too.
        if row.get(crate::fields::HIERARCHICAL).and_then(Value::as_bool) == Some(true) {
            field.insert(crate::fields::HIERARCHICAL.into(), json!(true));
            if let Some(Value::Array(operators)) = field.get_mut("operators") {
                for op in [
                    core_catalogs::filter::Operator::AncestorsOf,
                    core_catalogs::filter::Operator::DescendantOf,
                ] {
                    operators.push(json!({"name": op.as_str(), "operand": op.operand(false)}));
                }
            }
        }
        if entry.is_some_and(|entry| entry.computed) {
            field.insert("computed".into(), json!(true));
            field.insert("readOnly".into(), json!(true));
            if let Some(formula) = user
                .and_then(|definition| definition.field(field_name))
                .and_then(|field| field.attributes.formula.as_ref())
            {
                field.insert("returnType".into(), json!(formula.return_type));
            } else if let Some(formula) = registry
                .get(name)
                .and_then(|collection| collection.field(field_name))
                .and_then(|field| field.spec.formula.as_ref())
            {
                field.insert("returnType".into(), json!(formula.return_type));
            }
        }
        if let Some(picklist) = user
            .and_then(|u| u.field(field_name))
            .and_then(|f| f.attributes.picklist.as_ref())
        {
            field.insert("picklist".into(), picklist.clone());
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
                    "inverseName": row.get("inverseName").cloned().unwrap_or(Value::Null),
                }),
            );
        }
        out.push(Value::Object(field));
        served.push(row.clone());
    }
    let json_schema = json_schema(registry, name, system, user)?;
    let schema_hash = schema::schema_hash(&json_schema);
    let attributes = json!({
        "name": name,
        "displayName": collection.get("displayName").cloned().unwrap_or(Value::Null),
        "systemCollection": system,
        "readOnly": read_only,
        "displayField": display_field,
        "trackHistory": collection.get("trackHistory").and_then(Value::as_bool).unwrap_or(false),
        "kind": kind,
        "tenancy": tenancy,
        "fields": out,
        "schema": json_schema,
        "schemaHash": schema_hash,
        "validationRules": client_rules(user),
    });
    Ok(Definition {
        attributes,
        collection: collection.clone(),
        fields: served,
    })
}
