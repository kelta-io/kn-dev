//! `POST /api/collections/_define` (spec p1/07 → Wizard API contract, C20): a collection, its
//! fields and its table in one transaction, all or nothing.
//!
//! The document is spec p1/03's package collection document limited to what a tenant may set,
//! with the type aliases of R24. [`define`] checks the whole document first and answers every
//! problem it finds at once, each on its pointer: [`check`] needs no database, and a second pass
//! reads the tenant's collections for a taken name and each reference target. Then it writes the collection
//! (its effect creates the table and the four audit fields), each field in order, and
//! `displayFieldId` and `uniqueConstraints` (spec p2/05), through the write pipeline, so every row gets its version and its
//! `ConfigChanged` and every §2/§3 rule applies with the same codes. A later failure answers on
//! the pointer of the element that failed; the caller rolls back, so nothing is left behind.

use std::collections::BTreeMap;

use core_model::SystemCollectionRegistry;
use core_model::kernel::{COLLECTIONS, FIELDS};
use core_model::spec::AUDIT_FIELDS;
use kn_outbox::PendingReceipt;
use serde_json::{Map, Value, json};

use crate::collections;
use crate::definitions::{invalid, uuid};
use crate::error::{FieldError, WriteError};
use crate::fields;
use crate::pipeline::{Pipeline, Request};
use crate::store::{self, Record, Tx};

/// The document's resource type.
pub const RESOURCE_TYPE: &str = "collection-definitions";

/// The collection keys a tenant may set.
pub const COLLECTION_KEYS: [&str; 18] = [
    "name",
    "idPrefix",
    "displayName",
    "description",
    "active",
    "icon",
    "deprecated",
    // Kn-dev spec p8/27 R10.
    "inNewMenu",
    "treeScope",
    "treeReads",
    "displayField",
    "fields",
    "uniqueConstraints",
    "rangeKeys",
    "ledger",
    // Kn-dev spec p8/23 R1, R8.
    "relatedLists",
    "keyFields",
    // Kn-dev spec p8/25 R9.
    "composer",
];

/// The field keys a tenant may set.
pub const FIELD_KEYS: [&str; 26] = [
    "name",
    "type",
    "displayName",
    "description",
    "required",
    "unique",
    "default",
    "encrypted",
    "classification",
    // Kn-dev spec p10/08 R1: what an erasure does to the field.
    "erasureAction",
    "erasureReplacement",
    "enum",
    "validation",
    "reference",
    "immutable",
    "systemMaintained",
    "typeConfig",
    "picklist",
    "formula",
    "rollup",
    "autoNumber",
    "applicableWhen",
    "derive",
    "money",
    "display",
    "deprecated",
];

/// The keys of a field's `reference`.
pub const REFERENCE_KEYS: [&str; 3] = ["collection", "relationshipName", "inverseName"];

/// What `_define` wrote.
#[derive(Debug)]
pub struct Defined {
    /// The `collections` record.
    pub collection: Record,
    /// Its `fields` records in field order, audit fields first.
    pub fields: Vec<Record>,
    /// The events of every write; commit with them.
    pub pending: Vec<PendingReceipt>,
}

fn refused(pointer: &str, key: &str) -> FieldError {
    invalid(pointer, format!("'{key}' cannot be set by a tenant"))
}

/// The document's problems that need no database. Pointers are relative to
/// `/data/attributes/` (a [`FieldError`]'s field).
pub fn check(registry: &SystemCollectionRegistry, body: &Value) -> Result<Map<String, Value>, Vec<FieldError>> {
    let shape = || {
        vec![FieldError {
            field: None,
            code: Some(crate::error::VALIDATION_FAILED.into()),
            message: format!("The body must be {{\"data\": {{\"type\": \"{RESOURCE_TYPE}\", \"attributes\": {{…}}}}}}"),
            meta: Map::new(),
        }]
    };
    let Some(data) = body.get("data").and_then(Value::as_object) else {
        return Err(shape());
    };
    if data.get("type").and_then(Value::as_str) != Some(RESOURCE_TYPE) {
        return Err(shape());
    }
    let Some(attributes) = data.get("attributes").and_then(Value::as_object) else {
        return Err(shape());
    };
    let mut errors = Vec::new();
    for key in attributes.keys() {
        if !COLLECTION_KEYS.contains(&key.as_str()) {
            errors.push(refused(key, key));
        }
    }
    if let Some(error) = collections::name_error(attributes.get("name"), "name", &|_| false) {
        errors.push(error);
    }
    let catalog = registry.catalog();
    let mut names: BTreeMap<String, usize> = BTreeMap::new();
    let mut columns: BTreeMap<String, String> = BTreeMap::new();
    let list = match attributes.get("fields") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(list)) => list.clone(),
        Some(_) => {
            errors.push(invalid("fields", "fields must be an array of field documents"));
            Vec::new()
        }
    };
    for (i, field) in list.iter().enumerate() {
        let at = |key: &str| format!("fields/{i}/{key}");
        let Some(field) = field.as_object() else {
            errors.push(invalid(&format!("fields/{i}"), "A field must be an object"));
            continue;
        };
        for key in field.keys() {
            if !FIELD_KEYS.contains(&key.as_str()) {
                errors.push(refused(&at(key), key));
            }
        }
        match fields::name_error(field.get("name"), &at("name"), true) {
            Some(error) => errors.push(error),
            None => {
                let name = field.get("name").and_then(Value::as_str).unwrap_or_default().to_owned();
                if names.insert(name.clone(), i).is_some() {
                    errors.push(FieldError::new(
                        &at("name"),
                        "unique",
                        crate::messages::render("unique", &[]),
                    ));
                } else if !field
                    .get("type")
                    .and_then(Value::as_str)
                    .and_then(|key| catalog.resolve(key))
                    .is_some_and(|entry| entry.computed)
                {
                    match fields::column_of(&name, &at("name")) {
                        Err(error) => errors.push(*error),
                        Ok(column) => {
                            let clash = if core_storage::naming::is_system_column(&column) {
                                Some("the platform".to_owned())
                            } else {
                                columns.get(&column).map(|other| format!("field '{other}'"))
                            };
                            match clash {
                                Some(by) => errors.push(FieldError::new(
                                    &at("name"),
                                    crate::definitions::COLUMN_NAME_CONFLICT,
                                    format!(
                                        "Field '{name}' would use column '{column}', which {by} already uses; choose \
                                         another name"
                                    ),
                                )),
                                None => {
                                    columns.insert(column, name);
                                }
                            }
                        }
                    }
                }
            }
        }
        let entry = match field.get("type") {
            Some(Value::String(input)) => {
                let entry = fields::resolve_type(catalog, input);
                if entry.is_none() {
                    errors.push(fields::type_error(input, &at("type")));
                }
                entry
            }
            None | Some(Value::Null) => {
                errors.push(FieldError::new(
                    &at("type"),
                    "nullable",
                    crate::messages::render("nullable", &[]),
                ));
                None
            }
            Some(_) => {
                errors.push(fields::type_error(&field["type"].to_string(), &at("type")));
                None
            }
        };
        let reference = field.get("reference");
        if let Some(reference) = reference.filter(|r| !r.is_null()) {
            match reference.as_object() {
                None => errors.push(invalid(&at("reference"), "reference must be an object")),
                Some(reference) => {
                    for key in reference.keys() {
                        if !REFERENCE_KEYS.contains(&key.as_str()) {
                            errors.push(refused(&format!("fields/{i}/reference/{key}"), key));
                        }
                    }
                }
            }
        }
        if let Some(entry) = entry {
            let target = reference
                .and_then(|r| r.get("collection"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty());
            match (entry.relationship.is_some(), target) {
                (true, None) => errors.push(invalid(
                    &format!("fields/{i}/reference/collection"),
                    "A reference field needs a target collection",
                )),
                (false, Some(_)) => errors.push(invalid(
                    &at("reference"),
                    format!("A {} field has no reference", entry.key),
                )),
                _ => {}
            }
        }
    }
    if let Some(display) = attributes.get("displayField").filter(|v| !v.is_null()) {
        let known = display
            .as_str()
            .is_some_and(|d| names.contains_key(d) || AUDIT_FIELDS.contains(&d));
        if !known {
            errors.push(invalid(
                "displayField",
                "Display field must be a field of this collection",
            ));
        } else if let Some(&i) = display.as_str().and_then(|d| names.get(d))
            && list[i].get("type").and_then(Value::as_str) == Some("MONEY")
        {
            // Kn-dev spec p10/03 R9.
            errors.push(FieldError::new(
                "displayField",
                "moneyKey",
                "A MONEY field cannot be the display field: a name is text",
            ));
        }
    }
    if errors.is_empty() {
        Ok(attributes.clone())
    } else {
        Err(errors)
    }
}

/// The document key of `fields` attribute `attribute`.
fn field_key(attribute: &str) -> &str {
    match attribute {
        "uniqueConstraint" => "unique",
        "defaultValue" => "default",
        "referenceTarget" | "referenceCollectionId" => "reference/collection",
        "relationshipName" => "reference/relationshipName",
        "inverseName" => "reference/inverseName",
        "constraints" => "validation",
        "fieldTypeConfig" => "typeConfig",
        other => other,
    }
}

/// `error` with its pointers moved under field `index` (or kept on the collection).
fn at(error: WriteError, index: Option<usize>) -> WriteError {
    match error {
        WriteError::Validation(errors) => WriteError::Validation(
            errors
                .into_iter()
                .map(|mut e| {
                    e.field = match (index, e.field.as_deref()) {
                        (Some(i), Some(field)) => Some(format!("fields/{i}/{}", field_key(field))),
                        (Some(i), None) => Some(format!("fields/{i}")),
                        (None, Some("displayFieldId")) => Some("displayField".into()),
                        (None, field) => field.map(str::to_owned),
                    };
                    e
                })
                .collect(),
        ),
        other => other,
    }
}

/// The `fields` record of document field `field`, at position `index` of collection `id`.
fn field_body(id: &Value, index: usize, field: &Map<String, Value>) -> Record {
    let mut body = Record::new();
    body.insert("collectionId".into(), id.clone());
    for (key, attribute) in [
        ("name", "name"),
        ("type", "fieldType"),
        ("displayName", "displayName"),
        ("description", "description"),
        ("required", "required"),
        ("unique", "uniqueConstraint"),
        ("default", "defaultValue"),
        ("immutable", "immutable"),
        ("systemMaintained", "systemMaintained"),
        ("encrypted", "encrypted"),
        ("classification", "classification"),
        ("erasureAction", "erasureAction"),
        ("erasureReplacement", "erasureReplacement"),
        ("typeConfig", "fieldTypeConfig"),
        ("picklist", "picklist"),
        ("formula", "formula"),
        ("rollup", "rollup"),
        ("autoNumber", "autoNumber"),
        ("applicableWhen", "applicableWhen"),
        ("derive", "derive"),
        ("money", "money"),
        ("display", "display"),
        ("deprecated", "deprecated"),
    ] {
        if let Some(value) = field.get(key) {
            body.insert(attribute.into(), value.clone());
        }
    }
    let mut constraints = field
        .get("validation")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(values) = field.get("enum").filter(|v| !v.is_null()) {
        constraints.insert("enumValues".into(), values.clone());
    }
    if !constraints.is_empty() {
        body.insert("constraints".into(), Value::Object(constraints));
    }
    if let Some(reference) = field.get("reference").and_then(Value::as_object) {
        if let Some(target) = reference.get("collection") {
            body.insert("referenceTarget".into(), target.clone());
        }
        if let Some(name) = reference.get("relationshipName") {
            body.insert("relationshipName".into(), name.clone());
        }
        if let Some(name) = reference.get("inverseName") {
            body.insert("inverseName".into(), name.clone());
        }
    }
    body.insert("fieldOrder".into(), json!(AUDIT_FIELDS.len() + index));
    body
}

/// The document's problems that need the tenant's stored collections, so that `_define`
/// answers them with the others (C20): a taken name (R4) and each reference target that is not
/// an active collection a field may reference (C18). A field may reference the collection the
/// document defines.
async fn stored_errors(
    registry: &SystemCollectionRegistry,
    tx: &mut Tx<'_, '_>,
    body: &Value,
) -> Result<Vec<FieldError>, WriteError> {
    let Some(attributes) = body.pointer("/data/attributes").and_then(Value::as_object) else {
        return Ok(Vec::new());
    };
    let collections = registry
        .get(COLLECTIONS)
        .ok_or_else(|| WriteError::Internal("no collections collection".into()))?;
    let own = attributes.get("name").and_then(Value::as_str);
    let mut errors = Vec::new();
    if let Some(name) = own
        && !store::find_by(tx, collections, "name", &json!(name)).await?.is_empty()
    {
        errors.push(FieldError::new(
            "name",
            "unique",
            crate::messages::render("unique", &[]),
        ));
    }
    let list = attributes
        .get("fields")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for (i, field) in list.iter().enumerate() {
        let Some(target) = field
            .pointer("/reference/collection")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty() && Some(*t) != own)
        else {
            continue;
        };
        let pointer = format!("fields/{i}/reference/collection");
        let row = store::find_by(tx, collections, "name", &json!(target))
            .await?
            .into_iter()
            .next();
        let active = row
            .as_ref()
            .is_some_and(|r| r.get("active").and_then(Value::as_bool).unwrap_or(true));
        if !active || target == core_model::kernel::TENANTS {
            errors.push(invalid(
                &pointer,
                format!("Reference target '{target}' is not an active collection"),
            ));
        } else if let Err(core_storage::PlanError::NotATarget(t)) =
            core_storage::plan::reference_target(registry, target)
        {
            errors.push(invalid(
                &pointer,
                format!("Collection '{t}' cannot be a reference target"),
            ));
        }
    }
    Ok(errors)
}

// Sources precede their formulas regardless of presentation order; fieldOrder retains the
// caller's original index. Parsing uses the portable hard cap, and each actual field write
// still runs the effective tenant compiler limits and every ordinary permission/guard.
fn formula_order(list: &[Map<String, Value>]) -> Result<Vec<usize>, WriteError> {
    use std::cmp::Reverse;
    use std::collections::{BTreeSet, BinaryHeap};
    let computed = |field: &Map<String, Value>| field.get("formula").is_some_and(|value| !value.is_null());
    let names: BTreeMap<&str, usize> = list
        .iter()
        .enumerate()
        .filter_map(|(index, field)| field.get("name").and_then(Value::as_str).map(|name| (name, index)))
        .collect();
    let mut dependencies = vec![Vec::new(); list.len()];
    let limits = core_formula::Limits {
        max_expression_bytes: 1_048_576,
        ..core_formula::Limits::default()
    };
    let engine = core_formula::Engine::default();
    let invalid = |pointer: String, diagnostic: core_formula::Diagnostic| {
        WriteError::field(
            FieldError::new(&pointer, "FORMULA_INVALID", "Formula definition is invalid")
                .with_meta(Map::from_iter([("diagnostics".to_owned(), json!([diagnostic]))])),
        )
    };
    for (index, field) in list.iter().enumerate() {
        // A formula's sources and, kn-dev spec p8/13, a condition's are written first.
        let expressions = [
            (
                field
                    .get("formula")
                    .and_then(|formula| formula.get("expression"))
                    .and_then(Value::as_str),
                "formula",
            ),
            (field.get("applicableWhen").and_then(Value::as_str), "applicableWhen"),
            // Kn-dev spec p8/16: a derivation's sources and its lookups' references.
            (
                field
                    .get("derive")
                    .and_then(|derive| derive.get("expression"))
                    .and_then(Value::as_str),
                "derive",
            ),
        ];
        let lookups = field
            .get("derive")
            .and_then(|derive| derive.get("lookups"))
            .and_then(Value::as_object);
        for (expression, member) in expressions {
            let Some(expression) = expression else { continue };
            let refs = engine
                .extract_field_refs(expression, limits)
                .map_err(|diagnostic| invalid(format!("fields/{index}/{member}"), diagnostic))?;
            dependencies[index].extend(
                refs.iter()
                    // Kn-dev spec p8/40 R40: a path starts at a reference of this collection.
                    .map(|name| name.split('.').next().unwrap_or(name))
                    .filter(|name| !lookups.is_some_and(|lookups| lookups.contains_key(*name)))
                    .filter_map(|name| names.get(name).copied())
                    .filter(|source| *source != index),
            );
        }
        for lookup in lookups.into_iter().flat_map(|lookups| lookups.values()) {
            if let Some(source) = lookup
                .get("reference")
                .and_then(Value::as_str)
                .and_then(|name| names.get(name).copied())
                .filter(|source| *source != index)
            {
                dependencies[index].push(source);
            }
        }
    }
    let mut incoming = dependencies.iter().map(Vec::len).collect::<Vec<_>>();
    let mut dependants = vec![Vec::new(); list.len()];
    for (index, sources) in dependencies.iter().enumerate() {
        for source in sources {
            dependants[*source].push(index);
        }
    }
    let mut ready = BinaryHeap::new();
    for (index, count) in incoming.iter().enumerate() {
        if *count == 0 {
            ready.push(Reverse((computed(&list[index]), index)));
        }
    }
    let mut order = Vec::with_capacity(list.len());
    while let Some(Reverse((_, index))) = ready.pop() {
        order.push(index);
        for dependant in &dependants[index] {
            incoming[*dependant] -= 1;
            if incoming[*dependant] == 0 {
                ready.push(Reverse((computed(&list[*dependant]), *dependant)));
            }
        }
    }
    if order.len() != list.len() {
        // Find an actual back edge iteratively; an acyclic dependant of a cycle is not
        // incorrectly blamed merely because Kahn's ordering left it unscheduled.
        let mut complete = BTreeSet::new();
        for root in 0..list.len() {
            if complete.contains(&root) {
                continue;
            }
            let mut active = BTreeSet::from([root]);
            let mut stack = vec![(root, 0usize)];
            while let Some((index, next)) = stack.last_mut() {
                if *next == dependencies[*index].len() {
                    complete.insert(*index);
                    active.remove(index);
                    stack.pop();
                    continue;
                }
                let source = dependencies[*index][*next];
                *next += 1;
                if active.contains(&source) {
                    let member = if computed(&list[source]) {
                        "formula"
                    } else if list[source].get("derive").is_some_and(|d| !d.is_null()) {
                        "derive"
                    } else {
                        "applicableWhen"
                    };
                    return Err(invalid(
                        format!("fields/{source}/{member}"),
                        core_formula::Diagnostic {
                            code: "CYCLE".to_owned(),
                            message: "Formula dependencies contain a cycle".to_owned(),
                            position: None,
                        },
                    ));
                }
                if !complete.contains(&source) {
                    active.insert(source);
                    stack.push((source, 0));
                }
            }
        }
        return Err(WriteError::Internal("formula dependency ordering failed".to_owned()));
    }
    Ok(order)
}

/// Checks `body` and writes the collection, its fields and its table in `tx` as `request`.
/// The caller commits with [`Defined::pending`], or rolls back on an error.
pub async fn define(
    pipeline: &Pipeline,
    tx: &mut Tx<'_, '_>,
    request: &Request<'_>,
    body: &Value,
) -> Result<Defined, WriteError> {
    let registry = pipeline.registry();
    let checked = check(registry, body);
    let mut errors = match &checked {
        Ok(_) => Vec::new(),
        Err(errors) => errors.clone(),
    };
    errors.extend(stored_errors(registry, tx, body).await?);
    let attributes = match checked {
        Ok(attributes) if errors.is_empty() => attributes,
        _ => return Err(WriteError::Validation(errors)),
    };
    let list: Vec<Map<String, Value>> = attributes
        .get("fields")
        .and_then(Value::as_array)
        .map(|l| l.iter().filter_map(|f| f.as_object().cloned()).collect())
        .unwrap_or_default();
    let order = formula_order(&list)?;
    let collections = registry
        .get(COLLECTIONS)
        .ok_or_else(|| WriteError::Internal("no collections collection".into()))?;
    let fields = registry
        .get(FIELDS)
        .ok_or_else(|| WriteError::Internal("no fields collection".into()))?;
    let mut pending = Vec::new();
    let mut collection = Record::new();
    for key in [
        "name",
        "idPrefix",
        "displayName",
        "description",
        "active",
        "icon",
        "deprecated",
        "inNewMenu",
        "treeScope",
        "treeReads",
        // Kn-dev spec p8/25 R9.
        "composer",
    ] {
        if let Some(value) = attributes.get(key) {
            collection.insert(key.into(), value.clone());
        }
    }
    let created = pipeline
        .create(tx, request, collections, collection)
        .await
        .map_err(|e| at(e, None))?;
    pending.extend(created.pending);
    let id_value = created.record.get("id").cloned().unwrap_or(Value::Null);
    let id = uuid(&created.record, "id").ok_or_else(|| WriteError::Internal("a collection without an id".into()))?;
    // Kn-dev spec p8/14 R22: a display's rules read the record, so they are written once every
    // field exists. They are not stored values: they order nothing and form no cycle.
    let mut ruled = Vec::new();
    let mut ruled_ids = Vec::new();
    for index in order {
        let field = &list[index];
        let mut body = field_body(&id_value, index, field);
        if let Some(Value::Object(display)) = body.get_mut("display")
            && display
                .get("rules")
                .and_then(Value::as_array)
                .is_some_and(|r| !r.is_empty())
        {
            display.remove("rules");
            ruled.push(index);
        }
        let written = pipeline
            .create(tx, request, fields, body)
            .await
            .map_err(|e| at(e, Some(index)))?;
        if ruled.last() == Some(&index) {
            let id = uuid(&written.record, "id").ok_or_else(|| WriteError::Internal("a field without an id".into()))?;
            ruled_ids.push((index, id));
        }
        pending.extend(written.pending);
    }
    for (index, id) in ruled_ids {
        let display = list[index].get("display").cloned().unwrap_or(Value::Null);
        let updated = pipeline
            .update(
                tx,
                request,
                fields,
                id,
                Record::from_iter([("display".to_owned(), display)]),
            )
            .await
            .map_err(|e| at(e, Some(index)))?;
        pending.extend(updated.pending);
    }
    let mut stored_fields = store::find_by(tx, fields, "collectionId", &id_value).await?;
    let order = |r: &Record| r.get("fieldOrder").and_then(Value::as_i64).unwrap_or(i64::MAX);
    stored_fields.sort_by(|a, b| {
        order(a).cmp(&order(b)).then_with(|| {
            a.get("name")
                .map(Value::to_string)
                .cmp(&b.get("name").map(Value::to_string))
        })
    });
    let mut record = created.record;
    // `displayFieldId`, `uniqueConstraints` and `rangeKeys` name fields: written once the fields are.
    let mut change = Record::new();
    if let Some(display) = attributes.get("displayField").and_then(Value::as_str) {
        let field_id = stored_fields
            .iter()
            .find(|f| f.get("name").and_then(Value::as_str) == Some(display))
            .and_then(|f| f.get("id").cloned())
            .unwrap_or(Value::Null);
        change.insert("displayFieldId".into(), field_id);
    }
    if let Some(keys) = attributes.get("uniqueConstraints").filter(|v| !v.is_null()) {
        change.insert("uniqueConstraints".into(), keys.clone());
    }
    // Kn-dev spec p2/48: range keys name fields too.
    if let Some(ledger) = attributes.get("ledger").filter(|v| !v.is_null()) {
        change.insert("ledger".into(), ledger.clone());
    }
    // Kn-dev spec p8/23: related lists and key fields name fields too.
    for key in ["relatedLists", "keyFields"] {
        if let Some(value) = attributes.get(key).filter(|v| !v.is_null()) {
            change.insert(key.into(), value.clone());
        }
    }
    if let Some(keys) = attributes.get("rangeKeys").filter(|v| !v.is_null()) {
        change.insert("rangeKeys".into(), keys.clone());
    }
    if !change.is_empty() {
        let updated = pipeline
            .update(tx, request, collections, id, change)
            .await
            .map_err(|e| at(e, None))?;
        pending.extend(updated.pending);
        record = updated.record;
    }
    Ok(Defined {
        collection: record,
        fields: stored_fields,
        pending,
    })
}

#[cfg(test)]
mod tests;
