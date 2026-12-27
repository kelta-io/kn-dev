//! The approval strip of `kn.record-detail` (kn-dev spec p8/36 R31–R33): what waits, who asked,
//! when and why, from the record's `meta.approval.pending` (spec p3/12 C1) and one read of the
//! request it names. A refused read leaves the strip without them.
//!
//! Its buttons are the page's own record actions (spec p3/12 C2), moved out of the menu: Reject and
//! Approve for the caller's own assignment, else Recall and Cancel where the server allows them. The
//! host runs each with its own dialog; a host without that action draws no button.

use serde_json::{Map, Value};

use crate::controller::{Controller, Env, encode_component};
use crate::display::{message, projected_label};
use crate::egress::Request;
use crate::format::format_value;
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};
use crate::models::record_detail::{approval_pending, record_actions, record_ref};

/// The strip's read, and the same read without `include` when the caller may not read users.
pub(crate) const STEP: &str = "approvalRequest";
const PLAIN_STEP: &str = "approvalRequest:plain";
/// `{id, row, by}`: the request read, with its submitter's name when the caller may see it.
const LOCAL: &str = "approvalRequest";

const APPROVE: &str = "core.approvals.approve";
const REJECT: &str = "core.approvals.reject";
const RECALL: &str = "core.approvals.recall";
const CANCEL: &str = "core.approvals.cancel";

pub(crate) fn owns(step: &str) -> bool {
    matches!(step, STEP | PLAIN_STEP)
}

/// After the record: its pending request, once. What the strip shows of it never changes.
pub(crate) fn record_read(controller: &mut Controller, io: &mut Io, node: &str) {
    let request = record_ref(controller, node)
        .and_then(approval_pending)
        .and_then(|pending| str_of(pending, "request"))
        .map(str::to_owned);
    let held = controller
        .local(node, LOCAL)
        .and_then(|held| str_of(held, "id"))
        .map(str::to_owned);
    if request == held {
        return;
    }
    for step in [STEP, PLAIN_STEP] {
        controller.block_cancel(io, node, step);
    }
    let Some(id) = request else {
        controller.set_local(io, node, LOCAL, Value::Null);
        return;
    };
    controller.set_local(io, node, LOCAL, object([("id", Value::from(id.as_str()))]));
    ask(controller, io, node, STEP, &id);
}

fn ask(controller: &mut Controller, io: &mut Io, node: &str, step: &str, id: &str) {
    let query = if step == STEP {
        vec![("include".to_owned(), "submittedBy".to_owned())]
    } else {
        Vec::new()
    };
    let path = format!("/api/approval-requests/{}", encode_component(id));
    controller.block_http(
        io,
        node,
        step,
        Request::get(path, query, REQUEST_TIMEOUT_MS),
    );
}

pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    let Some(id) = controller
        .local(node, LOCAL)
        .and_then(|held| str_of(held, "id"))
        .map(str::to_owned)
    else {
        return;
    };
    if step == STEP && crate::models::record_write::include_refused(reply) {
        ask(controller, io, node, PLAIN_STEP, &id);
        return;
    }
    let Some(body) = reply.ok_body().filter(|body| body["data"].is_object()) else {
        return;
    };
    let row = &body["data"];
    let submitter = &row["relationships"]["submittedBy"]["data"];
    let by = body["included"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|each| each["type"] == submitter["type"] && each["id"] == submitter["id"])
        .and_then(|user| user["meta"]["displayLabel"].as_str().map(str::to_owned))
        .or_else(|| projected_label(&object([("name", Value::from("submittedBy"))]), row));
    let held = object([
        ("id", Value::from(id)),
        ("at", row["attributes"]["submittedAt"].clone()),
        ("comment", row["attributes"]["comment"].clone()),
        ("by", by.map_or(Value::Null, Value::from)),
    ]);
    controller.set_local(io, node, LOCAL, held);
}

/// The keys the strip holds for this caller, primary last.
fn keys(pending: &Value) -> Vec<&'static str> {
    if pending["assignment"].is_string() {
        return vec![REJECT, APPROVE];
    }
    [(RECALL, "recallable"), (CANCEL, "cancellable")]
        .into_iter()
        .filter(|(_, may)| pending[*may] == Value::Bool(true))
        .map(|(key, _)| key)
        .collect()
}

/// The strip's buttons among the page's `actions`.
fn actions(env: &Env<'_>, props: &Map<String, Value>, record: &Value) -> Vec<Value> {
    let Some(pending) = approval_pending(record).filter(|_| !env.read_only) else {
        return Vec::new();
    };
    let listed = record_actions(env, props);
    keys(pending)
        .into_iter()
        .filter_map(|key| listed.iter().find(|action| action["key"] == key).cloned())
        .map(|mut action| {
            let tone = if action["key"] == APPROVE {
                "primary"
            } else {
                "neutral"
            };
            action["tone"] = Value::from(tone);
            action
        })
        .collect()
}

/// The page's `actions` that stay in its menu and header: those the strip does not hold.
pub(crate) fn other_actions(
    env: &Env<'_>,
    props: &Map<String, Value>,
    record: Option<&Value>,
) -> Vec<Value> {
    let held = record.map_or_else(Vec::new, |record| actions(env, props, record));
    record_actions(env, props)
        .into_iter()
        .filter(|action| !held.iter().any(|each| each["key"] == action["key"]))
        .collect()
}

/// The strip, while a request is pending.
pub(crate) fn model(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    record: &Value,
) -> Option<Value> {
    let pending = approval_pending(record)?;
    let read = controller.local(node, LOCAL).unwrap_or(&Value::Null);
    let text = |name: &str| str_of(read, name).filter(|text| !text.trim().is_empty());
    let time = text("at").map(|at| {
        format_value(
            &Value::from(at),
            Some(&object([("kind", Value::from("datetime"))])),
            env.time_zone,
            env.locale,
        )
    });
    let asked = match (text("by"), time) {
        (Some(name), Some(time)) => Some(message(
            env,
            "blocks.detail.approvalAskedBy",
            &[("name", Value::from(name)), ("time", Value::from(time))],
        )),
        (None, Some(time)) => Some(message(
            env,
            "blocks.detail.approvalAsked",
            &[("time", Value::from(time))],
        )),
        (Some(name), None) => Some(message(
            env,
            "blocks.detail.approvalAskedByName",
            &[("name", Value::from(name))],
        )),
        (None, None) => None,
    };
    let locked = pending["locked"]["update"] == Value::Bool(true);
    let or_null = |value: Option<&str>| value.map_or(Value::Null, Value::from);
    Some(object([
        (
            "label",
            Value::from(message(env, "blocks.detail.approvalPending", &[])),
        ),
        ("locked", Value::Bool(locked)),
        (
            "lockedLabel",
            if locked {
                Value::from(message(env, "blocks.detail.approvalLocked", &[]))
            } else {
                Value::Null
            },
        ),
        (
            "step",
            or_null(str_of(pending, "currentStep").filter(|step| !step.is_empty())),
        ),
        ("asked", asked.map_or(Value::Null, Value::from)),
        ("comment", or_null(text("comment"))),
        ("actions", Value::Array(actions(env, props, record))),
    ]))
}
