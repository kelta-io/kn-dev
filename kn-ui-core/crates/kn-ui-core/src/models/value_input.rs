//! The value inputs of kn-dev spec p2/45 §B and §F: `kn.toggle-input`, `kn.slider-input`,
//! `kn.tag-input` (its options in `tag_input`) and `kn.scan-input`. Each writes exactly one of
//! (R5, R29):
//! - `state`: a view state entry, one commit per write (`boolean`, `integer`, `string-array`,
//!   `string`);
//! - `field`: a field of the enclosing `kn.record-form`, as a field control: its `change` goes to
//!   the form as `kn.record-control`'s does, so field security, client rules, `required` and the
//!   save's errors apply (p2/34), and the form's checks take the node's `label` and `required`.
//!
//! A node with both or neither, a `field` outside a form, or a field of a type the input does not
//! take draws `status: "invalid"` (`VIEW_PROP_INVALID` at the prop; core-views reports what the
//! props and the catalog decide before the view is served).
//!
//! Kept per node: `draft` (the slider's value while keys or a drag move it, committed after a
//! 300 ms pause or on release), `error` and `announce` (the scan's mismatch and its live text),
//! and `tag_input`'s own.

use serde_json::{Map, Value};

use crate::controller::{Controller, Env};
use crate::display::message;
use crate::fields::{FieldTypes, field_named, matches_pattern, renderer_of};
use crate::format::format_value;
use crate::io::Io;
use crate::json::{object, str_of};
use crate::models::record_detail::schema_types;
use crate::models::slider::{Range, number};
use crate::models::{record_form, tag_input};
use kn_value_format::Decimal;

pub(crate) const TOGGLE: &str = "kn.toggle-input";
pub(crate) const SLIDER: &str = "kn.slider-input";
pub(crate) const TAGS: &str = "kn.tag-input";
pub(crate) const SCAN: &str = "kn.scan-input";
/// The keys this module draws.
pub(crate) const KEYS: [&str; 4] = [TOGGLE, SLIDER, TAGS, SCAN];
/// The keyboard's pause before a slider commits (R8).
const SLIDER_PAUSE_MS: u64 = 300;
const COMMIT_STEP: &str = "commit";
const SCAN_STEP: &str = "scan";
/// The formats a scan asks for when the node names none (R29).
const DEFAULT_FORMATS: [&str; 3] = ["qr", "code-128", "ean-13"];

/// Where the value goes.
pub(crate) enum Target<'a> {
    State(&'a str),
    Field(&'a str),
    /// Both or neither (`VIEW_PROP_INVALID` at `prop`).
    Invalid(&'static str),
}

pub(crate) fn target(props: &Map<String, Value>) -> Target<'_> {
    let named = |name: &str| {
        props
            .get(name)
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
    };
    match (named("state"), named("field")) {
        (Some(state), None) => Target::State(state),
        (None, Some(field)) => Target::Field(field),
        (Some(_), Some(_)) => Target::Invalid("field"),
        (None, None) => Target::Invalid("state"),
    }
}

/// The field types each input takes (R5, R29).
fn accepts(key: &str, field_type: &str) -> bool {
    match key {
        TOGGLE => field_type == "BOOLEAN",
        SLIDER => matches!(
            field_type,
            "INTEGER" | "LONG" | "DOUBLE" | "PERCENT" | "MONEY"
        ),
        TAGS => matches!(field_type, "MULTI_PICKLIST" | "ARRAY"),
        SCAN => field_type == "STRING",
        _ => false,
    }
}

fn text_prop(props: &Map<String, Value>, name: &str) -> Option<String> {
    props.get(name).and_then(Value::as_str).map(str::to_owned)
}

fn invalid(env: &Env<'_>, prop: &str) -> Value {
    object([
        ("status", Value::from("invalid")),
        ("prop", Value::from(prop)),
        (
            "errorText",
            Value::from(message(env, "kn.value-input.invalid", &[])),
        ),
    ])
}

/// The field a field-mode node writes, from its form's definition: `(form, field, types)`.
pub(crate) fn form_field(
    controller: &Controller,
    node: &str,
    name: &str,
) -> Option<(String, Value, FieldTypes)> {
    let form = controller.ancestor(node, &[record_form::KEY])?;
    let form_props = controller.block_props(&form).cloned().unwrap_or_default();
    let (schema, types) = schema_types(controller, &form_props)?;
    let field = field_named(&schema, name)?.clone();
    Some((form, field, types))
}

/// The node's props as `kn.record-control` reads them: `description` is its `help`.
fn control_props(props: &Map<String, Value>) -> Map<String, Value> {
    let mut adapted = props.clone();
    if let Some(description) = props.get("description").filter(|value| value.is_string()) {
        adapted.insert("help".to_owned(), description.clone());
    }
    adapted
}

/// A form control's value as the input's: the toggle's boolean, the slider's number, the tags'
/// strings, the scan's text.
fn from_control(key: &str, renderer: &str, control: &Value) -> Value {
    match key {
        TOGGLE => Value::Bool(control == &Value::Bool(true)),
        SLIDER => {
            let text = if renderer == "money" {
                control.get("amount").cloned().unwrap_or(Value::Null)
            } else {
                control.clone()
            };
            match text.as_str().map(str::trim) {
                Some(text) if !text.is_empty() => {
                    Decimal::parse(text).map_or(Value::Null, |value| number(&value))
                }
                _ => Value::Null,
            }
        }
        TAGS => {
            let items = if renderer == "json" {
                control
                    .as_str()
                    .and_then(|text| serde_json::from_str::<Value>(text).ok())
                    .unwrap_or(Value::Null)
            } else {
                control.clone()
            };
            Value::Array(
                items
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|item| item.is_string())
                    .cloned()
                    .collect(),
            )
        }
        _ => match control.as_str() {
            Some(text) if !text.is_empty() => Value::from(text),
            _ => Value::Null,
        },
    }
}

/// The input's value as the form's control value (the inverse of [`from_control`]); `current` is
/// the control's value now, whose other parts (a money's currency) stay.
fn to_control(key: &str, renderer: &str, value: &Value, current: &Value) -> Value {
    match key {
        SLIDER => {
            let text = match value {
                Value::Null => String::new(),
                other => Decimal::from_json(other.get("amount").unwrap_or(other))
                    .map_or_else(String::new, |d| d.text()),
            };
            if renderer == "money" {
                let mut parts = current.as_object().cloned().unwrap_or_default();
                parts.insert("amount".to_owned(), Value::from(text));
                Value::Object(parts)
            } else {
                Value::from(text)
            }
        }
        TAGS if renderer == "json" => {
            Value::from(serde_json::to_string_pretty(value).unwrap_or_default())
        }
        SCAN => Value::from(value.as_str().unwrap_or_default()),
        _ => value.clone(),
    }
}

/// The shared part of the model: where the value comes from and what the form says of it.
fn base(
    controller: &Controller,
    node: &str,
    key: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    match target(props) {
        Target::Invalid(prop) => invalid(env, prop),
        Target::State(entry) => {
            let value = controller
                .state_value(entry)
                .cloned()
                .unwrap_or(Value::Null);
            let value = match key {
                TOGGLE => Value::Bool(value == Value::Bool(true)),
                TAGS if !value.is_array() => Value::Array(Vec::new()),
                _ => value,
            };
            object([
                ("status", Value::from("ready")),
                ("mode", Value::from("state")),
                (
                    "label",
                    Value::from(text_prop(props, "label").unwrap_or_default()),
                ),
                ("value", value),
                (
                    "required",
                    Value::Bool(props.get("required") == Some(&Value::Bool(true))),
                ),
                ("error", Value::Null),
                (
                    "help",
                    props.get("description").cloned().unwrap_or(Value::Null),
                ),
                (
                    "disabled",
                    Value::Bool(props.get("disabled") == Some(&Value::Bool(true))),
                ),
            ])
        }
        Target::Field(name) => {
            if controller.ancestor(node, &[record_form::KEY]).is_none() {
                return invalid(env, "field");
            }
            let control = record_form::control(controller, node, &control_props(props), env);
            match str_of(&control, "status") {
                Some("unknown") => return invalid(env, "field"),
                Some("ready" | "readOnly") => {}
                // Kn-dev spec p8/13 R18: an input has no `notApplicable`; it is not drawn either.
                Some("notApplicable") => return object([("status", Value::from("hidden"))]),
                _ => return control,
            }
            let Some((_, field, types)) = form_field(controller, node, name) else {
                return object([("status", Value::from("loading"))]);
            };
            if !accepts(key, str_of(&field, "type").unwrap_or_default()) {
                return invalid(env, "field");
            }
            if str_of(&control, "status") == Some("readOnly") {
                return object([
                    ("status", Value::from("readOnly")),
                    ("mode", Value::from("field")),
                    ("label", control["label"].clone()),
                    ("value", control["value"].clone()),
                ]);
            }
            let renderer = renderer_of(&field, &types);
            let disabled = control["disabled"] == Value::Bool(true)
                || props.get("disabled") == Some(&Value::Bool(true));
            object([
                ("status", Value::from("ready")),
                ("mode", Value::from("field")),
                ("label", control["label"].clone()),
                ("value", from_control(key, renderer, &control["value"])),
                ("required", control["required"].clone()),
                ("error", control["error"].clone()),
                ("help", control["help"].clone()),
                ("disabled", Value::Bool(disabled)),
            ])
        }
    }
}

/// The node's model (`render-models/<key>.v1`).
pub(crate) fn model(
    controller: &Controller,
    node: &str,
    key: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let mut model = base(controller, node, key, props, env);
    if model["status"] != "ready" {
        return model;
    }
    match key {
        SLIDER => slider_model(controller, node, props, env, &mut model),
        TAGS => tag_input::model(controller, node, props, env, &mut model),
        SCAN => scan_model(controller, node, props, env, &mut model),
        _ => {}
    }
    model
}

/// Writes `value`: one state commit, or the form's `change` for the field. `true` when written.
pub(crate) fn commit(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    props: &Map<String, Value>,
    value: Value,
) -> bool {
    match target(props) {
        Target::Invalid(_) => false,
        Target::State(entry) => controller.write_state(io, entry, value),
        Target::Field(name) => {
            let Some((_, field, types)) = form_field(controller, node, name) else {
                return false;
            };
            if !accepts(key, str_of(&field, "type").unwrap_or_default()) {
                return false;
            }
            let control = record_form::control(controller, node, &control_props(props), env);
            if control["status"] != "ready" || control["disabled"] == Value::Bool(true) {
                return false;
            }
            let renderer = renderer_of(&field, &types);
            let sent = to_control(key, renderer, &value, &control["value"]);
            record_form::control_event(
                controller,
                io,
                env,
                node,
                props,
                "change",
                &object([("value", sent)]),
            )
        }
    }
}

/// Whether the node may take an edit now.
fn editable(
    controller: &Controller,
    node: &str,
    key: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> bool {
    let model = base(controller, node, key, props, env);
    model["status"] == "ready" && model["disabled"] != Value::Bool(true)
}

/// A shown node's first reads (the tags' labels of chosen records).
pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    props: &Map<String, Value>,
) {
    if key == TAGS {
        let model = base(controller, node, key, props, env);
        tag_input::start(controller, io, node, props, &model["value"]);
    }
}

/// A block answer of the node's own (the tags' searches and labels).
pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    key: &str,
    step: &str,
    reply: &crate::io::Reply,
) {
    if key == TAGS {
        tag_input::answered(controller, io, node, step, reply);
    }
}

/// The node's event; `true` when taken.
#[allow(clippy::too_many_arguments)]
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    if !editable(controller, node, key, props, env) {
        return true;
    }
    match key {
        TOGGLE if name == "change" => {
            let on = payload.get("value") == Some(&Value::Bool(true));
            commit(controller, io, env, node, key, props, Value::Bool(on));
            true
        }
        SLIDER => slider_event(controller, io, env, node, props, name, payload),
        TAGS => tag_input::event(controller, io, env, node, props, name, payload),
        SCAN => scan_event(controller, io, env, node, props, name, payload),
        _ => false,
    }
}

/// A timer of the node's fired: the slider's pause is over.
pub(crate) fn fired(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    step: &str,
) {
    if key == SLIDER && step == COMMIT_STEP {
        let props = controller.block_props(node).cloned().unwrap_or_default();
        commit_draft(controller, io, env, node, &props);
    }
}

/// A device port answered (`scanner.scan`): `{format, text}`, or anything else for a cancel.
pub(crate) fn device(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    step: &str,
    value: &Value,
) {
    if key != SCAN || step != SCAN_STEP {
        return;
    }
    controller.set_local(io, node, "scanning", Value::Null);
    let props = controller.block_props(node).cloned().unwrap_or_default();
    if let Some(text) = value.get("text").and_then(Value::as_str) {
        let text = text.to_owned();
        scanned(controller, io, env, node, &props, &text);
    }
}

// ---- slider (R7, R8) ----

fn range_of(props: &Map<String, Value>) -> Option<Range> {
    Range::of(
        props.get("min").unwrap_or(&Value::Null),
        props.get("max").unwrap_or(&Value::Null),
        props.get("step"),
    )
}

/// The value shown now: the draft while keys or a drag move it, else the written one.
fn slider_now(controller: &Controller, node: &str, model: &Value) -> Value {
    controller
        .local(node, "draft")
        .filter(|draft| !draft.is_null())
        .cloned()
        .unwrap_or_else(|| model["value"].clone())
}

fn position(range: &Range, value: &Decimal) -> Value {
    let span = range.max.subtract(&range.min);
    let fraction = value
        .subtract(&range.min)
        .divide(&span, 6, kn_value_format::Rounding::HalfExpand)
        .unwrap_or_else(Decimal::zero);
    number(&fraction)
}

fn slider_model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
    model: &mut Value,
) {
    let Some(range) = range_of(props) else {
        *model = invalid(env, "max");
        return;
    };
    let now = slider_now(controller, node, model);
    let shown = Decimal::from_json(&now).unwrap_or_else(|| range.min.clone());
    model["value"] = now.clone();
    model["now"] = number(&shown);
    model["min"] = number(&range.min);
    model["max"] = number(&range.max);
    model["step"] = number(&range.step);
    model["position"] = position(&range, &shown);
    model["valueText"] = match props.get("format") {
        Some(format) if !now.is_null() => Value::from(format_value(
            &number(&shown),
            Some(format),
            env.time_zone,
            env.locale,
        )),
        _ => Value::Null,
    };
    model["showInput"] = Value::Bool(props.get("showInput") != Some(&Value::Bool(false)));
    let label = model["label"].clone();
    model["numberLabel"] = Value::from(message(env, "kn.slider-input.number", &[("label", label)]));
    model["marks"] = Value::Array(
        props
            .get("marks")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|mark| {
                let value = Decimal::from_json(mark.get("value")?)?;
                (value >= range.min && value <= range.max).then(|| {
                    object([
                        ("value", number(&value)),
                        (
                            "label",
                            mark.get("label").cloned().unwrap_or(Value::from("")),
                        ),
                        ("position", position(&range, &value)),
                    ])
                })
            })
            .collect(),
    );
}

fn commit_draft(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    controller.block_cancel(io, node, COMMIT_STEP);
    let Some(draft) = controller
        .local(node, "draft")
        .filter(|d| !d.is_null())
        .cloned()
    else {
        return;
    };
    commit(controller, io, env, node, SLIDER, props, draft);
    controller.set_local(io, node, "draft", Value::Null);
}

fn slider_event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    let Some(range) = range_of(props) else {
        return true;
    };
    let shown = {
        let model = base(controller, node, SLIDER, props, env);
        Decimal::from_json(&slider_now(controller, node, &model))
            .unwrap_or_else(|| range.min.clone())
    };
    match name {
        // A key moves the draft at once; the entry is written after the pause (R8).
        "key" => {
            let key = payload
                .get("key")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let rtl = payload.get("rtl") == Some(&Value::Bool(true));
            if let Some(next) = range.key(&shown, key, rtl) {
                controller.set_local(io, node, "draft", number(&next));
                controller.block_timer(io, node, COMMIT_STEP, SLIDER_PAUSE_MS);
            }
        }
        // A drag moves the draft only; its release writes once.
        "drag" => {
            if let Some(raw) = payload.get("value").and_then(Decimal::from_json) {
                controller.block_cancel(io, node, COMMIT_STEP);
                controller.set_local(io, node, "draft", number(&range.value(&raw)));
            }
        }
        "release" => commit_draft(controller, io, env, node, props),
        // The number field: written at once, snapped.
        "change" => {
            controller.block_cancel(io, node, COMMIT_STEP);
            controller.set_local(io, node, "draft", Value::Null);
            let value = match payload.get("value") {
                Some(Value::Null) | None => Value::Null,
                Some(raw) => match Decimal::from_json(raw)
                    .or_else(|| raw.as_str().and_then(|t| Decimal::parse(t.trim())))
                {
                    Some(raw) => number(&range.value(&raw)),
                    None => return true,
                },
            };
            commit(controller, io, env, node, SLIDER, props, value);
        }
        _ => return false,
    }
    true
}

// ---- scan (R29–R31) ----

fn scan_model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
    model: &mut Value,
) {
    let label = model["label"].as_str().unwrap_or_default().to_owned();
    let scanner = env.offers("scanner");
    let manual = props.get("manual") != Some(&Value::Bool(false));
    model["scanner"] = Value::Bool(scanner);
    model["manual"] = Value::Bool(manual);
    model["scanLabel"] = Value::from(message(
        env,
        "kn.scan-input.scan",
        &[("label", Value::from(label))],
    ));
    model["scanning"] = Value::Bool(controller.local(node, "scanning") == Some(&Value::Bool(true)));
    model["unavailableText"] = if !scanner && !manual {
        Value::from(message(env, "kn.scan-input.unavailable", &[]))
    } else {
        Value::Null
    };
    if let Some(error) = controller.local(node, "error").filter(|e| e.is_string()) {
        model["error"] = error.clone();
    }
    model["announce"] = controller
        .local(node, "announce")
        .cloned()
        .unwrap_or(Value::Null);
}

/// A scanned or entered text: trimmed, checked against `pattern`, written in one commit, then
/// the `scan` event's actions run (R30). A mismatch writes nothing.
fn scanned(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    text: &str,
) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    if let Some(pattern) = props.get("pattern").and_then(Value::as_str)
        && !matches_pattern(pattern, text)
    {
        controller.set_local(io, node, "announce", Value::Null);
        controller.set_local(
            io,
            node,
            "error",
            Value::from(message(env, "kn.scan-input.mismatch", &[])),
        );
        return;
    }
    controller.set_local(io, node, "error", Value::Null);
    if !commit(controller, io, env, node, SCAN, props, Value::from(text)) {
        return;
    }
    controller.set_local(
        io,
        node,
        "announce",
        Value::from(message(
            env,
            "kn.scan-input.scanned",
            &[("text", Value::from(text))],
        )),
    );
    let wired = controller
        .node(node)
        .and_then(|definition| definition.get("events"))
        .and_then(|events| events.get("scan"))
        .is_some();
    if wired {
        controller.dispatch(io, env, node, "scan");
    }
}

fn scan_event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    match name {
        // The manual field's Enter.
        "submit" => {
            if props.get("manual") == Some(&Value::Bool(false)) {
                return true;
            }
            let text = payload
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            scanned(controller, io, env, node, props, &text);
        }
        // The scan button: the host's `Scanner` (R1), only where it is offered.
        "scanStart" => {
            if !env.offers("scanner") {
                return true;
            }
            let formats: Vec<Value> = match props.get("formats").and_then(Value::as_array) {
                Some(formats) if !formats.is_empty() => formats.clone(),
                _ => DEFAULT_FORMATS
                    .iter()
                    .map(|format| Value::from(*format))
                    .collect(),
            };
            let label = text_prop(props, "label").unwrap_or_default();
            let prompt = message(env, "kn.scan-input.scan", &[("label", Value::from(label))]);
            let fields = object([
                ("formats", Value::Array(formats)),
                ("prompt", Value::from(prompt)),
                (
                    "cancelLabel",
                    Value::from(message(env, "kn.scan-input.cancel", &[])),
                ),
                (
                    "viewfinderText",
                    Value::from(message(env, "kn.scan-input.viewfinder", &[])),
                ),
            ]);
            if controller.block_device(io, node, SCAN_STEP, "scanner.scan", fields) {
                controller.set_local(io, node, "scanning", Value::Bool(true));
            }
        }
        _ => return false,
    }
    true
}
