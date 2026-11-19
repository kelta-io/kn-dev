//! The config tools' calls (kn-dev spec p5/15 C3–C5, C10, C12): each is one request of the config
//! API (`/api/admin/config/…`) as the caller, or, for `seed_records`, the reference reads and one
//! create per record. Their arguments were checked against the tool's `inputSchema` first
//! ([`crate::tools::call`]); this module checks what the published schema cannot say (the files
//! form or the items form, C4) and sends the request. A result is the server's document unchanged,
//! and a refusal is its status and errors with their pointers unchanged; kn-mcp's own errors point
//! into the tool arguments.

use http::{Method, StatusCode};
use serde_json::{Map, Value, json};

use crate::catalog::{
    APPLY_CONFIG, Catalog, DESCRIBE_CONFIG_TYPE, EXPORT_CONFIG, GET_CONFIG_ITEM, LIST_CONFIG_ITEMS,
    LIST_CONFIG_TYPES, PLAN_CONFIG, SEED_RECORDS,
};
use crate::config_schema::{export_form_problem, plan_form_problem};
use crate::metrics::ToolOutcome;
use crate::platform::{Api, ApiCall, ApiError};
use crate::tools::{PLATFORM_TIMEOUT, ToolResult, escape, invalid, platform_error, sized, string};

/// `get_config_item`'s not-found code (C3).
pub const CONFIG_ITEM_NOT_FOUND: &str = "CONFIG_ITEM_NOT_FOUND";
/// The platform's code of a destructive delegated apply without an approval (C10).
pub const DESTRUCTIVE_NEEDS_SESSION: &str = "DESTRUCTIVE_NEEDS_SESSION";
/// A reference value of `seed_records` that names no record (C12).
pub const SEED_REFERENCE_UNRESOLVED: &str = "SEED_REFERENCE_UNRESOLVED";
/// A reference value of `seed_records` that names more than one record (C12).
pub const SEED_REFERENCE_AMBIGUOUS: &str = "SEED_REFERENCE_AMBIGUOUS";
/// The file the approval command names (C10): the agent writes its request there.
pub const APPROVAL_FILE: &str = "plan-request.json";

/// What a result over `max-result-bytes` asks for, by tool.
fn too_large_hint(tool: &str) -> &'static str {
    match tool {
        EXPORT_CONFIG => {
            "Ask for a selection: roots with a closure (exact or dependencies), or excludeTypes."
        }
        LIST_CONFIG_ITEMS => "Ask for a smaller page.size, or filter by key.",
        SEED_RECORDS => "Seed fewer records in one call.",
        _ => "Ask for less.",
    }
}

/// The tool error of a platform refusal of `tool`.
fn refused(tool: &str, error: ApiError, max_bytes: usize) -> ToolResult {
    platform_error(error, max_bytes, too_large_hint(tool))
}

/// One config tool call, after the schema check.
pub(crate) async fn run(
    catalog: &Catalog,
    api: &dyn Api,
    tool: &'static str,
    arguments: &Value,
    max_bytes: usize,
) -> ToolResult {
    let hint = too_large_hint(tool);
    let (call, form) = match tool {
        LIST_CONFIG_TYPES => (
            ApiCall::get(&["admin", "config", "types"], Vec::new()),
            None,
        ),
        DESCRIBE_CONFIG_TYPE => (
            ApiCall::get(
                &["admin", "config", "types", string(arguments, "type")],
                Vec::new(),
            ),
            None,
        ),
        LIST_CONFIG_ITEMS => (items_call(arguments), None),
        GET_CONFIG_ITEM => return get_item(api, arguments, max_bytes).await,
        PLAN_CONFIG => (
            resource_call(&["admin", "config", "plans"], "config-plans", arguments),
            plan_form_problem(arguments),
        ),
        APPLY_CONFIG => (
            resource_call(&["admin", "config", "applies"], "config-applies", arguments),
            plan_form_problem(arguments),
        ),
        EXPORT_CONFIG => (
            resource_call(&["admin", "config", "exports"], "config-exports", arguments),
            export_form_problem(arguments),
        ),
        SEED_RECORDS => return seed(catalog, api, arguments, max_bytes).await,
        _ => return invalid("", "unknown tool"),
    };
    if let Some((pointer, detail)) = form {
        return invalid(&pointer, detail);
    }
    match api.send(call).await {
        Ok(document) => sized(ToolResult::ok(document), max_bytes, hint),
        Err(error) if tool == APPLY_CONFIG => apply_refused(error, arguments, max_bytes),
        Err(error) => refused(tool, error, max_bytes),
    }
}

/// `POST` of `segments` with `arguments` as the `attributes` of one `kind` resource (C4: sent
/// verbatim; the engine's pointers name `/data/attributes/…`).
fn resource_call(segments: &[&str], kind: &str, arguments: &Value) -> ApiCall {
    ApiCall::new(
        Method::POST,
        segments,
        Vec::new(),
        Some(json!({"data": {"type": kind, "attributes": arguments}})),
    )
}

/// `GET /api/admin/config/types/{type}/items` with the list's filters and page (C3).
fn items_call(arguments: &Value) -> ApiCall {
    let mut query = Vec::new();
    if let Some(key) = arguments.get("key").and_then(Value::as_str) {
        query.push(("filter[key]".to_owned(), key.to_owned()));
    }
    if let Some(provenance) = arguments.get("provenance").and_then(Value::as_str) {
        query.push(("filter[provenance]".to_owned(), provenance.to_owned()));
    }
    if let Some(in_tree) = arguments.get("inTree").and_then(Value::as_bool) {
        query.push(("filter[inTree]".to_owned(), in_tree.to_string()));
    }
    if let Some(page) = arguments.get("page").and_then(Value::as_object) {
        for key in ["number", "size"] {
            if let Some(value) = page.get(key).and_then(Value::as_u64) {
                query.push((format!("page[{key}]"), value.to_string()));
            }
        }
    }
    ApiCall::get(
        &[
            "admin",
            "config",
            "types",
            string(arguments, "type"),
            "items",
        ],
        query,
    )
}

/// `get_config_item` (C3): the list filtered by `filter[key]`; the one served `config-items`
/// resource, or `404 CONFIG_ITEM_NOT_FOUND` for no match or a match the tenant deleted.
async fn get_item(api: &dyn Api, arguments: &Value, max_bytes: usize) -> ToolResult {
    let config_type = string(arguments, "type");
    let key = string(arguments, "key");
    let document = match api.send(items_call(arguments)).await {
        Ok(document) => document,
        Err(error) => return refused(GET_CONFIG_ITEM, error, max_bytes),
    };
    let found = document
        .get("data")
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .find(|item| item.pointer("/attributes/key").and_then(Value::as_str) == Some(key))
        })
        .filter(|item| item.pointer("/attributes/deleted").and_then(Value::as_bool) != Some(true));
    match found {
        Some(item) => sized(
            ToolResult::ok(json!({"data": item})),
            max_bytes,
            too_large_hint(GET_CONFIG_ITEM),
        ),
        None => {
            let mut extra = Map::new();
            extra.insert("meta".into(), json!({"type": config_type, "key": key}));
            ToolResult::local(
                StatusCode::NOT_FOUND,
                CONFIG_ITEM_NOT_FOUND,
                format!(
                    "No {config_type} item has the natural key {key}. list_config_items lists the type's items."
                ),
                extra,
            )
        }
    }
}

/// A refused apply (C5, C10): the platform's errors, with the approval command beside them for
/// `DESTRUCTIVE_NEEDS_SESSION`, and a deadline's detail saying how to tell whether it applied.
fn apply_refused(error: ApiError, arguments: &Value, max_bytes: usize) -> ToolResult {
    if error == ApiError::Timeout {
        let mut result = ToolResult::local(
            StatusCode::GATEWAY_TIMEOUT,
            PLATFORM_TIMEOUT,
            "The platform did not answer before the call's deadline, and the apply may have committed. Call plan_config again with the same request (without planDigest, allowDestructive and touchesAdministrators): an empty plan means it applied.".into(),
            Map::new(),
        );
        result.outcome = ToolOutcome::PlatformError;
        return result;
    }
    let needs_session = matches!(
        &error,
        ApiError::Api { status, errors } if *status == StatusCode::FORBIDDEN
            && errors.iter().any(|e| e.get("code").and_then(Value::as_str) == Some(DESTRUCTIVE_NEEDS_SESSION))
    );
    let mut result = refused(APPLY_CONFIG, error, max_bytes);
    if needs_session && let Value::Object(members) = &mut result.structured {
        let digest = string(arguments, "planDigest");
        members.insert(
            "approval".into(),
            json!({
                "digest": digest,
                "command": format!("kelta approve --digest {digest} -f {APPROVAL_FILE}"),
                "file": APPROVAL_FILE,
                "detail": format!(
                    "This plan has destructive steps, which need the person's own approval. Write the request you sent (these apply_config arguments without planDigest, allowDestructive and touchesAdministrators) as JSON to {APPROVAL_FILE}, show the person the plan's destructive steps, ask them to run the command, then call apply_config again with the same arguments."
                ),
            }),
        );
    }
    result
}

/// One reference of `seed_records` (C12).
struct Reference {
    field: String,
    target: String,
    key_field: String,
}

/// `seed_records` (C12): every reference value resolved first, as the caller, then one create per
/// record in order, stopping at the first failure.
async fn seed(catalog: &Catalog, api: &dyn Api, arguments: &Value, max_bytes: usize) -> ToolResult {
    let collection = string(arguments, "collection");
    let records: &[Value] = arguments
        .get("records")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice);
    let references = match references_of(catalog, collection, arguments) {
        Ok(references) => references,
        Err(result) => return result,
    };
    // Resolve each distinct (field, value) once.
    let mut resolved: Vec<(String, String, String)> = Vec::new();
    let mut problems: Vec<Value> = Vec::new();
    for (index, record) in records.iter().enumerate() {
        for reference in &references {
            let Some(value) = record.get(&reference.field) else {
                continue;
            };
            let pointer = format!("/records/{index}/{}", escape(&reference.field));
            if value.is_null() {
                continue;
            }
            let Some(value) = key_value(value) else {
                return invalid(
                    &pointer,
                    "a reference value is the target's key value (a string, a number or a boolean) or null",
                );
            };
            if resolved
                .iter()
                .any(|(field, known, _)| *field == reference.field && *known == value)
            {
                continue;
            }
            let call = ApiCall::get(
                &[reference.target.as_str()],
                vec![
                    (format!("filter[{}]", reference.key_field), value.clone()),
                    (
                        format!("fields[{}]", reference.target),
                        reference.key_field.clone(),
                    ),
                    ("page[size]".to_owned(), "2".to_owned()),
                ],
            );
            let found = match api.send(call).await {
                Ok(document) => document
                    .get("data")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
                Err(error) => {
                    return with_progress(refused(SEED_RECORDS, error, max_bytes), &[], None);
                }
            };
            let code = match found.as_slice() {
                [one] => {
                    if let Some(id) = one.get("id").and_then(Value::as_str) {
                        resolved.push((reference.field.clone(), value, id.to_owned()));
                        continue;
                    }
                    SEED_REFERENCE_UNRESOLVED
                }
                [] => SEED_REFERENCE_UNRESOLVED,
                _ => SEED_REFERENCE_AMBIGUOUS,
            };
            let detail = if code == SEED_REFERENCE_AMBIGUOUS {
                format!(
                    "More than one {} record has {} {value}; reference a field whose values are unique.",
                    reference.target, reference.key_field
                )
            } else {
                format!(
                    "No {} record has {} {value}.",
                    reference.target, reference.key_field
                )
            };
            problems.push(json!({
                "status": "422",
                "code": code,
                "detail": detail,
                "source": {"pointer": pointer},
            }));
            // Report a value once: later records with it point at the same problem.
            resolved.push((reference.field.clone(), value, String::new()));
        }
    }
    if !problems.is_empty() {
        let result = ToolResult::error(
            StatusCode::UNPROCESSABLE_ENTITY,
            problems,
            ToolOutcome::ToolError,
        );
        return with_progress(result, &[], None);
    }
    let mut created: Vec<Value> = Vec::new();
    for (index, record) in records.iter().enumerate() {
        let mut attributes = record.as_object().cloned().unwrap_or_default();
        let mut relationships = Map::new();
        for reference in &references {
            let Some(value) = attributes.remove(&reference.field) else {
                continue;
            };
            let data = key_value(&value)
                .and_then(|value| {
                    resolved
                        .iter()
                        .find(|(field, known, _)| *field == reference.field && *known == value)
                })
                .map_or(
                    Value::Null,
                    |(_, _, id)| json!({"type": reference.target, "id": id}),
                );
            relationships.insert(reference.field.clone(), json!({"data": data}));
        }
        let mut data = Map::new();
        data.insert("type".into(), json!(collection));
        data.insert("attributes".into(), Value::Object(attributes));
        if !relationships.is_empty() {
            data.insert("relationships".into(), Value::Object(relationships));
        }
        let call = ApiCall::new(
            Method::POST,
            &[collection],
            Vec::new(),
            Some(json!({"data": data})),
        );
        match api.send(call).await {
            Ok(document) => {
                let id = document.pointer("/data/id").cloned().unwrap_or(Value::Null);
                created.push(json!({"index": index, "id": id}));
            }
            Err(error) => {
                return with_progress(
                    refused(SEED_RECORDS, error, max_bytes),
                    &created,
                    Some(index),
                );
            }
        }
    }
    sized(
        ToolResult::ok(json!({"created": created, "failed": null})),
        max_bytes,
        too_large_hint(SEED_RECORDS),
    )
}

/// A reference value as a query value: a string, a number or a boolean.
fn key_value(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// `result` with `created` and `failed` beside its status and errors (C12).
fn with_progress(mut result: ToolResult, created: &[Value], failed: Option<usize>) -> ToolResult {
    if let Value::Object(members) = &mut result.structured {
        members.insert("created".into(), json!(created));
        members.insert(
            "failed".into(),
            failed.map_or(Value::Null, |index| json!({"index": index})),
        );
    }
    result
}

/// The `references` of `seed_records`: each field a by-id reference of `collection` whose target
/// is the named collection (C12).
fn references_of(
    catalog: &Catalog,
    collection: &str,
    arguments: &Value,
) -> Result<Vec<Reference>, ToolResult> {
    let Some(references) = arguments.get("references").and_then(Value::as_object) else {
        return Ok(Vec::new());
    };
    let definition = catalog.collection(collection);
    let mut out = Vec::new();
    for (field, spec) in references {
        let pointer = format!("/references/{}", escape(field));
        let Some(target_type) = definition.and_then(|c| c.relationship_type(field)) else {
            return Err(invalid(
                &pointer,
                format!(
                    "{field} is not a reference field of {collection} (a by-id x-kn-ref of its schema)"
                ),
            ));
        };
        let Some((target, key_field)) = spec.as_str().and_then(|spec| spec.split_once('.')) else {
            return Err(invalid(&pointer, "a reference is <collection>.<keyField>"));
        };
        if target != target_type {
            return Err(invalid(
                &pointer,
                format!("{field} references {target_type}, not {target}"),
            ));
        }
        out.push(Reference {
            field: field.clone(),
            target: target.to_owned(),
            key_field: key_field.to_owned(),
        });
    }
    Ok(out)
}
