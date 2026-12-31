//! `kn.record-form` and `kn.record-control` (kn-dev spec p1/11 → Record form, p2/26 → Client
//! evaluation, p2/34 R11, p2/46 R46; the port of `RecordForm.tsx`, `RecordControl.tsx`,
//! `clientRules.ts` and `FieldControl.tsx`'s data): create or edit one record. Each editable
//! field is a control whose value is the core's; `change {field, value}` edits it, `submit` (or a
//! view's `submitForm`) runs the client checks, then the definition's client rules on
//! `core-formula`, then `POST`s, or `PATCH`es the changed fields with `If-Match`. A failed save
//! shows its errors at their fields and the rest in the summary, and focuses the first invalid
//! field (the `focus` effect, ops/ui-portability R19). `409 STALE_WRITE` opens the conflict.
//!
//! Conditional fields (kn-dev spec p8/13 R17–R19): each field's `applicableWhen` is evaluated on
//! `core-formula` over the form's live values after every change. A field that does not apply is
//! not drawn (`notApplicable`), is skipped by the checks, is left out of a create, and on an edit
//! is sent as `null` when the stored record holds a value for it, with a notice shown first.
//!
//! Derived values (kn-dev spec p8/16 R19, R20): each served `derive` is compiled on `core-formula`
//! with its lookups as named inputs, typed as their target fields (the targets' definitions are
//! read before the form is ready). A create's start derives every derived field the view gave no
//! starting value; a change derives, in dependency order, each derived field the changed field is
//! a source of. A lookup is one `GET /api/{target}/{id}?fields[{target}]=…` per reference value,
//! the latest winning. A non-editable derived field is never sent and shows read-only; a field
//! whose value is the derivation's own (`derived`) is left to the server too.
//!
//! The `saved` event (kn-dev spec p8/16 R21–R25): a `2xx` of the form's own save writes the id to
//! `savedState` and, wired, runs `saved` in place of the navigation to `routes.detail`; a save of
//! another node's `submitForm` runs it after that run ends. A renderer never sends it.
//!
//! Kept per node: `phase`, `record`, `etag`, `recordStatus`, `recordError`, `plain`, `values`
//! (control values by field), `dirty`, `errors` (`{field: {type, message}}`), `summary`,
//! `failure`, `conflict`, `submits`, `run` (the `submitForm` run that waits), `shown` (the client
//! rules already shown), `search:<field>` (a reference control's options), `notApplicable` (the
//! fields that do not apply), `clears` (those an edit sends as `null`), `derived` (the fields
//! whose value is the derivation's own), `lookups` (by reference: the `id` read, its `status` and
//! the target's `values`) and `deriveWaiting` (the derived fields waiting on a lookup).

use std::collections::{BTreeMap, BTreeSet};

use core_formula::{
    CompiledFormula, Engine, Environment, FieldSchema, FieldType, Limits, ValueType,
};
use serde_json::{Map, Value};

use crate::controller::{Catalog, Controller, Env, Resolved, encode_component};
use crate::display::{field_display, message};
use crate::egress::Request;
use crate::fields::{
    Converted, FieldTypes, collection_label, companion_values, companions_of, display_value,
    field_label, field_named, field_value, field_visibility, fields_of, first_invalid_field,
    from_control_value, is_editable, name_of, renderer_of, storage_of, to_control_value,
    visible_fields,
};
use crate::io::{Io, Job, REQUEST_TIMEOUT_MS, Reply, StepOutcome};
use crate::json::{object, str_of};
use crate::models::defined_values;
use crate::models::draft_grid;
use crate::models::form_summary;
use crate::models::record_detail::{
    collection_of, record_of, references_of, schema_types, slot_nodes,
};
use crate::models::record_list::{error_of, link, read_reference_targets, route_name};
use crate::models::record_page;
use crate::models::record_when;
use crate::models::record_write::{self, SaveError};

pub(crate) const KEY: &str = "kn.record-form";
pub(crate) const CONTROL_KEY: &str = "kn.record-control";
/// kn-shell's file field (kn-dev spec p6/09 C18): a host-drawn editor of one `JSON` field of its
/// form, whose model is `kn.record-control`'s and whose `change` goes to the form as its does, so
/// the file is held, checked and sent like any other value of the form.
pub(crate) const FILE_INPUT_KEY: &str = "kn.file-input";
/// The keys that are a form's field control when they name a `field` (kn-dev spec p2/45 R5): the
/// form's checks take their `label`, `help` (a value input's `description`) and `required`.
pub(crate) const FIELD_CONTROLS: [&str; 6] = [
    CONTROL_KEY,
    "kn.toggle-input",
    "kn.slider-input",
    "kn.tag-input",
    "kn.scan-input",
    FILE_INPUT_KEY,
];
const RECORD_STEP: &str = "record";
const SAVE_STEP: &str = "save";
/// Kn-dev spec p8/32 R11: the media type and path of an atomic request.
const ATOMIC_MEDIA: &str = "application/vnd.api+json; ext=\"https://jsonapi.org/ext/atomic\"";
const ATOMIC_PATH: &str = "/api/operations";
/// The parent's local id in an atomic request.
const PARENT_LID: &str = "p";
const SEARCH_STEP: &str = "search:";
const DEFINITION_STEP: &str = "defined:";
/// The typed texts of each `DEFINED_VALUES` field's number items, by field (kn-dev spec p10/11 R36).
const DEFINED_TYPED: &str = "definedTyped";
const LOOKUP_STEP: &str = "lookup:";
/// Kn-dev spec p9/13 R14: a field's named choices list, read once per form.
const CHOICES_STEP: &str = "choices:";
/// Kn-dev spec p8/22: the read that labels a reference's value no search or record labelled.
const LABEL_STEP: &str = "label:";
/// R14: the one page of choices read; a longer list says so.
pub(crate) const CHOICES_MAX: usize = 200;
/// The event the form raises once it saved (kn-dev spec p8/16 R21).
pub(crate) const SAVED: &str = "saved";
const MAX_INCLUDE: usize = 10;
const REFERENCE_OPTIONS: u64 = 10;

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

pub(crate) fn local_object(controller: &Controller, node: &str, name: &str) -> Map<String, Value> {
    controller
        .local(node, name)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

pub(crate) fn local_strings(controller: &Controller, node: &str, name: &str) -> Vec<String> {
    controller
        .local(node, name)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn creating(controller: &Controller, node: &str, props: &Map<String, Value>) -> bool {
    id_of(props).is_none() || record_of(controller, node).is_none()
}

// ---- reads ----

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
        "values",
        "dirty",
        "errors",
        "summary",
        "failure",
        "conflict",
        "shown",
        "notApplicable",
        "clears",
        "derived",
        "lookups",
        "deriveWaiting",
        "labels",
        "definitions",
        DEFINED_TYPED,
        "lines",
        "lineSeq",
        "lineOpen",
        "lineProblems",
        "dirtyLines",
        "idemKey",
        "atomic",
    ] {
        controller.set_local(io, node, name, Value::Null);
    }
    controller.set_local(io, node, "submits", Value::from(0));
    controller.set_local(io, node, "phase", Value::from("loading"));
    if collection_of(props).is_none() {
        controller.set_local(io, node, "phase", Value::from("misconfigured"));
        return;
    }
    resume(controller, io, env, node, props);
}

/// After the catalogs: the record to edit, or the create form's starting values.
pub(crate) fn resume(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    if phase(controller, node) == "ready" {
        // A reference search that waited for its target's definition goes now.
        let waiting: Vec<(String, String)> = schema_types(controller, props)
            .map(|(schema, _)| fields_of(&schema).to_vec())
            .unwrap_or_default()
            .iter()
            .filter_map(|field| {
                let step = format!("{SEARCH_STEP}{}", name_of(field));
                let search = controller.local(node, &step)?;
                (str_of(search, "status") == Some("loading") && !controller.block_busy(node, &step))
                    .then(|| {
                        (
                            name_of(field).to_owned(),
                            str_of(search, "text").unwrap_or_default().to_owned(),
                        )
                    })
            })
            .collect();
        for (field, text) in waiting {
            search(controller, io, env, node, props, &field, &text);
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
        Catalog::Ready(ref schema) if types.is_some() => {
            // Spec p10/03 R33: a money control's picker and digits are the served currencies'.
            need_currencies(controller, io, env, node, props);
            // R19: a lookup is typed as its target field, so the targets' definitions come first.
            // One that fails leaves its derivations to the server.
            let mut targets = lookup_targets(schema);
            // Kn-dev spec p8/22: a by-key reference takes its target's natural key from it.
            targets.extend(
                visible_fields(schema, env)
                    .into_iter()
                    .filter_map(|field| key_target(env, schema, field))
                    .map(str::to_owned),
            );
            controller.collection_schemas(io, targets.iter().map(String::as_str));
            let mut waiting = false;
            for target in &targets {
                waiting |= matches!(
                    controller.collection_schema(io, node, target),
                    Catalog::Pending
                );
            }
            if waiting {
                return;
            }
            controller.set_local(io, node, "phase", Value::from("ready"));
            if id_of(props).is_some() {
                read(controller, io, env, node, props);
            } else {
                reset_values(controller, io, env, node, props);
                controller.set_local(io, node, "recordStatus", Value::from("ready"));
            }
        }
        Catalog::Ready(_) => {}
    }
}

/// Reads the `currencies` rows when the form edits a money field.
fn need_currencies(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    if let Some((schema, types)) = schema_types(controller, props) {
        let fields = editable_fields(controller, env, node, &schema, props);
        controller.need_currencies(io, &fields, &types);
    }
}

fn read(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    let (Some(collection), Some(id)) = (collection_of(props), id_of(props)) else {
        return;
    };
    let Some(schema) = controller.schema_of(collection).cloned() else {
        return;
    };
    let include: Vec<String> = visible_fields(&schema, env)
        .into_iter()
        .filter(|field| {
            str_of(&field["reference"], "target")
                .is_some_and(|target| crate::fields::object_permission(env, target).read)
        })
        // Kn-dev spec p9/13 R14: a field with named choices reads nothing of its target; its
        // label is the served `meta.label`.
        .filter(|field| choices_of(controller, props, name_of(field)).is_none())
        .map(|field| name_of(field).to_owned())
        .take(MAX_INCLUDE)
        .collect();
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

/// The fields the caller may change on this form, in definition order. A non-editable derived
/// field is the server's (kn-dev spec p8/16 R20).
fn editable_fields(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    schema: &Value,
    props: &Map<String, Value>,
) -> Vec<Value> {
    let update = !creating(controller, node, props);
    visible_fields(schema, env)
        .into_iter()
        .filter(|field| !is_fixed(field) && is_editable(field, schema, env, update))
        .cloned()
        .collect()
}

/// The fields whose value the form holds: the editable ones and the non-editable derived ones it
/// previews (kn-dev spec p8/16 R20), in definition order.
pub(crate) fn form_fields(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    schema: &Value,
    props: &Map<String, Value>,
) -> Vec<Value> {
    let update = !creating(controller, node, props);
    visible_fields(schema, env)
        .into_iter()
        .filter(|field| is_fixed(field) || is_editable(field, schema, env, update))
        .cloned()
        .collect()
}

/// `props` without each `fieldControls.<field>.value`: the starting values a create reads once
/// (kn-dev spec p8/16 R26), so a change of their bindings alone does not start the form again.
pub(crate) fn without_values(props: &Map<String, Value>) -> Map<String, Value> {
    let mut props = props.clone();
    if let Some(Value::Object(controls)) = props.get_mut("fieldControls") {
        for control in controls.values_mut() {
            if let Value::Object(members) = control {
                members.remove("value");
            }
        }
    }
    props
}

/// The view's starting value of `field` on a create (`fieldControls.<field>.value`, R26).
fn start_value<'a>(props: &'a Map<String, Value>, field: &str) -> Option<&'a Value> {
    props
        .get("fieldControls")
        .and_then(|controls| controls.get(field))
        .and_then(|control| control.get("value"))
}

/// The starting values of a create that the page's URL names (kn-dev spec p8/23 R12 `create-related`,
/// Q6): the query member `values`, a JSON object of field name to value. A view's own
/// `fieldControls.<field>.value` wins over it.
pub(crate) fn url_values(controller: &Controller, node: &str) -> Map<String, Value> {
    // The composed create panel reads nothing from the page's query (p8/28 R15).
    if controller.in_panel(node) {
        return Map::new();
    }
    controller
        .route_query()
        .get("values")
        .and_then(Value::as_str)
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

/// The record a create returns to after its save (kn-dev spec p8/23 R12 `create-related`): the
/// query member `returnTo`, a JSON object `{collection, id}`. A record, never a URL.
fn return_to(controller: &Controller, node: &str) -> Option<(String, String)> {
    if controller.in_panel(node) {
        return None;
    }
    let text = controller.route_query().get("returnTo")?.as_str()?;
    let value: Value = serde_json::from_str(text).ok()?;
    let part = |name: &str| {
        value
            .get(name)
            .and_then(Value::as_str)
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
    };
    Some((part("collection")?, part("id")?))
}

/// `valuesOf`: each editable field's control value, from the record or, on a create, the
/// field's `fieldControls.<field>.value` or its default.
fn reset_values(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    let Some((schema, types)) = schema_types(controller, props) else {
        return;
    };
    let record = record_of(controller, node);
    // What was typed before the view was rebuilt (kn-dev spec p2/46 R40a), taken back once.
    let draft = controller.take_draft(node).filter(|_| !env.read_only);
    let mut values = Map::new();
    let from_url = url_values(controller, node);
    for field in form_fields(controller, env, node, &schema, props) {
        let name = name_of(&field).to_owned();
        let renderer = renderer_of(&field, &types);
        let (value, companions) = match &record {
            Some(record) => (
                field_value(record, &name).cloned().unwrap_or(Value::Null),
                companion_values(&field, companions_of(&field, &types), record),
            ),
            None => (
                // A non-editable derived field takes no starting value (R26): it is derived.
                (!is_fixed(&field))
                    .then(|| {
                        start_value(props, &name)
                            .or_else(|| from_url.get(&name))
                            .or_else(|| field.get("default"))
                    })
                    .flatten()
                    .cloned()
                    .unwrap_or(Value::Null),
                // Every companion part starts empty, so each has its control (`field-<name>-<suffix>`).
                companion_values(&field, companions_of(&field, &types), &Value::Null),
            ),
        };
        let value = if str_of(&field, "type") == Some("DEFINED_VALUES") && value.is_object() {
            object([("values", value["values"].clone())])
        } else {
            value
        };
        values.insert(
            name,
            to_control_value(renderer, &value, &companions, env.time_zone),
        );
    }
    let typed = draft.map_or_else(Vec::new, |draft| {
        give_draft(controller, io, node, &draft, &schema, &mut values)
    });
    controller.set_local(io, node, "values", Value::Object(values));
    controller.set_local(io, node, "dirty", Value::from(typed.clone()));
    controller.set_local(io, node, "errors", Value::Null);
    controller.set_local(io, node, DEFINED_TYPED, Value::Null);
    controller.set_local(io, node, "derived", Value::Array(Vec::new()));
    controller.set_local(io, node, "deriveWaiting", Value::Null);
    // R19: a create derives every derived field the view gave no starting value (R26: a given one
    // is the user's). An edit derives only on a change.
    if record.is_none() {
        let given: Vec<String> = fields_of(&schema)
            .iter()
            .map(name_of)
            .filter(|name| {
                start_value(props, name).is_some()
                    || from_url.contains_key(*name)
                    || typed.iter().any(|each| each == name)
            })
            .map(str::to_owned)
            .collect();
        let every: Vec<String> = fields_of(&schema)
            .iter()
            .filter(|field| derive_of(field).is_some())
            .map(|field| name_of(field).to_owned())
            .filter(|name| !given.contains(name))
            .collect();
        derive(controller, io, env, node, props, &[], &every, &given);
    } else if !typed.is_empty() {
        derive(controller, io, env, node, props, &typed, &[], &typed);
    }
    refresh_applicability(controller, io, env, node, props);
    read_labels(controller, io, env, node, props, false);
    read_definitions(controller, io, env, node, props, &schema, &types);
}

/// The draft's changed fields the form still has, over `values`: their names. A record edited
/// since keeps the version the draft was typed on, so its save asks as any stale one does
/// (`409 STALE_WRITE`) and never overwrites the other change silently.
fn give_draft(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    draft: &Map<String, Value>,
    schema: &Value,
    values: &mut Map<String, Value>,
) -> Vec<String> {
    let mut typed = Vec::new();
    for name in draft["dirty"].as_array().into_iter().flatten() {
        let name = name.as_str().unwrap_or_default();
        let fixed = field_named(schema, name).is_none_or(is_fixed);
        if let (false, Some(value), Some(held)) =
            (fixed, draft["values"].get(name), values.get_mut(name))
        {
            held.clone_from(value);
            typed.push(name.to_owned());
        }
    }
    if let Some(etag) = draft.get("etag").filter(|_| !typed.is_empty()) {
        controller.set_local(io, node, "etag", etag.clone());
    }
    if let Some(key) = draft.get("idemKey") {
        controller.set_local(io, node, "idemKey", key.clone());
    }
    if let Some(lines) = draft.get("lines") {
        draft_grid::give_lines(controller, io, node, lines);
    }
    typed
}

fn defined_input(value: Option<&Value>) -> Map<String, Value> {
    value
        .and_then(Value::as_str)
        .and_then(|value| serde_json::from_str::<Value>(value).ok())
        .and_then(|mut value| value["values"].take().as_object().cloned())
        .unwrap_or_default()
}

fn defined_typed(controller: &Controller, form: &str, field: &str) -> defined_values::Typed {
    controller
        .local(form, DEFINED_TYPED)
        .and_then(|typed| typed.get(field)?.as_object().cloned())
        .unwrap_or_default()
}

fn read_definitions(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    schema: &Value,
    types: &FieldTypes,
) {
    let Some(collection) = collection_of(props) else {
        return;
    };
    let record = record_of(controller, node);
    let values = local_object(controller, node, "values");
    let mut definitions = local_object(controller, node, "definitions");
    for field in fields_of(schema) {
        let name = name_of(field);
        let config = &schema["schema"]["properties"][name]["x-kn-defined-values"];
        let Some(select) = config["select"].as_object() else {
            continue;
        };
        if !values.contains_key(name) {
            continue;
        }
        let pin = record
            .as_ref()
            .and_then(|row| field_value(row, name))
            .and_then(|v| str_of(v, "set"));
        let selection = |source: &str| {
            let source_field = field_named(schema, source)?;
            let current = values.get(source)?;
            let Converted::Ok { value, .. } = from_control_value(
                env,
                source_field,
                renderer_of(source_field, types),
                current,
                storage_of(source_field, types),
            ) else {
                return None;
            };
            match value {
                Value::String(text) if !text.is_empty() => Some(text),
                Value::Bool(_) | Value::Number(_) => Some(value.to_string()),
                _ => None,
            }
        };
        let unchanged = |source: &str| {
            let Some(field) = field_named(schema, source) else {
                return true;
            };
            let old = record
                .as_ref()
                .and_then(|record| field_value(record, source))
                .unwrap_or(&Value::Null);
            let old = to_control_value(renderer_of(field, types), old, &Map::new(), env.time_zone);
            values.get(source).is_none_or(|current| *current == old)
        };
        let as_of = str_of(config, "asOf");
        let keep_pin =
            select.values().filter_map(Value::as_str).all(unchanged) && as_of.is_none_or(unchanged);
        let (path, query) = if let Some(pin) = pin.filter(|_| keep_pin) {
            (
                format!("/api/field-definition-sets/{}", encode_component(pin)),
                vec![("include".to_owned(), "items".to_owned())],
            )
        } else {
            let mut query: Vec<_> = select
                .iter()
                .filter_map(|(key, source)| {
                    Some((
                        format!("select[{key}]"),
                        selection(source.as_str()?)?.to_owned(),
                    ))
                })
                .collect();
            if let Some(date) = as_of.and_then(selection) {
                query.push(("asOf".to_owned(), date.chars().take(10).collect()));
            }
            let org_node = record
                .as_ref()
                .and_then(|record| field_value(record, "orgNode"))
                .and_then(Value::as_str);
            if let Some(org_node) = org_node {
                query.push(("orgNode".to_owned(), org_node.to_owned()));
            }
            (
                format!(
                    "/api/{}/_defined-fields/{}",
                    encode_component(collection),
                    encode_component(name)
                ),
                query,
            )
        };
        let wanted = serde_json::json!([path, query]);
        if definitions
            .get(name)
            .is_some_and(|old| old["wanted"] == wanted)
        {
            continue;
        }
        let step = format!("{DEFINITION_STEP}{name}");
        controller.block_cancel(io, node, &step);
        let sent = controller.block_http(
            io,
            node,
            &step,
            Request::get(path, query, REQUEST_TIMEOUT_MS),
        );
        definitions.insert(
            name.to_owned(),
            object([
                ("wanted", wanted),
                ("reselect", Value::Bool(pin.is_some() && !keep_pin)),
                ("pending", Value::Bool(sent)),
                ("document", Value::Null),
            ]),
        );
    }
    controller.set_local(io, node, "definitions", Value::Object(definitions));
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
            let page = object([
                ("data", Value::Array(vec![document["data"].clone()])),
                (
                    "included",
                    document
                        .get("included")
                        .cloned()
                        .unwrap_or_else(|| Value::Array(Vec::new())),
                ),
            ]);
            controller.set_local(io, node, "record", document);
            controller.set_local(io, node, "recordStatus", Value::from("ready"));
            reset_values(controller, io, env, node, &props);
            if let Some((schema, _)) = schema_types(controller, &props) {
                // R14: a field with named choices takes its stored label from the served
                // `meta.label`, so its target is never read.
                let fields: Vec<Value> = visible_fields(&schema, env)
                    .into_iter()
                    .filter(|field| choices_of(controller, &props, name_of(field)).is_none())
                    .cloned()
                    .collect();
                read_reference_targets(controller, io, node, &fields, &page);
            }
            crate::models::signature::context_ready(controller, io, env, node);
        }
        _ if step.starts_with(DEFINITION_STEP) => {
            let field = &step[DEFINITION_STEP.len()..];
            let mut definitions = local_object(controller, node, "definitions");
            let Some(definition) = definitions.get_mut(field) else {
                return;
            };
            definition["pending"] = Value::Bool(false);
            if let Some(document) = reply.ok_body() {
                definition["document"] = document.clone();
                if definition["reselect"] == Value::Bool(true)
                    && let Some(items) = defined_values::items_of(document)
                {
                    let values = local_object(controller, node, "values");
                    let before = defined_input(values.get(field));
                    let cleaned = defined_values::applying(&items, &before);
                    if cleaned != before {
                        change(
                            controller,
                            io,
                            env,
                            node,
                            &props,
                            field,
                            Value::from(serde_json::json!({"values": cleaned}).to_string()),
                        );
                    }
                }
            }
            controller.set_local(io, node, "definitions", Value::Object(definitions));
        }
        SAVE_STEP => save_answered(controller, io, env, node, &props, reply),
        _ if step.starts_with(draft_grid::ROW_PREFIX) => {
            draft_grid::lookup_answered(controller, io, env, node, step, reply);
        }
        _ if step.starts_with(LABEL_STEP) => label_answered(controller, io, node, step, reply),
        _ if step.starts_with(SEARCH_STEP) => search_answered(controller, io, node, step, reply),
        _ if step.starts_with(CHOICES_STEP) => choices_answered(controller, io, node, step, reply),
        _ if step.starts_with(LOOKUP_STEP) => {
            lookup_answered(controller, io, env, node, &props, step, reply);
            read_labels(controller, io, env, node, &props, true);
        }
        _ => crate::models::record_list::refs_answered(controller, io, node, step, reply),
    }
}

/// A reference search's answer: its options, each the target record's display value.
pub(crate) fn search_answered(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    let mut search = controller
        .local(node, step)
        .cloned()
        .unwrap_or_else(|| object([]));
    match reply.ok_body() {
        Some(document) => {
            let target = str_of(&search, "target").map(str::to_owned);
            let schema = target.as_deref().and_then(|t| controller.schema_of(t));
            // Kn-dev spec p8/22: a by-key reference's option is the key, not the id.
            let key = str_of(&search, "key");
            let options: Vec<Value> = document["data"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|record| {
                    let (value, label) = match key {
                        None => (record["id"].clone(), display_value(record, schema)),
                        Some(key) => {
                            let value = field_value(record, key)?.as_str()?;
                            (Value::from(value), key_label(record, schema, value))
                        }
                    };
                    Some(object([("value", value), ("label", Value::from(label))]))
                })
                .collect();
            search["options"] = Value::Array(options);
            search["status"] = Value::from("ready");
        }
        None => search["status"] = Value::from("error"),
    }
    controller.set_local(io, node, step, search);
}

/// A field's named choices (kn-dev spec p9/13 R14): `fieldControls.<field>.choicesFrom`, a list
/// path egress admits, on a LOOKUP field; and `choicesLabel`, the attribute that names a choice
/// (default `name`).
pub(crate) struct Choices {
    path: String,
    label: String,
}

fn choices_of(controller: &Controller, props: &Map<String, Value>, field: &str) -> Option<Choices> {
    let control = props.get("fieldControls")?.get(field)?;
    let path = crate::egress::choices_path(control.get("choicesFrom")?.as_str()?)?;
    let (schema, _) = schema_types(controller, props)?;
    field_named(&schema, field)?.get("reference")?;
    let label = control
        .get("choicesLabel")
        .and_then(Value::as_str)
        .filter(|label| !label.is_empty())
        .unwrap_or("name");
    Some(Choices {
        path: path.to_owned(),
        label: label.to_owned(),
    })
}

/// R14: a search of a field with named choices. The list is read once per form
/// (`GET {choicesFrom}?page[size]=200`); every search, that one's included, filters it here.
fn choices_search(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    field: &str,
    text: &str,
    choices: &Choices,
) {
    let step = format!("{CHOICES_STEP}{field}");
    let search_step = format!("{SEARCH_STEP}{field}");
    let mut search = controller
        .local(node, &search_step)
        .cloned()
        .unwrap_or_else(|| object([]));
    search["text"] = Value::from(text);
    search["choices"] = Value::Bool(true);
    match controller.local(node, &step).cloned() {
        Some(list) if str_of(&list, "status") == Some("ready") => {
            controller.set_local(io, node, &search_step, filtered(&search, &list));
        }
        Some(list) if str_of(&list, "status") == Some("loading") => {
            search["status"] = Value::from("loading");
            controller.set_local(io, node, &search_step, search);
        }
        _ => {
            controller.set_local(
                io,
                node,
                &step,
                object([
                    ("status", Value::from("loading")),
                    ("label", Value::from(choices.label.as_str())),
                ]),
            );
            search["status"] = Value::from("loading");
            controller.set_local(io, node, &search_step, search);
            let query = vec![("page[size]".to_owned(), CHOICES_MAX.to_string())];
            if !controller.block_http(
                io,
                node,
                &step,
                Request::get(choices.path.clone(), query, REQUEST_TIMEOUT_MS),
            ) {
                controller.set_local(io, node, &step, Value::Null);
                controller.set_local(
                    io,
                    node,
                    &search_step,
                    object([("status", Value::from("error"))]),
                );
            }
        }
    }
}

/// The choices whose label holds the search's text (any case), as the search's options.
fn filtered(search: &Value, list: &Value) -> Value {
    let text = str_of(search, "text")
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let options: Vec<Value> = list["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|option| {
            text.is_empty()
                || str_of(option, "label").is_some_and(|label| label.to_lowercase().contains(&text))
        })
        .cloned()
        .collect();
    let mut search = search.clone();
    search["options"] = Value::Array(options);
    search["status"] = Value::from("ready");
    search["truncated"] = Value::Bool(list["truncated"] == Value::Bool(true));
    search
}

/// R14: the choices list's answer: each row's `choicesLabel` attribute (else its id), and whether
/// the list held more than one page.
fn choices_answered(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    let field = &step[CHOICES_STEP.len()..];
    let search_step = format!("{SEARCH_STEP}{field}");
    let mut list = controller
        .local(node, step)
        .cloned()
        .unwrap_or_else(|| object([]));
    let Some(document) = reply.ok_body() else {
        // Not kept: the next search reads the list again.
        controller.set_local(io, node, step, Value::Null);
        let mut search = controller
            .local(node, &search_step)
            .cloned()
            .unwrap_or_else(|| object([]));
        search["status"] = Value::from("error");
        controller.set_local(io, node, &search_step, search);
        return;
    };
    let label = str_of(&list, "label").unwrap_or("name").to_owned();
    let rows = document["data"].as_array().map_or(&[][..], Vec::as_slice);
    let options: Vec<Value> = rows
        .iter()
        .filter_map(|row| {
            let id = str_of(row, "id")?;
            let text = match &row["attributes"][label.as_str()] {
                Value::String(text) if !text.is_empty() => text.clone(),
                _ => id.to_owned(),
            };
            Some(object([
                ("value", Value::from(id)),
                ("label", Value::from(text)),
            ]))
        })
        .collect();
    let total = document["meta"]["page"]["total"].as_u64();
    let truncated = total.map_or_else(
        || rows.len() >= CHOICES_MAX && !document["links"]["next"].is_null(),
        |total| total > CHOICES_MAX as u64,
    );
    list["status"] = Value::from("ready");
    list["options"] = Value::Array(options);
    list["truncated"] = Value::Bool(truncated);
    controller.set_local(io, node, step, list.clone());
    let search = controller
        .local(node, &search_step)
        .cloned()
        .unwrap_or_else(|| object([]));
    controller.set_local(io, node, &search_step, filtered(&search, &list));
}

/// Whether `step` is a reference search's.
pub(crate) fn is_search_step(step: &str) -> bool {
    step.starts_with(SEARCH_STEP)
}

/// The searches that waited for their target's definition, as `(field, text, target)`.
pub(crate) fn waiting_searches(
    controller: &Controller,
    node: &str,
    fields: &[Value],
) -> Vec<(String, String, String)> {
    fields
        .iter()
        .filter_map(|field| {
            let step = format!("{SEARCH_STEP}{}", name_of(field));
            let search = controller.local(node, &step)?;
            (str_of(search, "status") == Some("loading") && !controller.block_busy(node, &step))
                .then(|| {
                    (
                        name_of(field).to_owned(),
                        str_of(search, "text").unwrap_or_default().to_owned(),
                        str_of(&field["reference"], "target")
                            .unwrap_or_default()
                            .to_owned(),
                    )
                })
        })
        .collect()
}

fn props_target(
    controller: &Controller,
    props: &Map<String, Value>,
    field: &str,
) -> Option<String> {
    let (schema, _) = schema_types(controller, props)?;
    field_named(&schema, field)
        .and_then(|field| str_of(&field["reference"], "target"))
        .map(str::to_owned)
}

// ---- checks ----

/// On an edit a blank write-only field keeps its stored value: it is neither checked nor sent.
pub(crate) fn keeps_blank(update: bool, field: &Value, value: &Value) -> bool {
    update
        && field["writeOnly"] == Value::Bool(true)
        && match value {
            Value::Null => true,
            Value::String(text) => text.is_empty(),
            _ => false,
        }
}

pub(crate) fn check(
    env: &Env<'_>,
    field: &Value,
    types: &FieldTypes,
    value: &Value,
    update: bool,
) -> Option<String> {
    if keeps_blank(update, field, value) {
        return None;
    }
    match from_control_value(
        env,
        field,
        renderer_of(field, types),
        value,
        storage_of(field, types),
    ) {
        Converted::Ok { .. } => None,
        Converted::Failed(text) => Some(text),
    }
}

/// A view's override of one field: its label, `help` and `required` (`kn.record-control`).
fn shown(field: &Value, props: &Map<String, Value>) -> Value {
    let mut shown = field.clone();
    if let Some(label) = props.get("label").and_then(Value::as_str) {
        shown["displayName"] = Value::from(label);
    }
    let help = props.get("help").or_else(|| props.get("description"));
    if let Some(help) = help.and_then(Value::as_str) {
        shown["description"] = Value::from(help);
    }
    if props.get("required") == Some(&Value::Bool(true)) {
        shown["required"] = Value::Bool(true);
    }
    shown
}

/// Each editable field as a control checks it: the field with the overrides of the
/// `kn.record-control` that shows it, if any.
fn checked_fields(controller: &Controller, node: &str, fields: &[Value]) -> Vec<Value> {
    let overrides: Vec<Map<String, Value>> = controller
        .block_nodes()
        .iter()
        .filter(|block| {
            controller
                .node(block)
                .and_then(|definition| str_of(definition, "type"))
                .is_some_and(|key| FIELD_CONTROLS.contains(&key))
                && controller.ancestor(block, &[KEY]).as_deref() == Some(node)
        })
        .filter_map(|block| controller.block_props(block).cloned())
        .collect();
    fields
        .iter()
        .map(|field| {
            overrides
                .iter()
                .find(|props| props.get("field").and_then(Value::as_str) == Some(name_of(field)))
                .map_or_else(|| field.clone(), |props| shown(field, props))
        })
        .collect()
}

/// The formula type of a field (`formulaType`).
pub(crate) fn formula_type(field: &Value, types: &FieldTypes) -> ValueType {
    if let Some(declared) = field
        .get("returnType")
        .filter(|value| !value.is_null())
        .and_then(|value| serde_json::from_value::<ValueType>(value.clone()).ok())
    {
        return declared;
    }
    match storage_of(field, types) {
        Some("integer" | "float" | "decimal") => ValueType::Number,
        Some("boolean") => ValueType::Boolean,
        Some("date") => ValueType::Date,
        Some("datetime") => ValueType::Datetime,
        // Kn-dev spec p10/03 R16: a money field reads as a money value.
        Some("money") => ValueType::Money,
        Some("json" | "bytes" | "vector") => ValueType::Json,
        _ => ValueType::Text,
    }
}

/// The schema's fields as `core-formula` types them, every one nullable.
pub(crate) fn formula_schema(schema: &Value, types: &FieldTypes) -> FieldSchema {
    fields_of(schema)
        .iter()
        .map(|field| {
            (
                name_of(field).to_owned(),
                FieldType {
                    value_type: formula_type(field, types),
                    nullable: true,
                },
            )
        })
        .collect()
}

/// A client rule that failed (`RuleFailure`).
pub(crate) struct RuleFailure {
    pub(crate) rule: String,
    pub(crate) message: String,
    pub(crate) field: Option<String>,
    pub(crate) error: bool,
}

/// `failedClientRules`: the definition's rules that fail for `values`, in the schema's
/// `formulaTimeZone`. A compile or evaluation error skips the rule (the server decides).
pub(crate) fn failed_rules(
    env: &Env<'_>,
    schema: &Value,
    types: &FieldTypes,
    values: &Map<String, Value>,
    create: bool,
) -> Vec<RuleFailure> {
    let applying: Vec<&Value> = schema["validationRules"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|rule| match str_of(rule, "evaluateOn") {
            Some("CREATE_AND_UPDATE") => true,
            Some("CREATE") => create,
            Some("UPDATE") => !create,
            _ => false,
        })
        .collect();
    let Some(zone) = str_of(schema, "formulaTimeZone") else {
        return Vec::new();
    };
    if applying.is_empty() {
        return Vec::new();
    }
    let Ok(environment) = Environment::new(env.now, zone) else {
        return Vec::new();
    };
    let field_schema = formula_schema(schema, types);
    let engine = Engine::default();
    let mut failures = Vec::new();
    for rule in applying {
        let expression = str_of(rule, "errorConditionFormula").unwrap_or_default();
        let Ok(compiled) = engine.compile(expression, Some(&field_schema), Limits::default())
        else {
            continue;
        };
        let Ok(result) = engine.evaluate(&compiled, values, &environment, Limits::default()) else {
            continue;
        };
        if result == Value::Bool(true) {
            failures.push(RuleFailure {
                rule: str_of(rule, "name").unwrap_or_default().to_owned(),
                message: str_of(rule, "errorMessage").unwrap_or_default().to_owned(),
                field: str_of(rule, "errorField").map(str::to_owned),
                error: str_of(rule, "severity") != Some("WARNING"),
            });
        }
    }
    failures
}

/// The record stage 8a will see: the loaded record (or the defaults) merged with the form.
pub(crate) fn rule_values(
    env: &Env<'_>,
    schema: &Value,
    types: &FieldTypes,
    record: Option<&Value>,
    fields: &[Value],
    values: &Map<String, Value>,
) -> Map<String, Value> {
    let mut merged = Map::new();
    for field in fields_of(schema) {
        let name = name_of(field);
        let value = match record {
            Some(record) => field_value(record, name).cloned(),
            None => field.get("default").cloned(),
        };
        merged.insert(name.to_owned(), value.unwrap_or(Value::Null));
    }
    for field in fields {
        let control = values.get(name_of(field)).unwrap_or(&Value::Null);
        if let Converted::Ok { value, .. } = from_control_value(
            env,
            field,
            renderer_of(field, types),
            control,
            storage_of(field, types),
        ) {
            merged.insert(name_of(field).to_owned(), value);
        }
    }
    merged
}

/// The record a form's rules see now: [`rule_values`] over its live values (kn-dev spec p8/13
/// R17, p8/24 R8). `None` until the record to edit (or a create's starting values) is there.
pub(crate) fn live_values(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    schema: &Value,
    types: &FieldTypes,
) -> Option<Map<String, Value>> {
    let ready = controller
        .local(node, "recordStatus")
        .and_then(Value::as_str)
        == Some("ready");
    if !ready {
        return None;
    }
    let record = record_of(controller, node);
    let editable = editable_fields(controller, env, node, schema, props);
    let values = local_object(controller, node, "values");
    Some(rule_values(
        env,
        schema,
        types,
        record.as_ref(),
        &editable,
        &values,
    ))
}

/// The fields whose every control sits under a `visibleWhen` that does not hold (kn-dev spec
/// p8/24 R18): the form keeps and sends their values, checks none of them and lists their errors
/// in the summary.
fn hidden_fields(controller: &Controller, env: &Env<'_>, node: &str) -> Vec<String> {
    fn walk(
        controller: &Controller,
        env: &Env<'_>,
        node: &Value,
        hidden: bool,
        found: &mut BTreeMap<String, bool>,
    ) {
        let hidden = hidden
            || node.get(record_when::MEMBER).is_some()
                && !matches!(
                    controller.visibility(node, env),
                    Resolved::Value(Value::Bool(true))
                );
        let kind = str_of(node, "type");
        if (kind == Some(CONTROL_KEY) || kind.is_some_and(|kind| FIELD_CONTROLS.contains(&kind)))
            && let Some(field) = node["props"]["field"].as_str()
        {
            *found.entry(field.to_owned()).or_insert(true) &= hidden;
        }
        for slot in node["slots"].as_object().into_iter().flat_map(Map::values) {
            for child in slot.as_array().into_iter().flatten() {
                walk(controller, env, child, hidden, found);
            }
        }
    }
    let mut found = BTreeMap::new();
    if let Some(form) = controller.node(node) {
        // The form's own condition hides the form, not its fields.
        for slot in form["slots"].as_object().into_iter().flat_map(Map::values) {
            for child in slot.as_array().into_iter().flatten() {
                walk(controller, env, child, false, &mut found);
            }
        }
    }
    found
        .into_iter()
        .filter_map(|(field, hidden)| hidden.then_some(field))
        .collect()
}

// ---- applicability (kn-dev spec p8/13 R17–R20) ----

/// A field's condition: its `applicableWhen`, when it has one.
fn condition_of(field: &Value) -> Option<&str> {
    field
        .get("applicableWhen")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|condition| !condition.is_empty())
}

/// Whether one of the schema's fields has a condition.
pub(crate) fn has_conditions(schema: &Value) -> bool {
    fields_of(schema)
        .iter()
        .any(|field| condition_of(field).is_some())
}

/// Blank as a condition's "must be empty" reads it: null, an empty text or an empty list.
pub(crate) fn is_blank(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.is_empty(),
        Some(Value::Array(items)) => items.is_empty(),
        _ => false,
    }
}

/// The fields of `schema` that do not apply to `values` (a record as stage 8a′ sees it), in
/// field order (R17): a condition whose result is false or blank. A condition that does not
/// compile, does not type as BOOLEAN or fails to evaluate here applies: the server decides. A
/// field that does not apply is blank on the record the server checks (the form clears it), so
/// a chained condition is evaluated again with those fields null until nothing changes.
pub(crate) fn not_applying(
    env: &Env<'_>,
    schema: &Value,
    types: &FieldTypes,
    values: &Map<String, Value>,
) -> Vec<String> {
    let conditional: Vec<(&str, &str)> = fields_of(schema)
        .iter()
        .filter_map(|field| condition_of(field).map(|condition| (name_of(field), condition)))
        .collect();
    if conditional.is_empty() {
        return Vec::new();
    }
    let zone = str_of(schema, "formulaTimeZone").unwrap_or("UTC");
    let Ok(environment) = Environment::new(env.now, zone) else {
        return Vec::new();
    };
    let field_schema = formula_schema(schema, types);
    let engine = Engine::default();
    let compiled: Vec<(&str, CompiledFormula)> = conditional
        .into_iter()
        .filter_map(|(name, condition)| {
            engine
                .compile(condition, Some(&field_schema), Limits::default())
                .ok()
                .filter(|compiled| compiled.inferred_type() == ValueType::Boolean)
                .map(|compiled| (name, compiled))
        })
        .collect();
    let mut off: Vec<String> = Vec::new();
    // Each pass can only follow a chain one step further; a cycle is refused at save (R3).
    for _ in 0..=compiled.len() {
        let mut record = values.clone();
        for name in &off {
            record.insert(name.clone(), Value::Null);
        }
        let next: Vec<String> = compiled
            .iter()
            .filter(|(_, compiled)| {
                matches!(
                    engine.evaluate(compiled, &record, &environment, Limits::default()),
                    Ok(ref result) if *result == Value::Bool(false) || is_blank(Some(result))
                )
            })
            .map(|(name, _)| (*name).to_owned())
            .collect();
        if next == off {
            break;
        }
        off = next;
    }
    off
}

/// The fields of `record` that do not apply and are blank: a record page does not show them
/// (R20). A field that does not apply but still holds a stored value shows as stored.
pub(crate) fn blank_not_applying(
    env: &Env<'_>,
    schema: &Value,
    types: &FieldTypes,
    record: &Value,
) -> Vec<String> {
    // Drawn on every projection: only a blank field with a condition can be left out.
    let candidate = fields_of(schema).iter().any(|field| {
        condition_of(field).is_some() && is_blank(field_value(record, name_of(field)))
    });
    if !candidate {
        return Vec::new();
    }
    let values = rule_values(env, schema, types, Some(record), &[], &Map::new());
    not_applying(env, schema, types, &values)
        .into_iter()
        .filter(|name| is_blank(field_value(record, name)))
        .collect()
}

/// The form's fields that do not apply now (`notApplicable`).
pub(crate) fn off_fields(controller: &Controller, node: &str) -> Vec<String> {
    local_strings(controller, node, "notApplicable")
}

/// Evaluates the conditions again over the form's live values (R17): `notApplicable`, and on an
/// edit `clears` (R19), the editable fields that stopped applying while the stored record holds
/// a value for them. A write-only field's value is never read, so it counts as held while its
/// condition held on the stored record.
fn refresh_applicability(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    let Some((schema, types)) = schema_types(controller, props) else {
        return;
    };
    if !has_conditions(&schema) {
        return;
    }
    let record = record_of(controller, node);
    let editable = editable_fields(controller, env, node, &schema, props);
    let values = local_object(controller, node, "values");
    let live = rule_values(env, &schema, &types, record.as_ref(), &editable, &values);
    let off = not_applying(env, &schema, &types, &live);
    let clears: Vec<Value> = match &record {
        Some(record) if !creating(controller, node, props) => {
            let stored = rule_values(env, &schema, &types, Some(record), &[], &Map::new());
            let stored_off = not_applying(env, &schema, &types, &stored);
            editable
                .iter()
                .map(name_of)
                .filter(|name| off.iter().any(|each| each == name))
                .filter(|name| {
                    let write_only = field_named(&schema, name)
                        .is_some_and(|field| field["writeOnly"] == Value::Bool(true));
                    if write_only {
                        !stored_off.iter().any(|each| each == name)
                    } else {
                        !is_blank(field_value(record, name))
                    }
                })
                .map(Value::from)
                .collect()
        }
        _ => Vec::new(),
    };
    controller.set_local(
        io,
        node,
        "notApplicable",
        Value::Array(off.into_iter().map(Value::from).collect()),
    );
    controller.set_local(io, node, "clears", Value::Array(clears));
}

/// `fields` without those that do not apply.
pub(crate) fn applying(fields: &[Value], off: &[String]) -> Vec<Value> {
    fields
        .iter()
        .filter(|field| !off.iter().any(|name| name == name_of(field)))
        .cloned()
        .collect()
}

/// The record stage 8a sees for the form: the fields that do not apply are blank (R19).
fn checked_values(
    env: &Env<'_>,
    schema: &Value,
    types: &FieldTypes,
    record: Option<&Value>,
    fields: &[Value],
    values: &Map<String, Value>,
    off: &[String],
) -> Map<String, Value> {
    let mut merged = rule_values(env, schema, types, record, fields, values);
    for name in off {
        merged.insert(name.clone(), Value::Null);
    }
    merged
}

// ---- derived values (kn-dev spec p8/16 R19, R20) ----

/// A field's served `derive`, when it has one (R18: a caller who cannot read a source gets only
/// `editable`).
fn derive_of(field: &Value) -> Option<&Map<String, Value>> {
    field.get("derive").and_then(Value::as_object)
}

/// A non-editable derived field (`editable` false or absent, R10): the server's alone.
pub(crate) fn is_fixed(field: &Value) -> bool {
    derive_of(field).is_some_and(|derive| derive.get("editable") != Some(&Value::Bool(true)))
}

/// One lookup of a derivation: its input `name`, the `reference` field it reads through and the
/// target's `field`.
struct LookupRef {
    name: String,
    reference: String,
    field: String,
}

fn lookups_of(field: &Value) -> Vec<LookupRef> {
    derive_of(field)
        .and_then(|derive| derive.get("lookups"))
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(name, lookup)| {
            Some(LookupRef {
                name: name.clone(),
                reference: str_of(lookup, "reference")?.to_owned(),
                field: str_of(lookup, "field")?.to_owned(),
            })
        })
        .collect()
}

/// The collection a reference field of `schema` points to.
fn reference_target(schema: &Value, reference: &str) -> Option<String> {
    let field = field_named(schema, reference)?;
    str_of(&field["reference"], "target")
        .or_else(|| str_of(field, "referenceTarget"))
        .filter(|target| !target.is_empty())
        .map(str::to_owned)
}

/// The collections the schema's lookups read (R19), whose definitions type them.
pub(crate) fn lookup_targets(schema: &Value) -> BTreeSet<String> {
    fields_of(schema)
        .iter()
        .filter(|field| derive_of(field).is_some_and(|derive| derive.contains_key("expression")))
        .flat_map(lookups_of)
        .filter_map(|lookup| reference_target(schema, &lookup.reference))
        .collect()
}

/// One derivation the client can preview.
struct Derivation {
    field: String,
    compiled: CompiledFormula,
    /// What it reads: the fields of its expression and its lookups' references.
    sources: Vec<String>,
    lookups: Vec<LookupRef>,
}

/// The schema's derivations that compile here (R19): each expression over the schema plus its
/// lookups, typed as their target fields. One without an expression (R18), with a lookup whose
/// target is unknown, that does not compile, or that reads a formula field (the definition
/// serves no formula's expression, so the client cannot follow it) is the server's alone.
fn derivations(controller: &Controller, schema: &Value, types: &FieldTypes) -> Vec<Derivation> {
    let base = formula_schema(schema, types);
    let engine = Engine::default();
    let mut out = Vec::new();
    for field in fields_of(schema) {
        let Some(expression) = derive_of(field)
            .and_then(|derive| derive.get("expression"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|expression| !expression.is_empty())
        else {
            continue;
        };
        let lookups = lookups_of(field);
        let mut typed = base.clone();
        let mut known = true;
        for lookup in &lookups {
            let target = reference_target(schema, &lookup.reference)
                .and_then(|target| controller.schema_of(&target))
                .and_then(|target| field_named(target, &lookup.field));
            match target {
                Some(target) => {
                    typed.insert(
                        lookup.name.clone(),
                        FieldType {
                            value_type: formula_type(target, types),
                            nullable: true,
                        },
                    );
                }
                None => known = false,
            }
        }
        if !known {
            continue;
        }
        let Ok(compiled) = engine.compile(expression, Some(&typed), Limits::default()) else {
            continue;
        };
        let reads_formula = compiled.field_refs().iter().any(|name| {
            field_named(schema, name).is_some_and(|read| read["computed"] == Value::Bool(true))
        });
        if reads_formula {
            continue;
        }
        let mut sources: Vec<String> = compiled
            .field_refs()
            .iter()
            .filter(|name| !lookups.iter().any(|lookup| &lookup.name == *name))
            .cloned()
            .collect();
        for lookup in &lookups {
            if !sources.contains(&lookup.reference) {
                sources.push(lookup.reference.clone());
            }
        }
        out.push(Derivation {
            field: name_of(field).to_owned(),
            compiled,
            sources,
            lookups,
        });
    }
    out
}

/// The derivations to run, in dependency order: those `changed` is a source of and those named
/// in `include`, then every one an earlier one is a source of (R8's "supplies"), never one in
/// `skip`.
fn affected<'a>(
    all: &'a [Derivation],
    changed: &[String],
    include: &[String],
    skip: &[String],
) -> Vec<&'a Derivation> {
    let mut hit: BTreeSet<&str> = changed.iter().map(String::as_str).collect();
    let mut chosen: Vec<&Derivation> = Vec::new();
    loop {
        let next: Vec<&Derivation> = all
            .iter()
            .filter(|each| !chosen.iter().any(|done| done.field == each.field))
            .filter(|each| !skip.contains(&each.field))
            .filter(|each| {
                include.contains(&each.field)
                    || each
                        .sources
                        .iter()
                        .any(|source| hit.contains(source.as_str()))
            })
            .collect();
        if next.is_empty() {
            break;
        }
        for each in next {
            hit.insert(each.field.as_str());
            chosen.push(each);
        }
    }
    // A derivation runs after every chosen one it reads; a cycle is refused at save (R4).
    let mut ordered: Vec<&Derivation> = Vec::new();
    while ordered.len() < chosen.len() {
        let ready = chosen.iter().find(|each| {
            !ordered.iter().any(|done| done.field == each.field)
                && !chosen.iter().any(|other| {
                    other.field != each.field
                        && each.sources.contains(&other.field)
                        && !ordered.iter().any(|done| done.field == other.field)
                })
        });
        match ready {
            Some(each) => ordered.push(each),
            None => {
                for each in &chosen {
                    if !ordered.iter().any(|done| done.field == each.field) {
                        ordered.push(each);
                    }
                }
            }
        }
    }
    ordered
}

/// A lookup's target values for the reference's current id.
enum Lookup {
    Ready(Map<String, Value>),
    Waiting,
    Failed,
}

/// The target values a reference's lookups read for `id`: kept, or read now with one
/// `GET /api/{target}/{id}?fields[{target}]=…` (R19). A request of the same reference still out
/// is cancelled, so the latest answer wins. A blank reference reads nothing: its lookups are null.
#[allow(clippy::too_many_arguments)]
fn lookup(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    prefix: &str,
    schema: &Value,
    all: &[Derivation],
    reference: &str,
    id: Option<&str>,
) -> Lookup {
    let kept_as = format!("{prefix}lookups");
    let mut lookups = local_object(controller, node, &kept_as);
    let wanted = id.map_or(Value::Null, Value::from);
    if let Some(kept) = lookups.get(reference).filter(|kept| kept["id"] == wanted) {
        return match str_of(kept, "status") {
            Some("ready") => Lookup::Ready(kept["values"].as_object().cloned().unwrap_or_default()),
            Some("loading") => Lookup::Waiting,
            _ => Lookup::Failed,
        };
    }
    let step = format!("{prefix}{LOOKUP_STEP}{reference}");
    let Some(id) = id else {
        controller.block_cancel(io, node, &step);
        lookups.insert(
            reference.to_owned(),
            object([
                ("id", Value::Null),
                ("status", Value::from("ready")),
                ("values", object([])),
            ]),
        );
        controller.set_local(io, node, &kept_as, Value::Object(lookups));
        return Lookup::Ready(Map::new());
    };
    let Some(target) = reference_target(schema, reference) else {
        return Lookup::Failed;
    };
    let fields: BTreeSet<&str> = all
        .iter()
        .flat_map(|each| each.lookups.iter())
        .filter(|each| each.reference == reference)
        .map(|each| each.field.as_str())
        .collect();
    let path = format!(
        "/api/{}/{}",
        encode_component(&target),
        encode_component(id)
    );
    let query = vec![(
        format!("fields[{target}]"),
        fields.into_iter().collect::<Vec<_>>().join(","),
    )];
    let sent = controller.block_http(
        io,
        node,
        &step,
        Request::get(path, query, REQUEST_TIMEOUT_MS),
    );
    lookups.insert(
        reference.to_owned(),
        object([
            ("id", Value::from(id)),
            (
                "status",
                Value::from(if sent { "loading" } else { "error" }),
            ),
            ("values", object([])),
        ]),
    );
    controller.set_local(io, node, &kept_as, Value::Object(lookups));
    if sent {
        Lookup::Waiting
    } else {
        Lookup::Failed
    }
}

/// A lookup's answer kept under `prefix`: the target's values the schema's derivations read.
/// `false` when no lookup of that reference is kept.
pub(crate) fn keep_lookup(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    prefix: &str,
    schema: &Value,
    reference: &str,
    reply: &Reply,
) -> bool {
    let kept_as = format!("{prefix}lookups");
    let mut lookups = local_object(controller, node, &kept_as);
    let Some(kept) = lookups.get_mut(reference) else {
        return false;
    };
    match reply.ok_body() {
        Some(document) if document["data"].is_object() => {
            let mut values = Map::new();
            for each in fields_of(schema).iter().flat_map(lookups_of) {
                if each.reference == reference {
                    values.insert(
                        each.field.clone(),
                        field_value(&document["data"], &each.field)
                            .cloned()
                            .unwrap_or(Value::Null),
                    );
                }
            }
            kept["status"] = Value::from("ready");
            kept["values"] = Value::Object(values);
        }
        _ => kept["status"] = Value::from("error"),
    }
    controller.set_local(io, node, &kept_as, Value::Object(lookups));
    true
}

/// A lookup's answer: the target's values, then the derivations that waited on it (R19). A
/// failed read leaves their values as they are.
fn lookup_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    step: &str,
    reply: &Reply,
) {
    let reference = step.trim_start_matches(LOOKUP_STEP);
    let Some((schema, _)) = schema_types(controller, props) else {
        return;
    };
    if !keep_lookup(controller, io, node, "", &schema, reference, reply) {
        return;
    }
    let waiting = local_strings(controller, node, "deriveWaiting");
    derive(controller, io, env, node, props, &[], &waiting, &[]);
    refresh_applicability(controller, io, env, node, props);
}

/// Derives, over the form's live values, each derived field `changed` is a source of and each
/// in `include`, in dependency order (R19). Each result becomes the field's control value and
/// the field joins `derived`; one that waits on a lookup joins `deriveWaiting`. One that does not
/// evaluate, or whose lookup failed, keeps its value: the server decides.
#[allow(clippy::too_many_arguments)]
fn derive(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    changed: &[String],
    include: &[String],
    skip: &[String],
) {
    let Some((schema, types)) = schema_types(controller, props) else {
        return;
    };
    if !has_derivations(&schema) {
        return;
    }
    let record = record_of(controller, node);
    let fields = form_fields(controller, env, node, &schema, props);
    derive_in(
        controller,
        io,
        env,
        node,
        "",
        &schema,
        &types,
        record.as_ref(),
        &fields,
        changed,
        include,
        skip,
    );
}

pub(crate) fn has_derivations(schema: &Value) -> bool {
    fields_of(schema)
        .iter()
        .any(|field| derive_of(field).is_some())
}

/// [`derive`] over the values kept on `node` under `prefix` (a form's own, or a draft line's,
/// kn-dev spec p8/32 R8): `values`, `derived`, `deriveWaiting` and `lookups`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn derive_in(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    prefix: &str,
    schema: &Value,
    types: &FieldTypes,
    record: Option<&Value>,
    fields: &[Value],
    changed: &[String],
    include: &[String],
    skip: &[String],
) {
    let all = derivations(controller, schema, types);
    let chosen = affected(&all, changed, include, skip);
    if chosen.is_empty() {
        return;
    }
    let zone = str_of(schema, "formulaTimeZone").unwrap_or("UTC");
    let Ok(environment) = Environment::new(env.now, zone) else {
        return;
    };
    let [values_as, derived_as, waiting_as] =
        ["values", "derived", "deriveWaiting"].map(|name| format!("{prefix}{name}"));
    let mut values = local_object(controller, node, &values_as);
    let mut live = rule_values(env, schema, types, record, fields, &values);
    let mut derived = local_strings(controller, node, &derived_as);
    let mut waiting = local_strings(controller, node, &waiting_as);
    let engine = Engine::default();
    for each in chosen {
        waiting.retain(|name| name != &each.field);
        let mut inputs = live.clone();
        let mut ready = true;
        let mut failed = false;
        let references: BTreeSet<&str> =
            each.lookups.iter().map(|l| l.reference.as_str()).collect();
        for reference in references {
            let id = live
                .get(reference)
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_owned);
            match lookup(
                controller,
                io,
                node,
                prefix,
                schema,
                &all,
                reference,
                id.as_deref(),
            ) {
                Lookup::Ready(found) => {
                    for input in each.lookups.iter().filter(|l| l.reference == reference) {
                        inputs.insert(
                            input.name.clone(),
                            found.get(&input.field).cloned().unwrap_or(Value::Null),
                        );
                    }
                }
                Lookup::Waiting => ready = false,
                Lookup::Failed => failed = true,
            }
        }
        if failed {
            continue;
        }
        // One that reads a derivation still waiting waits too, so it never runs on a stale value.
        if !ready || each.sources.iter().any(|source| waiting.contains(source)) {
            waiting.push(each.field.clone());
            continue;
        }
        let Ok(result) = engine.evaluate(&each.compiled, &inputs, &environment, Limits::default())
        else {
            continue;
        };
        let Some(field) = fields.iter().find(|field| name_of(field) == each.field) else {
            // A field the form does not hold (hidden): the server derives it.
            continue;
        };
        let control = to_control_value(
            renderer_of(field, types),
            &result,
            &Map::new(),
            env.time_zone,
        );
        let control = match (values.get(&each.field), control) {
            // A money control's parts other than the derived ones stay as they were.
            (Some(Value::Object(kept)), Value::Object(parts)) => {
                let mut merged = kept.clone();
                merged.extend(parts);
                Value::Object(merged)
            }
            (_, control) => control,
        };
        values.insert(each.field.clone(), control);
        live.insert(each.field.clone(), result);
        if !derived.contains(&each.field) {
            derived.push(each.field.clone());
        }
    }
    controller.set_local(io, node, &values_as, Value::Object(values));
    controller.set_local(io, node, &derived_as, Value::from(derived));
    controller.set_local(
        io,
        node,
        &waiting_as,
        if waiting.is_empty() {
            Value::Null
        } else {
            Value::from(waiting)
        },
    );
}

/// The attributes of a field and its companions (`<field>_<suffix>`).
pub(crate) fn without_field(
    attributes: &mut Map<String, Value>,
    field: &Value,
    types: &FieldTypes,
) {
    attributes.remove(name_of(field));
    for suffix in companions_of(field, types) {
        attributes.remove(&crate::fields::companion_attribute(field, suffix));
    }
}

/// The write of the form (`writeOf`): create sends every non-null value and companion; an edit
/// the changed fields only, but a blank write-only field.
pub(crate) fn write_of(
    env: &Env<'_>,
    types: &FieldTypes,
    fields: &[Value],
    values: &Map<String, Value>,
    dirty: &[String],
    update: bool,
) -> Map<String, Value> {
    let mut attributes = Map::new();
    for field in fields {
        let name = name_of(field);
        let control = values.get(name).unwrap_or(&Value::Null);
        let Converted::Ok { value, companions } = from_control_value(
            env,
            field,
            renderer_of(field, types),
            control,
            storage_of(field, types),
        ) else {
            continue;
        };
        if !update {
            if !value.is_null() {
                attributes.insert(name.to_owned(), value);
            }
            for (companion, value) in companions {
                if !value.is_null() {
                    attributes.insert(companion, value);
                }
            }
        } else if dirty.iter().any(|each| each == name) && !keeps_blank(update, field, control) {
            attributes.insert(name.to_owned(), value);
            attributes.extend(companions);
        }
    }
    attributes
}

pub(crate) fn toast(io: &mut Io, severity: &str, text: String) {
    io.push(object([
        ("kind", Value::from("toast")),
        ("severity", Value::from(severity)),
        ("text", Value::from(text)),
    ]));
}

/// Focuses `field`'s control in the form `node`. A collapsed section around the control opens
/// first: hidden, it could take no focus, and its error would not show (kn-dev spec p2/34 R5a).
pub(crate) fn focus(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    field: &str,
) {
    if let Some(control) = controller
        .node(node)
        .and_then(|form| control_node(form, field))
        .map(str::to_owned)
    {
        record_page::open_sections(controller, io, env, &control);
    }
    io.push(object([
        ("kind", Value::from("focus")),
        ("node", Value::from(node)),
        ("field", Value::from(field)),
    ]));
}

/// The id of the control of `field` under `form`, in slot order.
fn control_node<'a>(form: &'a Value, field: &str) -> Option<&'a str> {
    form["slots"]
        .as_object()?
        .values()
        .filter_map(Value::as_array)
        .flatten()
        .find_map(|child| {
            let control = str_of(child, "type").is_some_and(|key| FIELD_CONTROLS.contains(&key))
                && str_of(&child["props"], "field") == Some(field);
            if control {
                str_of(child, "id")
            } else {
                control_node(child, field)
            }
        })
}

pub(crate) fn error_entry(kind: &str, message: String) -> Value {
    object([
        ("type", Value::from(kind)),
        ("message", Value::from(message)),
    ])
}

/// The first field in form order with an error gets focus (R19).
pub(crate) fn focus_first_invalid(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    fields: &[Value],
) {
    let errors = local_object(controller, node, "errors");
    let order: Vec<String> = fields
        .iter()
        .map(|field| name_of(field).to_owned())
        .collect();
    if let Some(name) = first_invalid_field(&order, |name| errors.contains_key(name)) {
        focus(controller, io, env, node, name);
    }
}

fn resume_run(controller: &mut Controller, io: &mut Io, node: &str, outcome: StepOutcome) {
    if let Some(run) = controller.local(node, "run").and_then(Value::as_u64) {
        controller.set_local(io, node, "run", Value::Null);
        io.jobs.push_back(Job::Resume {
            controller: controller.id,
            run,
            outcome,
        });
    }
}

/// Whether the form's save is out.
pub(crate) fn saving(controller: &Controller, node: &str) -> bool {
    controller.block_busy(node, SAVE_STEP)
}

/// The form's submit (`onSubmit`): `Some` when it ended at once, `None` while the save is out (a
/// `submitForm` run waits for it: `Done` once saved, `Stop` otherwise).
pub(crate) fn submit(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    run: Option<u64>,
) -> Option<StepOutcome> {
    let props = controller.block_props(node).cloned().unwrap_or_default();
    // R25: a preview's save is inert, so it raises no `saved`.
    if controller.preview() {
        controller.inert(io, "submitForm");
        return Some(StepOutcome::Done);
    }
    let Some((schema, types)) = schema_types(controller, &props) else {
        return Some(StepOutcome::Stop);
    };
    let ready = controller
        .local(node, "recordStatus")
        .and_then(Value::as_str)
        == Some("ready");
    if !ready || controller.block_busy(node, SAVE_STEP) || schema["readOnly"] == Value::Bool(true) {
        return Some(StepOutcome::Stop);
    }
    let update = !creating(controller, node, &props);
    refresh_applicability(controller, io, env, node, &props);
    let off = off_fields(controller, node);
    let all = checked_fields(
        controller,
        node,
        &editable_fields(controller, env, node, &schema, &props),
    );
    // R19: a field that does not apply is neither checked nor sent, but cleared on an edit.
    let fields = applying(&all, &off);
    let values = local_object(controller, node, "values");
    let submits = controller
        .local(node, "submits")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    controller.set_local(io, node, "submits", Value::from(submits + 1));
    controller.set_local(io, node, "summary", Value::Null);
    controller.set_local(io, node, "failure", Value::Null);
    // Kn-dev spec p8/32 R5, R10: every line is checked with the parent, before any request.
    if !update && let Some(text) = draft_grid::blocked(controller, env, node) {
        controller.set_local(io, node, "summary", Value::Array(vec![Value::from(text)]));
        return Some(StepOutcome::Stop);
    }
    let lines = if update {
        draft_grid::Checked::default()
    } else {
        draft_grid::check(controller, io, env, node)
    };
    if lines.waiting {
        return Some(StepOutcome::Stop);
    }
    // Kn-dev spec p8/24 R18: a hidden control's value is sent, not checked.
    let hidden = hidden_fields(controller, env, node);
    let drawn = applying(&fields, &hidden);
    let mut errors = Map::new();
    for field in &drawn {
        let value = values.get(name_of(field)).unwrap_or(&Value::Null);
        if let Some(text) = check(env, field, &types, value, update) {
            errors.insert(name_of(field).to_owned(), error_entry("client", text));
        }
    }
    let definitions = local_object(controller, node, "definitions");
    let mut waiting = false;
    for field in &drawn {
        let name = name_of(field);
        let Some(definition) = definitions.get(name) else {
            continue;
        };
        waiting |= definition["pending"] == Value::Bool(true);
        if let Some(items) = defined_values::items_of(&definition["document"])
            && let Some((key, substitutions)) = defined_values::check(
                &items,
                &defined_input(values.get(name)),
                &defined_typed(controller, node, name),
            )
            .values()
            .next()
        {
            errors.insert(
                name.to_owned(),
                error_entry("client", message(env, key, substitutions)),
            );
        }
    }
    if waiting {
        return Some(StepOutcome::Stop);
    }
    let invalid = !errors.is_empty();
    controller.set_local(io, node, "errors", Value::Object(errors));
    if invalid {
        focus_first_invalid(controller, io, env, node, &drawn);
        return Some(StepOutcome::Stop);
    }
    let record = record_of(controller, node);
    let failures = failed_rules(
        env,
        &schema,
        &types,
        &checked_values(
            env,
            &schema,
            &types,
            record.as_ref(),
            &fields,
            &values,
            &off,
        ),
        !update,
    );
    if failures.iter().any(|failure| failure.error) {
        let mut errors = Map::new();
        let mut rest = Vec::new();
        for failure in failures.iter().filter(|failure| failure.error) {
            match &failure.field {
                Some(field) if drawn.iter().any(|each| name_of(each) == field) => {
                    errors.insert(field.clone(), error_entry("rule", failure.message.clone()));
                }
                _ => rest.push(Value::from(failure.message.clone())),
            }
        }
        controller.set_local(io, node, "errors", Value::Object(errors));
        controller.set_local(io, node, "summary", Value::Array(rest));
        focus_first_invalid(controller, io, env, node, &drawn);
        return Some(StepOutcome::Stop);
    }
    if let Some(invalid) = &lines.invalid {
        draft_grid::focus(controller, io, env, node, invalid);
        return Some(StepOutcome::Stop);
    }
    // Each distinct warning once, the parent's and the lines' alike.
    let warnings: Vec<(&str, &str)> = failures
        .iter()
        .map(|failure| (failure.rule.as_str(), failure.message.as_str()))
        .chain(
            lines
                .warnings
                .iter()
                .map(|(rule, message)| (rule.as_str(), message.as_str())),
        )
        .collect();
    let mut toasted = BTreeSet::new();
    for (_, text) in &warnings {
        if toasted.insert(*text) {
            toast(io, "warning", (*text).to_owned());
        }
    }
    controller.set_local(
        io,
        node,
        "shown",
        Value::Array(
            warnings
                .iter()
                .map(|(rule, _)| Value::from(*rule))
                .collect(),
        ),
    );
    let collection = collection_of(&props).unwrap_or_default().to_owned();
    let dirty = local_strings(controller, node, "dirty");
    let mut attributes = write_of(env, &types, &fields, &values, &dirty, update);
    // Kn-dev spec p8/24 R18: a value cleared in a control that is now hidden has no client check
    // to stop it, so it is sent as `null` rather than dropped, and the server decides.
    for field in &fields {
        let name = name_of(field);
        if update
            && hidden.iter().any(|each| each == name)
            && dirty.iter().any(|each| each == name)
            && !keeps_blank(update, field, values.get(name).unwrap_or(&Value::Null))
            && is_blank(values.get(name))
        {
            attributes.entry(name.to_owned()).or_insert(Value::Null);
        }
    }
    // R20: a value that is the derivation's own is the server's to derive (a non-editable derived
    // field is never among `fields`).
    let derived = local_strings(controller, node, "derived");
    for field in fields
        .iter()
        .filter(|field| derived.iter().any(|name| name == name_of(field)))
    {
        without_field(&mut attributes, field, &types);
    }
    if update {
        for name in local_strings(controller, node, "clears") {
            attributes.insert(name, Value::Null);
        }
    }
    let id = record
        .as_ref()
        .and_then(|record| str_of(record, "id"))
        .map(str::to_owned);
    if update && attributes.is_empty() {
        controller.set_local(io, node, "atomic", Value::Null);
        controller.set_local(io, node, "dirty", Value::Array(Vec::new()));
        saved(
            controller,
            io,
            env,
            node,
            &props,
            &collection,
            id.as_deref().unwrap_or_default(),
            run,
        );
        return Some(StepOutcome::Done);
    }
    // Kn-dev spec p8/32 R11, R16: with a line, or a key an earlier send still holds, the parent
    // and its lines are one atomic request.
    let held = controller
        .local(node, "idemKey")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if !update && (!lines.lines.is_empty() || held.is_some()) {
        let key = held.unwrap_or_else(|| io.uuid());
        controller.set_local(io, node, "idemKey", Value::from(key.as_str()));
        let mut request = Request::post(
            ATOMIC_PATH,
            atomic_body(&collection, &all, &attributes, &lines.lines),
            REQUEST_TIMEOUT_MS,
        );
        request
            .headers
            .insert("Content-Type".into(), Value::from(ATOMIC_MEDIA));
        request
            .headers
            .insert("Idempotency-Key".into(), Value::from(key));
        let sent: Vec<Value> = lines
            .lines
            .iter()
            .map(|line| {
                Value::Array(vec![
                    Value::from(line.list.as_str()),
                    Value::from(line.key.as_str()),
                ])
            })
            .collect();
        controller.set_local(io, node, "atomic", Value::Array(sent));
        return send_save(controller, io, node, request, run);
    }
    controller.set_local(io, node, "atomic", Value::Null);
    let path = match &id {
        Some(id) if update => format!(
            "/api/{}/{}",
            encode_component(&collection),
            encode_component(id)
        ),
        _ => format!("/api/{}", encode_component(&collection)),
    };
    let mut request = Request::post(
        path,
        record_write::body(
            &collection,
            id.as_deref().filter(|_| update),
            &all,
            &attributes,
        ),
        REQUEST_TIMEOUT_MS,
    );
    if update {
        request.method = "PATCH";
        if let Some(etag) = controller.local(node, "etag").and_then(Value::as_str) {
            request.headers.insert("If-Match".into(), Value::from(etag));
        }
    }
    send_save(controller, io, node, request, run)
}

/// Sends the save: `None` while it is out.
fn send_save(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    request: Request,
    run: Option<u64>,
) -> Option<StepOutcome> {
    if !controller.block_http(io, node, SAVE_STEP, request) {
        controller.set_local(
            io,
            node,
            "failure",
            object([("kind", Value::from("network"))]),
        );
        return Some(StepOutcome::Stop);
    }
    controller.set_local(io, node, "run", run.map_or(Value::Null, Value::from));
    None
}

/// The atomic request (kn-dev spec p8/32 R11): the parent's `add` as `lid` `p`, then each
/// line's, a line's parent line before it.
fn atomic_body(
    collection: &str,
    fields: &[Value],
    attributes: &Map<String, Value>,
    lines: &[draft_grid::Line],
) -> Value {
    let add = |lid: &str, mut data: Value| {
        data["lid"] = Value::from(lid);
        object([("op", Value::from("add")), ("data", data)])
    };
    let identifier = |kind: &str, lid: &str| {
        object([(
            "data",
            object([("type", Value::from(kind)), ("lid", Value::from(lid))]),
        )])
    };
    let mut operations = vec![add(
        PARENT_LID,
        record_write::body(collection, None, fields, attributes)["data"].take(),
    )];
    for line in lines {
        let mut data =
            record_write::body(&line.collection, None, &line.fields, &line.attributes)["data"]
                .take();
        data["relationships"][&line.field] = identifier(collection, PARENT_LID);
        if let Some((name, under)) = &line.under {
            data["relationships"][name] = identifier(&line.collection, under);
        }
        operations.push(add(&line.key, data));
    }
    object([("atomic:operations", Value::Array(operations))])
}

/// Toasts the server's warnings the client has not shown, each distinct one once.
fn server_warnings<'a>(
    controller: &Controller,
    io: &mut Io,
    node: &str,
    warnings: impl Iterator<Item = &'a Value>,
) {
    let shown = local_strings(controller, node, "shown");
    let mut toasted = BTreeSet::new();
    for warning in warnings {
        let rule = str_of(warning, "rule").unwrap_or_default();
        let text = str_of(warning, "message").unwrap_or_default();
        if !shown.iter().any(|each| each == rule) && toasted.insert(text.to_owned()) {
            toast(io, "warning", text.to_owned());
        }
    }
}

/// An atomic request's answer (kn-dev spec p8/32 R13–R16). `sent` are its lines, in operation
/// order after the parent.
#[allow(clippy::too_many_arguments)]
fn atomic_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    reply: &Reply,
    sent: &[(String, String)],
) {
    // R16: a `200` and a `4xx` but `429` are definitive; after anything else the next send
    // uses the same key.
    let definitive = reply.ok_body().is_some()
        || reply
            .error_status()
            .is_some_and(|status| (400..500).contains(&status) && status != 429);
    if definitive {
        controller.set_local(io, node, "idemKey", Value::Null);
    }
    if let Some(body) = reply.ok_body() {
        let results = body["atomic:results"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        server_warnings(
            controller,
            io,
            node,
            results.iter().flat_map(|result| {
                result["meta"]["validationWarnings"]
                    .as_array()
                    .into_iter()
                    .flatten()
            }),
        );
        let id = results
            .first()
            .and_then(|result| str_of(&result["data"], "id"))
            .unwrap_or_default()
            .to_owned();
        controller.set_local(io, node, "dirty", Value::Array(Vec::new()));
        draft_grid::clear(controller, io, node);
        let run = controller.local(node, "run").and_then(Value::as_u64);
        resume_run(controller, io, node, StepOutcome::Done);
        controller.record_written(io);
        let collection = draft_grid::parent_type(props);
        saved(controller, io, env, node, props, &collection, &id, run);
        return;
    }
    if !definitive {
        controller.set_local(io, node, "failure", error_of(reply));
        resume_run(controller, io, node, StepOutcome::Stop);
        return;
    }
    let errors = match reply {
        Reply::Answer {
            body: Some(body), ..
        } => body["errors"].as_array().cloned().unwrap_or_default(),
        _ => Vec::new(),
    };
    // A refusal that names nothing (a proxy's `413`) is the form's failure.
    if errors.is_empty() {
        controller.set_local(io, node, "failure", error_of(reply));
    }
    let fields = applying(
        &applying(
            &schema_types(controller, props).map_or_else(Vec::new, |(schema, _)| {
                editable_fields(controller, env, node, &schema, props)
            }),
            &off_fields(controller, node),
        ),
        &hidden_fields(controller, env, node),
    );
    let mut parent = local_object(controller, node, "errors");
    let mut lines: BTreeMap<usize, draft_grid::Refused> = BTreeMap::new();
    let mut parent_failed = false;
    let mut summary = Vec::new();
    for error in &errors {
        if str_of(error, "code") == Some("IDEMPOTENCY_KEY_REUSED") {
            summary.push(message(env, "blocks.form.lines.savedEarlier", &[]));
            continue;
        }
        let text = str_of(error, "detail")
            .or_else(|| str_of(error, "title"))
            .unwrap_or_default()
            .to_owned();
        let place = str_of(&error["source"], "pointer")
            .and_then(|pointer| pointer.strip_prefix("/atomic:operations/"))
            .and_then(|rest| {
                let at = rest.find('/').unwrap_or(rest.len());
                Some((rest[..at].parse::<usize>().ok()?, &rest[at..]))
            });
        let Some((operation, rest)) = place else {
            summary.push(text);
            continue;
        };
        let field = record_write::pointer_field(Some(rest))
            .or_else(|| str_of(&error["meta"], "field").map(str::to_owned));
        // R15: a collection that cannot join an atomic write refuses the whole request.
        if field.is_none() && str_of(error, "code") == Some("FORBIDDEN") {
            summary.push(text);
            continue;
        }
        if operation == 0 {
            parent_failed = true;
            match field.filter(|name| fields.iter().any(|each| name_of(each) == name)) {
                Some(name) => {
                    parent.insert(name, error_entry("server", text));
                }
                None => summary.push(text),
            }
        } else if operation <= sent.len() {
            let line = lines.entry(operation - 1).or_default();
            match field {
                Some(name) => line.cells.push((name, text)),
                None => line.row.push(text),
            }
        } else {
            summary.push(text);
        }
    }
    controller.set_local(io, node, "errors", Value::Object(parent.clone()));
    controller.set_local(
        io,
        node,
        "summary",
        Value::Array(summary.into_iter().map(Value::from).collect()),
    );
    let first = draft_grid::refused(controller, io, env, node, sent, &lines, parent_failed);
    if fields
        .iter()
        .any(|field| parent.contains_key(name_of(field)))
    {
        focus_first_invalid(controller, io, env, node, &fields);
    } else if let Some(invalid) = first {
        draft_grid::focus(controller, io, env, node, &invalid);
    }
    resume_run(controller, io, node, StepOutcome::Stop);
}

/// The form's checks of `names` only, for a wizard step over the form (kn-dev spec p2/45 R33):
/// each field's client check (`required` included, with its control's overrides) and the
/// definition's client rules whose `errorField` is one of them. Their errors replace those
/// fields' old ones, and later changes check again. The invalid names, in `names`' order; `None`
/// while the form is not ready to check.
pub(crate) fn check_fields(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    names: &[String],
) -> Option<Vec<String>> {
    let props = controller.block_props(node).cloned()?;
    let (schema, types) = schema_types(controller, &props)?;
    if controller
        .local(node, "recordStatus")
        .and_then(Value::as_str)
        != Some("ready")
    {
        return None;
    }
    let update = !creating(controller, node, &props);
    refresh_applicability(controller, io, env, node, &props);
    let off = off_fields(controller, node);
    let all = applying(
        &checked_fields(
            controller,
            node,
            &editable_fields(controller, env, node, &schema, &props),
        ),
        &off,
    );
    let values = local_object(controller, node, "values");
    let mut errors = local_object(controller, node, "errors");
    for name in names {
        errors.remove(name);
    }
    let hidden = hidden_fields(controller, env, node);
    for field in applying(&all, &hidden)
        .iter()
        .filter(|field| names.iter().any(|n| n == name_of(field)))
    {
        let value = values.get(name_of(field)).unwrap_or(&Value::Null);
        if let Some(text) = check(env, field, &types, value, update) {
            errors.insert(name_of(field).to_owned(), error_entry("client", text));
        }
    }
    let record = record_of(controller, node);
    for failure in failed_rules(
        env,
        &schema,
        &types,
        &checked_values(env, &schema, &types, record.as_ref(), &all, &values, &off),
        !update,
    ) {
        if let Some(field) = failure
            .field
            .filter(|field| names.contains(field) && !hidden.contains(field))
            && failure.error
            && !errors.contains_key(&field)
        {
            errors.insert(field, error_entry("rule", failure.message));
        }
    }
    let invalid = names
        .iter()
        .filter(|name| errors.contains_key(name.as_str()))
        .cloned()
        .collect();
    controller.set_local(io, node, "errors", Value::Object(errors));
    controller.set_local(io, node, "stepChecked", Value::Bool(true));
    Some(invalid)
}

/// The form saved `id` (R21–R24): the id goes to `savedState`, then a wired `saved` runs in place
/// of the navigation to `routes.detail`, after `run` (the `submitForm` that saved it) ends.
#[allow(clippy::too_many_arguments)]
fn saved(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    collection: &str,
    id: &str,
    run: Option<u64>,
) {
    if let Some(state) = props
        .get("savedState")
        .and_then(Value::as_str)
        .filter(|state| !state.is_empty())
    {
        controller.write_state(io, state, Value::from(id));
    }
    let wired = controller
        .node(node)
        .and_then(|definition| definition.get("events"))
        .and_then(|events| events.get(SAVED))
        .is_some();
    if wired {
        toast(io, "success", message(env, "blocks.form.saved", &[]));
        controller.raise(io, env, node, SAVED, run);
    } else if let Some(drawer) = controller.drawer_of(node) {
        // R20: a form in a drawer with no wired `saved` closes it instead of navigating; the
        // composed create panel then reads its page again (R16).
        toast(io, "success", message(env, "blocks.form.saved", &[]));
        if drawer == crate::controller::PANEL {
            crate::models::record_actions::panel_saved(controller, io, env);
        }
        controller.close_drawer(io, &drawer);
    } else {
        // A create that came from a `create-related` link goes back to that record (p8/23 R12).
        let back = record_of(controller, node)
            .is_none()
            .then(|| return_to(controller, node))
            .flatten();
        match back {
            Some((parent, parent_id)) if route_name(props, "detail").is_some() => {
                // The page it goes back to does not show the new record, so say it was saved.
                toast(io, "success", message(env, "blocks.form.saved", &[]));
                after_save(io, env, props, &parent, &parent_id);
            }
            _ => after_save(io, env, props, collection, id),
        }
    }
}

fn after_save(io: &mut Io, env: &Env<'_>, props: &Map<String, Value>, collection: &str, id: &str) {
    if let Some(detail) = route_name(props, "detail") {
        io.navigate(
            env.manifest,
            detail,
            Map::from_iter([
                ("collection".to_owned(), Value::from(collection)),
                ("id".to_owned(), Value::from(id)),
            ]),
            false,
        );
    } else {
        toast(io, "success", message(env, "blocks.form.saved", &[]));
    }
}

fn save_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    reply: &Reply,
) {
    if let Some(sent) = controller.local(node, "atomic").and_then(Value::as_array) {
        let sent: Vec<(String, String)> = sent
            .iter()
            .filter_map(|line| Some((line[0].as_str()?.to_owned(), line[1].as_str()?.to_owned())))
            .collect();
        atomic_answered(controller, io, env, node, props, reply, &sent);
        return;
    }
    let Some((schema, types)) = schema_types(controller, props) else {
        return;
    };
    let collection = collection_of(props).unwrap_or_default().to_owned();
    // An error at a field that does not apply or whose control is hidden has no control: it
    // goes to the summary.
    let fields = applying(
        &applying(
            &editable_fields(controller, env, node, &schema, props),
            &off_fields(controller, node),
        ),
        &hidden_fields(controller, env, node),
    );
    if let Some(body) = reply
        .ok_body()
        .cloned()
        .or_else(|| matches!(reply, Reply::Answer { status: 204, .. }).then(Value::default))
    {
        // The server's warnings, but for those the client has shown.
        server_warnings(
            controller,
            io,
            node,
            body["meta"]["validationWarnings"]
                .as_array()
                .into_iter()
                .flatten(),
        );
        let id = str_of(&body["data"], "id")
            .map(str::to_owned)
            .or_else(|| {
                record_of(controller, node)
                    .and_then(|record| str_of(&record, "id").map(str::to_owned))
            })
            .unwrap_or_default();
        controller.set_local(io, node, "dirty", Value::Array(Vec::new()));
        let run = controller.local(node, "run").and_then(Value::as_u64);
        resume_run(controller, io, node, StepOutcome::Done);
        controller.record_written(io);
        saved(controller, io, env, node, props, &collection, &id, run);
        return;
    }
    let mut errors = local_object(controller, node, "errors");
    let mut summary = Vec::new();
    match record_write::save_error(reply) {
        SaveError::Stale => controller.set_local(io, node, "conflict", Value::Bool(true)),
        SaveError::ReadOnly => {
            let detail = error_of(reply)["detail"]
                .as_str()
                .map_or_else(|| message(env, "blocks.error.title", &[]), str::to_owned);
            toast(io, "error", detail);
        }
        SaveError::Fields {
            fields: found,
            summary: rest,
        } => {
            summary.extend(rest);
            for (name, messages) in &found {
                let text: Vec<&str> = messages
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                if fields.iter().any(|field| name_of(field) == name) {
                    errors.insert(name.clone(), error_entry("server", text.join(" ")));
                } else {
                    summary.extend(text.iter().map(|each| (*each).to_owned()));
                }
            }
        }
        SaveError::Other(_) => controller.set_local(io, node, "failure", error_of(reply)),
    }
    controller.set_local(io, node, "errors", Value::Object(errors));
    controller.set_local(
        io,
        node,
        "summary",
        Value::Array(summary.into_iter().map(Value::from).collect()),
    );
    let _ = types;
    focus_first_invalid(controller, io, env, node, &fields);
    resume_run(controller, io, node, StepOutcome::Stop);
}

// ---- events ----

#[allow(clippy::too_many_arguments)]
fn change(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    field: &str,
    value: Value,
) {
    let Some((schema, types)) = schema_types(controller, props) else {
        return;
    };
    let fields = checked_fields(
        controller,
        node,
        &editable_fields(controller, env, node, &schema, props),
    );
    let Some(shown) = fields.iter().find(|each| name_of(each) == field) else {
        return;
    };
    if controller.block_busy(node, SAVE_STEP) {
        return;
    }
    // R49: the editor's document comes back in canonical form, a paste's HTML imported.
    let value = if renderer_of(shown, &types) == "rich_text" {
        crate::rich_text::control(&value)
    } else {
        value
    };
    let mut values = local_object(controller, node, "values");
    let value = if renderer_of(shown, &types) == "money" {
        // A failed read of the currencies is asked again.
        controller.need_currencies(io, [shown], &types);
        let previous = values.get(field).cloned().unwrap_or(Value::Null);
        crate::fields::money_typed(env, shown, &previous, value)
    } else {
        value
    };
    remember_pick(controller, io, node, field, &value);
    values.insert(field.to_owned(), value.clone());
    controller.set_local(io, node, "values", Value::Object(values));
    let mut dirty = local_strings(controller, node, "dirty");
    if !dirty.iter().any(|each| each == field) {
        dirty.push(field.to_owned());
        controller.set_local(io, node, "dirty", Value::from(dirty));
    }
    // Kn-dev spec p8/16 R20: the user's own value is no longer the derivation's; R19: the change
    // derives what it is a source of.
    let mut derived = local_strings(controller, node, "derived");
    if derived.iter().any(|each| each == field) {
        derived.retain(|each| each != field);
        controller.set_local(io, node, "derived", Value::from(derived));
    }
    derive(
        controller,
        io,
        env,
        node,
        props,
        &[field.to_owned()],
        &[],
        &[],
    );
    // R17: every change may move a field in or out of applying.
    refresh_applicability(controller, io, env, node, props);
    read_labels(controller, io, env, node, props, true);
    read_definitions(controller, io, env, node, props, &schema, &types);
    // After a submit (or a wizard step's check) a change checks its field again
    // (`reValidateMode: onChange`).
    if controller
        .local(node, "submits")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        > 0
        || controller.local(node, "stepChecked") == Some(&Value::Bool(true))
    {
        let mut errors = local_object(controller, node, "errors");
        let update = !creating(controller, node, props);
        match check(env, shown, &types, &value, update) {
            Some(text) => {
                errors.insert(field.to_owned(), error_entry("client", text));
            }
            None => {
                errors.remove(field);
            }
        }
        controller.set_local(io, node, "errors", Value::Object(errors));
    }
}

/// A reference control's search (`SearchReferenceControl`): its target's display field by
/// `icontains` (a text field) or `eq`, the id by `eq` when the target has none, and the field's
/// `fieldControls.<field>.filter`.
fn search(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    field: &str,
    text: &str,
) {
    if let Some(choices) = choices_of(controller, props, field) {
        choices_search(controller, io, node, field, text, &choices);
        return;
    }
    let (target, key) = match props_target(controller, props, field) {
        Some(target) => (target, None),
        None => {
            let Some(reference) = props_key_ref(controller, env, props, field) else {
                return;
            };
            (reference.target, Some(reference.key))
        }
    };
    let filters = props
        .get("fieldControls")
        .map_or(&Value::Null, |controls| &controls[field]["filter"])
        .clone();
    reference_search(
        controller,
        io,
        node,
        (&target, key.as_deref()),
        field,
        text,
        &filters,
    );
}

/// A reference field's search on `node` (the form's, or a detail's inline edit) of `target`, whose
/// options are its ids, or with `key` (a by-key string, kn-dev spec p8/22) that attribute. `filters` are
/// `{field: value}` equalities added to the query. The step's local keeps `status`, `text`,
/// `target` and the `options`.
pub(crate) fn reference_search(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    (target, key): (&str, Option<&str>),
    field: &str,
    text: &str,
    filters: &Value,
) {
    let target = target.to_owned();
    let step = format!("{SEARCH_STEP}{field}");
    let target_schema = match controller.collection_schema(io, node, &target) {
        Catalog::Ready(schema) => schema,
        Catalog::Pending => {
            // The target's definition first; the search goes when it answers (`resume`).
            controller.set_local(
                io,
                node,
                &step,
                object([
                    ("status", Value::from("loading")),
                    ("text", Value::from(text)),
                    ("target", Value::from(target.as_str())),
                    ("key", key.map_or(Value::Null, Value::from)),
                ]),
            );
            return;
        }
        Catalog::Error(_) => {
            controller.set_local(io, node, &step, object([("status", Value::from("error"))]));
            return;
        }
    };
    let types = controller.known_field_types();
    let mut query = Vec::new();
    let text = text.trim();
    if !text.is_empty() {
        let display = str_of(&target_schema, "displayField")
            .and_then(|name| field_named(&target_schema, name));
        match display {
            None => query.push((
                format!("filter[{}][eq]", key.unwrap_or("id")),
                text.to_owned(),
            )),
            Some(display) => {
                let textual = matches!(renderer_of(display, &types), "text" | "textarea");
                query.push((
                    format!(
                        "filter[{}][{}]",
                        name_of(display),
                        if textual { "icontains" } else { "eq" }
                    ),
                    text.to_owned(),
                ));
            }
        }
    }
    for (name, wanted) in filters.as_object().into_iter().flatten() {
        if let Some(wanted) = wanted.as_str() {
            query.push((format!("filter[{name}][eq]"), wanted.to_owned()));
        }
    }
    query.push(("page[size]".to_owned(), REFERENCE_OPTIONS.to_string()));
    controller.block_cancel(io, node, &step);
    let mut kept = controller
        .local(node, &step)
        .cloned()
        .unwrap_or_else(|| object([]));
    kept["status"] = Value::from("loading");
    kept["text"] = Value::from(text);
    kept["target"] = Value::from(target.as_str());
    kept["key"] = key.map_or(Value::Null, Value::from);
    controller.set_local(io, node, &step, kept);
    let path = format!("/api/{}", encode_component(&target));
    if !controller.block_http(
        io,
        node,
        &step,
        Request::get(path, query, REQUEST_TIMEOUT_MS),
    ) {
        controller.set_local(io, node, &step, object([("status", Value::from("error"))]));
    }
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
    let field = payload
        .get("field")
        .and_then(Value::as_str)
        .map(str::to_owned);
    match name {
        // A change while the save runs is refused, as `change` refuses it.
        "definedChange" if controller.block_busy(node, SAVE_STEP) => {}
        "definedChange" => {
            if let (Some(field), Some(key)) = (field, str_of(payload, "key")) {
                let definitions = local_object(controller, node, "definitions");
                let values = local_object(controller, node, "values");
                let mut selected = defined_input(values.get(&field));
                let mut typed = defined_typed(controller, node, &field);
                if let Some(items) = definitions
                    .get(&field)
                    .and_then(|definition| defined_values::items_of(&definition["document"]))
                    && defined_values::replace(
                        &items,
                        &mut selected,
                        &mut typed,
                        key,
                        payload.get("value"),
                    )
                {
                    let mut every = local_object(controller, node, DEFINED_TYPED);
                    every.insert(field.clone(), Value::Object(typed));
                    controller.set_local(io, node, DEFINED_TYPED, Value::Object(every));
                    change(
                        controller,
                        io,
                        env,
                        node,
                        props,
                        &field,
                        Value::from(serde_json::json!({"values": selected}).to_string()),
                    );
                }
            }
        }
        "change" => {
            if let Some(field) = field {
                let value = payload.get("value").cloned().unwrap_or(Value::Null);
                change(controller, io, env, node, props, &field, value);
            }
        }
        "search" => {
            if let Some(field) = field {
                let text = payload
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                search(controller, io, env, node, props, &field, text);
            }
        }
        "submit" => {
            let _ = submit(controller, io, env, node, None);
        }
        // A link of the error summary.
        "focusField" => {
            if let Some(field) = field
                && local_object(controller, node, "errors").contains_key(&field)
            {
                focus(controller, io, env, node, &field);
            }
        }
        "keepEditing" => controller.set_local(io, node, "conflict", Value::Null),
        "reloadRecord" => {
            controller.set_local(io, node, "conflict", Value::Null);
            controller.set_local(io, node, "summary", Value::Null);
            controller.set_local(io, node, "failure", Value::Null);
            read(controller, io, env, node, props);
        }
        "retry" => {
            if phase(controller, node) == "error" {
                start(controller, io, env, node, props);
            } else {
                read(controller, io, env, node, props);
            }
        }
        _ => return false,
    }
    true
}

/// Change events sent on a `kn.record-control` (or `kn.file-input`) go to its form.
pub(crate) fn control_event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    let Some(form) = controller.ancestor(node, &[KEY]) else {
        return false;
    };
    if !matches!(name, "change" | "search" | "definedChange") {
        return false;
    }
    let Some(field) = props.get("field").and_then(Value::as_str) else {
        return true;
    };
    let mut payload = payload.clone();
    if !payload.is_object() {
        payload = object([]);
    }
    payload["field"] = Value::from(field);
    let form_props = controller.block_props(&form).cloned().unwrap_or_default();
    event(controller, io, env, &form, &form_props, name, &payload)
}

// ---- kn-dev spec p8/22: pickers from metadata ----

/// The collection a `STRING` field's values are keys of: its served `x-kn-ref` with `by: "key"`
/// (spec p2/08), when the caller may read it. A platform resource and a key scoped `within`
/// another are not offered.
fn key_target<'a>(env: &Env<'_>, schema: &'a Value, field: &Value) -> Option<&'a str> {
    if field.get("reference").is_some() || field["writeOnly"] == Value::Bool(true) {
        return None;
    }
    let property = &schema["schema"]["properties"][name_of(field)];
    let reference = &property["x-kn-ref"];
    if property["type"] != "string"
        || reference["by"] != "key"
        || reference["scope"] != "tenant"
        || reference.get("within").is_some()
        || reference.get("credentialTypes").is_some()
    {
        return None;
    }
    str_of(reference, "type").filter(|target| crate::fields::object_permission(env, target).read)
}

/// A by-key reference's target and the one attribute its natural key is.
struct KeyRef {
    target: String,
    key: String,
}

/// [`key_target`] once the target's definition is held: a target without a one-field natural key
/// (or whose definition cannot be read) keeps the text box.
fn key_ref(
    controller: &Controller,
    env: &Env<'_>,
    schema: &Value,
    field: &Value,
) -> Option<KeyRef> {
    let target = key_target(env, schema, field)?;
    let key = match controller.schema_of(target)?["schema"]["x-kn-natural-key"].as_array() {
        Some(parts) if parts.len() == 1 => parts[0].as_str()?.to_owned(),
        _ => return None,
    };
    Some(KeyRef {
        target: target.to_owned(),
        key,
    })
}

fn props_key_ref(
    controller: &Controller,
    env: &Env<'_>,
    props: &Map<String, Value>,
    field: &str,
) -> Option<KeyRef> {
    let (schema, _) = schema_types(controller, props)?;
    key_ref(controller, env, &schema, field_named(&schema, field)?)
}

/// A by-key reference's control in place of the text box: the lookup's picker over its target.
fn key_control(
    controller: &Controller,
    env: &Env<'_>,
    form: &str,
    field: &Value,
    value: &Value,
    stored: Option<String>,
    mut model: Value,
) -> Value {
    let Some((schema, _)) = controller
        .block_props(form)
        .and_then(|props| schema_types(controller, props))
    else {
        return model;
    };
    let Some(reference) = key_ref(controller, env, &schema, field) else {
        return model;
    };
    let value = match value {
        Value::String(text) if text.is_empty() => Value::Null,
        other => other.clone(),
    };
    model["renderer"] = Value::from("reference");
    model["value"] = value.clone();
    model["reference"] = reference_control_to(
        controller,
        env,
        form,
        name_of(field),
        &reference.target,
        &value,
        stored,
    );
    model
}

/// A key's label: the target record's display value, else the key itself.
fn key_label(record: &Value, schema: Option<&Value>, key: &str) -> String {
    schema
        .and_then(|schema| str_of(schema, "displayField"))
        .and_then(|display| field_value(record, display))
        .and_then(Value::as_str)
        .filter(|label| !label.is_empty())
        .map_or_else(|| key.to_owned(), str::to_owned)
}

/// A string field's `enum` as select options, the stored value kept when the list lacks it.
fn enum_options(field: &Value, renderer: &str, value: &Value) -> Option<Value> {
    if !matches!(renderer, "text" | "textarea") || field["writeOnly"] == Value::Bool(true) {
        return None;
    }
    let listed: Vec<&str> = field["enum"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    if listed.is_empty() {
        return None;
    }
    let option = |code: &str, disabled: bool| {
        object([
            ("value", Value::from(code)),
            ("label", Value::from(code)),
            ("disabled", Value::Bool(disabled)),
        ])
    };
    let mut options: Vec<Value> = listed.iter().map(|code| option(code, false)).collect();
    if let Some(held) = value.as_str()
        && !held.is_empty()
        && !listed.contains(&held)
    {
        options.push(option(held, true));
    }
    Some(Value::Array(options))
}

/// The label kept for `field`'s `value`: a picked option's, or the label read's.
pub(crate) fn known_label(
    controller: &Controller,
    form: &str,
    field: &str,
    value: &Value,
) -> Option<String> {
    let kept = controller.local(form, "labels")?.get(field)?;
    if kept["value"] != *value {
        return None;
    }
    if let Some(label) = str_of(kept, "label") {
        return Some(label.to_owned());
    }
    let record = kept.get("record").filter(|record| record.is_object())?;
    let schema = controller.schema_of(str_of(kept, "target")?)?;
    Some(match str_of(kept, "key") {
        None => display_value(record, Some(schema)),
        Some(_) => key_label(record, Some(schema), value.as_str()?),
    })
}

/// A value picked from the field's options keeps its label after the options change.
fn remember_pick(controller: &mut Controller, io: &mut Io, node: &str, field: &str, value: &Value) {
    let Some(label) = controller
        .local(node, &format!("{SEARCH_STEP}{field}"))
        .and_then(|search| search["options"].as_array())
        .into_iter()
        .flatten()
        .find(|option| option["value"] == *value)
        .and_then(|option| str_of(option, "label"))
        .map(str::to_owned)
    else {
        return;
    };
    let mut labels = local_object(controller, node, "labels");
    labels.insert(
        field.to_owned(),
        object([("value", value.clone()), ("label", Value::from(label))]),
    );
    controller.set_local(io, node, "labels", Value::Object(labels));
}

/// Kn-dev spec p8/22: one read for each reference value that no record or option labels: a
/// view's starting value, a derived one, a by-key one. A field with named choices reads its list.
/// `derived_only`: after a change, only what a derivation set; the user's own pick has its label.
fn read_labels(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    derived_only: bool,
) {
    let Some((schema, _)) = schema_types(controller, props) else {
        return;
    };
    let values = local_object(controller, node, "values");
    let derived = local_strings(controller, node, "derived");
    let record = record_of(controller, node);
    for field in form_fields(controller, env, node, &schema, props) {
        let name = name_of(&field);
        if derived_only && !derived.iter().any(|each| each == name) {
            continue;
        }
        let Some(value) = values
            .get(name)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
        else {
            continue;
        };
        let stored = record
            .as_ref()
            .and_then(|record| field_value(record, name))
            .and_then(Value::as_str);
        if let Some(choices) = choices_of(controller, props, name) {
            if stored != Some(value)
                && controller
                    .local(node, &format!("{SEARCH_STEP}{name}"))
                    .is_none()
            {
                choices_search(controller, io, node, name, "", &choices);
            }
            continue;
        }
        let kept = controller
            .local(node, "labels")
            .and_then(|labels| labels.get(name));
        if kept.is_some_and(|kept| kept["value"] == value) {
            continue;
        }
        let (target, key) = match str_of(&field["reference"], "target") {
            Some(target) => {
                if !crate::fields::object_permission(env, target).read || stored == Some(value) {
                    continue;
                }
                (target.to_owned(), None)
            }
            None => match key_ref(controller, env, &schema, &field) {
                Some(reference) => (reference.target, Some(reference.key)),
                None => continue,
            },
        };
        let display = match controller.collection_schema(io, node, &target) {
            Catalog::Ready(schema) => str_of(&schema, "displayField").map(str::to_owned),
            _ => None,
        };
        let mut labels = local_object(controller, node, "labels");
        labels.insert(
            name.to_owned(),
            object([
                ("value", Value::from(value)),
                ("target", Value::from(target.as_str())),
                ("key", key.as_deref().map_or(Value::Null, Value::from)),
            ]),
        );
        controller.set_local(io, node, "labels", Value::Object(labels));
        let mut query = Vec::new();
        if let Some(display) = display {
            let fields = match &key {
                Some(key) if *key != display => format!("{display},{key}"),
                _ => display,
            };
            query.push((format!("fields[{target}]"), fields));
        }
        let mut path = format!("/api/{}", encode_component(&target));
        match &key {
            Some(key) => {
                query.push((format!("filter[{key}][eq]"), value.to_owned()));
                query.push(("page[size]".to_owned(), "1".to_owned()));
            }
            None => path = format!("{path}/{}", encode_component(value)),
        }
        let step = format!("{LABEL_STEP}{name}");
        controller.block_cancel(io, node, &step);
        let _ = controller.block_http(
            io,
            node,
            &step,
            Request::get(path, query, REQUEST_TIMEOUT_MS),
        );
    }
}

/// A label read's answer. A failed one leaves the value as its own label.
fn label_answered(controller: &mut Controller, io: &mut Io, node: &str, step: &str, reply: &Reply) {
    let field = &step[LABEL_STEP.len()..];
    let mut labels = local_object(controller, node, "labels");
    let Some(kept) = labels.get_mut(field) else {
        return;
    };
    let data = reply.ok_body().map(|document| &document["data"]);
    let record = match data {
        Some(Value::Array(rows)) => rows.first(),
        other => other.filter(|data| data.is_object()),
    };
    kept["record"] = record.cloned().unwrap_or(Value::Null);
    controller.set_local(io, node, "labels", Value::Object(labels));
}

// ---- models ----

/// A picklist's options as `PicklistControl` offers them: active ones the dependency permits,
/// plus the selected ones.
pub(crate) fn picklist_options(
    field: &Value,
    value: &Value,
    record_values: &Map<String, Value>,
) -> Value {
    let source = &field["picklist"];
    let selected: Vec<&str> = match value {
        Value::Array(items) => items.iter().filter_map(Value::as_str).collect(),
        Value::String(text) if !text.is_empty() => vec![text.as_str()],
        _ => Vec::new(),
    };
    let allowed: Option<Vec<&str>> =
        source
            .get("dependency")
            .filter(|d| d.is_object())
            .map(|dependency| {
                let controller = str_of(dependency, "field")
                    .and_then(|name| record_values.get(name))
                    .and_then(Value::as_str);
                controller
                    .and_then(|key| dependency["mapping"][key].as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect()
            });
    let permits = |option: &str| {
        allowed
            .as_ref()
            .is_none_or(|allowed| allowed.contains(&option))
    };
    let options: Vec<&Value> = source["values"]
        .as_array()
        .map_or(Vec::new(), |values| values.iter().collect());
    let mut offered: Vec<Value> = options
        .iter()
        .filter_map(|option| {
            let code = str_of(option, "value")?;
            let active = option["active"] != Value::Bool(false);
            (active && permits(code) || selected.contains(&code)).then(|| {
                object([
                    ("value", Value::from(code)),
                    (
                        "label",
                        Value::from(str_of(option, "label").unwrap_or(code)),
                    ),
                    ("disabled", Value::Bool(!active || !permits(code))),
                ])
            })
        })
        .collect();
    for code in &selected {
        if !options
            .iter()
            .any(|option| str_of(option, "value") == Some(code))
        {
            offered.push(object([
                ("value", Value::from(*code)),
                ("label", Value::from(*code)),
                ("disabled", Value::Bool(true)),
            ]));
        }
    }
    Value::Array(offered)
}

/// The renderers whose value is text, so a `writeOnly` field of one takes a masked input.
const MASKABLE: [&str; 11] = [
    "text", "textarea", "json", "email", "phone", "url", "integer", "number", "percent", "date",
    "datetime",
];

/// The failed read's error with `what` failed: the collection's definition or the record.
fn failed(controller: &Controller, node: &str, what: &str) -> Value {
    let mut error = controller
        .local(node, "recordError")
        .filter(|error| error.is_object())
        .cloned()
        .unwrap_or_else(|| object([]));
    error["what"] = Value::from(what);
    error
}

/// One editable field's control (`FieldControl`'s data).
fn control_model(
    controller: &Controller,
    env: &Env<'_>,
    form: &str,
    field: &Value,
    types: &FieldTypes,
) -> Value {
    let name = name_of(field);
    let values = local_object(controller, form, "values");
    let errors = local_object(controller, form, "errors");
    let value = values.get(name).cloned().unwrap_or(Value::Null);
    let stored = stored_label(controller, form, field, &value)
        .or_else(|| known_label(controller, form, name, &value));
    let mut model = control_of(
        controller,
        env,
        form,
        field,
        types,
        &Control {
            values: &values,
            error: errors.get(name).and_then(|error| str_of(error, "message")),
            busy: controller.block_busy(form, SAVE_STEP),
            stored_record: record_of(controller, form).is_some(),
            stored_label: stored.clone(),
        },
    );
    if str_of(field, "type") == Some("DEFINED_VALUES") {
        let definitions = local_object(controller, form, "definitions");
        let definition = definitions.get(name);
        let pending =
            definition.is_some_and(|definition| definition["pending"] == Value::Bool(true));
        let show_errors = controller
            .local(form, "submits")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            > 0;
        if !pending {
            model["definedValues"] = defined_values::render(
                env,
                definition.map(|definition| &definition["document"]),
                &defined_input(Some(&value)),
                &defined_typed(controller, form, name),
                &field_label(field),
                (show_errors, controller.block_busy(form, SAVE_STEP), false),
            );
        } else {
            model["definedLoading"] = Value::Bool(true);
        }
    }
    key_control(controller, env, form, field, &value, stored, model)
}

/// What one control shows beside its field: the values of its form (or row), its error, whether
/// a write runs, whether it edits a stored record, and a reference's stored label.
pub(crate) struct Control<'a> {
    pub(crate) values: &'a Map<String, Value>,
    pub(crate) error: Option<&'a str>,
    pub(crate) busy: bool,
    pub(crate) stored_record: bool,
    pub(crate) stored_label: Option<String>,
}

/// One editable field's control, the form's and a line grid's cell alike (kn-dev spec p8/15 R9):
/// `node` keeps the reference search (`search:<field>`).
pub(crate) fn control_of(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    field: &Value,
    types: &FieldTypes,
    input: &Control<'_>,
) -> Value {
    let name = name_of(field);
    let renderer = renderer_of(field, types);
    let values = input.values;
    let value = values.get(name).cloned().unwrap_or(Value::Null);
    let mut model = object([
        ("field", Value::from(name)),
        ("label", Value::from(field_label(field))),
        ("renderer", Value::from(renderer)),
        ("value", value.clone()),
        ("error", input.error.map_or(Value::Null, Value::from)),
        (
            "required",
            Value::Bool(field["required"] == Value::Bool(true)),
        ),
        (
            "help",
            field.get("description").cloned().unwrap_or(Value::Null),
        ),
        ("disabled", Value::Bool(input.busy)),
    ]);
    // A write-only text is masked (spec p2/21 R12); on an edit a blank one keeps its value, so it
    // is not required.
    if field["writeOnly"] == Value::Bool(true) && MASKABLE.contains(&renderer) {
        model["writeOnly"] = Value::Bool(true);
        if input.stored_record {
            model["keepsBlank"] = Value::Bool(true);
            model["required"] = Value::Bool(false);
            model["placeholder"] = Value::from(message(env, "blocks.form.keepBlank", &[]));
        }
    }
    // A decimal-stored number or amount is exact text, never a binary number input.
    if storage_of(field, types) == Some("decimal")
        && matches!(renderer, "number" | "percent" | "integer")
    {
        model["decimal"] = Value::Bool(true);
    }
    // Spec p10/03 R33: a money control is an amount input whose step and digits come from the
    // currency's exponent, and a currency picker, both bound to the one `{amount, currency}`.
    if renderer == "money" {
        model["money"] = crate::fields::money_member(env, field, &value);
    }
    // Kn-dev spec p8/14 R26: a money, percent or unit amount shows its affix; the typed text
    // stays as typed.
    if matches!(renderer, "number" | "percent" | "integer" | "money")
        && let Some(affix) = crate::display::affix(env, field, types, &value)
    {
        model["affix"] = affix;
    }
    // Kn-dev spec p8/22: a string with an `enum` is a select of its values.
    if let Some(options) = enum_options(field, renderer, &value) {
        model["renderer"] = Value::from("picklist");
        model["options"] = options;
        model["free"] = Value::Bool(false);
    }
    match renderer {
        "picklist" | "multi_picklist" => {
            model["options"] = picklist_options(field, &value, values);
            model["free"] = Value::Bool(field["picklist"]["restricted"] == Value::Bool(false));
        }
        "reference" => {
            // A hierarchical self lookup takes a tree picker (spec p2/42 R24).
            if field["hierarchical"] == Value::Bool(true) {
                model["hierarchical"] = Value::Bool(true);
            }
            model["reference"] = reference_control(
                controller,
                env,
                node,
                field,
                &value,
                input.stored_label.clone(),
            );
        }
        _ => {}
    }
    model
}

/// The label of the stored record's reference when `value` is still its id.
pub(crate) fn stored_label(
    controller: &Controller,
    form: &str,
    field: &Value,
    value: &Value,
) -> Option<String> {
    let id = value.as_str()?;
    let name = name_of(field);
    let record = record_of(controller, form)?;
    if field_value(&record, name).and_then(Value::as_str) != Some(id) {
        return None;
    }
    let references = references_of(controller, form);
    crate::display::reference_of(&references, field, &record).map(|reference| reference.label)
}

/// A reference control's search state on `node` (a form, or a detail's inline edit): the chosen
/// id's label (the record's reference when it is the stored one, else a search option, else the
/// id), the search's `status` and `options`.
pub(crate) fn reference_model(
    controller: &Controller,
    env: &Env<'_>,
    form: &str,
    field: &Value,
    value: &Value,
) -> Value {
    let stored = stored_label(controller, form, field, value);
    reference_control(controller, env, form, field, value, stored)
}

/// [`reference_model`] with the stored label given (a grid row's, kn-dev spec p8/15 R9).
pub(crate) fn reference_control(
    controller: &Controller,
    env: &Env<'_>,
    form: &str,
    field: &Value,
    value: &Value,
    stored: Option<String>,
) -> Value {
    let target = str_of(&field["reference"], "target").unwrap_or_default();
    reference_control_to(controller, env, form, name_of(field), target, value, stored)
}

/// [`reference_control`] of field `name` pointing at `target`: a lookup's, or a by-key string's.
fn reference_control_to(
    controller: &Controller,
    env: &Env<'_>,
    form: &str,
    name: &str,
    target: &str,
    value: &Value,
    stored: Option<String>,
) -> Value {
    let search = controller.local(form, &format!("{SEARCH_STEP}{name}"));
    let selected = value.as_str().map(|id| {
        let label = stored
            .or_else(|| {
                search
                    .and_then(|search| search["options"].as_array())
                    .into_iter()
                    .flatten()
                    .find(|option| option["value"] == id)
                    .and_then(|option| str_of(option, "label").map(str::to_owned))
            })
            .unwrap_or_else(|| id.to_owned());
        Value::from(label)
    });
    let placeholder = controller
        .schema_of(target)
        .map_or_else(|| target.to_owned(), collection_label);
    let truncated = search.is_some_and(|search| search["truncated"] == Value::Bool(true));
    let mut model = object([
        ("collection", Value::from(target)),
        ("selectedLabel", selected.unwrap_or(Value::Null)),
        (
            "placeholder",
            Value::from(message(
                env,
                "blocks.reference.search",
                &[("collection", Value::from(placeholder))],
            )),
        ),
        (
            "status",
            search
                .and_then(|search| search.get("status"))
                .cloned()
                .unwrap_or(Value::from("idle")),
        ),
        (
            "options",
            search
                .and_then(|search| search.get("options"))
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new())),
        ),
    ]);
    // Kn-dev spec p9/13 R14: a choices list longer than one page says so, in the search field's
    // placeholder, so the render model keeps its shape.
    if truncated {
        model["placeholder"] = Value::from(message(
            env,
            "blocks.recordForm.choicesTruncated",
            &[("count", Value::from(CHOICES_MAX))],
        ));
    }
    model
}

pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let text = |key: &str| Value::from(message(env, key, &[]));
    let mut model = object([("status", Value::from(phase(controller, node)))]);
    match phase(controller, node) {
        "loading" => {
            model["loadingText"] = text("blocks.form.loading");
            return model;
        }
        "misconfigured" | "error" => {
            model["status"] = Value::from("error");
            model["error"] = failed(controller, node, "collection");
            return model;
        }
        _ => {}
    }
    let Some((schema, types)) = schema_types(controller, props) else {
        return model;
    };
    match controller
        .local(node, "recordStatus")
        .and_then(Value::as_str)
    {
        Some("ready") => {}
        Some("error") => {
            model["status"] = Value::from("error");
            model["error"] = failed(controller, node, "record");
            return model;
        }
        _ => {
            model["status"] = Value::from("loading");
            model["loadingText"] = text("blocks.form.loading");
            return model;
        }
    }
    let collection = collection_of(props).unwrap_or_default();
    let record = record_of(controller, node);
    model["title"] = Value::from(match &record {
        None => message(
            env,
            "blocks.form.newTitle",
            &[("collection", Value::from(collection_label(&schema)))],
        ),
        Some(record) => message(
            env,
            "blocks.form.editTitle",
            &[("name", Value::from(display_value(record, Some(&schema))))],
        ),
    });
    let all = checked_fields(
        controller,
        node,
        &editable_fields(controller, env, node, &schema, props),
    );
    // R18: a field that does not apply is not drawn, and its old error is not listed.
    let editable = applying(&all, &off_fields(controller, node));
    let has_sections = controller
        .node(node)
        .and_then(|definition| definition["slots"]["sections"].as_array())
        .is_some_and(|nodes| !nodes.is_empty());
    if !has_sections {
        // Kn-dev spec p8/16 R20: a non-editable derived field shows its live value, read-only.
        let shown = applying(
            &checked_fields(
                controller,
                node,
                &form_fields(controller, env, node, &schema, props),
            ),
            &off_fields(controller, node),
        );
        model["fields"] = Value::Array(
            shown
                .iter()
                .map(|field| {
                    let mut control = control_model(controller, env, node, field, &types);
                    if is_fixed(field) {
                        control["readOnly"] = Value::Bool(true);
                        control["disabled"] = Value::Bool(true);
                        control["required"] = Value::Bool(false);
                    }
                    control
                })
                .collect(),
        );
    }
    // R19: what an edit's save will clear, as soon as it stops applying.
    let clears = local_strings(controller, node, "clears");
    let notices: Vec<Value> = all
        .iter()
        .filter(|field| clears.iter().any(|name| name == name_of(field)))
        .map(|field| {
            object([
                ("field", Value::from(name_of(field))),
                (
                    "text",
                    Value::from(message(
                        env,
                        "blocks.form.notApplicable",
                        &[("field", Value::from(field_label(field)))],
                    )),
                ),
            ])
        })
        .collect();
    if !notices.is_empty() {
        model["notices"] = Value::Array(notices);
    }
    let errors = local_object(controller, node, "errors");
    let mut problems: Vec<Value> = editable
        .iter()
        .filter_map(|field| {
            let error = errors.get(name_of(field))?;
            let message = str_of(error, "message").filter(|text| !text.is_empty())?;
            let text = if str_of(error, "type") == Some("server") {
                format!("{}: {message}", field_label(field))
            } else {
                message.to_owned()
            };
            Some(object([
                ("field", Value::from(name_of(field))),
                ("text", Value::from(text)),
            ]))
        })
        .collect();
    problems.extend(
        local_strings(controller, node, "summary")
            .into_iter()
            .map(|text| object([("field", Value::Null), ("text", Value::from(text))])),
    );
    let submitted = controller
        .local(node, "submits")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        > 0;
    if submitted && !problems.is_empty() {
        model["summary"] = object([
            ("title", text("blocks.form.summary")),
            ("items", Value::Array(problems)),
        ]);
    }
    if let Some(failure) = controller
        .local(node, "failure")
        .filter(|value| value.is_object())
    {
        let busy = failure["status"] == 503;
        model["failure"] = object([
            (
                "title",
                text(if busy {
                    "blocks.error.busy"
                } else {
                    "blocks.error.title"
                }),
            ),
            (
                "detail",
                failure.get("detail").cloned().unwrap_or(Value::Null),
            ),
            (
                "requestId",
                failure.get("requestId").cloned().unwrap_or(Value::Null),
            ),
        ]);
    }
    // Kn-dev spec p8/32 R5: required lines the caller may not create.
    if let Some(text) = draft_grid::blocked(controller, env, node) {
        model["blocked"] = Value::from(text);
    }
    let saving = controller.block_busy(node, SAVE_STEP);
    model["saving"] = Value::Bool(saving);
    // A wizard over the form saves it from its last step (spec p2/45 R32): no Save of its own.
    if schema["readOnly"] != Value::Bool(true)
        && !crate::models::wizard::holds_wizard(controller.node(node))
    {
        model["saveLabel"] = text("blocks.form.save");
    }
    let (route, params) = match &record {
        None => (
            "list",
            Map::from_iter([("collection".to_owned(), Value::from(collection))]),
        ),
        Some(record) => (
            "detail",
            Map::from_iter([
                ("collection".to_owned(), Value::from(collection)),
                ("id".to_owned(), record["id"].clone()),
            ]),
        ),
    };
    let cancel = link(env, route_name(props, route), params);
    model["cancel"] = if controller.drawer_of(node).is_some() {
        // R20: a form in a drawer cancels by closing it.
        object([
            ("label", text("blocks.form.cancel")),
            ("close", Value::Bool(true)),
        ])
    } else if cancel.is_null() {
        Value::Null
    } else {
        object([("label", text("blocks.form.cancel")), ("link", cancel)])
    };
    // Kn-dev spec p8/36 R42–R44: the side column, the summary card then the `rail` slot.
    if let Some(card) = form_summary::model(controller, env, node, props, &schema, &types) {
        model["summaryCard"] = card;
    }
    let rail = slot_nodes(controller, node, "rail").unwrap_or_default();
    if !rail.is_empty() && record_page::any_shows(controller, env, &rail) {
        model["rail"] = Value::Bool(true);
    }
    if model.get("summaryCard").is_some() || model.get("rail").is_some() {
        model["railLabel"] = text("blocks.detail.rail");
    }
    if controller.local(node, "conflict") == Some(&Value::Bool(true)) {
        model["conflict"] = object([
            ("title", text("blocks.conflict.title")),
            ("description", text("blocks.conflict.description")),
            ("keepEditing", text("blocks.conflict.keep")),
            ("reload", text("blocks.conflict.reload")),
            (
                "busy",
                Value::Bool(controller.block_busy(node, RECORD_STEP)),
            ),
        ]);
    }
    model
}

/// `kn.record-control` (and `kn.file-input`, whose host draws the file picker over the same model):
/// its form's control for one field, the value alone where the caller may not change it (on an
/// existing record), nothing for a field the caller may not read, and an error for a field the
/// collection lacks.
pub(crate) fn control(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let Some(form) = controller.ancestor(node, &[KEY]) else {
        return object([
            ("status", Value::from("unknown")),
            (
                "errorText",
                Value::from(message(env, "blocks.record.unknownField", &[])),
            ),
        ]);
    };
    let form_props = controller.block_props(&form).cloned().unwrap_or_default();
    let Some((schema, types)) = schema_types(controller, &form_props) else {
        return object([("status", Value::from("loading"))]);
    };
    if controller
        .local(&form, "recordStatus")
        .and_then(Value::as_str)
        != Some("ready")
    {
        return object([("status", Value::from("loading"))]);
    }
    let name = props
        .get("field")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let collection = str_of(&schema, "name").unwrap_or_default();
    if field_visibility(env, collection, name) == "HIDDEN" {
        return object([("status", Value::from("hidden"))]);
    }
    let span = props.get("span").cloned().unwrap_or(Value::from(1));
    let visible = visible_fields(&schema, env);
    let Some(field) = visible.iter().find(|field| name_of(field) == name) else {
        return if field_named(&schema, name).is_some() {
            object([("status", Value::from("hidden"))])
        } else {
            object([
                ("status", Value::from("unknown")),
                (
                    "errorText",
                    Value::from(message(env, "blocks.record.unknownField", &[])),
                ),
            ])
        };
    };
    // R18: a field that does not apply is not drawn (distinct from `hidden`, field security).
    if off_fields(controller, &form)
        .iter()
        .any(|each| each == name)
    {
        return object([("status", Value::from("notApplicable"))]);
    }
    let field = shown(field, props);
    // Kn-dev spec p8/16 R20: a non-editable derived field shows the live preview, read-only, on a
    // create and on an edit.
    if is_fixed(&field) {
        let control = local_object(controller, &form, "values")
            .get(name)
            .cloned()
            .unwrap_or(Value::Null);
        let value = match from_control_value(
            env,
            &field,
            renderer_of(&field, &types),
            &control,
            storage_of(&field, &types),
        ) {
            Converted::Ok { value, .. } => value,
            Converted::Failed(_) => Value::Null,
        };
        let mut record = record_of(controller, &form)
            .unwrap_or_else(|| object([("id", Value::Null), ("attributes", object([]))]));
        record["attributes"][name] = value;
        let references = references_of(controller, &form);
        return object([
            ("status", Value::from("readOnly")),
            ("field", Value::from(name)),
            ("label", Value::from(field_label(&field))),
            ("span", span),
            (
                "value",
                field_display(
                    env,
                    controller.area,
                    &field,
                    &record,
                    &types,
                    &references,
                    false,
                    true,
                    Some(&schema),
                ),
            ),
        ]);
    }
    let editable = props.get("readOnly") != Some(&Value::Bool(true))
        && editable_fields(controller, env, &form, &schema, &form_props)
            .iter()
            .any(|each| name_of(each) == name);
    if editable {
        let mut model = control_model(controller, env, &form, &field, &types);
        model["status"] = Value::from("ready");
        model["span"] = span;
        return model;
    }
    let Some(record) = record_of(controller, &form) else {
        return object([("status", Value::from("hidden"))]);
    };
    let references = references_of(controller, &form);
    object([
        ("status", Value::from("readOnly")),
        ("field", Value::from(name)),
        ("label", Value::from(field_label(&field))),
        ("span", span),
        (
            "value",
            field_display(
                env,
                controller.area,
                &field,
                &record,
                &types,
                &references,
                false,
                true,
                Some(&schema),
            ),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use crate::models::entry_harness::http;
    use crate::models::lines_harness as lines;

    #[test]
    fn create_form_draws_marked_grids_and_saves_them_atomically() {
        let mut page = lines::open(&lines::edit());
        let grid = lines::grid(&page);
        assert_eq!(grid["status"], "ready", "{grid}");
        assert_eq!(grid["draft"], true);
        let columns: Vec<&str> = grid["columns"]
            .as_array()
            .expect("columns")
            .iter()
            .filter_map(|column| column["field"].as_str())
            .collect();
        assert_eq!(columns, ["product", "qty"]);
        lines::number(&mut page, "A-1");
        let first = lines::add_line(&mut page, None, "Bolt", "2");
        lines::add_line(&mut page, Some(&first), "Washer", "4");
        // A blank row is not sent.
        lines::line_event(&mut page, "addRow", serde_json::json!({}));
        let grid = lines::grid(&page);
        assert_eq!(
            grid["totals"]["cells"][1]["text"], "⟦number:6|digits=3⟧",
            "{grid}"
        );
        assert!(http(&page.effects, "POST").is_empty(), "rows write nothing");
        let effects = lines::submit(&mut page);
        let posts = http(&effects, "POST");
        assert_eq!(posts.len(), 1, "{effects:?}");
        let post = posts[0];
        assert_eq!(post["path"], "/api/operations");
        assert_eq!(
            post["headers"]["Content-Type"],
            "application/vnd.api+json; ext=\"https://jsonapi.org/ext/atomic\""
        );
        assert!(post["headers"]["Idempotency-Key"].is_string());
        assert_eq!(
            post["body"],
            serde_json::json!({"atomic:operations": [
                {"op": "add", "data": {"type": "orders", "lid": "p", "attributes": {"number": "A-1"}}},
                {"op": "add", "data": {"type": "lines", "lid": "n1",
                    "attributes": {"product": "Bolt", "qty": 2, "position": 1024},
                    "relationships": {"order": {"data": {"type": "orders", "lid": "p"}}}}},
                {"op": "add", "data": {"type": "lines", "lid": "n2",
                    "attributes": {"product": "Washer", "qty": 4, "position": 1024},
                    "relationships": {"order": {"data": {"type": "orders", "lid": "p"}},
                        "parent": {"data": {"type": "lines", "lid": "n1"}}}}}
            ]})
        );
        let done = page.answer(
            &post["id"].clone(),
            200,
            serde_json::json!({"atomic:results": [
                {"data": {"type": "orders", "id": "o1"}},
                {"data": {"type": "lines", "id": "l1"},
                    "meta": {"validationWarnings": [{"rule": "w", "message": "Check this"}]}},
                {"data": {"type": "lines", "id": "l2"},
                    "meta": {"validationWarnings": [{"rule": "w", "message": "Check this"}]}}
            ]}),
        );
        let toasts = done
            .iter()
            .filter(|effect| effect["kind"] == "toast" && effect["text"] == "Check this")
            .count();
        assert_eq!(toasts, 1, "{done:?}");
        let navigate = done.iter().find(|effect| effect["kind"] == "navigate");
        assert!(
            navigate.is_some_and(|effect| effect.to_string().contains("o1")),
            "{done:?}"
        );
    }

    #[test]
    fn a_form_with_no_lines_posts_as_today() {
        let mut edit = lines::edit();
        edit.as_object_mut().expect("edit").remove("minRows");
        let mut page = lines::open(&edit);
        lines::number(&mut page, "A-1");
        let effects = lines::submit(&mut page);
        let posts = http(&effects, "POST");
        assert_eq!(posts[0]["path"], "/api/orders", "{effects:?}");
        assert!(posts[0]["headers"].get("Idempotency-Key").is_none());
    }

    #[test]
    fn edit_form_draws_no_draft_grid() {
        let mut props = lines::form_props();
        props["id"] = serde_json::json!("o1");
        let page = lines::open_props(
            lines::server(&lines::edit()),
            lines::manifest(true),
            props,
            false,
            false,
        );
        // An edit is today's single node: no definition read for lines, no grid.
        assert!(page.node("kn.related-list").is_null());
        assert!(
            !page
                .effects
                .iter()
                .any(|effect| effect["path"] == "/api/collection-definitions/lines")
        );
    }

    #[test]
    fn lines_need_create_permission() {
        let mut page = lines::open_props(
            lines::server(&lines::edit()),
            lines::manifest(false),
            lines::form_props(),
            false,
            false,
        );
        assert_eq!(lines::grid(&page)["status"], "hidden");
        // `minRows` cannot be met: the form says so and sends nothing.
        assert_eq!(
            lines::form(&page)["blocked"],
            "You may not add the required Lines"
        );
        lines::number(&mut page, "A-1");
        let effects = lines::submit(&mut page);
        assert!(http(&effects, "POST").is_empty(), "{effects:?}");
    }

    #[test]
    fn line_checks_run_before_the_request() {
        let mut page = lines::open(&lines::edit());
        lines::number(&mut page, "A-1");
        // `minRows` first.
        let effects = lines::submit(&mut page);
        assert!(http(&effects, "POST").is_empty());
        assert_eq!(lines::grid(&page)["problem"], "Lines: add at least 1");
        // A required field and a rule, each at its cell; the parent's own error too.
        let first = lines::add_line(&mut page, None, "", "1");
        lines::add_line(&mut page, None, "Nut", "0");
        lines::line_event(
            &mut page,
            "cellChange",
            serde_json::json!({"key": first, "field": "qty", "value": "3"}),
        );
        lines::line_event(&mut page, "saveRow", serde_json::json!({"key": first}));
        let effects = lines::submit(&mut page);
        assert!(http(&effects, "POST").is_empty(), "{effects:?}");
        let rows = lines::grid(&page)["rows"].clone();
        assert_eq!(
            rows[0]["problems"]["cells"]["product"], "product is required.",
            "{rows}"
        );
        assert_eq!(
            rows[1]["problems"]["cells"]["qty"]
                .as_str()
                .or_else(|| rows[1]["problems"]["row"][0].as_str()),
            Some("Quantity must be positive"),
            "{rows}"
        );
        // The first invalid row opens at its cell and takes focus.
        assert_eq!(rows[0]["editing"]["field"], "product");
        let focus = effects.iter().find(|effect| effect["kind"] == "focus");
        assert_eq!(focus.expect("focus")["field"], "product");
    }

    /// Kn-dev spec p2/34 R5a: what a refused field's collapsed sections do.
    #[test]
    fn a_refused_field_opens_its_collapsed_sections_and_takes_focus() {
        let focused = |effects: &[Value]| {
            effects
                .iter()
                .filter(|effect| effect["kind"] == "focus")
                .map(|effect| (effect["node"].clone(), effect["field"].clone()))
                .collect::<Vec<_>>()
        };
        let number = || vec![(Value::from("form"), Value::from("number"))];
        for stored in [false, true] {
            let mut page = lines::open_sections(stored, false);
            lines::number(&mut page, "A-1");
            assert_eq!(lines::collapsed(&page), [true, true, true]);
            let effects = lines::submit(&mut page);
            let post = http(&effects, "POST")[0].clone();
            assert!(focused(&effects).is_empty(), "{effects:?}");
            let effects = page.answer(
                &post["id"].clone(),
                422,
                serde_json::json!({"errors": [{"status": "422", "code": "VALIDATION_RULE",
                    "detail": "is taken", "source": {"pointer": "/data/attributes/number"}}]}),
            );
            assert_eq!(focused(&effects), number());
            // The sections around the field, not their neighbour; the preference is not written.
            assert_eq!(lines::collapsed(&page), [false, false, true]);
            assert!(http(&effects, "PATCH").is_empty() && http(&effects, "POST").is_empty());

            // A summary link after the user closed the section again.
            page.event("kn.record-section", "toggle", serde_json::json!({}));
            assert_eq!(lines::collapsed(&page), [true, false, true]);
            let link = serde_json::json!({"field": "number"});
            let effects = page.event("kn.record-form", "focusField", link);
            assert_eq!(focused(&effects), number());
            assert_eq!(lines::collapsed(&page), [false, false, true]);
            // Only a field with an error is one.
            let other = serde_json::json!({"field": "secret"});
            let effects = page.event("kn.record-form", "focusField", other);
            assert!(focused(&effects).is_empty(), "{effects:?}");
        }
    }

    /// A refused submit goes back to the wizard step of the field, whose sections it opens.
    #[test]
    fn a_refused_wizard_opens_the_sections_of_the_step_it_returns_to() {
        let mut page = lines::open_sections(false, true);
        lines::number(&mut page, "A-1");
        page.event("kn.wizard", "next", serde_json::json!({}));
        assert!(lines::collapsed(&page).is_empty(), "the second step");
        let effects = page.event("kn.wizard", "submit", serde_json::json!({}));
        let post = http(&effects, "POST")[0].clone();
        let effects = page.answer(
            &post["id"].clone(),
            422,
            serde_json::json!({"errors": [{"status": "422", "code": "VALIDATION_RULE",
                "detail": "is taken", "source": {"pointer": "/data/attributes/number"}}]}),
        );
        assert!(effects.iter().any(|effect| effect["field"] == "number"));
        assert_eq!(lines::collapsed(&page), [false, false, true]);
    }

    /// A client check's refusal opens them too.
    #[test]
    fn a_client_refusal_opens_collapsed_sections() {
        let mut page = lines::open_sections(false, false);
        let effects = lines::submit(&mut page);
        assert!(http(&effects, "POST").is_empty(), "{effects:?}");
        assert!(effects.iter().any(|effect| effect["kind"] == "focus"));
        assert_eq!(lines::collapsed(&page), [false, false, true]);
    }

    #[test]
    fn add_stops_at_max_operations() {
        let mut manifest = lines::manifest(true);
        manifest["settings"] = serde_json::json!({"atomic.max-operations": 3});
        let mut page = lines::open_props(
            lines::server(&lines::edit()),
            manifest,
            lines::form_props(),
            false,
            false,
        );
        lines::add_line(&mut page, None, "A", "1");
        lines::add_line(&mut page, None, "B", "1");
        let grid = lines::grid(&page);
        assert!(grid.get("add").is_none(), "{grid}");
        assert_eq!(grid["addUnavailable"], "At most 2 lines");
        lines::line_event(&mut page, "addRow", serde_json::json!({}));
        assert_eq!(lines::grid(&page)["rows"].as_array().map(Vec::len), Some(2));
    }

    #[test]
    fn preview_submit_is_inert() {
        let mut page = lines::open_props(
            lines::server(&lines::edit()),
            lines::manifest(true),
            lines::form_props(),
            false,
            true,
        );
        lines::number(&mut page, "A-1");
        lines::add_line(&mut page, None, "Bolt", "1");
        let effects = lines::submit(&mut page);
        assert!(http(&effects, "POST").is_empty(), "{effects:?}");
        assert!(effects.iter().any(|effect| effect["kind"] == "inert"));
    }

    #[test]
    fn a_refused_save_maps_errors_and_keeps_the_key_until_definitive() {
        let mut page = lines::open(&lines::edit());
        lines::number(&mut page, "A-1");
        let first = lines::add_line(&mut page, None, "Bolt", "2");
        lines::add_line(&mut page, Some(&first), "Washer", "4");
        let send = |page: &mut crate::models::entry_harness::Page| {
            let effects = lines::submit(page);
            http(&effects, "POST")[0].clone()
        };
        let lost = send(&mut page);
        page.answer(&lost["id"].clone(), 503, serde_json::json!({}));
        let again = send(&mut page);
        assert_eq!(
            again["headers"]["Idempotency-Key"],
            lost["headers"]["Idempotency-Key"]
        );
        page.answer(
            &again["id"].clone(),
            422,
            serde_json::json!({"errors": [{"status": "422", "code": "VALIDATION_FAILED",
                "detail": "Too long",
                "source": {"pointer": "/atomic:operations/1/data/attributes/product"}}]}),
        );
        let rows = lines::grid(&page)["rows"].clone();
        assert_eq!(
            rows[0]["problems"]["cells"]["product"], "Too long",
            "{rows}"
        );
        assert_eq!(rows[0]["editing"]["field"], "product");
        assert_eq!(rows[1]["notChecked"], "Not checked", "{rows}");
        let next = send(&mut page);
        assert_ne!(
            next["headers"]["Idempotency-Key"],
            lost["headers"]["Idempotency-Key"]
        );
        page.answer(
            &next["id"].clone(),
            409,
            serde_json::json!({"errors": [{"status": "409", "code": "IDEMPOTENCY_KEY_REUSED",
                "source": {"header": "Idempotency-Key"}}]}),
        );
        assert_eq!(
            lines::form(&page)["summary"]["items"][0]["text"],
            "An earlier save went through",
            "{}",
            lines::form(&page)
        );
    }

    #[test]
    fn rows_move_cancel_and_delete() {
        let mut page = lines::open(&lines::edit());
        let first = lines::add_line(&mut page, None, "A", "1");
        let second = lines::add_line(&mut page, None, "B", "1");
        let keys = |page: &crate::models::entry_harness::Page| -> Vec<String> {
            lines::grid(page)["rows"]
                .as_array()
                .expect("rows")
                .iter()
                .filter_map(|row| row["key"].as_str().map(str::to_owned))
                .collect()
        };
        lines::line_event(&mut page, "moveUp", serde_json::json!({"key": second}));
        assert_eq!(keys(&page), [second.clone(), first.clone()]);
        lines::line_event(
            &mut page,
            "editCell",
            serde_json::json!({"key": first, "field": "qty"}),
        );
        lines::line_event(
            &mut page,
            "cellChange",
            serde_json::json!({"key": first, "field": "qty", "value": "9"}),
        );
        lines::line_event(&mut page, "cancelRow", serde_json::json!({"key": first}));
        assert_eq!(
            lines::grid(&page)["totals"]["cells"][1]["text"],
            "⟦number:2|digits=3⟧"
        );
        // A new row never kept goes with its cancel.
        lines::line_event(&mut page, "addRow", serde_json::json!({}));
        lines::line_event(&mut page, "cancelRow", serde_json::json!({"key": "n3"}));
        lines::add_line(&mut page, Some(&first), "C", "1");
        lines::line_event(&mut page, "delete", serde_json::json!({"key": first}));
        assert_eq!(keys(&page), [second]);
    }

    use serde_json::json;

    use super::*;

    #[test]
    fn a_picklist_offers_what_its_dependency_permits() {
        let field = json!({"picklist": {"values": [
            {"value": "a", "label": "A"}, {"value": "b"}, {"value": "c", "active": false}],
            "dependency": {"field": "kind", "mapping": {"x": ["a"]}}}});
        let values = json!({"kind": "x"})
            .as_object()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            picklist_options(&field, &json!("c"), &values),
            json!([{"value": "a", "label": "A", "disabled": false}, {"value": "c", "label": "c", "disabled": true}])
        );
    }

    #[test]
    fn a_blank_write_only_field_keeps_its_value_on_an_edit() {
        let field = json!({"writeOnly": true});
        assert!(keeps_blank(true, &field, &json!("")));
        assert!(!keeps_blank(false, &field, &json!("")));
        assert!(!keeps_blank(true, &field, &json!("x")));
    }

    // ---- conditional fields (kn-dev spec p8/13 R17–R19) ----

    /// Steps of `kn.record-form.conditional.json`: the definition, the record, the create form's
    /// changes and submit, the edit form's country change and Save.
    const DEFINITION: usize = 4;
    const RECORD: usize = 5;
    const CREATE_COUNTRY_US: usize = 7;
    const CREATE_COUNTRY_GB: usize = 9;
    const CREATE_SUBMIT: usize = 11;
    const EDIT_COUNTRY_GB: usize = 13;
    const EDIT_SAVE: usize = 14;

    /// The conditional fixture with `edit` applied to it, and its `now`.
    fn conditional(edit: impl FnOnce(&mut Value)) -> (Value, String) {
        load("conditional", edit)
    }

    /// The fixture `kn.record-form.<part>.json` with `edit` applied to it, and its `now`.
    fn load(part: &str, edit: impl FnOnce(&mut Value)) -> (Value, String) {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/render/models/kn.record-form.{part}.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let mut fixture: Value =
            serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json");
        edit(&mut fixture);
        let now = fixture["context"]["now"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        (fixture, now)
    }

    fn core_of(fixture: &Value) -> crate::UiCore {
        crate::UiCore::new(
            &fixture["catalog"],
            fixture["manifest"].clone(),
            fixture["context"].clone(),
        )
    }

    /// Replays steps `from..=to`; the last step's effects.
    fn replay(
        core: &mut crate::UiCore,
        fixture: &Value,
        now: &str,
        steps: std::ops::RangeInclusive<usize>,
    ) -> Vec<Value> {
        let mut effects = Vec::new();
        for index in steps {
            effects = core
                .handle(&fixture["steps"][index]["input"], Some(now))
                .effects;
        }
        effects
    }

    /// The model of the node `id` in the session's tree.
    fn model(core: &crate::UiCore, id: &str) -> Value {
        fn find<'a>(value: &'a Value, id: &str) -> Option<&'a Value> {
            match value {
                Value::Object(map)
                    if map.get("id") == Some(&Value::from(id)) && map.contains_key("key") =>
                {
                    Some(value)
                }
                Value::Object(map) => map.values().find_map(|each| find(each, id)),
                Value::Array(items) => items.iter().find_map(|each| find(each, id)),
                _ => None,
            }
        }
        let tree = core.tree("s1").expect("the session");
        find(tree, id)
            .map(|node| node["model"].clone())
            .unwrap_or_else(|| panic!("no node {id}"))
    }

    fn flat_fields(core: &crate::UiCore) -> Vec<String> {
        model(core, "create")["fields"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|control| control["field"].as_str().map(str::to_owned))
            .collect()
    }

    fn sent(effects: &[Value], method: &str) -> Value {
        effects
            .iter()
            .find(|effect| effect["kind"] == "http" && effect["method"] == method)
            .unwrap_or_else(|| panic!("no {method} in {effects:?}"))["body"]["data"]["attributes"]
            .clone()
    }

    // ---- blocks with a condition (kn-dev spec p8/24 R8, R18) ----

    /// Whether the tree holds the node `id`.
    fn drawn(core: &crate::UiCore, id: &str) -> bool {
        core.tree("s1")
            .expect("the session")
            .to_string()
            .contains(&format!("\"view-node-{id}\""))
    }

    /// Sends the control `node` a change, as the edit form of `kn.record-form.visible-when.json`.
    fn change(core: &mut crate::UiCore, now: &str, node: &str, value: &str) {
        let input = json!({"kind": "event", "session": "s1", "generation": "2", "node": node,
                           "name": "change", "payload": {"value": value}});
        core.handle(&input, Some(now));
    }

    fn save(core: &mut crate::UiCore, now: &str) -> Vec<Value> {
        let input = json!({"kind": "event", "session": "s1", "generation": "2", "node": "save",
                           "name": "click"});
        core.handle(&input, Some(now)).effects
    }

    #[test]
    fn visible_when_follows_live_values() {
        let (fixture, now) = load("visible-when", |_| {});
        let mut core = core_of(&fixture);
        replay(&mut core, &fixture, &now, 0..=RECORD);
        assert!(drawn(&core, "us") && drawn(&core, "gb"));
        change(&mut core, &now, "c-country", "GB");
        assert!(!drawn(&core, "us"), "in the same step");
        change(&mut core, &now, "c-name", "Hide");
        assert!(!drawn(&core, "gb") && !drawn(&core, "c-nhs"));
        change(&mut core, &now, "c-name", "Alpha");
        assert!(drawn(&core, "gb"));
    }

    /// R18: a hidden control keeps its value, which the save sends, and no client check reads it.
    #[test]
    fn visible_when_keeps_hidden_values() {
        let (fixture, now) = load("visible-when", |fixture| {
            let definition = &mut fixture["steps"][2]["input"]["result"]["body"]["data"]["attributes"]
                ["definition"];
            definition["nodes"][1]["slots"]["sections"][1]["visibleWhen"] = json!("name <> 'Hide'");
        });
        // The required SSN is cleared: while its section shows, the save is refused.
        let mut core = core_of(&fixture);
        replay(&mut core, &fixture, &now, 0..=RECORD);
        change(&mut core, &now, "c-ssn", "");
        assert!(
            save(&mut core, &now)
                .iter()
                .all(|effect| effect["kind"] != "http")
        );
        // Hidden, it is not checked, and the dirty value is sent: the server decides.
        change(&mut core, &now, "c-name", "Hide");
        assert!(!drawn(&core, "c-ssn"));
        let body = sent(&save(&mut core, &now), "PATCH");
        assert_eq!(body["name"], "Hide");
        assert_eq!(body.get("ssn"), Some(&Value::Null), "{body}");
    }

    #[test]
    fn condition_tracks_live_values() {
        let (fixture, now) = conditional(|_| {});
        let mut core = core_of(&fixture);
        replay(&mut core, &fixture, &now, 0..=RECORD);
        // No country yet: a blank condition does not apply.
        assert_eq!(flat_fields(&core), ["name", "country"]);
        // The edit form's record is US: ssn is drawn, nhsNumber is not, nor its section.
        assert_eq!(model(&core, "c-ssn")["status"], "ready");
        assert_eq!(model(&core, "c-nhs"), json!({"status": "notApplicable"}));
        assert_eq!(model(&core, "us")["shows"], true);
        assert_eq!(model(&core, "gb")["shows"], false);

        replay(&mut core, &fixture, &now, RECORD + 1..=CREATE_COUNTRY_US);
        assert_eq!(flat_fields(&core), ["name", "country", "ssn"], "flip in");
        replay(
            &mut core,
            &fixture,
            &now,
            CREATE_COUNTRY_US + 1..=CREATE_COUNTRY_GB,
        );
        assert_eq!(
            flat_fields(&core),
            ["name", "country", "nhsNumber"],
            "flip out"
        );
        // A create holds nothing stored: no notice.
        assert!(model(&core, "create").get("notices").is_none());

        replay(
            &mut core,
            &fixture,
            &now,
            CREATE_COUNTRY_GB + 1..=EDIT_COUNTRY_GB,
        );
        assert_eq!(model(&core, "c-ssn"), json!({"status": "notApplicable"}));
        assert_eq!(model(&core, "c-nhs")["status"], "ready");
        assert_eq!(
            model(&core, "us")["shows"],
            false,
            "a section none of whose fields applies"
        );
        assert_eq!(model(&core, "gb")["shows"], true);
    }

    #[test]
    fn uncompilable_condition_applies() {
        for condition in [
            "country = ",
            "NOPE(country)",
            "country",
            "unknownField = 'US'",
        ] {
            let (fixture, now) = conditional(|fixture| {
                fixture["steps"][DEFINITION]["input"]["result"]["body"]["data"]["attributes"]["fields"]
                    [2]["applicableWhen"] = Value::from(condition);
            });
            let mut core = core_of(&fixture);
            replay(&mut core, &fixture, &now, 0..=CREATE_COUNTRY_GB);
            // Neither compiles to a BOOLEAN here: ssn applies whatever the country, and the
            // server decides. nhsNumber's condition still tracks the country.
            assert_eq!(
                flat_fields(&core),
                ["name", "country", "ssn", "nhsNumber"],
                "{condition}"
            );
        }
        // One that compiles but fails to evaluate applies too.
        let (fixture, now) = conditional(|fixture| {
            fixture["steps"][DEFINITION]["input"]["result"]["body"]["data"]["attributes"]["fields"]
                [2]["applicableWhen"] = Value::from("1 / 0 > 1");
        });
        let mut core = core_of(&fixture);
        replay(&mut core, &fixture, &now, 0..=RECORD);
        assert_eq!(flat_fields(&core), ["name", "country", "ssn"]);
    }

    #[test]
    fn submit_clears_fields_that_stop_applying() {
        let (fixture, now) = conditional(|_| {});
        let mut core = core_of(&fixture);
        // The create: ssn was typed while it applied, then stopped applying. Its required check
        // is skipped and the POST leaves it out.
        let effects = replay(&mut core, &fixture, &now, 0..=CREATE_SUBMIT);
        assert_eq!(
            sent(&effects, "POST"),
            json!({"country": "GB", "name": "Beta", "nhsNumber": "9434765919"})
        );
        // The edit: the notice shows as soon as ssn stops applying, before any save.
        replay(
            &mut core,
            &fixture,
            &now,
            CREATE_SUBMIT + 1..=EDIT_COUNTRY_GB,
        );
        assert_eq!(
            model(&core, "edit")["notices"],
            json!([{"field": "ssn", "text": "SSN no longer applies and will be cleared"}])
        );
        // The PATCH clears it; nhsNumber, blank and untouched, is not sent.
        let effects = replay(&mut core, &fixture, &now, EDIT_SAVE..=EDIT_SAVE);
        assert_eq!(
            sent(&effects, "PATCH"),
            json!({"country": "GB", "ssn": null})
        );

        // Back to US before saving: nothing is cleared and the notice goes.
        let (fixture, now) = conditional(|_| {});
        let mut core = core_of(&fixture);
        replay(&mut core, &fixture, &now, 0..=EDIT_COUNTRY_GB);
        let mut back = fixture["steps"][EDIT_COUNTRY_GB]["input"].clone();
        back["payload"]["value"] = Value::from("US");
        core.handle(&back, Some(&now));
        assert!(model(&core, "edit").get("notices").is_none());
        let effects = replay(&mut core, &fixture, &now, EDIT_SAVE..=EDIT_SAVE);
        assert_eq!(sent(&effects, "PATCH"), json!({"country": "US"}));
    }

    /// Kn-dev spec p6/09 C18: a `kn.file-input` inside a form is that form's control of its
    /// `field`. Its model is `kn.record-control`'s, the form's checks take its overrides, and its
    /// `change` is the form's, so the value is held and sent like any other.
    #[test]
    fn a_file_input_is_its_forms_control() {
        fn retype(value: &mut Value) {
            match value {
                Value::Object(map) if map.get("id") == Some(&Value::from("c-country")) => {
                    map.insert("type".into(), Value::from(FILE_INPUT_KEY));
                    map.insert(
                        "props".into(),
                        json!({"field": "country", "label": "Upload"}),
                    );
                }
                Value::Object(map) => map.values_mut().for_each(retype),
                Value::Array(items) => items.iter_mut().for_each(retype),
                _ => {}
            }
        }
        let (fixture, now) = conditional(|fixture| {
            let mut entry = fixture["catalog"]
                .as_array()
                .and_then(|entries| entries.iter().find(|entry| entry["key"] == CONTROL_KEY))
                .cloned()
                .expect("the control's entry");
            entry["key"] = Value::from(FILE_INPUT_KEY);
            entry["props"]["properties"]["accept"] = json!({"type": "string"});
            if let Some(entries) = fixture["catalog"].as_array_mut() {
                entries.push(entry);
            }
            retype(&mut fixture["steps"][2]["input"]["result"]["body"]["data"]);
        });
        let mut core = core_of(&fixture);
        replay(&mut core, &fixture, &now, 0..=RECORD);
        let control = model(&core, "c-country");
        assert_eq!(control["status"], "ready", "{control}");
        assert_eq!(control["field"], "country");
        assert_eq!(control["label"], "Upload", "the node's own label");
        assert_eq!(control["value"], "US");

        // The edit form's change on the file input: the form holds it, ssn stops applying, and
        // Save sends it.
        replay(
            &mut core,
            &fixture,
            &now,
            CREATE_SUBMIT + 1..=EDIT_COUNTRY_GB,
        );
        assert_eq!(model(&core, "c-country")["value"], "GB");
        assert_eq!(model(&core, "c-ssn"), json!({"status": "notApplicable"}));
        let effects = replay(&mut core, &fixture, &now, EDIT_SAVE..=EDIT_SAVE);
        assert_eq!(
            sent(&effects, "PATCH"),
            json!({"country": "GB", "ssn": null})
        );
    }

    #[test]
    fn a_chained_condition_follows_the_field_it_reads() {
        let schema = json!({"formulaTimeZone": "UTC", "fields": [
            {"name": "country", "type": "string"},
            {"name": "ssn", "type": "string", "applicableWhen": "country = 'US'"},
            {"name": "ssnNote", "type": "string", "applicableWhen": "NOT(ISBLANK(ssn))"},
        ]});
        let types = FieldTypes::default();
        let catalog = std::collections::BTreeMap::new();
        let manifest = json!({});
        let context = json!({});
        let cells = crate::models::data_table::CellMemo::default();
        let env = Env {
            currencies: &[],
            read_only: false,
            compact: false,
            catalog: &catalog,
            manifest: &manifest,
            messages: None,
            now: "2026-03-31T12:00:00Z",
            time_zone: "UTC",
            week_start: 1,
            slug: "acme",
            context: &context,
            locale: &crate::format::FixtureLocale,
            cells: &cells,
        };
        let values = |country: &str| {
            json!({"country": country, "ssn": "123-45-6789", "ssnNote": null})
                .as_object()
                .cloned()
                .unwrap_or_default()
        };
        assert!(not_applying(&env, &schema, &types, &values("US")).is_empty());
        // ssn does not apply, so the form clears it, so its note does not apply either.
        assert_eq!(
            not_applying(&env, &schema, &types, &values("GB")),
            ["ssn", "ssnNote"]
        );
    }

    // ---- derived values and the saved event (kn-dev spec p8/16 R19–R26) ----

    /// Steps of `kn.record-form.derived.json`.
    const DERIVED_READY: usize = 5;
    const DERIVED_QUANTITY: usize = 7;
    const DERIVED_STALE: usize = 9;
    const DERIVED_LOOKUP: usize = 10;
    const DERIVED_NAME: usize = 11;
    const DERIVED_SUBMIT: usize = 12;
    /// Steps of `kn.record-form.saved.json`.
    const SAVED_READY: usize = 4;
    const SAVED_FORGED: usize = 5;
    const SAVED_NAME: usize = 6;
    const SAVED_SUBMIT: usize = 7;
    const SAVED_ANSWER: usize = 8;

    /// The render answer's view definition of a fixture.
    fn definition_of(fixture: &mut Value) -> &mut Value {
        &mut fixture["steps"][2]["input"]["result"]["body"]["data"]["attributes"]["definition"]
    }

    /// The flat control of `field` in the node `id`'s model.
    fn control_of(core: &crate::UiCore, id: &str, field: &str) -> Value {
        model(core, id)["fields"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|control| control["field"] == field)
            .cloned()
            .unwrap_or_else(|| panic!("no control {field}"))
    }

    fn event_input(node: &str, name: &str, payload: Value) -> Value {
        json!({"kind": "event", "session": "s1", "generation": "2", "node": node,
            "name": name, "payload": payload})
    }

    fn kinds(effects: &[Value]) -> Vec<String> {
        effects
            .iter()
            .filter(|effect| effect["kind"] != "timer")
            .map(|effect| match effect["kind"].as_str() {
                Some("toast") => format!("toast {}", effect["text"].as_str().unwrap_or_default()),
                Some("navigate") => {
                    format!("navigate {}", effect["route"].as_str().unwrap_or_default())
                }
                Some("http") => format!("http {}", effect["method"].as_str().unwrap_or_default()),
                other => other.unwrap_or_default().to_owned(),
            })
            .collect()
    }

    /// The text node `id`'s text in the session's tree.
    fn text_of(core: &crate::UiCore, id: &str) -> Value {
        fn find(value: &Value, id: &str) -> Option<Value> {
            match value {
                Value::Object(map) if map.get("id") == Some(&Value::from(id)) => {
                    map.get("text").cloned()
                }
                Value::Object(map) => map.values().find_map(|each| find(each, id)),
                Value::Array(items) => items.iter().find_map(|each| find(each, id)),
                _ => None,
            }
        }
        find(core.tree("s1").expect("the session"), id).unwrap_or(Value::Null)
    }

    #[test]
    fn derivation_follows_live_values() {
        let (fixture, now) = load("derived", |_| {});
        let mut core = core_of(&fixture);
        replay(&mut core, &fixture, &now, 0..=DERIVED_READY);
        // No price yet: the lookup reads nothing, so listPrice is blank and netTotal is 0.
        assert_eq!(control_of(&core, "create", "listPrice")["value"], "");
        let net = control_of(&core, "create", "netTotal");
        assert_eq!(
            (&net["value"], &net["readOnly"]),
            (&json!("0"), &json!(true))
        );
        assert_eq!(
            control_of(&core, "create", "listPrice").get("readOnly"),
            None
        );

        // The quantity while the lookup is out: netTotal reads listPrice, which waits.
        replay(
            &mut core,
            &fixture,
            &now,
            DERIVED_READY + 1..=DERIVED_QUANTITY,
        );
        assert_eq!(control_of(&core, "create", "netTotal")["value"], "0");
        // The stale answer of the first price changes nothing.
        replay(
            &mut core,
            &fixture,
            &now,
            DERIVED_QUANTITY + 1..=DERIVED_STALE,
        );
        assert_eq!(control_of(&core, "create", "listPrice")["value"], "");
        // The latest answer: listPrice, then netTotal from it.
        replay(&mut core, &fixture, &now, DERIVED_LOOKUP..=DERIVED_LOOKUP);
        assert_eq!(control_of(&core, "create", "listPrice")["value"], "12.5");
        assert_eq!(control_of(&core, "create", "netTotal")["value"], "37.5");
        // Another quantity derives netTotal at once: the lookup has answered.
        core.handle(
            &event_input(
                "create",
                "change",
                json!({"field": "quantity", "value": "4"}),
            ),
            Some(&now),
        );
        assert_eq!(control_of(&core, "create", "netTotal")["value"], "50");
        // An expression that does not compile leaves its value: the server decides.
        replay(&mut core, &fixture, &now, DERIVED_NAME..=DERIVED_NAME);
        assert_eq!(control_of(&core, "create", "code")["value"], "");
    }

    #[test]
    fn submit_leaves_derived_fields_to_the_server() {
        let (fixture, now) = load("derived", |_| {});
        let mut core = core_of(&fixture);
        let effects = replay(&mut core, &fixture, &now, 0..=DERIVED_SUBMIT);
        // listPrice is the derivation's own, netTotal and code are not editable.
        assert_eq!(
            sent(&effects, "POST"),
            json!({"name": "Widget", "quantity": 3})
        );
    }

    #[test]
    fn an_edit_of_an_editable_derived_field_is_sent() {
        let (fixture, now) = load("derived", |_| {});
        let mut core = core_of(&fixture);
        replay(&mut core, &fixture, &now, 0..=DERIVED_NAME);
        core.handle(
            &event_input(
                "create",
                "change",
                json!({"field": "listPrice", "value": "10"}),
            ),
            Some(&now),
        );
        // The user's own listPrice is sent; netTotal follows it in the preview, and is left out.
        assert_eq!(control_of(&core, "create", "netTotal")["value"], "30");
        let effects = replay(&mut core, &fixture, &now, DERIVED_SUBMIT..=DERIVED_SUBMIT);
        assert_eq!(
            sent(&effects, "POST"),
            json!({"listPrice": 10, "name": "Widget", "quantity": 3})
        );

        // A later derivation of it puts it back to the derivation's own.
        let (fixture, now) = load("derived", |_| {});
        let mut core = core_of(&fixture);
        replay(&mut core, &fixture, &now, 0..=DERIVED_READY);
        core.handle(
            &event_input(
                "create",
                "change",
                json!({"field": "listPrice", "value": "10"}),
            ),
            Some(&now),
        );
        replay(
            &mut core,
            &fixture,
            &now,
            DERIVED_READY + 1..=DERIVED_SUBMIT,
        );
        assert_eq!(control_of(&core, "create", "listPrice")["value"], "12.5");
    }

    #[test]
    fn a_renderer_saved_is_dropped() {
        let (fixture, now) = load("saved", |_| {});
        let mut core = core_of(&fixture);
        replay(&mut core, &fixture, &now, 0..=SAVED_READY);
        let before = core.tree("s1").cloned();
        let effects = replay(&mut core, &fixture, &now, SAVED_FORGED..=SAVED_FORGED);
        assert!(effects.is_empty(), "{effects:?}");
        assert_eq!(core.tree("s1").cloned(), before, "no state written");
        assert_eq!(text_of(&core, "shown"), "");
    }

    #[test]
    fn wired_saved_replaces_detail_navigation() {
        let (fixture, now) = load("saved", |_| {});
        let mut core = core_of(&fixture);
        let effects = replay(&mut core, &fixture, &now, 0..=SAVED_ANSWER);
        // The saved toast, then saved's own navigate with the id written first; no
        // records.detail.
        assert_eq!(kinds(&effects), ["toast Saved.", "navigate items.detail"]);
        assert_eq!(effects[1]["params"], json!({"id": "r9"}));
        assert_eq!(text_of(&core, "shown"), "r9");

        // Not wired: the form follows routes.detail, and savedState is still written.
        let (fixture, now) = load("saved", |fixture| {
            definition_of(fixture)["nodes"][0]["events"] = json!({});
        });
        let mut core = core_of(&fixture);
        let effects = replay(&mut core, &fixture, &now, 0..=SAVED_ANSWER);
        assert_eq!(kinds(&effects), ["navigate records.detail"]);
        assert_eq!(text_of(&core, "shown"), "r9");
    }

    #[test]
    fn a_create_with_return_to_goes_back_to_that_record() {
        let unwired = |return_to: &str| {
            let return_to = return_to.to_owned();
            let (fixture, now) = load("saved", move |fixture| {
                definition_of(fixture)["nodes"][0]["events"] = json!({});
                fixture["steps"][0]["input"]["target"]["query"] = json!({"returnTo": return_to});
            });
            let mut core = core_of(&fixture);
            let effects = replay(&mut core, &fixture, &now, 0..=SAVED_ANSWER);
            (kinds(&effects), effects)
        };

        let (seen, effects) = unwired(r#"{"collection":"projects","id":"p1"}"#);
        assert_eq!(seen, ["toast Saved.", "navigate records.detail"]);
        assert_eq!(
            effects[1]["params"],
            json!({"collection": "projects", "id": "p1"})
        );

        // Anything but a record's collection and id is ignored.
        for bad in [
            r#""/elsewhere""#,
            r#"{"collection":"projects"}"#,
            "nonsense",
        ] {
            let (seen, effects) = unwired(bad);
            assert_eq!(seen, ["navigate records.detail"], "{bad}");
            assert_eq!(effects[0]["params"]["id"], "r9", "{bad}");
        }
    }

    #[test]
    fn saved_runs_after_the_submitting_run() {
        let (page, _) = load("page", |_| {});
        let button = page["catalog"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| entry["key"] == "kn.button")
            .cloned()
            .expect("kn.button");
        let (fixture, now) = load("saved", |fixture| {
            fixture["catalog"]
                .as_array_mut()
                .expect("catalog")
                .push(button);
            let definition = definition_of(fixture);
            definition["actions"]["save"] = json!({"kind": "submitForm", "nodeId": "create"});
            definition["actions"]["done"] =
                json!({"kind": "toast", "severity": "success", "message": "Done."});
            definition["nodes"].as_array_mut().expect("nodes").push(
                json!({"kind": "component", "id": "go", "type": "kn.button",
                    "componentVersion": "1.1.0", "props": {}, "slots": {},
                    "events": {"click": ["save", "done"]}}),
            );
        });
        let mut core = core_of(&fixture);
        replay(&mut core, &fixture, &now, 0..=SAVED_NAME);
        let effects = core
            .handle(&event_input("go", "click", Value::Null), Some(&now))
            .effects;
        assert_eq!(kinds(&effects), ["http POST"]);
        // The submitting run ends (its toast), then saved runs.
        let effects = replay(&mut core, &fixture, &now, SAVED_ANSWER..=SAVED_ANSWER);
        assert_eq!(
            kinds(&effects),
            ["toast Saved.", "toast Done.", "navigate items.detail"]
        );
    }

    /// Kn-dev spec p8/28 R20 on `kn.record-form.saved-in-drawer.json`: a form in a drawer with no
    /// wired `saved` closes the drawer after saving, not navigating; a wired one decides itself.
    #[test]
    fn saved_in_a_drawer_closes_it() {
        let has = |core: &crate::UiCore, id: &str| {
            format!("{}", core.tree("s1").expect("tree")["root"])
                .contains(&format!("\"id\":\"{id}\""))
        };
        let (fixture, now) = load("saved-in-drawer", |_| {});
        let mut core = core_of(&fixture);
        // Through the typed name and Save: the POST is out, the drawer is open.
        replay(&mut core, &fixture, &now, 0..=7);
        assert!(has(&core, "side"));
        let tree = core.tree("s1").expect("tree").clone();
        // Order-independent: the member order of a JSON object depends on serde_json's features.
        let compact = tree.to_string();
        assert!(
            compact.contains(r#""close":true"#) && compact.contains(r#""cancel":{"#),
            "{tree}"
        );
        let effects = replay(&mut core, &fixture, &now, 8..=8);
        assert_eq!(kinds(&effects), ["toast Saved."], "{effects:?}");
        assert!(!has(&core, "side"), "the drawer closed");

        // A wired `saved` runs as today and decides for itself: the drawer stays open.
        let (fixture, now) = load("saved-in-drawer", |fixture| {
            let definition = definition_of(fixture);
            definition["actions"]["after"] =
                json!({"kind": "toast", "message": "Done", "severity": "success"});
            definition["nodes"][1]["slots"]["children"][0]["events"] = json!({"saved": ["after"]});
        });
        let mut core = core_of(&fixture);
        replay(&mut core, &fixture, &now, 0..=7);
        let effects = replay(&mut core, &fixture, &now, 8..=8);
        assert_eq!(
            kinds(&effects),
            ["toast Saved.", "toast Done"],
            "{effects:?}"
        );
        assert!(has(&core, "side"));
    }

    #[test]
    fn preview_raises_no_saved() {
        let (fixture, now) = load("saved", |fixture| {
            fixture["steps"][0]["input"]["preview"] = Value::Bool(true);
        });
        let mut core = core_of(&fixture);
        let effects = replay(&mut core, &fixture, &now, 0..=SAVED_SUBMIT);
        // The save is inert: no POST, so no saved and no state.
        assert_eq!(kinds(&effects), ["inert"]);
        assert_eq!(effects[0]["action"], "submitForm");
        assert_eq!(text_of(&core, "shown"), "");
    }

    #[test]
    fn bound_value_starts_a_create() {
        let (page, _) = load("page", |_| {});
        let button = page["catalog"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| entry["key"] == "kn.button")
            .cloned()
            .expect("kn.button");
        let (fixture, now) = load("saved", |fixture| {
            fixture["catalog"]
                .as_array_mut()
                .expect("catalog")
                .push(button);
            let definition = definition_of(fixture);
            definition["state"]["draft"] =
                json!({"schema": {"type": "string", "maxLength": 40}, "default": "Preset"});
            definition["actions"]["other"] =
                json!({"kind": "setState", "name": "draft", "value": "Other"});
            definition["nodes"][0]["props"]["fieldControls"] =
                json!({"name": {"value": {"$state": "draft"}}});
            definition["nodes"].as_array_mut().expect("nodes").push(
                json!({"kind": "component", "id": "go", "type": "kn.button",
                    "componentVersion": "1.1.0", "props": {}, "slots": {},
                    "events": {"click": ["other"]}}),
            );
        });
        let mut core = core_of(&fixture);
        replay(&mut core, &fixture, &now, 0..=SAVED_READY);
        assert_eq!(control_of(&core, "create", "name")["value"], "Preset");
        // A later change of the binding does not touch the form, nor restart it.
        let effects = core
            .handle(&event_input("go", "click", Value::Null), Some(&now))
            .effects;
        assert!(kinds(&effects).is_empty(), "{effects:?}");
        assert_eq!(control_of(&core, "create", "name")["value"], "Preset");
        let effects = replay(&mut core, &fixture, &now, SAVED_SUBMIT..=SAVED_SUBMIT);
        assert_eq!(sent(&effects, "POST"), json!({"name": "Preset"}));

        // A value counts as the user's (R20): the create's start does not derive it, a
        // derivation reading it does, and it is sent.
        let (fixture, now) = load("derived", |fixture| {
            definition_of(fixture)["nodes"][0]["props"]["fieldControls"] =
                json!({"listPrice": {"value": "7"}});
        });
        let mut core = core_of(&fixture);
        replay(&mut core, &fixture, &now, 0..=DERIVED_READY);
        assert_eq!(control_of(&core, "create", "listPrice")["value"], "7");
        assert_eq!(control_of(&core, "create", "netTotal")["value"], "0");
        replay(
            &mut core,
            &fixture,
            &now,
            DERIVED_QUANTITY..=DERIVED_QUANTITY,
        );
        assert_eq!(control_of(&core, "create", "netTotal")["value"], "21");
        let effects = replay(&mut core, &fixture, &now, DERIVED_NAME..=DERIVED_SUBMIT);
        assert_eq!(
            sent(&effects, "POST"),
            json!({"listPrice": 7, "name": "Widget", "quantity": 3})
        );
    }

    /// Formats a zero as `Intl` does in `en-US` and `de-DE`'s places: `€0`, `0%`, `0 kg`.
    struct AffixLocale;

    impl crate::Locale for AffixLocale {
        fn format(&self, spec: &Value) -> String {
            let value = spec["value"].as_str().unwrap_or_default();
            match spec["kind"].as_str() {
                Some("currency") => match spec["currency"].as_str() {
                    Some("EUR") => format!("€{value}"),
                    Some("SEK") => format!("{value}\u{a0}kr"),
                    Some(code) => format!("{code}\u{a0}{value}"),
                    None => value.to_owned(),
                },
                Some("percent") => format!("{value}%"),
                Some("unit") => format!("{value} kg"),
                _ => value.to_owned(),
            }
        }

        fn plural(&self, _: &str) -> String {
            "other".to_owned()
        }
    }

    /// Kn-dev spec p8/14 R26: a currency control shows its code's symbol where the locale puts it
    /// (the typed companion code first, else the display format's), a percent `%`, a unit amount
    /// its short unit; a plain number none; the typed text stays as typed.
    #[test]
    fn currency_control_has_affix() {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/render/models/kn.record-form.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let mut fixture: Value =
            serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json");
        // The rows come from the served read alone, never the manifest (spec p10/03 R35).
        fixture["steps"][5]["input"]["result"]["body"]["data"] = Value::Array(
            [
                ("EUR", 2, "Euro", "€", true),
                ("SEK", 2, "Krona", "kr", true),
                ("JPY", 0, "Yen", "¥", true),
                ("DEM", 2, "Mark", "DM", false),
            ]
            .map(|(code, exponent, name, symbol, active)| {
                json!({"type": "currencies", "id": code, "attributes": {"code": code,
                    "exponent": exponent, "name": name, "symbol": symbol, "active": active}})
            })
            .into(),
        );
        // The fixture's field types answer a `money` entry; this test names it as the field type is.
        for step in fixture["steps"].as_array_mut().into_iter().flatten() {
            for entry in step["input"]["result"]["body"]["data"]
                .as_array_mut()
                .into_iter()
                .flatten()
            {
                if entry["id"] == "money" {
                    entry["attributes"] =
                        json!({"key": "MONEY", "renderer": "money", "storageType": "money"});
                    entry["id"] = json!("MONEY");
                }
            }
        }
        let fields = fixture["steps"][4]["input"]["result"]["body"]["data"]["attributes"]["fields"]
            .as_array_mut()
            .expect("fields");
        fields.push(json!({"name": "price", "type": "MONEY",
            "money": {"currency": {"mode": "fixed", "code": "EUR"}}}));
        fields.push(json!({"name": "cost", "type": "MONEY",
            "money": {"currency": {"mode": "variable", "allowed": ["SEK", "JPY", "DEM"]}}}));
        fields.push(
            json!({"name": "share", "type": "number", "display": {"format": {"kind": "percent"}}}),
        );
        fields.push(json!({"name": "weight", "type": "decimal",
            "display": {"format": {"kind": "unit", "unit": "kilogram"}}}));
        let now = fixture["context"]["now"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let mut core = crate::UiCore::with_locale(
            &fixture["catalog"],
            fixture["manifest"].clone(),
            fixture["context"].clone(),
            Box::new(AffixLocale),
        );
        for step in fixture["steps"].as_array().into_iter().flatten().take(6) {
            core.handle(&step["input"], Some(&now));
        }
        let control = |core: &crate::UiCore, name: &str| -> Value {
            let tree = core.tree("s1").expect("the session");
            let mut found = Value::Null;
            let mut stack = vec![&tree["root"]];
            while let Some(node) = stack.pop() {
                if node["key"] == "kn.record-form" {
                    found = node["model"]["fields"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|control| control["field"] == name)
                        .cloned()
                        .unwrap_or(Value::Null);
                }
                for children in node["slots"]
                    .as_object()
                    .into_iter()
                    .flat_map(|slots| slots.values())
                {
                    stack.extend(children.as_array().into_iter().flatten());
                }
            }
            found
        };
        assert_eq!(
            control(&core, "price")["affix"],
            json!({"start": "€"}),
            "{}",
            control(&core, "price")
        );
        assert_eq!(control(&core, "share")["affix"], json!({"end": "%"}));
        assert_eq!(control(&core, "weight")["affix"], json!({"end": "kg"}));
        assert_eq!(control(&core, "amount").get("affix"), None);
        // A fixed field shows its code, not editable; its amount takes the exponent.
        let price = control(&core, "price");
        assert_eq!(price["renderer"], json!("money"));
        assert_eq!(price["money"]["editable"], json!(false));
        assert_eq!(price["money"]["code"], json!("EUR"));
        assert_eq!(
            price["money"]["amount"],
            json!({"step": "0.01", "digits": 2})
        );
        // A variable field picks among the active currencies its `allowed` names, and has no
        // affix or digits until one is chosen.
        let cost = control(&core, "cost");
        assert_eq!(cost["money"]["editable"], json!(true));
        let codes: Vec<&str> = cost["money"]["currencies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["code"].as_str())
            .collect();
        assert_eq!(codes, ["SEK", "JPY"]);
        assert_eq!(cost["money"]["amount"], Value::Null);
        assert_eq!(cost.get("affix"), None);
        let change = |core: &mut crate::UiCore, field: &str, value: Value| {
            core.handle(
                &json!({"kind": "event", "session": "s1", "generation": "2", "node": "form", "name": "change",
                    "payload": {"field": field, "value": value}}),
                Some(&now),
            );
        };
        // The typed code gives the affix and the digits; the typed amount stays as typed.
        change(
            &mut core,
            "cost",
            json!({"amount": "1234.50", "currency": "SEK"}),
        );
        let cost = control(&core, "cost");
        assert_eq!(cost["affix"], json!({"end": "kr"}), "{cost}");
        assert_eq!(
            cost["value"],
            json!({"amount": "1234.50", "currency": "SEK"})
        );
        assert_eq!(cost["money"]["amount"]["digits"], json!(2));
        // A digit beyond the exponent is refused as typed: the amount stays as it was.
        change(
            &mut core,
            "cost",
            json!({"amount": "1234.505", "currency": "SEK"}),
        );
        assert_eq!(
            control(&core, "cost")["value"],
            json!({"amount": "1234.50", "currency": "SEK"})
        );
        // JPY has no fraction.
        change(
            &mut core,
            "cost",
            json!({"amount": "1234", "currency": "JPY"}),
        );
        assert_eq!(
            control(&core, "cost")["money"]["amount"],
            json!({"step": "1", "digits": 0})
        );
        change(
            &mut core,
            "cost",
            json!({"amount": "1234.5", "currency": "JPY"}),
        );
        assert_eq!(control(&core, "cost")["value"]["amount"], json!("1234"));
    }

    // ---- kn-dev spec p8/22: pickers from metadata ----

    /// The pickers fixture up to its form being ready, after `edit`.
    fn pickers(edit: impl FnOnce(&mut Value)) -> crate::UiCore {
        let (fixture, now) = load("pickers", edit);
        let mut core = core_of(&fixture);
        replay(&mut core, &fixture, &now, 0..=6);
        core
    }

    #[test]
    fn a_target_the_caller_cannot_read_keeps_the_text_box() {
        let core = pickers(|fixture| {
            fixture["manifest"]["principal"]["permissions"]["objectPermissions"]["kinds"] =
                json!({"canRead": false});
        });
        assert_eq!(control_of(&core, "form", "kind")["renderer"], "text");
    }

    #[test]
    fn a_composite_key_keeps_the_text_box() {
        let core = pickers(|fixture| {
            fixture["steps"][5]["input"]["result"]["body"]["data"]["attributes"]["schema"]["x-kn-natural-key"] =
                json!(["code", "label"]);
        });
        assert_eq!(control_of(&core, "form", "kind")["renderer"], "text");
    }

    #[test]
    fn a_scoped_key_keeps_the_text_box() {
        let core = pickers(|fixture| {
            fixture["steps"][4]["input"]["result"]["body"]["data"]["attributes"]["schema"]["properties"]
                ["kind"]["x-kn-ref"]["within"] = json!("self");
        });
        assert_eq!(control_of(&core, "form", "kind")["renderer"], "text");
    }

    #[test]
    fn a_stored_value_outside_the_enum_stays_offered() {
        let field = json!({"name": "status", "enum": ["a", "b"]});
        assert_eq!(
            super::enum_options(&field, "text", &json!("c")),
            Some(json!([
                {"value": "a", "label": "a", "disabled": false},
                {"value": "b", "label": "b", "disabled": false},
                {"value": "c", "label": "c", "disabled": true},
            ]))
        );
        assert_eq!(super::enum_options(&field, "integer", &json!("a")), None);
        assert_eq!(
            super::enum_options(&json!({"enum": []}), "text", &json!("a")),
            None
        );
    }

    // ---- kn-dev spec p9/13 R14: choices from a named list ----

    /// The fixture `kn.record-form<suffix>.json` with `fieldControls.owner` set to `control` and
    /// the catalog's prop schema widened to take it, as `kn.record-form` 1.5.0's does.
    fn choices_fixture(suffix: &str, control: &Value) -> (Value, String) {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/render/models/kn.record-form{suffix}.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let mut fixture: Value =
            serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json");
        for entry in fixture["catalog"].as_array_mut().into_iter().flatten() {
            if entry["key"] == "kn.record-form" {
                let properties = &mut entry["props"]["properties"]["fieldControls"]["additionalProperties"]
                    ["properties"];
                properties["choicesFrom"] =
                    json!({"type": "string", "pattern": "^/api/[a-z][a-z0-9-]*$"});
                properties["choicesLabel"] = json!({"type": "string"});
            }
        }
        definition_of(&mut fixture)["nodes"][0]["props"]["fieldControls"]["owner"] =
            control.clone();
        let now = fixture["context"]["now"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        (fixture, now)
    }

    /// The create fixture with choices, replayed through its definition's answer.
    fn create_with_choices(control: &Value) -> crate::UiCore {
        let (fixture, now) = choices_fixture("", control);
        let mut core = core_of(&fixture);
        replay(&mut core, &fixture, &now, 0..=4);
        core
    }

    fn search(core: &mut crate::UiCore, text: &str) -> Vec<Value> {
        core.handle(
            &event_input("form", "search", json!({"field": "owner", "text": text})),
            Some("2026-01-01T00:00:00Z"),
        )
        .effects
    }

    fn reads(effects: &[Value]) -> Vec<(String, Value)> {
        effects
            .iter()
            .filter(|effect| effect["kind"] == "http")
            .map(|effect| {
                (
                    effect["path"].as_str().unwrap_or_default().to_owned(),
                    effect["query"].clone(),
                )
            })
            .collect()
    }

    fn answer(core: &mut crate::UiCore, effects: &[Value], body: Value) -> Vec<Value> {
        let id = effects
            .iter()
            .find(|effect| effect["kind"] == "http")
            .and_then(|effect| effect["id"].as_str())
            .expect("a read")
            .to_owned();
        let input = json!({"kind": "answer", "id": id, "result": {"status": 200,
            "headers": {"Content-Type": "application/vnd.api+json"}, "body": body}});
        core.handle(&input, Some("2026-01-01T00:00:00Z")).effects
    }

    fn reference(core: &crate::UiCore) -> Value {
        control_of(core, "form", "owner")["reference"].clone()
    }

    fn profiles() -> Value {
        json!({"data": [
            {"type": "assignable-users", "id": "u1", "attributes": {"name": "Uma", "displayName": "Uma (ops)"}},
            {"type": "assignable-users", "id": "u2", "attributes": {"name": "Ola", "displayName": "Ola (sales)"}},
            {"type": "assignable-users", "id": "u3", "attributes": {"name": "Bruno"}}
        ], "meta": {"page": {"number": 1, "size": 200, "total": 3, "totalPages": 1}}})
    }

    #[test]
    fn choices_from_a_named_list() {
        let mut core = create_with_choices(&json!({"choicesFrom": "/api/assignable-users"}));
        let effects = search(&mut core, "");
        // One read of the named list, never the target collection or its definition.
        assert_eq!(
            reads(&effects),
            vec![(
                "/api/assignable-users".to_owned(),
                json!([["page[size]", "200"]])
            )]
        );
        assert_eq!(reference(&core)["status"], "loading");
        let effects = answer(&mut core, &effects, profiles());
        assert!(reads(&effects).is_empty(), "{effects:?}");
        let control = reference(&core);
        assert_eq!(control["status"], "ready");
        assert_eq!(
            control["options"],
            json!([{"value": "u1", "label": "Uma"}, {"value": "u2", "label": "Ola"},
                {"value": "u3", "label": "Bruno"}])
        );
        // A path past the prop schema's pattern refuses the node: no form, no read.
        let mut core = create_with_choices(&json!({"choicesFrom": "/api/a/b"}));
        assert!(reads(&search(&mut core, "um")).is_empty());
        let tree = core.tree("s1").expect("the session").to_string();
        assert!(tree.contains("VIEW_PROPS_INVALID"), "{tree}");
    }

    #[test]
    fn choices_filter_locally() {
        let mut core = create_with_choices(&json!({"choicesFrom": "/api/assignable-users"}));
        let effects = search(&mut core, "UM");
        answer(&mut core, &effects, profiles());
        // The search typed before the answer is applied to it.
        assert_eq!(
            reference(&core)["options"],
            json!([{"value": "u1", "label": "Uma"}])
        );
        // Later searches read nothing.
        let effects = search(&mut core, "a");
        assert!(reads(&effects).is_empty(), "{effects:?}");
        assert_eq!(
            reference(&core)["options"],
            json!([{"value": "u1", "label": "Uma"}, {"value": "u2", "label": "Ola"}])
        );
        search(&mut core, "zz");
        assert_eq!(reference(&core)["options"], json!([]));
        assert_eq!(reference(&core)["status"], "ready");
        // Picking one shows its label.
        core.handle(
            &event_input("form", "change", json!({"field": "owner", "value": "u2"})),
            Some("2026-01-01T00:00:00Z"),
        );
        search(&mut core, "");
        assert_eq!(reference(&core)["selectedLabel"], "Ola");
    }

    #[test]
    fn choices_label_names_the_attribute() {
        let mut core = create_with_choices(
            &json!({"choicesFrom": "/api/assignable-users", "choicesLabel": "displayName"}),
        );
        let effects = search(&mut core, "");
        answer(&mut core, &effects, profiles());
        // A row without the attribute is labelled by its id.
        assert_eq!(
            reference(&core)["options"],
            json!([{"value": "u1", "label": "Uma (ops)"}, {"value": "u2", "label": "Ola (sales)"},
                {"value": "u3", "label": "u3"}])
        );
    }

    #[test]
    fn choices_past_200_say_so() {
        let mut core = create_with_choices(&json!({"choicesFrom": "/api/assignable-users"}));
        let plain = reference(&core)["placeholder"].clone();
        let effects = search(&mut core, "");
        let rows: Vec<Value> = (0..200)
            .map(|n| json!({"type": "assignable-users", "id": format!("u{n}"), "attributes": {"name": format!("User {n}")}}))
            .collect();
        answer(
            &mut core,
            &effects,
            json!({"data": rows, "meta": {"page": {"number": 1, "size": 200, "total": 250, "totalPages": 2}}}),
        );
        let control = reference(&core);
        assert_eq!(control["options"].as_array().map(Vec::len), Some(200));
        assert_eq!(control["options"][0]["value"], "u0", "served order");
        assert_ne!(control["placeholder"], plain, "{control}");
        assert!(
            control["placeholder"]
                .as_str()
                .is_some_and(|text| text.contains("choicesTruncated")),
            "{control}"
        );
        // A list that fits says nothing.
        let mut core = create_with_choices(&json!({"choicesFrom": "/api/assignable-users"}));
        let effects = search(&mut core, "");
        answer(&mut core, &effects, profiles());
        assert_eq!(reference(&core)["placeholder"], plain);
    }

    /// The edit fixture with an owner control in its section, choices on, through the record's
    /// answer; the effects of that answer.
    fn edit_with_choices(record: Value) -> (crate::UiCore, Vec<Value>) {
        let (mut fixture, now) =
            choices_fixture(".edit", &json!({"choicesFrom": "/api/assignable-users"}));
        let children = &mut definition_of(&mut fixture)["nodes"][0]["slots"]["sections"][0]["slots"]
            ["children"];
        children.as_array_mut().expect("children").push(json!({
            "componentVersion": "1.0.0", "events": {}, "id": "c-owner", "kind": "component",
            "props": {"field": "owner"}, "slots": {}, "type": "kn.record-control"}));
        fixture["steps"][5]["input"]["result"]["body"] = record;
        let mut core = core_of(&fixture);
        replay(&mut core, &fixture, &now, 0..=3);
        let effects = replay(&mut core, &fixture, &now, 4..=4);
        let record_read = effects
            .iter()
            .find(|effect| effect["kind"] == "http")
            .cloned()
            .expect("the record read");
        assert_eq!(record_read["path"], "/api/items/r1");
        assert!(
            !record_read["query"].to_string().contains("owner"),
            "no include of a choices field: {record_read}"
        );
        let effects = replay(&mut core, &fixture, &now, 5..=5);
        (core, effects)
    }

    fn stored_record() -> Value {
        json!({"data": {"type": "items", "id": "r1", "attributes": {"name": "Alpha"},
            "relationships": {"owner": {"data": {"type": "users", "id": "u9"},
                "meta": {"label": "Vera"}}}}})
    }

    #[test]
    fn stored_value_outside_choices_keeps_label() {
        let (mut core, _) = edit_with_choices(stored_record());
        assert_eq!(
            model(&core, "c-owner")["reference"]["selectedLabel"],
            "Vera"
        );
        let effects = core
            .handle(
                &event_input("form", "search", json!({"field": "owner", "text": ""})),
                Some("2026-01-01T00:00:00Z"),
            )
            .effects;
        answer(&mut core, &effects, profiles());
        let control = model(&core, "c-owner")["reference"].clone();
        // u9 is not among the choices: it stays selected, with its served label.
        assert_eq!(control["selectedLabel"], "Vera", "{control}");
        assert_eq!(model(&core, "c-owner")["value"], "u9");
        assert_eq!(control["options"].as_array().map(Vec::len), Some(3));
    }

    #[test]
    fn choices_from_skips_the_target_read() {
        let (_, effects) = edit_with_choices(stored_record());
        // No `GET /api/users…` and no users definition for the label.
        assert!(reads(&effects).is_empty(), "{effects:?}");
        // Without choices the same record reads its target's definition for the label.
        let (fixture, now) = load("edit", |_| {});
        let mut core = core_of(&fixture);
        let effects = replay(&mut core, &fixture, &now, 0..=5);
        assert!(!reads(&effects).is_empty());
    }
}
