//! The tenant's OpenAPI 3.1 document (kn-dev spec p10/15 R19-R25): the data collections a caller
//! may read, as the record API serves them, built from the same served definitions as
//! `GET /api/collection-definitions` (the `collection-schema.v1` attributes each caller is
//! served), by this one function, so the two cannot disagree (R22).
//!
//! The document describes shapes only: it never holds a record, a setting value, an org node id
//! or another tenant's name (R25). A field the caller's profile hides is already absent from the
//! served definition, so it is absent here; a read-only one is `readOnly`.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

/// The OpenAPI document's media type (kn-dev spec p10/15 R19).
pub const MEDIA_TYPE: &str = "application/vnd.oai.openapi+json;version=3.1.0";
/// The JSON:API media type of the record routes.
pub const JSONAPI: &str = "application/vnd.api+json";

/// One served collection definition: its name and the `collection-schema.v1` attributes as the
/// caller is served them.
#[derive(Clone, Debug)]
pub struct Served {
    /// The collection's name.
    pub name: String,
    /// The served attributes (`collection-schema.v1`).
    pub attributes: Value,
}

/// What the document is built from.
#[derive(Clone, Debug)]
pub struct Input<'a> {
    /// The public API's contract major (the kn-protocol `openapi/core` `info.version` major).
    pub contract_major: u64,
    /// The served definitions, in name order.
    pub served: &'a [Served],
    /// `generated/app-surface.json`: the platform operations an app calls (R20 c).
    pub app_surface: &'a Value,
    /// The error catalog's codes (R20 d).
    pub error_codes: &'a [String],
}

/// The definition version (R21): SHA-256 of the served collections' `schemaHash` values in name
/// order. It changes exactly when a served schema does.
pub fn definition_version(served: &[Served]) -> String {
    let mut hash = Sha256::new();
    let mut ordered: Vec<&Served> = served.iter().collect();
    ordered.sort_by(|a, b| a.name.cmp(&b.name));
    for one in ordered {
        let text = one
            .attributes
            .get("schemaHash")
            .and_then(Value::as_str)
            .unwrap_or_default();
        hash.update(text.as_bytes());
        hash.update(b"\n");
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// `info.version`: `<contract major>+<definition version>` (R21, R29).
pub fn version(contract_major: u64, served: &[Served]) -> String {
    format!("{contract_major}+{}", definition_version(served))
}

/// The collections the document describes: data collections the caller may read (R20 a). A config
/// type, a log and a collection whose rules the caller cannot read are left out.
pub fn describes(attributes: &Value) -> bool {
    attributes.get("kind").and_then(Value::as_str) == Some("data")
}

/// `Name` as a schema name: `purchase-orders` is `PurchaseOrders`.
fn pascal(name: &str) -> String {
    name.split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            chars
                .next()
                .map(|c| c.to_ascii_uppercase().to_string() + chars.as_str())
                .unwrap_or_default()
        })
        .collect()
}

/// The filter operators that apply to a field of storage type `type_key` (records.yaml's matrix).
fn operators(type_key: &str) -> Vec<&'static str> {
    let mut ops = vec!["eq", "neq", "in", "isnull"];
    match type_key {
        "MULTI_PICKLIST" => return vec!["isnull", "contains", "containsAny", "containsAll", "eq", "neq"],
        "STRING" | "TEXT" | "PICKLIST" | "EMAIL" | "URL" | "PHONE" | "RICH_TEXT" => {
            ops.extend(["contains", "starts", "ends", "icontains", "istarts", "iends", "ieq"]);
            ops.extend(["gt", "gte", "lt", "lte"]);
        }
        "JSON" => ops.extend(["contains", "starts", "ends", "icontains", "istarts", "iends", "ieq"]),
        "INTEGER" | "LONG" | "FLOAT" | "DOUBLE" | "DECIMAL" | "MONEY" | "PERCENT" | "DATE" | "DATETIME" => {
            ops.extend(["gt", "gte", "lt", "lte"]);
        }
        _ => {}
    }
    ops
}

/// Rewrites `#/$defs/<x>` references of one collection's schema to its component names.
fn rehome(value: &mut Value, prefix: &str) {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(reference)) = map.get_mut("$ref")
                && let Some(rest) = reference.strip_prefix("#/$defs/")
            {
                *reference = format!("#/components/schemas/{prefix}{}", sanitize(rest));
            }
            for child in map.values_mut() {
                rehome(child, prefix);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| rehome(item, prefix)),
        _ => {}
    }
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
        .collect()
}

fn error_response(description: &str) -> Value {
    json!({
        "description": description,
        "content": { JSONAPI: { "schema": { "$ref": "#/components/schemas/Error" } } },
    })
}

fn errors() -> Value {
    json!({
        "400": error_response("A malformed request"),
        "401": error_response("No valid credential"),
        "403": error_response("The caller may not do this"),
        "404": error_response("Not found"),
        "429": error_response("A rate limit; see Retry-After"),
    })
}

/// The relationship names of a collection's schema (properties with `x-kn-ref`), and its
/// attribute properties.
fn split(schema: &Value) -> (Map<String, Value>, Map<String, Value>) {
    let mut attributes = Map::new();
    let mut relationships = Map::new();
    if let Some(Value::Object(properties)) = schema.get("properties") {
        for (name, property) in properties {
            if property.get("x-kn-ref").is_some() {
                relationships.insert(name.clone(), property.clone());
            } else {
                attributes.insert(name.clone(), property.clone());
            }
        }
    }
    (attributes, relationships)
}

/// Whether every property the caller is served is read-only (a read-only profile: R20 b).
fn all_read_only(properties: &Map<String, Value>) -> bool {
    !properties.is_empty()
        && properties
            .values()
            .all(|p| p.get("readOnly").and_then(Value::as_bool) == Some(true))
}

fn list_parameters(name: &str, attributes: &Map<String, Value>, relationships: &Map<String, Value>) -> Vec<Value> {
    let mut parameters = Vec::new();
    for (field, property) in attributes.iter().chain(relationships.iter()) {
        let type_key = property
            .get("x-kn-field-type")
            .and_then(Value::as_str)
            .unwrap_or("STRING");
        for operator in operators(type_key) {
            parameters.push(json!({
                "name": format!("filter[{field}][{operator}]"),
                "in": "query",
                "required": false,
                "schema": { "type": "string" },
            }));
        }
    }
    parameters.push(json!({
        "name": "sort", "in": "query", "required": false, "schema": { "type": "string" },
        "description": "A comma-separated list of fields; a leading - sorts descending.",
    }));
    parameters.push(json!({
        "name": format!("fields[{name}]"), "in": "query", "required": false,
        "schema": { "type": "string" },
        "description": "A comma-separated sparse fieldset.",
    }));
    let paths: Vec<&String> = relationships.keys().collect();
    parameters.push(json!({
        "name": "include", "in": "query", "required": false,
        "schema": { "type": "string" },
        "description": format!("Relationship paths to include: {}.", paths.iter().map(|p| p.as_str()).collect::<Vec<_>>().join(", ")),
        "x-kn-include": paths,
    }));
    for page in ["page[number]", "page[size]"] {
        parameters.push(
            json!({ "name": page, "in": "query", "required": false, "schema": { "type": "integer", "minimum": 1 } }),
        );
    }
    parameters
}

/// One collection: its component schemas and its paths, added to `schemas` and `paths`.
fn collection(served: &Served, schemas: &mut Map<String, Value>, paths: &mut Map<String, Value>) {
    let name = served.name.as_str();
    let attributes = &served.attributes;
    let Some(mut schema) = attributes.get("schema").cloned() else {
        return;
    };
    let type_name = pascal(name);
    let prefix = format!("{type_name}_");
    if let Some(Value::Object(defs)) = schema.as_object_mut().and_then(|m| m.remove("$defs")) {
        for (key, mut def) in defs {
            rehome(&mut def, &prefix);
            schemas.insert(format!("{prefix}{}", sanitize(&key)), def);
        }
    }
    rehome(&mut schema, &prefix);
    let collection_deprecated = attributes.get("deprecated").and_then(Value::as_bool) == Some(true);
    let (mut attribute_properties, relationship_properties) = split(&schema);
    // A field's `deprecated` rides from the definition's fields (R27); display only.
    if let Some(Value::Array(fields)) = attributes.get("fields") {
        for field in fields {
            if field.get("deprecated").and_then(Value::as_bool) == Some(true)
                && let Some(field_name) = field.get("name").and_then(Value::as_str)
                && let Some(Value::Object(property)) = attribute_properties.get_mut(field_name)
            {
                property.insert("deprecated".into(), Value::Bool(true));
            }
        }
    }
    let read_only_all = all_read_only(&attribute_properties) && relationship_properties.is_empty();
    let collection_read_only = attributes.get("readOnly").and_then(Value::as_bool) == Some(true);
    let writable = !collection_read_only && !read_only_all;
    let required: Vec<Value> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|r| {
            r.iter()
                .filter(|n| n.as_str().is_some_and(|n| attribute_properties.contains_key(n)))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let mut attribute_schema = json!({
        "type": "object",
        "properties": attribute_properties,
    });
    if !required.is_empty() {
        attribute_schema["required"] = Value::Array(required);
    }
    // R24: what `kn-sdk-types --from-openapi` needs to rebuild the collection's schema as
    // `collection-definitions` serves it: the type, its schema hash and the relationship
    // properties that the attributes leave out.
    attribute_schema["x-kn-type"] = json!(name);
    if let Some(hash) = attributes.get("schemaHash").and_then(Value::as_str) {
        attribute_schema["x-kn-schema-hash"] = json!(hash);
    }
    if !relationship_properties.is_empty() {
        attribute_schema["x-kn-relationship-properties"] = json!(relationship_properties);
    }
    schemas.insert(format!("{type_name}Attributes"), attribute_schema);
    let mut relationships = Map::new();
    for (field, property) in &relationship_properties {
        let target = property
            .pointer("/x-kn-ref/type")
            .and_then(Value::as_str)
            .unwrap_or("records");
        relationships.insert(
            field.clone(),
            json!({
                "type": "object",
                "properties": { "data": { "oneOf": [
                    { "type": "null" },
                    { "type": "object", "required": ["type", "id"],
                      "properties": { "type": { "const": target }, "id": { "type": "string" } } },
                ] } },
            }),
        );
    }
    schemas.insert(
        type_name.clone(),
        json!({
            "type": "object",
            "required": ["type", "id"],
            "properties": {
                "type": { "const": name },
                "id": { "type": "string" },
                "attributes": { "$ref": format!("#/components/schemas/{type_name}Attributes") },
                "relationships": { "type": "object", "properties": relationships },
                "links": { "type": "object" },
                "meta": { "type": "object" },
            },
        }),
    );
    // R20 e: the names of the collection's validation rules and their `errorField`, never a
    // formula or a message.
    let rules: Vec<Value> = attributes
        .get("validationRules")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|rule| {
            let rule_name = rule.get("name").and_then(Value::as_str)?;
            let mut out = json!({ "name": rule_name });
            if let Some(field) = rule.get("errorField").and_then(Value::as_str) {
                out["errorField"] = json!(field);
            }
            Some(out)
        })
        .collect();
    let operation = |id: &str, summary: &str| {
        let mut op = json!({ "operationId": id, "summary": summary, "tags": [name] });
        if collection_deprecated {
            op["deprecated"] = Value::Bool(true);
        }
        op["x-kn-validation-rules"] = Value::Array(rules.clone());
        op
    };
    let document = |status: &str, description: &str| {
        json!({ status: { "description": description, "content": { JSONAPI: { "schema": {
            "type": "object", "required": ["data"],
            "properties": { "data": { "$ref": format!("#/components/schemas/{type_name}") },
                            "included": { "type": "array", "items": { "type": "object" } },
                            "links": { "type": "object" }, "meta": { "type": "object" } } } } } } })
    };
    let body = json!({ "required": true, "content": { JSONAPI: { "schema": {
        "type": "object", "required": ["data"],
        "properties": { "data": { "type": "object", "required": ["type"],
            "properties": { "type": { "const": name },
                "attributes": { "$ref": format!("#/components/schemas/{type_name}Attributes") },
                "relationships": { "type": "object" } } } } } } } });
    let id_parameter = json!({ "name": "id", "in": "path", "required": true, "schema": { "type": "string" } });

    let mut collection_item = Map::new();
    let mut list = operation(&format!("list_{}", sanitize(name)), &format!("List {name}"));
    list["parameters"] = Value::Array(list_parameters(
        name,
        &attribute_properties_of(schemas, &type_name),
        &relationship_properties,
    ));
    let mut list_responses = errors();
    list_responses["200"] = json!({ "description": "A page of records", "content": { JSONAPI: { "schema": {
        "type": "object", "required": ["data"],
        "properties": { "data": { "type": "array", "items": { "$ref": format!("#/components/schemas/{type_name}") } },
                        "included": { "type": "array", "items": { "type": "object" } },
                        "links": { "type": "object" }, "meta": { "type": "object" } } } } } });
    list["responses"] = list_responses;
    collection_item.insert("get".into(), list);
    let mut one = Map::new();
    let mut read = operation(&format!("get_{}", sanitize(name)), &format!("Read one of {name}"));
    read["parameters"] =
        json!([id_parameter.clone(), { "name": "include", "in": "query", "schema": { "type": "string" } }]);
    let mut read_responses = errors();
    merge(&mut read_responses, document("200", "The record"));
    read["responses"] = read_responses;
    one.insert("get".into(), read);
    if writable {
        let mut create = operation(&format!("create_{}", sanitize(name)), &format!("Create one of {name}"));
        create["requestBody"] = body.clone();
        let mut create_responses = errors();
        merge(&mut create_responses, document("201", "The created record"));
        create_responses["409"] = error_response("A conflict");
        create_responses["422"] =
            error_response("A validation rule or a field check failed; `meta.rule` names the rule");
        create["responses"] = create_responses;
        collection_item.insert("post".into(), create);
        let mut update = operation(&format!("update_{}", sanitize(name)), &format!("Update one of {name}"));
        update["parameters"] =
            json!([id_parameter.clone(), { "name": "If-Match", "in": "header", "schema": { "type": "string" } }]);
        update["requestBody"] = body;
        let mut update_responses = errors();
        merge(&mut update_responses, document("200", "The updated record"));
        update_responses["412"] = error_response("The ETag no longer matches");
        update_responses["422"] =
            error_response("A validation rule or a field check failed; `meta.rule` names the rule");
        update["responses"] = update_responses;
        one.insert("patch".into(), update);
        let mut delete = operation(&format!("delete_{}", sanitize(name)), &format!("Delete one of {name}"));
        delete["parameters"] =
            json!([id_parameter, { "name": "If-Match", "in": "header", "schema": { "type": "string" } }]);
        let mut delete_responses = errors();
        delete_responses["204"] = json!({ "description": "Deleted" });
        delete["responses"] = delete_responses;
        one.insert("delete".into(), delete);
    }
    paths.insert(format!("/api/{name}"), Value::Object(collection_item));
    paths.insert(format!("/api/{name}/{{id}}"), Value::Object(one));
}

/// Adds `extra`'s members to `target`, both objects.
fn merge(target: &mut Value, extra: Value) {
    if let (Value::Object(target), Value::Object(extra)) = (target, extra) {
        target.extend(extra);
    }
}

fn attribute_properties_of(schemas: &Map<String, Value>, type_name: &str) -> Map<String, Value> {
    schemas
        .get(&format!("{type_name}Attributes"))
        .and_then(|s| s.get("properties"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// The platform operations an app calls (R20 c): `generated/app-surface.json`'s `operations`, each
/// `{method, path, operationId, summary, contract}`.
fn app_surface(surface: &Value, paths: &mut Map<String, Value>) {
    for op in surface
        .get("operations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(method), Some(path), Some(id)) = (
            op.get("method").and_then(Value::as_str),
            op.get("path").and_then(Value::as_str),
            op.get("operationId").and_then(Value::as_str),
        ) else {
            continue;
        };
        let entry = paths.entry(path.to_owned()).or_insert_with(|| json!({}));
        let mut operation = json!({
            "operationId": id,
            "summary": op.get("summary").cloned().unwrap_or(Value::Null),
            "tags": ["platform"],
            "responses": errors(),
        });
        if let Some(contract) = op.get("contract") {
            operation["x-kn-contract"] = contract.clone();
        }
        if op.get("deprecated").and_then(Value::as_bool) == Some(true) {
            operation["deprecated"] = Value::Bool(true);
        }
        operation["responses"]["200"] =
            json!({ "description": "The answer", "content": { JSONAPI: { "schema": { "type": "object" } } } });
        entry[method.to_ascii_lowercase()] = operation;
    }
}

/// The document (R19-R25).
pub fn document(input: &Input<'_>) -> Value {
    let mut schemas = Map::new();
    let mut paths = Map::new();
    let mut seen = BTreeSet::new();
    for served in input.served {
        if !describes(&served.attributes) || !seen.insert(served.name.clone()) {
            continue;
        }
        collection(served, &mut schemas, &mut paths);
    }
    app_surface(input.app_surface, &mut paths);
    schemas.insert(
        "Error".into(),
        json!({
            "type": "object",
            "required": ["errors"],
            "properties": { "errors": { "type": "array", "items": {
                "type": "object",
                "properties": {
                    "status": { "type": "string" },
                    "code": { "type": "string", "enum": input.error_codes },
                    "title": { "type": "string" },
                    "detail": { "type": "string" },
                    "source": { "type": "object" },
                    "meta": { "type": "object", "properties": {
                        "requestId": { "type": "string" },
                        "rule": { "type": "string", "description": "The validation rule's stable name (422 VALIDATION_RULE_FAILED)." },
                    } },
                },
            } } },
            "x-kn-error-catalog": "errors.yaml",
        }),
    );
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "Tenant API",
            "version": version(input.contract_major, input.served),
            "description": "The collections this caller may use and the platform operations an app calls. Shapes only: no record, setting value or secret.",
        },
        "servers": [{ "url": "/{tenantSlug}", "variables": { "tenantSlug": { "default": "tenant" } } }],
        "security": [{ "bearer": [] }],
        "paths": Value::Object(paths),
        "components": {
            "securitySchemes": { "bearer": { "type": "http", "scheme": "bearer" } },
            "schemas": Value::Object(schemas),
        },
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn orders(extra_field: bool) -> Served {
        let mut properties = json!({
            "title": { "type": "string", "maxLength": 80, "x-kn-field-type": "STRING" },
            "total": { "type": "number", "x-kn-field-type": "DECIMAL" },
            "customer": { "type": "string", "x-kn-field-type": "LOOKUP", "x-kn-ref": { "type": "accounts", "by": "id" } },
        });
        if extra_field {
            properties["note"] = json!({ "type": "string", "x-kn-field-type": "TEXT" });
        }
        Served {
            name: "purchase-orders".into(),
            attributes: json!({
                "name": "purchase-orders",
                "kind": "data",
                "readOnly": false,
                "schemaHash": if extra_field { "b".repeat(64) } else { "a".repeat(64) },
                "schema": { "type": "object", "properties": properties, "required": ["title"] },
                "fields": [{ "name": "total", "deprecated": true }],
                "validationRules": [{ "name": "totalPositive", "errorField": "total", "formula": "total > 0", "message": "hidden-text" }],
            }),
        }
    }

    fn built(served: &[Served]) -> Value {
        document(&Input {
            contract_major: 2,
            served,
            app_surface: &json!({ "operations": [{ "method": "GET", "path": "/api/me", "operationId": "getMe", "summary": "me" }] }),
            error_codes: &["NOT_FOUND".to_owned()],
        })
    }

    /// R20 a, b, e: operations, typed attributes, relationships, filters, includes, deprecation,
    /// rule names with no formula or message; the platform operations and the Error schema.
    #[test]
    fn describes_the_collection() {
        let doc = built(&[orders(false)]);
        let paths = doc["paths"].as_object().unwrap();
        assert!(paths.contains_key("/api/purchase-orders") && paths.contains_key("/api/purchase-orders/{id}"));
        assert!(paths["/api/purchase-orders"]["post"].is_object());
        assert!(paths["/api/purchase-orders/{id}"]["delete"].is_object());
        let list = &paths["/api/purchase-orders"]["get"];
        let names: Vec<&str> = list["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"filter[total][gte]") && !names.contains(&"filter[total][contains]"));
        assert!(names.contains(&"filter[title][contains]"));
        let include = list["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "include")
            .unwrap();
        assert_eq!(include["x-kn-include"], json!(["customer"]));
        let attrs = &doc["components"]["schemas"]["PurchaseOrdersAttributes"];
        assert_eq!(attrs["properties"]["total"]["deprecated"], true);
        assert_eq!(attrs["required"], json!(["title"]));
        let rel =
            &doc["components"]["schemas"]["PurchaseOrders"]["properties"]["relationships"]["properties"]["customer"];
        assert_eq!(
            rel["properties"]["data"]["oneOf"][1]["properties"]["type"]["const"],
            "accounts"
        );
        let rules = &list["x-kn-validation-rules"];
        assert_eq!(rules, &json!([{ "name": "totalPositive", "errorField": "total" }]));
        assert!(!doc.to_string().contains("total > 0") && !doc.to_string().contains("hidden-text"));
        assert_eq!(doc["paths"]["/api/me"]["get"]["operationId"], "getMe");
        assert_eq!(
            doc["components"]["schemas"]["Error"]["properties"]["errors"]["items"]["properties"]["code"]["enum"],
            json!(["NOT_FOUND"])
        );
    }

    /// R20 b: a read-only collection has no write operations; a config type is not described.
    #[test]
    fn read_only_and_config_collections() {
        let mut read_only = orders(false);
        read_only.attributes["readOnly"] = json!(true);
        let mut config = orders(false);
        config.name = "settings".into();
        config.attributes["kind"] = json!("config");
        let doc = built(&[read_only, config]);
        let item = &doc["paths"]["/api/purchase-orders"];
        assert!(item["get"].is_object() && item.get("post").is_none());
        assert!(doc["paths"].get("/api/settings").is_none());
    }

    /// R21: the version changes with a served schema hash and with nothing else; the major leads.
    #[test]
    fn version_follows_the_schema_hashes() {
        let a = version(2, &[orders(false)]);
        assert_eq!(a, version(2, &[orders(false)]));
        assert_ne!(a, version(2, &[orders(true)]));
        assert!(a.starts_with("2+"));
        assert_eq!(built(&[orders(false)])["info"]["version"], a);
    }

    /// R22: every field the schema serves is a property of the document, and the reverse.
    #[test]
    fn agrees_with_collection_definitions() {
        let served = orders(true);
        let doc = built(std::slice::from_ref(&served));
        let served_fields: BTreeSet<String> = served.attributes["schema"]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        let attrs = doc["components"]["schemas"]["PurchaseOrdersAttributes"]["properties"]
            .as_object()
            .unwrap();
        let rels = doc["components"]["schemas"]["PurchaseOrders"]["properties"]["relationships"]["properties"]
            .as_object()
            .unwrap();
        let in_doc: BTreeSet<String> = attrs.keys().chain(rels.keys()).cloned().collect();
        assert_eq!(served_fields, in_doc);
    }
}
