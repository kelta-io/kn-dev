//! `kn.record-detail` (kn-dev spec p1/11 → Record detail, p2/34, p2/46 R25, R27, R46; the port of
//! `RecordDetail.tsx`): one record read with `include` for its readable references (a refused
//! include reads it plain), its display value as the title, the approval badge, Edit, More
//! actions with Delete and the route's record actions, every readable field with inline edit
//! (`If-Match`), the related lists of the definition while the `body` slot is empty, the tabs
//! (`model.groups`: the `tabs` slot's sections, then History) and whether the rail shows. The
//! blocks in its slots read this block's record (`record_page`).
//!
//! Kept per node: `phase`, `record` (the document), `etag`, `recordStatus`, `recordError`,
//! `plain`, `refs`, `editing`, `conflict`, `deleting`, `tab`.

use serde_json::{Map, Value};

use crate::controller::{Catalog, Controller, Env, Resolved, encode_component};
use crate::display::{References, field_display, message, reference_of};
use crate::egress::Request;
use crate::fields::{
    Converted, FieldTypes, companion_values, companions_of, display_value, field_label,
    field_value, from_control_value, is_audit_field, is_editable, name_of, object_permission,
    readable_fields, renderer_of, storage_of, to_control_value,
};
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};
use crate::models::record_list::{
    deleting_model, error_of, link, read_reference_targets, route_name,
};
use crate::models::record_page;
use crate::models::record_write::{self, SaveError};

pub(crate) const KEY: &str = "kn.record-detail";
const RECORD_STEP: &str = "record";
const SAVE_STEP: &str = "save";
const DELETE_STEP: &str = "delete";
const MAX_INCLUDE: usize = 10;
const DETAILS_TAB: &str = "details";
const HISTORY_TAB: &str = "history";

pub(crate) fn collection_of(props: &Map<String, Value>) -> Option<&str> {
    props
        .get("collection")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
}

fn id_of(props: &Map<String, Value>) -> Option<&str> {
    props
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
}

fn phase<'a>(controller: &'a Controller, node: &str) -> &'a str {
    controller
        .local(node, "phase")
        .and_then(Value::as_str)
        .unwrap_or("loading")
}

pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    controller.forget_failed_catalogs();
    for name in [
        "record",
        "etag",
        "recordError",
        "plain",
        "editing",
        "conflict",
        "deleting",
    ] {
        controller.set_local(io, node, name, Value::Null);
    }
    controller.set_local(io, node, "phase", Value::from("loading"));
    let Some(collection) = collection_of(props).map(str::to_owned) else {
        controller.set_local(io, node, "phase", Value::from("misconfigured"));
        return;
    };
    controller.hold_collections(io, node, std::collections::BTreeSet::from([collection]));
    resume(controller, io, env, node, props);
}

/// After the catalogs: the record.
pub(crate) fn resume(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    if phase(controller, node) != "loading" {
        return;
    }
    let Some(collection) = collection_of(props).map(str::to_owned) else {
        return;
    };
    let schema = controller.collection_schema(io, node, &collection);
    let types = controller.field_types(io, node);
    match schema {
        Catalog::Pending => {}
        Catalog::Error(status) => {
            controller.set_local(
                io,
                node,
                "recordError",
                object([("status", status.map_or(Value::Null, Value::from))]),
            );
            controller.set_local(io, node, "phase", Value::from("error"));
        }
        Catalog::Ready(_) if types.is_some() => {
            controller.set_local(io, node, "phase", Value::from("ready"));
            read(controller, io, env, node, props);
        }
        Catalog::Ready(_) => {}
    }
}

/// The readable references whose target the caller may read, at most ten (`useDetailRecord`).
fn include_of(schema: &Value, env: &Env<'_>) -> Vec<String> {
    readable_fields(schema, env)
        .into_iter()
        .filter(|field| {
            str_of(&field["reference"], "target")
                .is_some_and(|target| object_permission(env, target).read)
        })
        .map(|field| name_of(field).to_owned())
        .take(MAX_INCLUDE)
        .collect()
}

pub(crate) fn read(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    let (Some(collection), Some(id)) = (collection_of(props), id_of(props)) else {
        controller.set_local(io, node, "recordStatus", Value::from("loading"));
        return;
    };
    let Some(schema) = controller.schema_of(collection).cloned() else {
        return;
    };
    let include = include_of(&schema, env);
    let plain = controller.local(node, "plain") == Some(&Value::Bool(true));
    let query = if include.is_empty() || plain {
        Vec::new()
    } else {
        vec![("include".to_owned(), include.join(","))]
    };
    if controller.local(node, "record").is_none_or(Value::is_null) {
        controller.set_local(io, node, "recordStatus", Value::from("loading"));
    }
    let path = format!(
        "/api/{}/{}",
        encode_component(collection),
        encode_component(id)
    );
    if !controller.block_http(
        io,
        node,
        RECORD_STEP,
        Request::get(path, query, REQUEST_TIMEOUT_MS),
    ) {
        controller.set_local(io, node, "recordStatus", Value::from("error"));
    }
}

/// The record the page shows, its document (with `included`) and `ETag`.
pub(crate) fn record_of(controller: &Controller, node: &str) -> Option<Value> {
    controller
        .local(node, "record")
        .map(|document| document["data"].clone())
        .filter(Value::is_object)
}

/// The document the record's references are labelled from: the record as a one-row page.
fn page_of(controller: &Controller, node: &str) -> Value {
    let document = controller
        .local(node, "record")
        .cloned()
        .unwrap_or(Value::Null);
    object([
        ("data", Value::Array(vec![document["data"].clone()])),
        (
            "included",
            document
                .get("included")
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new())),
        ),
    ])
}

/// The labels of the record's references: the included rows', then the reads'.
pub(crate) fn references_of(controller: &Controller, node: &str) -> References {
    crate::models::record_list::references_in(controller, node, &page_of(controller, node))
}

pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    let props = controller.block_props(node).cloned().unwrap_or_default();
    if record_page::related_answered(controller, io, env, node, step, reply) {
        return;
    }
    match step {
        RECORD_STEP => {
            if record_write::include_refused(reply)
                && controller.local(node, "plain") != Some(&Value::Bool(true))
            {
                controller.set_local(io, node, "plain", Value::Bool(true));
                read(controller, io, env, node, &props);
                return;
            }
            let Some(document) = reply
                .ok_body()
                .filter(|body| body["data"].is_object())
                .cloned()
            else {
                controller.set_local(io, node, "recordError", error_of(reply));
                controller.set_local(io, node, "recordStatus", Value::from("error"));
                return;
            };
            controller.set_local(
                io,
                node,
                "etag",
                record_write::etag_of(reply).map_or(Value::Null, Value::from),
            );
            controller.set_local(io, node, "record", document);
            controller.set_local(io, node, "recordStatus", Value::from("ready"));
            let Some(schema) = collection_of(&props)
                .and_then(|name| controller.schema_of(name))
                .cloned()
            else {
                return;
            };
            let fields: Vec<Value> = readable_fields(&schema, env).into_iter().cloned().collect();
            let page = page_of(controller, node);
            read_reference_targets(controller, io, node, &fields, &page);
            record_page::start_default_related(controller, io, env, node, &schema);
        }
        SAVE_STEP => save_answered(controller, io, env, node, &props, reply),
        DELETE_STEP => delete_answered(controller, io, env, node, &props, reply),
        _ => crate::models::record_list::refs_answered(controller, io, node, step, reply),
    }
}

/// Whether the view fills the `body` slot (the default field list and related lists stay out).
pub(crate) fn has_body(controller: &Controller, node: &str) -> bool {
    slot_nodes(controller, node, "body").is_some_and(|nodes| !nodes.is_empty())
}

pub(crate) fn slot_nodes(controller: &Controller, node: &str, slot: &str) -> Option<Vec<Value>> {
    controller
        .node(node)
        .and_then(|definition| definition["slots"][slot].as_array())
        .cloned()
}

/// The record's collection definition and the field types, once both are read.
pub(crate) fn schema_types(
    controller: &Controller,
    props: &Map<String, Value>,
) -> Option<(Value, FieldTypes)> {
    let schema = controller.schema_of(collection_of(props)?)?.clone();
    Some((schema, controller.known_field_types()))
}

fn approval_pending(record: &Value) -> Option<&Value> {
    record["meta"]["approval"]["pending"]
        .as_object()
        .map(|_| &record["meta"]["approval"]["pending"])
}

/// What the caller may do to this record now (`canEdit`, `canDelete`).
pub(crate) fn can_edit(env: &Env<'_>, schema: &Value, collection: &str, record: &Value) -> bool {
    schema["readOnly"] != Value::Bool(true)
        && object_permission(env, collection).edit
        && approval_pending(record)
            .is_none_or(|pending| pending["locked"]["update"] != Value::Bool(true))
}

fn can_delete(
    env: &Env<'_>,
    schema: &Value,
    collection: &str,
    record: &Value,
    props: &Map<String, Value>,
) -> bool {
    schema["readOnly"] != Value::Bool(true)
        && object_permission(env, collection).delete
        && route_name(props, "list").is_some()
        && approval_pending(record)
            .is_none_or(|pending| pending["locked"]["delete"] != Value::Bool(true))
}

/// Fields in page order: every readable field, audit fields last.
fn page_fields(schema: &Value, env: &Env<'_>) -> Vec<Value> {
    let readable = readable_fields(schema, env);
    readable
        .iter()
        .filter(|field| !is_audit_field(field))
        .chain(readable.iter().filter(|field| is_audit_field(field)))
        .map(|field| (*field).clone())
        .collect()
}

// ---- one field, shared with `kn.record-field` ----

/// One field's value and inline edit as the page's record and the caller allow (spec p2/34 R6,
/// R7). `shown` may carry a view's label or `required`; `editable` false only narrows.
pub(crate) fn field_model(
    controller: &Controller,
    env: &Env<'_>,
    detail: &str,
    shown: &Value,
    editable: bool,
) -> Value {
    let props = controller.block_props(detail).cloned().unwrap_or_default();
    let Some((schema, types)) = schema_types(controller, &props) else {
        return Value::Null;
    };
    let Some(record) = record_of(controller, detail) else {
        return Value::Null;
    };
    let collection = collection_of(&props).unwrap_or_default();
    let references = references_of(controller, detail);
    let name = name_of(shown);
    let inline = editable
        && can_edit(env, &schema, collection, &record)
        && is_editable(shown, &schema, env, true);
    let value = field_display(
        env,
        controller.area,
        shown,
        &record,
        &types,
        &references,
        true,
        !inline || linked_reference(env, controller, shown, &record, &references),
    );
    let mut out = object([
        ("field", Value::from(name)),
        ("label", Value::from(field_label(shown))),
        ("value", value),
        ("editable", Value::Bool(inline)),
    ]);
    if inline {
        out["editLabel"] = Value::from(message(
            env,
            "blocks.detail.editField",
            &[("field", Value::from(field_label(shown)))],
        ));
    }
    let editing = controller
        .local(detail, "editing")
        .filter(|editing| str_of(editing, "field") == Some(name));
    if let (true, Some(editing)) = (inline, editing) {
        out["editing"] = object([
            ("renderer", Value::from(renderer_of(shown, &types))),
            ("value", editing["value"].clone()),
            ("error", editing["error"].clone()),
            (
                "busy",
                Value::Bool(controller.block_busy(detail, SAVE_STEP)),
            ),
            (
                "multiline",
                Value::Bool(matches!(
                    renderer_of(shown, &types),
                    "textarea" | "json" | "rich_text"
                )),
            ),
        ]);
    }
    out
}

/// A reference with a record route keeps its link beside the edit button.
fn linked_reference(
    env: &Env<'_>,
    controller: &Controller,
    field: &Value,
    record: &Value,
    references: &References,
) -> bool {
    reference_of(references, field, record).is_some_and(|reference| {
        !reference.label_only
            && crate::display::record_route(
                env,
                controller.area,
                &reference.collection,
                &reference.id,
            )
            .is_some()
    })
}

/// The shown field `name` of the detail's record, with the view's overrides.
pub(crate) fn shown_field(
    schema: &Value,
    env: &Env<'_>,
    name: &str,
    label: Option<&str>,
    required: bool,
) -> Option<Value> {
    let mut field = readable_fields(schema, env)
        .into_iter()
        .find(|field| name_of(field) == name)?
        .clone();
    if let Some(label) = label {
        field["displayName"] = Value::from(label);
    }
    if required {
        field["required"] = Value::Bool(true);
    }
    Some(field)
}

/// Inline-edit events, from the detail's own field list or a `kn.record-field` in its slots.
#[allow(clippy::too_many_arguments)]
pub(crate) fn field_event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    detail: &str,
    shown: &Value,
    editable: bool,
    name: &str,
    payload: &Value,
) -> bool {
    let props = controller.block_props(detail).cloned().unwrap_or_default();
    let (Some((schema, types)), Some(record)) = (
        schema_types(controller, &props),
        record_of(controller, detail),
    ) else {
        return true;
    };
    let collection = collection_of(&props).unwrap_or_default().to_owned();
    if !(editable
        && can_edit(env, &schema, &collection, &record)
        && is_editable(shown, &schema, env, true))
    {
        return true;
    }
    let field_name = name_of(shown).to_owned();
    let renderer = renderer_of(shown, &types);
    let editing = controller
        .local(detail, "editing")
        .filter(|editing| str_of(editing, "field") == Some(field_name.as_str()))
        .cloned();
    match name {
        "editField" => {
            let original = field_value(&record, &field_name)
                .cloned()
                .unwrap_or(Value::Null);
            let companions = companion_values(shown, companions_of(shown, &types), &record);
            let control = to_control_value(renderer, &original, &companions, env.time_zone);
            controller.set_local(
                io,
                detail,
                "editing",
                object([
                    ("field", Value::from(field_name)),
                    ("value", control),
                    ("error", Value::Null),
                ]),
            );
        }
        "fieldChange" => {
            if let Some(mut editing) = editing {
                editing["value"] = payload.get("value").cloned().unwrap_or(Value::Null);
                editing["error"] = Value::Null;
                controller.set_local(io, detail, "editing", editing);
            }
        }
        "cancelField" => {
            if editing.is_some() && !controller.block_busy(detail, SAVE_STEP) {
                controller.set_local(io, detail, "editing", Value::Null);
            }
        }
        "commitField" => {
            let Some(mut editing) = editing else {
                return true;
            };
            if controller.block_busy(detail, SAVE_STEP)
                || controller.local(detail, "conflict") == Some(&Value::Bool(true))
            {
                return true;
            }
            let (value, companions) = match from_control_value(
                env,
                shown,
                renderer,
                &editing["value"],
                storage_of(shown, &types),
            ) {
                Converted::Ok { value, companions } => (value, companions),
                Converted::Failed(text) => {
                    editing["error"] = Value::from(text);
                    controller.set_local(io, detail, "editing", editing);
                    return true;
                }
            };
            let unchanged = record_write::same(&value, field_value(&record, &field_name))
                && companions.iter().all(|(attribute, companion)| {
                    record_write::same(companion, record["attributes"].get(attribute))
                });
            if unchanged {
                controller.set_local(io, detail, "editing", Value::Null);
                return true;
            }
            let mut values = Map::from_iter([(field_name.clone(), value)]);
            values.extend(companions);
            let id = str_of(&record, "id").unwrap_or_default();
            let fields = vec![shown.clone()];
            let mut request = Request::post(
                format!(
                    "/api/{}/{}",
                    encode_component(&collection),
                    encode_component(id)
                ),
                record_write::body(&collection, Some(id), &fields, &values),
                REQUEST_TIMEOUT_MS,
            );
            request.method = "PATCH";
            if let Some(etag) = controller.local(detail, "etag").and_then(Value::as_str) {
                request.headers.insert("If-Match".into(), Value::from(etag));
            }
            if !controller.block_http(io, detail, SAVE_STEP, request) {
                editing["error"] = Value::from(message(env, "blocks.error.title", &[]));
                controller.set_local(io, detail, "editing", editing);
            }
        }
        _ => return false,
    }
    true
}

fn toast(io: &mut Io, severity: &str, text: String) {
    io.push(object([
        ("kind", Value::from("toast")),
        ("severity", Value::from(severity)),
        ("text", Value::from(text)),
    ]));
}

fn save_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    reply: &Reply,
) {
    let Some(mut editing) = controller
        .local(node, "editing")
        .filter(|editing| editing.is_object())
        .cloned()
    else {
        return;
    };
    if reply.ok_body().is_some() {
        controller.set_local(io, node, "editing", Value::Null);
        read(controller, io, env, node, props);
        return;
    }
    let field = str_of(&editing, "field").unwrap_or_default().to_owned();
    match record_write::save_error(reply) {
        SaveError::Stale => controller.set_local(io, node, "conflict", Value::Bool(true)),
        SaveError::Fields { fields, summary } => {
            let mut messages: Vec<String> = fields[&field]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            messages.extend(summary);
            editing["error"] = Value::from(if messages.is_empty() {
                message(env, "blocks.error.title", &[])
            } else {
                messages.join(" ")
            });
            controller.set_local(io, node, "editing", editing);
        }
        SaveError::ReadOnly | SaveError::Other(_) => {
            let detail = match record_write::save_error(reply) {
                SaveError::Other(Some(detail)) => detail,
                _ => error_of(reply)["detail"]
                    .as_str()
                    .map_or_else(|| message(env, "blocks.error.title", &[]), str::to_owned),
            };
            toast(io, "danger", detail);
        }
    }
}

fn delete_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    reply: &Reply,
) {
    let Some(deleting) = controller
        .local(node, "deleting")
        .filter(|value| value.is_object())
        .cloned()
    else {
        return;
    };
    if reply.ok_body().is_some() {
        controller.set_local(io, node, "deleting", Value::Null);
        if let Some(list) = route_name(props, "list") {
            let collection = collection_of(props).unwrap_or_default();
            io.navigate(
                env.manifest,
                list,
                Map::from_iter([("collection".to_owned(), Value::from(collection))]),
                false,
            );
        }
        toast(io, "success", message(env, "blocks.delete.done", &[]));
        return;
    }
    let error = error_of(reply);
    if error["status"] == 409
        && str_of(&error, "code") == Some("CONFIRMATION_REQUIRED")
        && str_of(&deleting, "stage") == Some("confirm")
    {
        let count = match reply {
            Reply::Answer {
                body: Some(body), ..
            } => body["errors"][0]["meta"]["records"].as_u64().unwrap_or(0),
            _ => 0,
        };
        let mut next = deleting;
        next["stage"] = Value::from("cascade");
        next["count"] = Value::from(count);
        controller.set_local(io, node, "deleting", next);
        return;
    }
    let mut failed = deleting;
    failed["error"] = error;
    controller.set_local(io, node, "deleting", failed);
}

pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    let Some((schema, _)) = schema_types(controller, props) else {
        return matches!(name, "retry");
    };
    let collection = collection_of(props).unwrap_or_default().to_owned();
    match name {
        "editField" | "fieldChange" | "cancelField" | "commitField" => {
            let target = payload
                .get("field")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| {
                    controller
                        .local(node, "editing")
                        .and_then(|editing| str_of(editing, "field"))
                        .map(str::to_owned)
                });
            let Some(field) =
                target.and_then(|target| shown_field(&schema, env, &target, None, false))
            else {
                return true;
            };
            field_event(controller, io, env, node, &field, true, name, payload)
        }
        "keepEditing" => {
            controller.set_local(io, node, "conflict", Value::Null);
            true
        }
        "reloadRecord" => {
            controller.set_local(io, node, "conflict", Value::Null);
            controller.set_local(io, node, "editing", Value::Null);
            read(controller, io, env, node, props);
            true
        }
        "retry" => {
            read(controller, io, env, node, props);
            true
        }
        "tab" => {
            controller.set_local(
                io,
                node,
                "tab",
                payload.get("name").cloned().unwrap_or(Value::Null),
            );
            true
        }
        "delete" => {
            let Some(record) = record_of(controller, node) else {
                return true;
            };
            if can_delete(env, &schema, &collection, &record, props) {
                controller.set_local(
                    io,
                    node,
                    "deleting",
                    object([
                        ("id", record["id"].clone()),
                        ("stage", Value::from("confirm")),
                        ("error", Value::Null),
                    ]),
                );
            }
            true
        }
        "confirmDelete" => {
            let Some(deleting) = controller
                .local(node, "deleting")
                .filter(|value| value.is_object())
                .cloned()
            else {
                return true;
            };
            if controller.block_busy(node, DELETE_STEP) {
                return true;
            }
            let id = str_of(&deleting, "id").unwrap_or_default();
            let mut request = Request::get(
                format!(
                    "/api/{}/{}",
                    encode_component(&collection),
                    encode_component(id)
                ),
                if str_of(&deleting, "stage") == Some("cascade") {
                    vec![("confirmDestructive".to_owned(), "true".to_owned())]
                } else {
                    Vec::new()
                },
                REQUEST_TIMEOUT_MS,
            );
            request.method = "DELETE";
            if let Some(etag) = controller.local(node, "etag").and_then(Value::as_str) {
                request.headers.insert("If-Match".into(), Value::from(etag));
            }
            let mut kept = deleting.clone();
            kept["error"] = Value::Null;
            controller.set_local(io, node, "deleting", kept);
            if !controller.block_http(io, node, DELETE_STEP, request) {
                let mut failed = deleting;
                failed["error"] = object([("kind", Value::from("network"))]);
                controller.set_local(io, node, "deleting", failed);
            }
            true
        }
        "cancelDelete" => {
            controller.block_cancel(io, node, DELETE_STEP);
            controller.set_local(io, node, "deleting", Value::Null);
            true
        }
        _ => record_page::related_event(controller, io, env, node, name, payload),
    }
}

/// A change of the held collection reads the record again (R40), unless an edit is open.
pub(crate) fn changed(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    record: Option<&str>,
) {
    let props = controller.block_props(node).cloned().unwrap_or_default();
    if record.is_some_and(|id| Some(id) != id_of(&props)) || phase(controller, node) != "ready" {
        return;
    }
    read(controller, io, env, node, &props);
}

/// The tabs: Details, the `tabs` slot's sections (each named by its node id), then History.
fn groups(controller: &Controller, env: &Env<'_>, node: &str, schema: &Value) -> Vec<Value> {
    let mut tabs = Vec::new();
    for child in slot_nodes(controller, node, "tabs").unwrap_or_default() {
        if str_of(&child, "type") != Some(record_page::SECTION_KEY)
            || !matches!(
                controller.visibility(&child, env),
                Resolved::Value(Value::Bool(true))
            )
        {
            continue;
        }
        let id = str_of(&child, "id").unwrap_or_default();
        let title = child["props"]["title"].as_str().unwrap_or(id);
        tabs.push(object([
            ("name", Value::from(id)),
            ("label", Value::from(title)),
        ]));
    }
    if schema["trackHistory"] == Value::Bool(true) {
        tabs.push(object([
            ("name", Value::from(HISTORY_TAB)),
            (
                "label",
                Value::from(message(env, "blocks.history.tab", &[])),
            ),
        ]));
    }
    if tabs.is_empty() {
        return tabs;
    }
    let mut all = vec![object([
        ("name", Value::from(DETAILS_TAB)),
        (
            "label",
            Value::from(message(env, "blocks.detail.details", &[])),
        ),
    ])];
    all.extend(tabs);
    all
}

pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let text = |key: &str| Value::from(message(env, key, &[]));
    let status = phase(controller, node);
    let mut model = object([("status", Value::from(status))]);
    match status {
        "loading" => {
            model["loadingText"] = text("blocks.detail.loading");
            return model;
        }
        "misconfigured" | "error" => {
            model["status"] = Value::from("error");
            model["error"] = controller
                .local(node, "recordError")
                .cloned()
                .unwrap_or_else(|| object([]));
            return model;
        }
        _ => {}
    }
    let Some((schema, _)) = schema_types(controller, props) else {
        return model;
    };
    match controller
        .local(node, "recordStatus")
        .and_then(Value::as_str)
    {
        Some("error") => {
            model["status"] = Value::from("error");
            model["error"] = controller
                .local(node, "recordError")
                .cloned()
                .unwrap_or_else(|| object([]));
            return model;
        }
        Some("ready") => {}
        _ => {
            model["status"] = Value::from("loading");
            model["loadingText"] = text("blocks.detail.loading");
            return model;
        }
    }
    let Some(record) = record_of(controller, node) else {
        return model;
    };
    let collection = collection_of(props).unwrap_or_default();
    let id = str_of(&record, "id").unwrap_or_default();
    model["title"] = Value::from(display_value(&record, Some(&schema)));
    if let Some(pending) = approval_pending(&record) {
        let locked = pending["locked"]["update"] == Value::Bool(true);
        model["approval"] = object([
            ("label", text("blocks.detail.approvalPending")),
            ("locked", Value::Bool(locked)),
            (
                "lockedLabel",
                if locked {
                    text("blocks.detail.approvalLocked")
                } else {
                    Value::Null
                },
            ),
        ]);
    }
    let params = Map::from_iter([
        ("collection".to_owned(), Value::from(collection)),
        ("id".to_owned(), Value::from(id)),
    ]);
    let edit = link(env, route_name(props, "edit"), params);
    model["edit"] = if can_edit(env, &schema, collection, &record) && !edit.is_null() {
        object([("link", edit), ("label", text("blocks.detail.edit"))])
    } else {
        Value::Null
    };
    let mut menu = Vec::new();
    if can_delete(env, &schema, collection, &record, props) {
        menu.push(object([
            ("key", Value::from("delete")),
            ("label", text("blocks.detail.delete")),
            ("tone", Value::from("danger")),
        ]));
    }
    for key in props
        .get("actions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        menu.push(object([
            ("key", Value::from(key)),
            (
                "label",
                Value::from(message(env, &format!("recordActions.{key}"), &[])),
            ),
        ]));
    }
    model["menu"] = Value::Array(menu);
    model["menuLabel"] = text("blocks.detail.moreActions");
    if !has_body(controller, node) {
        let fields: Vec<Value> = page_fields(&schema, env)
            .iter()
            .map(|field| field_model(controller, env, node, field, true))
            .collect();
        model["fields"] = Value::Array(fields);
        model["relatedLists"] = Value::Array(record_page::default_related_models(
            controller, env, node, &schema,
        ));
    }
    let groups = groups(controller, env, node, &schema);
    if !groups.is_empty() {
        let names: Vec<&str> = groups
            .iter()
            .filter_map(|group| str_of(group, "name"))
            .collect();
        let wanted = controller
            .local(node, "tab")
            .and_then(Value::as_str)
            .unwrap_or(DETAILS_TAB);
        model["tab"] = Value::from(if names.contains(&wanted) {
            wanted
        } else {
            DETAILS_TAB
        });
        model["tabsLabel"] = text("blocks.detail.tabs");
        model["groups"] = Value::Array(groups);
    }
    let rail = slot_nodes(controller, node, "rail").unwrap_or_default();
    model["rail"] = Value::Bool(!rail.is_empty() && record_page::any_shows(controller, env, &rail));
    model["railLabel"] = text("blocks.detail.rail");
    if controller.local(node, "conflict") == Some(&Value::Bool(true)) {
        model["conflict"] = object([
            ("title", text("blocks.conflict.title")),
            ("description", text("blocks.conflict.description")),
            ("keepEditing", text("blocks.conflict.keep")),
            ("reload", text("blocks.conflict.reload")),
        ]);
    }
    if let Some(deleting) = deleting_model(controller, env, node) {
        model["deleting"] = deleting;
    }
    model
}
