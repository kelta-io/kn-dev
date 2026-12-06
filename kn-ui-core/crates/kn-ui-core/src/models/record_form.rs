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
//! Kept per node: `phase`, `record`, `etag`, `recordStatus`, `recordError`, `plain`, `values`
//! (control values by field), `dirty`, `errors` (`{field: {type, message}}`), `summary`,
//! `failure`, `conflict`, `submits`, `run` (the `submitForm` run that waits), `shown` (the client
//! rules already shown), `search:<field>` (a reference control's options), `notApplicable` (the
//! fields that do not apply) and `clears` (those an edit sends as `null`).

use core_formula::{
    CompiledFormula, Engine, Environment, FieldSchema, FieldType, Limits, ValueType,
};
use serde_json::{Map, Value};

use crate::controller::{Catalog, Controller, Env, encode_component};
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
use crate::models::record_detail::{collection_of, record_of, references_of, schema_types};
use crate::models::record_list::{error_of, link, read_reference_targets, route_name};
use crate::models::record_write::{self, SaveError};

pub(crate) const KEY: &str = "kn.record-form";
pub(crate) const CONTROL_KEY: &str = "kn.record-control";
/// The keys that are a form's field control when they name a `field` (kn-dev spec p2/45 R5): the
/// form's checks take their `label`, `help` (a value input's `description`) and `required`.
pub(crate) const FIELD_CONTROLS: [&str; 5] = [
    CONTROL_KEY,
    "kn.toggle-input",
    "kn.slider-input",
    "kn.tag-input",
    "kn.scan-input",
];
const RECORD_STEP: &str = "record";
const SAVE_STEP: &str = "save";
const SEARCH_STEP: &str = "search:";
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

fn local_object(controller: &Controller, node: &str, name: &str) -> Map<String, Value> {
    controller
        .local(node, name)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

fn local_strings(controller: &Controller, node: &str, name: &str) -> Vec<String> {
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
            search(controller, io, node, props, &field, &text);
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

/// The fields the caller may change on this form, in definition order.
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
        .filter(|field| is_editable(field, schema, env, update))
        .cloned()
        .collect()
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
    let Some(values) = starting_values(controller, env, node, props) else {
        return;
    };
    controller.set_local(io, node, "values", Value::Object(values));
    controller.set_local(io, node, "dirty", Value::Array(Vec::new()));
    controller.set_local(io, node, "errors", Value::Null);
    refresh_applicability(controller, io, env, node, props);
}

/// Whether `before` and `after` differ only in `fieldControls.<field>.value` (kn-dev spec p8/18
/// R7): a bound starting value that changed, which never restarts the form.
pub(crate) fn only_starting_values(
    before: &Map<String, Value>,
    after: &Map<String, Value>,
) -> bool {
    let strip = |props: &Map<String, Value>| {
        let mut props = props.clone();
        if let Some(controls) = props
            .get_mut("fieldControls")
            .and_then(Value::as_object_mut)
        {
            for control in controls.values_mut() {
                if let Some(control) = control.as_object_mut() {
                    control.remove("value");
                }
            }
        }
        props
    };
    strip(before) == strip(after)
}

/// A create form's bound starting value changed (R7): each field the user has not changed takes
/// the new value; a value the user typed stays. An edit ignores `value`.
pub(crate) fn starting_values_changed(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    if record_of(controller, node).is_some() || controller.local(node, "values").is_none() {
        return;
    }
    let Some(fresh) = starting_values(controller, env, node, props) else {
        return;
    };
    let dirty = local_strings(controller, node, "dirty");
    let mut values = local_object(controller, node, "values");
    for (name, value) in fresh {
        if !dirty.contains(&name) {
            values.insert(name, value);
        }
    }
    controller.set_local(io, node, "values", Value::Object(values));
    refresh_applicability(controller, io, env, node, props);
}

/// The form's starting values: the record's on an edit; on a create each field's
/// `fieldControls.<field>.value` (a literal, or a binding the view resolved, kn-dev spec p8/18
/// R6, R7), else its default. A binding that resolved to nothing leaves the default.
fn starting_values(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) -> Option<Map<String, Value>> {
    let (schema, types) = schema_types(controller, props)?;
    let record = record_of(controller, node);
    let mut values = Map::new();
    for field in editable_fields(controller, env, node, &schema, props) {
        let name = name_of(&field).to_owned();
        let renderer = renderer_of(&field, &types);
        let (value, companions) = match &record {
            Some(record) => (
                field_value(record, &name).cloned().unwrap_or(Value::Null),
                companion_values(&field, companions_of(&field, &types), record),
            ),
            None => (
                props
                    .get("fieldControls")
                    .and_then(|controls| controls.get(&name))
                    .and_then(|control| control.get("value"))
                    .or_else(|| field.get("default"))
                    .cloned()
                    .unwrap_or(Value::Null),
                // Every companion part starts empty, so each has its control (`field-<name>-<suffix>`).
                companion_values(&field, companions_of(&field, &types), &Value::Null),
            ),
        };
        values.insert(
            name,
            to_control_value(renderer, &value, &companions, env.time_zone),
        );
    }
    Some(values)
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
                let fields: Vec<Value> =
                    visible_fields(&schema, env).into_iter().cloned().collect();
                read_reference_targets(controller, io, node, &fields, &page);
            }
            crate::models::signature::context_ready(controller, io, env, node);
        }
        SAVE_STEP => save_answered(controller, io, env, node, &props, reply),
        _ if step.starts_with(SEARCH_STEP) => search_answered(controller, io, node, step, reply),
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
            let options: Vec<Value> = document["data"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|record| {
                    object([
                        ("value", record["id"].clone()),
                        ("label", Value::from(display_value(record, schema))),
                    ])
                })
                .collect();
            search["options"] = Value::Array(options);
            search["status"] = Value::from("ready");
        }
        None => search["status"] = Value::from("error"),
    }
    controller.set_local(io, node, step, search);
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
fn keeps_blank(update: bool, field: &Value, value: &Value) -> bool {
    update
        && field["writeOnly"] == Value::Bool(true)
        && match value {
            Value::Null => true,
            Value::String(text) => text.is_empty(),
            _ => false,
        }
}

fn check(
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
fn formula_type(field: &Value, types: &FieldTypes) -> ValueType {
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
        Some("json" | "bytes" | "vector") => ValueType::Json,
        _ => ValueType::Text,
    }
}

/// The schema's fields as `core-formula` types them, every one nullable.
fn formula_schema(schema: &Value, types: &FieldTypes) -> FieldSchema {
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
struct RuleFailure {
    rule: String,
    message: String,
    field: Option<String>,
    error: bool,
}

/// `failedClientRules`: the definition's rules that fail for `values`, in the schema's
/// `formulaTimeZone`. A compile or evaluation error skips the rule (the server decides).
fn failed_rules(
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
fn rule_values(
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
fn applying(fields: &[Value], off: &[String]) -> Vec<Value> {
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

/// The write of the form (`writeOf`): create sends every non-null value and companion; an edit
/// the changed fields only, but a blank write-only field.
fn write_of(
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

fn toast(io: &mut Io, severity: &str, text: String) {
    io.push(object([
        ("kind", Value::from("toast")),
        ("severity", Value::from(severity)),
        ("text", Value::from(text)),
    ]));
}

fn focus(io: &mut Io, node: &str, field: &str) {
    io.push(object([
        ("kind", Value::from("focus")),
        ("node", Value::from(node)),
        ("field", Value::from(field)),
    ]));
}

fn error_entry(kind: &str, message: String) -> Value {
    object([
        ("type", Value::from(kind)),
        ("message", Value::from(message)),
    ])
}

/// The first field in form order with an error gets focus (R19).
fn focus_first_invalid(controller: &Controller, io: &mut Io, node: &str, fields: &[Value]) {
    let errors = local_object(controller, node, "errors");
    let order: Vec<String> = fields
        .iter()
        .map(|field| name_of(field).to_owned())
        .collect();
    if let Some(name) = first_invalid_field(&order, |name| errors.contains_key(name)) {
        focus(io, node, name);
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
    let mut errors = Map::new();
    for field in &fields {
        let value = values.get(name_of(field)).unwrap_or(&Value::Null);
        if let Some(text) = check(env, field, &types, value, update) {
            errors.insert(name_of(field).to_owned(), error_entry("client", text));
        }
    }
    let invalid = !errors.is_empty();
    controller.set_local(io, node, "errors", Value::Object(errors));
    if invalid {
        focus_first_invalid(controller, io, node, &fields);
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
                Some(field) if fields.iter().any(|each| name_of(each) == field) => {
                    errors.insert(field.clone(), error_entry("rule", failure.message.clone()));
                }
                _ => rest.push(Value::from(failure.message.clone())),
            }
        }
        controller.set_local(io, node, "errors", Value::Object(errors));
        controller.set_local(io, node, "summary", Value::Array(rest));
        focus_first_invalid(controller, io, node, &fields);
        return Some(StepOutcome::Stop);
    }
    for failure in &failures {
        toast(io, "warning", failure.message.clone());
    }
    controller.set_local(
        io,
        node,
        "shown",
        Value::Array(
            failures
                .iter()
                .map(|failure| Value::from(failure.rule.as_str()))
                .collect(),
        ),
    );
    let collection = collection_of(&props).unwrap_or_default().to_owned();
    let dirty = local_strings(controller, node, "dirty");
    let mut attributes = write_of(env, &types, &fields, &values, &dirty, update);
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
        after_save(
            io,
            env,
            &props,
            &collection,
            id.as_deref().unwrap_or_default(),
        );
        return Some(StepOutcome::Done);
    }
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
    for field in all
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
        if let Some(field) = failure.field.filter(|field| names.contains(field))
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
    let Some((schema, types)) = schema_types(controller, props) else {
        return;
    };
    let collection = collection_of(props).unwrap_or_default().to_owned();
    // An error at a field that does not apply has no control: it goes to the summary.
    let fields = applying(
        &editable_fields(controller, env, node, &schema, props),
        &off_fields(controller, node),
    );
    if let Some(body) = reply
        .ok_body()
        .cloned()
        .or_else(|| matches!(reply, Reply::Answer { status: 204, .. }).then(Value::default))
    {
        // The server's warnings, but for those the client has shown.
        let shown = local_strings(controller, node, "shown");
        for warning in body["meta"]["validationWarnings"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let rule = str_of(warning, "rule").unwrap_or_default();
            if !shown.iter().any(|each| each == rule) {
                toast(
                    io,
                    "warning",
                    str_of(warning, "message").unwrap_or_default().to_owned(),
                );
            }
        }
        let id = str_of(&body["data"], "id")
            .map(str::to_owned)
            .or_else(|| {
                record_of(controller, node)
                    .and_then(|record| str_of(&record, "id").map(str::to_owned))
            })
            .unwrap_or_default();
        controller.set_local(io, node, "dirty", Value::Array(Vec::new()));
        after_save(io, env, props, &collection, &id);
        resume_run(controller, io, node, StepOutcome::Done);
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
    focus_first_invalid(controller, io, node, &fields);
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
    values.insert(field.to_owned(), value.clone());
    controller.set_local(io, node, "values", Value::Object(values));
    let mut dirty = local_strings(controller, node, "dirty");
    if !dirty.iter().any(|each| each == field) {
        dirty.push(field.to_owned());
        controller.set_local(io, node, "dirty", Value::from(dirty));
    }
    // R17: every change may move a field in or out of applying.
    refresh_applicability(controller, io, env, node, props);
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
    node: &str,
    props: &Map<String, Value>,
    field: &str,
    text: &str,
) {
    let Some(target) = props_target(controller, props, field) else {
        return;
    };
    let filters = props
        .get("fieldControls")
        .map_or(&Value::Null, |controls| &controls[field]["filter"])
        .clone();
    reference_search(controller, io, node, &target, field, text, &filters);
}

/// A reference field's search on `node` (the form's, or a detail's inline edit): `filters` are
/// `{field: value}` equalities added to the query. The step's local keeps `status`, `text`,
/// `target` and the `options`.
pub(crate) fn reference_search(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    target: &str,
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
            None => query.push(("filter[id][eq]".to_owned(), text.to_owned())),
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
                search(controller, io, node, props, &field, text);
            }
        }
        "submit" => {
            let _ = submit(controller, io, env, node, None);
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

/// Change events sent on a `kn.record-control` go to its form.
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
    if !matches!(name, "change" | "search") {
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
    let renderer = renderer_of(field, types);
    let values = local_object(controller, form, "values");
    let value = values.get(name).cloned().unwrap_or(Value::Null);
    let error = local_object(controller, form, "errors")
        .get(name)
        .and_then(|error| str_of(error, "message"))
        .map_or(Value::Null, Value::from);
    let mut model = object([
        ("field", Value::from(name)),
        ("label", Value::from(field_label(field))),
        ("renderer", Value::from(renderer)),
        ("value", value.clone()),
        ("error", error),
        (
            "required",
            Value::Bool(field["required"] == Value::Bool(true)),
        ),
        (
            "help",
            field.get("description").cloned().unwrap_or(Value::Null),
        ),
        (
            "disabled",
            Value::Bool(controller.block_busy(form, SAVE_STEP)),
        ),
    ]);
    // A write-only text is masked (spec p2/21 R12); on an edit a blank one keeps its value, so it
    // is not required.
    if field["writeOnly"] == Value::Bool(true) && MASKABLE.contains(&renderer) {
        model["writeOnly"] = Value::Bool(true);
        if record_of(controller, form).is_some() {
            model["keepsBlank"] = Value::Bool(true);
            model["required"] = Value::Bool(false);
            model["placeholder"] = Value::from(message(env, "blocks.form.keepBlank", &[]));
        }
    }
    // A decimal-stored number or amount is exact text, never a binary number input.
    if storage_of(field, types) == Some("decimal")
        && matches!(renderer, "number" | "percent" | "integer" | "currency")
    {
        model["decimal"] = Value::Bool(true);
    }
    match renderer {
        "picklist" | "multi_picklist" => {
            model["options"] = picklist_options(field, &value, &values);
            model["free"] = Value::Bool(field["picklist"]["restricted"] == Value::Bool(false));
        }
        "reference" => {
            // A hierarchical self lookup takes a tree picker (spec p2/42 R24).
            if field["hierarchical"] == Value::Bool(true) {
                model["hierarchical"] = Value::Bool(true);
            }
            model["reference"] = reference_model(controller, env, form, field, &value);
        }
        _ => {}
    }
    model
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
    let name = name_of(field);
    let target = str_of(&field["reference"], "target").unwrap_or_default();
    let search = controller.local(form, &format!("{SEARCH_STEP}{name}"));
    let selected = value.as_str().map(|id| {
        let record = record_of(controller, form);
        let references = references_of(controller, form);
        let label = record
            .as_ref()
            .filter(|record| field_value(record, name).and_then(Value::as_str) == Some(id))
            .and_then(|record| {
                crate::display::reference_of(&references, field, record)
                    .map(|reference| reference.label.clone())
            })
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
    object([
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
    ])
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
        model["fields"] = Value::Array(
            editable
                .iter()
                .map(|field| control_model(controller, env, node, field, &types))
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
    model["cancel"] = if cancel.is_null() {
        Value::Null
    } else {
        object([("label", text("blocks.form.cancel")), ("link", cancel)])
    };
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

/// `kn.record-control`: its form's control for one field, the value alone where the caller may
/// not change it (on an existing record), nothing for a field the caller may not read, and an
/// error for a field the collection lacks.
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
            ),
        ),
    ])
}

#[cfg(test)]
mod tests {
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
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/render/models/kn.record-form.conditional.json",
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
            read_only: false,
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
}
