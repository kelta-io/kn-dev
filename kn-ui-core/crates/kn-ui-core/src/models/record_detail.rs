//! `kn.record-detail` (kn-dev spec p1/11 → Record detail, p2/34, p2/46 R25, R27, R46; the port of
//! `RecordDetail.tsx`): one record read with `include` for its readable references (a refused
//! include reads it plain), its display value as the title, the approval strip (`approval_strip`), Edit, More
//! actions with Delete and the route's record actions, every readable field with inline edit
//! (`If-Match`), the related lists of the definition while the `body` slot is empty, the tabs
//! (`model.groups`: the `tabs` slot's sections, then History) and whether the rail shows. The
//! blocks in its slots read this block's record (`record_page`).
//!
//! Kept per node: `phase`, `record` (the document), `etag`, `recordStatus`, `recordError`,
//! `plain`, `waiting` (its read waits for a definition), `refs`, `editing`, `conflict`, `deleting`, `tab`.

use std::borrow::Cow;
use std::collections::BTreeSet;

use serde_json::{Map, Value};

use crate::controller::{Catalog, Controller, Env, Resolved, encode_component};
use crate::display::{References, field_display, message, reference_of};
use crate::egress::Request;
use crate::fields::{
    Converted, FieldTypes, companion_values, companions_of, display_value, field_label,
    field_value, fields_of, from_control_value, is_audit_field, is_editable, name_of,
    object_permission, readable_fields, renderer_of, storage_of, to_control_value,
};
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};
use crate::models::record_list::{
    deleting_model, error_of, link, read_reference_targets, route_name,
};
use crate::models::record_write::{self, SaveError};
use crate::models::{
    approval_strip, defined_values, record_actions, record_form, record_page, record_values,
    related_record,
};

pub(crate) const KEY: &str = "kn.record-detail";
const RECORD_STEP: &str = "record";
const DEFINED_SET_STEP: &str = "defined-set:";
const SAVE_STEP: &str = "save";
const DELETE_STEP: &str = "delete";
const DETAILS_TAB: &str = "details";
const HISTORY_TAB: &str = "history";

/// A record block's props with the record page's `routes` and `actions` where the view names
/// none (the shell's `RecordPageProvider`): the manifest's route row of this collection whose
/// target is the block's own key (`kn.record-detail` or `kn.record-form`), by its literal
/// `collection` param, else the first of the session's area whose `collection` is bound to the
/// route. A view assigned to `detail.page` or `form.page` (p2/34 R11) is opened by its name, so
/// this is how it keeps its page's routes.
pub(crate) fn with_page_fallbacks(
    env: &Env<'_>,
    area: &str,
    key: &str,
    props: &Map<String, Value>,
) -> Map<String, Value> {
    if key != KEY && key != super::record_form::KEY {
        return props.clone();
    }
    let lacks = |name: &str| !props.get(name).is_some_and(|value| !value.is_null());
    if !lacks("routes") && !lacks("actions") {
        return props.clone();
    }
    let Some(collection) = collection_of(props) else {
        return props.clone();
    };
    let rows: Vec<&Value> = env
        .manifest
        .get("routes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|row| {
            row["target"]["kind"] == "component"
                && row["target"]["ref"] == key
                && row["enabled"] != Value::Bool(false)
        })
        .collect();
    let row = rows
        .iter()
        .find(|row| row["target"]["params"]["collection"] == collection)
        .or_else(|| {
            rows.iter().find(|row| {
                row["target"]["params"]["collection"]
                    .get("$route")
                    .is_some()
                    && str_of(row, "area").is_none_or(|own| own == area)
            })
        });
    let Some(params) = row.map(|row| &row["target"]["params"]) else {
        return props.clone();
    };
    let mut out = props.clone();
    for name in ["routes", "actions"] {
        if lacks(name) && !params[name].is_null() {
            out.insert(name.to_owned(), params[name].clone());
        }
    }
    out
}

/// The route's record actions (`props.actions`), each with its `recordActions.<key>` label.
pub(crate) fn record_actions(env: &Env<'_>, props: &Map<String, Value>) -> Vec<Value> {
    props
        .get("actions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|key| {
            object([
                ("key", Value::from(key)),
                (
                    "label",
                    Value::from(message(env, &format!("recordActions.{key}"), &[])),
                ),
            ])
        })
        .collect()
}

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
        "next",
        "conflict",
        "deleting",
        "definedSets",
        "approvalRequest",
        "waiting",
    ] {
        controller.set_local(io, node, name, Value::Null);
    }
    controller.set_local(io, node, "phase", Value::from("loading"));
    let Some(collection) = collection_of(props).map(str::to_owned) else {
        controller.set_local(io, node, "phase", Value::from("misconfigured"));
        return;
    };
    controller.hold_collections(io, node, std::collections::BTreeSet::from([collection]));
    crate::models::activity::detail_started(controller, io, env, node);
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
    if phase(controller, node) == "ready" {
        if controller.local(node, "waiting") == Some(&Value::Bool(true)) {
            read(controller, io, env, node, props);
        }
        // An inline edit's search that waited for its target's definition goes now.
        let fields = schema_types(controller, props)
            .map(|(schema, _)| fields_of(&schema).to_vec())
            .unwrap_or_default();
        for (field, text, target) in record_form::waiting_searches(controller, node, &fields) {
            record_form::reference_search(
                controller,
                io,
                node,
                (&target, None),
                &field,
                &text,
                &Value::Null,
            );
        }
        return;
    }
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
    // Kn-dev spec p8/40 R26: the paths its blocks name first. A definition on the way that is
    // still out brings the block back here (`resume`).
    let Some((include, ends)) = record_values::include(controller, io, env, node, &schema) else {
        controller.set_local(io, node, "waiting", Value::Bool(true));
        return;
    };
    controller.set_local(io, node, "waiting", Value::Null);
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
    controller.collection_schemas(io, ends.iter().map(String::as_str));
    for target in &ends {
        let _ = controller.collection_schema(io, node, target);
    }
}

/// The record the page shows, its document (with `included`) and `ETag`.
pub(crate) fn record_of(controller: &Controller, node: &str) -> Option<Value> {
    record_ref(controller, node).cloned()
}

/// `record_of` without the copy, for a projection that only reads it.
pub(crate) fn record_ref<'a>(controller: &'a Controller, node: &str) -> Option<&'a Value> {
    controller
        .local(node, "record")
        .map(|document| &document["data"])
        .filter(|record| record.is_object())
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
    // `references_in` reads only the document's `included`: the record's own document has it.
    let document = controller.local(node, "record").unwrap_or(&Value::Null);
    crate::models::record_list::references_in(controller, node, document)
}

fn read_defined_sets(controller: &mut Controller, io: &mut Io, node: &str, fields: &[Value]) {
    let Some(record) = record_ref(controller, node) else {
        return;
    };
    let pinned: BTreeSet<String> = fields
        .iter()
        .filter(|field| str_of(field, "type") == Some("DEFINED_VALUES"))
        .filter_map(|field| str_of(field_value(record, name_of(field))?, "set").map(str::to_owned))
        .collect();
    let mut cached = controller
        .local(node, "definedSets")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    cached.retain(|id, document| {
        let step = format!("{DEFINED_SET_STEP}{id}");
        if !pinned.contains(id) {
            controller.block_cancel(io, node, &step);
            return false;
        }
        !document.is_null() || controller.block_busy(node, &step)
    });
    for id in pinned {
        if cached.contains_key(&id) {
            continue;
        }
        let step = format!("{DEFINED_SET_STEP}{id}");
        let path = format!("/api/field-definition-sets/{}", encode_component(&id));
        let query = vec![("include".to_owned(), "items".to_owned())];
        if controller.block_http(
            io,
            node,
            &step,
            Request::get(path, query, REQUEST_TIMEOUT_MS),
        ) {
            cached.insert(id, Value::Null);
        }
    }
    controller.set_local(io, node, "definedSets", Value::Object(cached));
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
    if crate::models::record_links::owns_write(step) {
        crate::models::record_links::write_answered(controller, io, env, node, step, reply);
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
                controller.set_local(io, node, "next", Value::Null);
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
            // Kn-dev spec p8/29 R8: what a card or peek read of a target is old now.
            related_record::invalidate(controller, io, node);
            controller.set_local(io, node, "record", document.clone());
            controller.set_local(io, node, "recordStatus", Value::from("ready"));
            crate::models::record_links::visited(controller, io, env, node, &props, &document);
            crate::models::activity::record_read(controller, io, node);
            approval_strip::record_read(controller, io, node);
            crate::models::signature::context_ready(controller, io, env, node);
            let Some(schema) = collection_of(&props)
                .and_then(|name| controller.schema_of(name))
                .cloned()
            else {
                return;
            };
            let fields: Vec<Value> = readable_fields(&schema, env).into_iter().cloned().collect();
            read_defined_sets(controller, io, node, &fields);
            let page = page_of(controller, node);
            // Kn-dev spec p8/29 R11: the definitions of the referenced collections, once.
            related_record::read_targets(controller, io, env, node, &fields, &document["data"]);
            read_reference_targets(controller, io, node, &fields, &page);
            record_page::start_default_related(controller, io, env, node, &schema);
            // Kn-dev spec p8/23 R15: the launchable flows the page's record actions need.
            record_actions::start(controller, io, env, node);
            crate::models::record_reports::record_read(controller, io, env, node, &schema);
            related_record::settle(controller, io, env, node);
            give_draft(controller, io, env, node, &schema);
            open_next(controller, io, env, node);
        }
        _ if approval_strip::owns(step) => {
            approval_strip::answered(controller, io, node, step, reply);
        }
        _ if step.starts_with("peek:") => {
            related_record::answered(controller, io, node, step, reply);
        }
        _ if step.starts_with(DEFINED_SET_STEP) => {
            let id = &step[DEFINED_SET_STEP.len()..];
            let mut cached = controller
                .local(node, "definedSets")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            if let Some(entry) = cached.get_mut(id) {
                *entry = reply
                    .ok_body()
                    .filter(|document| str_of(&document["data"], "id") == Some(id))
                    .cloned()
                    .unwrap_or(Value::Null);
                controller.set_local(io, node, "definedSets", Value::Object(cached));
            }
        }
        SAVE_STEP => save_answered(controller, io, env, node, &props, reply),
        DELETE_STEP => delete_answered(controller, io, env, node, &props, reply),
        record_actions::STEP => record_actions::answered(controller, io, env, node, reply),
        _ if record_form::is_search_step(step) => {
            record_form::search_answered(controller, io, node, step, reply);
        }
        _ => {
            crate::models::record_list::refs_answered(controller, io, node, step, reply);
            related_record::settle(controller, io, env, node);
        }
    }
}

/// Whether the detail's `header` slot places a `kn.record-header`.
fn has_header_block(controller: &Controller, node: &str) -> bool {
    slot_nodes(controller, node, "header")
        .unwrap_or_default()
        .iter()
        .any(|child| str_of(child, "type") == Some("kn.record-header"))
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
    let (schema, types) = schema_ref(controller, props)?;
    Some((schema.clone(), types))
}

/// `schema_types` without the copy of the schema, for a projection that only reads it.
pub(crate) fn schema_ref<'a>(
    controller: &'a Controller,
    props: &Map<String, Value>,
) -> Option<(&'a Value, FieldTypes)> {
    let schema = controller.schema_of(collection_of(props)?)?;
    Some((schema, controller.known_field_types()))
}

pub(crate) fn approval_pending(record: &Value) -> Option<&Value> {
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

/// The read-only display of a dynamic field, shared by fields and header highlights.
pub(crate) fn defined_display(
    controller: &Controller,
    env: &Env<'_>,
    detail: &str,
    field: &Value,
    record: &Value,
) -> Option<Value> {
    if str_of(field, "type") != Some("DEFINED_VALUES") {
        return None;
    }
    // Use only the record's authorized values and the definitions of its exact pin.
    if let Some(stored) = field_value(record, name_of(field))
        && let (Some(pin), Some(values)) = (str_of(stored, "set"), stored["values"].as_object())
        && let Some(document) = controller
            .local(detail, "definedSets")
            .and_then(|sets| sets.get(pin))
        && !document.is_null()
    {
        let model = defined_values::render(
            env,
            Some(document),
            values,
            &Map::new(),
            "",
            (false, true, true),
        );
        if model["groups"]
            .as_array()
            .is_some_and(|groups| !groups.is_empty())
        {
            return Some(object([
                ("text", Value::from("")),
                ("definedValues", model),
            ]));
        }
    }
    Some(object([
        ("text", Value::from(message(env, "blocks.value.empty", &[]))),
        ("empty", Value::Bool(true)),
    ]))
}

/// One field's value and inline edit as the page's record and the caller allow (spec p2/34 R6,
/// R7). `shown` may carry a view's label or `required`; `editable` false only narrows.
pub(crate) fn field_model(
    controller: &Controller,
    env: &Env<'_>,
    detail: &str,
    shown: &Value,
    editable: bool,
) -> Value {
    // Drawn once per field on every projection: borrow the detail's props, schema and record.
    let empty = Map::new();
    let props = controller.block_props(detail).unwrap_or(&empty);
    let Some((schema, types)) = schema_ref(controller, props) else {
        return Value::Null;
    };
    let Some(record) = record_ref(controller, detail) else {
        return Value::Null;
    };
    let collection = collection_of(props).unwrap_or_default();
    let references = references_of(controller, detail);
    let name = name_of(shown);
    let inline = editable
        && can_edit(env, schema, collection, record)
        && is_editable(shown, schema, env, true);
    let value = defined_display(controller, env, detail, shown, record).unwrap_or_else(|| {
        field_display(
            env,
            controller.area,
            shown,
            record,
            &types,
            &references,
            true,
            !inline || linked_reference(env, controller, shown, record, &references),
            Some(schema),
        )
    });
    // Kn-dev spec p8/29 R11: a reference value that links offers its target's key fields.
    let peek = related_record::field_peek(
        controller,
        env,
        detail,
        shown,
        record,
        &value,
        (&types, &references),
    );
    let mut out = object([
        ("field", Value::from(name)),
        ("label", Value::from(field_label(shown))),
        ("value", value),
        ("editable", Value::Bool(inline)),
    ]);
    if let Some(peek) = peek {
        out["peek"] = peek;
    }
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
        // A picklist's choices, a reference's search and a money's currencies, as a form's control
        // has them.
        match renderer_of(shown, &types) {
            "money" => {
                out["editing"]["money"] =
                    crate::fields::money_member(env, shown, &editing["value"]);
            }
            "picklist" | "multi_picklist" => {
                let values = record["attributes"]
                    .as_object()
                    .cloned()
                    .unwrap_or_default();
                out["editing"]["options"] =
                    record_form::picklist_options(shown, &editing["value"], &values);
                out["editing"]["free"] =
                    Value::Bool(shown["picklist"]["restricted"] == Value::Bool(false));
            }
            "reference" => {
                out["editing"]["reference"] =
                    record_form::reference_model(controller, env, detail, shown, &editing["value"]);
            }
            _ => {}
        }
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
pub(crate) fn shown_field<'a>(
    schema: &'a Value,
    env: &Env<'_>,
    name: &str,
    label: Option<&str>,
    required: bool,
) -> Option<Cow<'a, Value>> {
    // Copied only to change it: a record page asks for every field on each projection.
    let mut field = Cow::Borrowed(crate::fields::readable_field(schema, env, name)?);
    if let Some(label) = label {
        field.to_mut()["displayName"] = Value::from(label);
    }
    if required {
        field.to_mut()["required"] = Value::Bool(true);
    }
    Some(field)
}

/// Opens the inline edit of `shown` on the record as it is now, when the caller may still edit it.
/// It takes the place of any other (kn-dev spec p8/28 R8b).
pub(crate) fn open_edit(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    detail: &str,
    shown: &Value,
) {
    let props = controller.block_props(detail).cloned().unwrap_or_default();
    let (Some((schema, types)), Some(record)) = (
        schema_types(controller, &props),
        record_of(controller, detail),
    ) else {
        return;
    };
    let collection = collection_of(&props).unwrap_or_default();
    if !(can_edit(env, &schema, collection, &record) && is_editable(shown, &schema, env, true)) {
        return;
    }
    controller.need_currencies(io, [shown], &types);
    let name = name_of(shown);
    let original = field_value(&record, name).cloned().unwrap_or(Value::Null);
    let companions = companion_values(shown, companions_of(shown, &types), &record);
    let control = to_control_value(
        renderer_of(shown, &types),
        &original,
        &companions,
        env.time_zone,
    );
    // A new edit starts with no search of an earlier one.
    controller.set_local(io, detail, &format!("search:{name}"), Value::Null);
    controller.set_local(
        io,
        detail,
        "editing",
        object([
            ("field", Value::from(name)),
            // Kept for the drawer's unsaved-work check (kn-dev spec p8/28 R8).
            ("original", control.clone()),
            ("value", control),
            ("error", Value::Null),
        ]),
    );
}

/// The inline edit open when the view was rebuilt (kn-dev spec p2/46 R40a) opens again, on the
/// version it was typed on, while its field may still be edited.
fn give_draft(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str, schema: &Value) {
    let Some(draft) = controller.take_draft(node) else {
        return;
    };
    let field = draft["field"].as_str().unwrap_or_default();
    let Some(shown) = shown_field(schema, env, field, None, false) else {
        return;
    };
    open_edit(controller, io, env, node, &shown);
    if let Some(mut editing) = controller
        .local(node, "editing")
        .filter(|editing| editing.is_object())
        .cloned()
    {
        editing["value"] = draft["value"].clone();
        controller.set_local(io, node, "editing", editing);
        controller.set_local(io, node, "etag", draft["etag"].clone());
    }
}

/// The edit that waited for a save opens on the record read after it (kn-dev spec p8/28 R8b).
fn open_next(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    if controller.block_busy(node, SAVE_STEP) {
        return;
    }
    let Some(shown) = controller
        .local(node, "next")
        .filter(|next| next.is_object())
        .cloned()
    else {
        return;
    };
    controller.set_local(io, node, "next", Value::Null);
    open_edit(controller, io, env, node, &shown);
}

/// The messages of a refused inline save, for the one open field: its own first, then each other
/// field's behind that field's label. A record-level pointer (`_record`, kn-dev spec p2/26) and a
/// field the caller cannot read add the message alone.
fn refusal_text(
    schema: Option<&Value>,
    env: &Env<'_>,
    field: &str,
    fields: &Map<String, Value>,
    summary: Vec<String>,
) -> String {
    let texts = |messages: &Value| -> Vec<String> {
        messages
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let mut messages = fields.get(field).map(texts).unwrap_or_default();
    for (name, refused) in fields.iter().filter(|(name, _)| *name != field) {
        let label = schema
            .and_then(|schema| shown_field(schema, env, name, None, false))
            .map(|field| field_label(&field));
        messages.extend(texts(refused).into_iter().map(|text| match &label {
            Some(label) => format!("{label}: {text}"),
            None => text,
        }));
    }
    messages.extend(summary);
    if messages.is_empty() {
        message(env, "blocks.error.title", &[])
    } else {
        messages.join(" ")
    }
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
            // The field already open keeps what was typed, and the conflict dialog comes first.
            if editing.is_some() || controller.local(detail, "conflict") == Some(&Value::Bool(true))
            {
                return true;
            }
            // One edit is open at a time (kn-dev spec p8/28 R8b): during a save the next one waits
            // for the answer, and typed text is never dropped unasked.
            if controller.block_busy(detail, SAVE_STEP)
                || controller
                    .local(detail, "next")
                    .is_some_and(Value::is_object)
            {
                controller.set_local(io, detail, "next", shown.clone());
                return true;
            }
            let open = controller
                .local(detail, "editing")
                .filter(|open| open["value"] != open["original"])
                .and_then(|open| str_of(open, "field"))
                .map(|open| {
                    shown_field(&schema, env, open, None, false)
                        .map_or_else(|| open.to_owned(), |field| field_label(&field))
                });
            match open {
                Some(open) => controller.ask_next_edit(io, open, detail, shown.clone()),
                None => open_edit(controller, io, env, detail, shown),
            }
        }
        "fieldChange" => {
            if let Some(mut editing) = editing {
                let mut value = payload.get("value").cloned().unwrap_or(Value::Null);
                if renderer == "money" {
                    // A failed read of the currencies is asked again.
                    controller.need_currencies(io, [shown], &types);
                    value = crate::fields::money_typed(env, shown, &editing["value"], value);
                }
                editing["value"] = value;
                editing["error"] = Value::Null;
                controller.set_local(io, detail, "editing", editing);
            }
        }
        "search" => {
            // The open edit's reference search (`search {field, text}`).
            if editing.is_some() && renderer == "reference" {
                let target = str_of(&shown["reference"], "target")
                    .unwrap_or_default()
                    .to_owned();
                let text = payload
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                record_form::reference_search(
                    controller,
                    io,
                    detail,
                    (&target, None),
                    &field_name,
                    text,
                    &Value::Null,
                );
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
            controller.inline_save_starts();
            if controller.block_http(io, detail, SAVE_STEP, request) {
                // What is being saved, for the unsaved-work guard (kn-dev spec p8/28 R8a).
                editing["sent"] = editing["value"].clone();
                controller.set_local(io, detail, "editing", editing);
            } else {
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

/// Whether the open inline edit of `node` is the one its save in flight carries (kn-dev spec p8/28
/// R8a).
pub(crate) fn is_saving(controller: &Controller, node: &str) -> bool {
    controller.block_busy(node, SAVE_STEP)
        && controller
            .local(node, "editing")
            .is_some_and(|editing| editing.get("sent") == editing.get("value"))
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
        controller.record_written(io);
        // Kn-dev spec p8/25 R26: the user's own write shows on their timeline at once.
        if let (Some(collection), Some(id)) = (collection_of(props), id_of(props)) {
            crate::models::activity::refresh_record(controller, io, collection, id);
        }
        controller.inline_save_answered(io, env, node, false);
        return;
    }
    // The refused edit stays, so the one that waited for it does not open.
    controller.set_local(io, node, "next", Value::Null);
    let field = str_of(&editing, "field").unwrap_or_default().to_owned();
    let error = record_write::save_error(reply);
    // Shown at the field or as the conflict dialog: a held move is dropped (p8/28 R8a).
    let shown = matches!(error, SaveError::Stale | SaveError::Fields { .. });
    match error {
        SaveError::Stale => controller.set_local(io, node, "conflict", Value::Bool(true)),
        SaveError::Fields { fields, summary } => {
            let schema = schema_types(controller, props).map(|(schema, _)| schema);
            editing["error"] =
                Value::from(refusal_text(schema.as_ref(), env, &field, &fields, summary));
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
    controller.inline_save_answered(io, env, node, shown);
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
        // In the split list (kn-dev spec p8/36 R22) the list is already beside it.
        let split = controller.split_deleted(io, node);
        if let Some(list) = route_name(props, "list").filter(|_| !split) {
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
    // A read-only collection closes the dialog with a toast (today's `ConfirmDialog`).
    if error["status"] == 403 && str_of(&error, "code") == Some("READ_ONLY_COLLECTION") {
        controller.set_local(io, node, "deleting", Value::Null);
        let text = str_of(&error, "detail")
            .map(str::to_owned)
            .unwrap_or_else(|| message(env, "blocks.error.title", &[]));
        toast(io, "error", text);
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
        "editField" | "fieldChange" | "cancelField" | "commitField" | "search" => {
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
        // Kn-dev spec p8/29 R16: a renderer shows or hides the peek of a reference value.
        "peek" | "peekClose" => {
            if let Some(field) = payload.get("field").and_then(Value::as_str) {
                related_record::toggle(controller, io, env, node, field, name == "peek");
            }
            true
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
        "action" => {
            let key = payload
                .get("key")
                .and_then(Value::as_str)
                .unwrap_or_default();
            // A data-defined record action (kn-dev spec p8/23 R18): the core runs it.
            if record_actions::press(controller, io, env, node, key) {
                return true;
            }
            // A route's record action (R25): the host runs it with the record as read; only a
            // key the model lists is taken.
            let listed = props
                .get("actions")
                .and_then(Value::as_array)
                .is_some_and(|actions| actions.iter().any(|action| action == key));
            if let (true, Some(record)) = (listed, record_of(controller, node)) {
                controller.record_action(io, node, key, record);
            }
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

/// The tabs: Details, the `tabs` slot's sections that show (each named by its node id; spec p2/34
/// R5), then History.
fn groups(controller: &Controller, env: &Env<'_>, node: &str, schema: &Value) -> Vec<Value> {
    let mut tabs = Vec::new();
    // Kn-dev spec p11/07 R6: a tab of the record's reports arrives later than the page, so it is
    // the last and moves no other.
    let mut reports = Vec::new();
    for child in slot_nodes(controller, node, "tabs").unwrap_or_default() {
        if str_of(&child, "type") != Some(record_page::SECTION_KEY)
            || record_page::is_group(&child)
            || !matches!(
                controller.visibility(&child, env),
                Resolved::Value(Value::Bool(true))
            )
            || !record_page::section_shows(controller, env, &child)
        {
            continue;
        }
        let id = str_of(&child, "id").unwrap_or_default();
        let about = crate::models::record_reports::only_reports(&child);
        let title = match child["props"]["title"].as_str() {
            Some(title) => title.to_owned(),
            None if about => message(env, "blocks.recordReports.title", &[]),
            None => id.to_owned(),
        };
        let mut tab = object([("name", Value::from(id)), ("label", Value::from(title))]);
        // Kn-dev spec ops/ui-ledger R13, R23: a section tab's `count`, once it resolves to a
        // whole number (a source's `total`); zero stays.
        if let Some(count) = child["props"].get("count")
            && let Resolved::Value(value) = controller.resolve(count, env)
            && let Some(count) = value.as_u64()
        {
            tab["count"] = Value::from(count);
        }
        if about {
            reports.push(tab);
            continue;
        }
        tabs.push(tab);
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
    tabs.append(&mut reports);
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

/// What a detail's slots place themselves (kn-dev spec ops/ui-ledger R23): the fields of its
/// `kn.record-field` and `kn.record-control` nodes and the `(collection, field)` of its
/// `kn.related-list` nodes, by their literal props, at any depth. The generated body (an empty
/// `body` slot) leaves them out, so a view that places a field or a related list elsewhere (the
/// rail, a tab) does not show it twice.
#[derive(Default)]
pub(crate) struct Placed {
    pub(crate) fields: std::collections::BTreeSet<String>,
    pub(crate) related: std::collections::BTreeSet<(String, String)>,
}

impl Placed {
    pub(crate) fn of(controller: &Controller, node: &str) -> Self {
        let mut placed = Self::default();
        for slot in ["header", "body", "tabs", "footer", "rail"] {
            for child in slot_nodes(controller, node, slot).unwrap_or_default() {
                placed.add(&child);
            }
        }
        placed
    }

    fn add(&mut self, node: &Value) {
        let props = &node["props"];
        match str_of(node, "type") {
            Some(record_page::FIELD_KEY | "kn.record-control") => {
                if let Some(field) = props["field"].as_str() {
                    self.fields.insert(field.to_owned());
                }
            }
            Some(record_page::RELATED_KEY) => {
                if let (Some(collection), Some(field)) =
                    (props["collection"].as_str(), props["field"].as_str())
                {
                    self.related
                        .insert((collection.to_owned(), field.to_owned()));
                }
            }
            _ => {}
        }
        for children in node["slots"]
            .as_object()
            .into_iter()
            .flat_map(|slots| slots.values())
        {
            for child in children.as_array().into_iter().flatten() {
                self.add(child);
            }
        }
    }
}

/// Whether `node` or a node in its slots is the record's activity (`kn.timeline` `activity`).
fn places_activity(node: &Value) -> bool {
    (str_of(node, "type") == Some("kn.timeline") && node["props"]["activity"] == Value::Bool(true))
        || node["slots"].as_object().is_some_and(|slots| {
            slots
                .values()
                .filter_map(Value::as_array)
                .flatten()
                .any(places_activity)
        })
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
    let Some((schema, types)) = schema_ref(controller, props) else {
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
    let Some(record) = record_ref(controller, node) else {
        return model;
    };
    let collection = collection_of(props).unwrap_or_default();
    let id = str_of(record, "id").unwrap_or_default();
    model["title"] = Value::from(display_value(record, Some(schema)));
    if let Some(strip) = approval_strip::model(controller, env, node, props, record) {
        model["approval"] = strip;
    }
    let params = Map::from_iter([
        ("collection".to_owned(), Value::from(collection)),
        ("id".to_owned(), Value::from(id)),
    ]);
    let edit = link(env, route_name(props, "edit"), params);
    model["edit"] = if can_edit(env, schema, collection, record) && !edit.is_null() {
        object([("link", edit), ("label", text("blocks.detail.edit"))])
    } else {
        Value::Null
    };
    // Kn-dev spec p8/23 R16: the code-registered actions, then the data-defined ones that are not
    // header buttons, then Delete last.
    // The approval strip holds its own (kn-dev spec p8/36 R32).
    let actions = approval_strip::other_actions(env, props, Some(record));
    let mut menu = actions.clone();
    let data = record_actions::items(controller, env, node);
    menu.extend(record_actions::menu_models(controller, node, &data));
    if can_delete(env, schema, collection, record, props) {
        menu.push(object([
            ("key", Value::from("delete")),
            ("label", text("blocks.detail.delete")),
            ("tone", Value::from("danger")),
        ]));
    }
    model["menu"] = Value::Array(menu);
    model["actions"] = Value::Array(actions);
    // The data-defined header buttons, for a page whose header slot has no `kn.record-header`
    // to draw them (the header draws them itself, `record_page::header_model`).
    if !data.is_empty() && !has_header_block(controller, node) {
        model["primaryActions"] =
            Value::Array(record_actions::primary_models(controller, node, &data));
    }
    // What a host's record action dialog and the activity panel and history read (R25).
    model["record"] = record.clone();
    // The read's ETag: a host block in a slot that writes the record sends it as `If-Match`.
    model["etag"] = controller
        .local(node, "etag")
        .filter(|etag| etag.is_string())
        .cloned()
        .unwrap_or(Value::Null);
    model["collection"] = Value::from(collection);
    model["systemCollection"] = Value::Bool(schema["systemCollection"] == Value::Bool(true));
    model["trackHistory"] = Value::Bool(schema["trackHistory"] == Value::Bool(true));
    // Kn-dev spec p8/14 R10: the collection's icon, beside the header's object-type overline.
    if let Some(icon) = crate::display::collection_icon(Some(schema)) {
        model["icon"] = Value::from(icon);
    }
    // The header's favorite: the record's own page.
    model["favorite"] = link(
        env,
        route_name(props, "detail"),
        Map::from_iter([
            ("collection".to_owned(), Value::from(collection)),
            ("id".to_owned(), Value::from(id)),
        ]),
    );
    model["menuLabel"] = text("blocks.detail.moreActions");
    // Kn-dev spec p8/10 R14, R18: a read-only session's page has no menu, record actions or
    // favourite, and links the record's own page in the workspace.
    crate::read_only::record_detail(env, &mut model);
    if !has_body(controller, node) {
        let placed = Placed::of(controller, node);
        // Kn-dev spec p8/13 R20: a field that does not apply and is blank is not shown.
        let off = record_form::blank_not_applying(env, schema, &types, record);
        let fields: Vec<Value> = page_fields(schema, env)
            .iter()
            .filter(|field| !placed.fields.contains(name_of(field)))
            .filter(|field| !off.iter().any(|name| name == name_of(field)))
            .map(|field| field_model(controller, env, node, field, true))
            .collect();
        model["fields"] = Value::Array(fields);
        model["relatedLists"] = Value::Array(record_page::default_related_models(
            controller, env, node, schema,
        ));
    }
    let groups = groups(controller, env, node, schema);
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
    // The `tabs` slot's groups (sections of sections), drawn below the fields as collapsible
    // groups of their own tabs, not as tabs.
    let related_groups: Vec<Value> = slot_nodes(controller, node, "tabs")
        .unwrap_or_default()
        .iter()
        .filter(|child| {
            record_page::is_group(child)
                && matches!(
                    controller.visibility(child, env),
                    Resolved::Value(Value::Bool(true))
                )
                && record_page::section_shows(controller, env, child)
        })
        .filter_map(|child| str_of(child, "id").map(Value::from))
        .collect();
    if !related_groups.is_empty() {
        model["relatedGroups"] = Value::Array(related_groups);
    }
    let rail = slot_nodes(controller, node, "rail").unwrap_or_default();
    model["rail"] = Value::Bool(!rail.is_empty() && record_page::any_shows(controller, env, &rail));
    // Kn-dev spec ops/ui-ledger R23: a view that places the record's activity (`kn.timeline`
    // with `activity`) shows it there, so the page's own activity panel stays out.
    if ["header", "body", "tabs", "footer", "rail"]
        .iter()
        .any(|slot| {
            slot_nodes(controller, node, slot)
                .unwrap_or_default()
                .iter()
                .any(places_activity)
        })
    {
        model["activityPlaced"] = Value::Bool(true);
    }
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Placed, places_activity};

    /// Kn-dev spec ops/ui-ledger R23: what the slots place (fields, controls, related lists, at any
    /// depth, by literal props) is what the generated body leaves out.
    #[test]
    fn the_slots_place_fields_and_related_lists_at_any_depth() {
        let mut placed = Placed::default();
        placed.add(
            &json!({"type": "kn.card", "props": {}, "slots": {"children": [
                {"type": "kn.record-section", "props": {}, "slots": {"children": [
                    {"type": "kn.record-field", "props": {"field": "createdAt"}, "slots": {}},
                    {"type": "kn.record-field", "props": {"field": {"$state": "x"}}, "slots": {}}
                ]}}
            ]}}),
        );
        placed.add(&json!({"type": "kn.record-section", "props": {}, "slots": {"children": [
            {"type": "kn.related-list", "props": {"collection": "tasks", "field": "deal"}, "slots": {}}
        ]}}));
        assert_eq!(placed.fields.into_iter().collect::<Vec<_>>(), ["createdAt"]);
        assert_eq!(
            placed.related.into_iter().collect::<Vec<_>>(),
            [("tasks".to_owned(), "deal".to_owned())]
        );
    }

    /// Kn-dev spec ops/ui-ledger R23: the record's activity is placed by a `kn.timeline` with
    /// `activity`, at any depth; a sourced timeline is not the record's activity.
    #[test]
    fn activity_is_placed_by_an_activity_timeline_at_any_depth() {
        let timeline = |activity: bool| json!({"type": "kn.timeline", "props": {"activity": activity}, "slots": {}});
        let card = |child: serde_json::Value| json!({"type": "kn.card", "props": {}, "slots": {"children": [child]}});
        assert!(places_activity(&timeline(true)));
        assert!(places_activity(&card(card(timeline(true)))));
        assert!(!places_activity(&card(timeline(false))));
        assert!(!places_activity(
            &json!({"type": "kn.stat", "props": {}, "slots": {}})
        ));
    }
}
