//! `kn.module-route-button`'s model (kn-dev spec p4/12 C20, p2/46 R25, R44): a button that calls
//! a module route and opens the page it answers with. It shows only when the manifest lists the
//! route's `POST` for this caller. `click` asks first when `confirm` names a message key
//! (`confirm` / `cancel` answer it), then `POST`s `{data: {type, attributes: body}}` with a fresh
//! `Idempotency-Key`; a `200` whose `data.attributes.url` passes the route's redirect hosts opens
//! it (`openExternal`, the button stays busy: the page is leaving). Anything else shows the
//! module's message for its error code, the detail, or the generic failure.
//!
//! Kept per node: `asking` (true), `error` (text), `left` (true once the redirect went out).

use serde_json::{Map, Value};

use crate::controller::{Controller, Env};
use crate::io::{Io, Reply};
use crate::json::object;
use crate::models::module_call::{Outcome, confirm_model, outcome, send};

const STEP: &str = "call";

fn route<'e>(env: &'e Env<'_>, props: &Map<String, Value>) -> Option<&'e Value> {
    let module = props.get("module").and_then(Value::as_str)?;
    let key = props.get("route").and_then(Value::as_str)?;
    env.module_route(module, key, "POST")
}

fn busy(controller: &Controller, node: &str) -> bool {
    controller.block_busy(node, STEP) || controller.local(node, "left") == Some(&Value::Bool(true))
}

fn call(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    controller.set_local(io, node, "asking", Value::Null);
    let Some(found) = route(env, props).cloned() else {
        return;
    };
    if busy(controller, node) {
        return;
    }
    controller.set_local(io, node, "error", Value::Null);
    let body = object([(
        "data",
        object([
            ("type", props.get("type").cloned().unwrap_or(Value::Null)),
            (
                "attributes",
                props
                    .get("body")
                    .filter(|body| body.is_object())
                    .cloned()
                    .unwrap_or_else(|| object([])),
            ),
        ]),
    )]);
    let path = env.module_path(&found, &[]);
    if !send(controller, io, node, STEP, "POST", path, Some(body)) {
        let text = crate::display::message(env, "blocks.moduleRoute.failed", &[]);
        controller.set_local(io, node, "error", Value::from(text));
    }
}

pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
) -> bool {
    match name {
        "click" => {
            if props.get("confirm").and_then(Value::as_str).is_some() {
                if !busy(controller, node) {
                    controller.set_local(io, node, "asking", Value::Bool(true));
                }
            } else {
                call(controller, io, env, node, props);
            }
        }
        "confirm" if controller.local(node, "asking") == Some(&Value::Bool(true)) => {
            call(controller, io, env, node, props);
        }
        "cancel" => controller.set_local(io, node, "asking", Value::Null),
        _ => return false,
    }
    true
}

pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    if step != STEP {
        return;
    }
    let props = controller.block_props(node).cloned().unwrap_or_default();
    let Some(found) = route(env, &props).cloned() else {
        return;
    };
    match outcome(io, env, &found, reply, true) {
        Outcome::Left => controller.set_local(io, node, "left", Value::Bool(true)),
        Outcome::Done => {}
        Outcome::Failed(text) => controller.set_local(io, node, "error", Value::from(text)),
    }
}

/// `render-models/kn.module-route-button.v1`.
pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    if route(env, props).is_none() {
        return object([("shown", Value::Bool(false))]);
    }
    let label = props
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let confirm = match (
        controller.local(node, "asking"),
        props.get("confirm").and_then(Value::as_str),
    ) {
        (Some(Value::Bool(true)), Some(key)) => confirm_model(env, label, key),
        _ => Value::Null,
    };
    object([
        ("shown", Value::Bool(true)),
        ("busy", Value::Bool(busy(controller, node))),
        (
            "error",
            controller
                .local(node, "error")
                .filter(|text| text.is_string())
                .cloned()
                .unwrap_or(Value::Null),
        ),
        ("confirm", confirm),
    ])
}
