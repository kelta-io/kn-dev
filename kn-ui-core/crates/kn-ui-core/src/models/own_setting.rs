//! The caller's own value of an object-valued user setting (spec p2/23 → User settings; the port
//! of `own-setting.ts`), read and written through `/api/me/setting-values` as a block's steps:
//! `<prefix>:read` finds the row (`filter[key]`), then a `PATCH` of the updated value or, with no
//! row, a `POST` (`<prefix>:create`); a `409` there (another tab stored the first value) reads
//! again (`<prefix>:reread`) and patches that row. `ui.list.mode-choices` (spec p2/28) and
//! `ui.layout.collapsed` (ops/ui-portability R20) use it.

use serde_json::Value;

use crate::controller::{Controller, encode_component};
use crate::egress::Request;
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};

const PATH: &str = "/api/me/setting-values";

/// Where a write stands after an answer.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Outcome {
    /// Another request of the write is in flight.
    Running,
    /// Stored: the value as written.
    Stored(Value),
    /// Not stored.
    Failed,
}

/// Starts a write of `key`: its row is read first. False when egress refused the read.
pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    prefix: &str,
    key: &str,
) -> bool {
    read(controller, io, node, &format!("{prefix}:read"), key)
}

fn read(controller: &mut Controller, io: &mut Io, node: &str, step: &str, key: &str) -> bool {
    let request = Request::get(
        PATH,
        vec![("filter[key]".to_owned(), key.to_owned())],
        REQUEST_TIMEOUT_MS,
    );
    controller.block_http(io, node, step, request)
}

fn patch(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    prefix: &str,
    id: &str,
    value: &Value,
) -> bool {
    let body = object([(
        "data",
        object([
            ("type", Value::from("setting-values")),
            ("id", Value::from(id)),
            ("attributes", object([("value", value.clone())])),
        ]),
    )]);
    let mut request = Request::post(
        format!("{PATH}/{}", encode_component(id)),
        body,
        REQUEST_TIMEOUT_MS,
    );
    request.method = "PATCH";
    controller.block_http(io, node, &format!("{prefix}:patch"), request)
}

/// Whether `step` is one of this write's.
pub(crate) fn owns(prefix: &str, step: &str) -> bool {
    step.strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix(':'))
        .is_some_and(|rest| matches!(rest, "read" | "reread" | "create" | "patch"))
}

/// An answer of one of the write's steps. `update` turns the stored value (null when none) into
/// the one to store; the last value sent is kept in the node's local `<prefix>:value`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    prefix: &str,
    key: &str,
    step: &str,
    reply: &Reply,
    update: &dyn Fn(&Value) -> Value,
) -> Outcome {
    answered_if(controller, io, node, prefix, key, step, reply, &|stored| {
        Some(update(stored))
    })
}

/// `answered` where `update` may answer `None`: nothing to write, so the stored value stands
/// (`Stored`, no `PATCH` or `POST`: kn-dev spec p8/27 R7's "already first").
#[allow(clippy::too_many_arguments)]
pub(crate) fn answered_if(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    prefix: &str,
    key: &str,
    step: &str,
    reply: &Reply,
    update: &dyn Fn(&Value) -> Option<Value>,
) -> Outcome {
    let kept = format!("{prefix}:value");
    let suffix = step.rsplit(':').next().unwrap_or_default();
    match suffix {
        "read" | "reread" => {
            let Some(document) = reply.ok_body() else {
                return Outcome::Failed;
            };
            let row = document["data"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|row| row["attributes"]["key"] == key);
            match (row, suffix) {
                (Some(row), _) => {
                    let id = str_of(row, "id").unwrap_or_default().to_owned();
                    let Some(value) = update(&row["attributes"]["value"]) else {
                        return Outcome::Stored(row["attributes"]["value"].clone());
                    };
                    controller.set_local(io, node, &kept, value.clone());
                    if patch(controller, io, node, prefix, &id, &value) {
                        Outcome::Running
                    } else {
                        Outcome::Failed
                    }
                }
                (None, "reread") => Outcome::Failed,
                (None, _) => {
                    let Some(value) = update(&Value::Null) else {
                        return Outcome::Stored(Value::Null);
                    };
                    controller.set_local(io, node, &kept, value.clone());
                    let body = object([(
                        "data",
                        object([
                            ("type", Value::from("setting-values")),
                            (
                                "attributes",
                                object([("key", Value::from(key)), ("value", value)]),
                            ),
                        ]),
                    )]);
                    let request = Request::post(PATH, body, REQUEST_TIMEOUT_MS);
                    if controller.block_http(io, node, &format!("{prefix}:create"), request) {
                        Outcome::Running
                    } else {
                        Outcome::Failed
                    }
                }
            }
        }
        "create" if reply.error_status() == Some(409) => {
            if read(controller, io, node, &format!("{prefix}:reread"), key) {
                Outcome::Running
            } else {
                Outcome::Failed
            }
        }
        "create" | "patch" if reply.ok_body().is_some() => Outcome::Stored(
            controller
                .local(node, &kept)
                .cloned()
                .unwrap_or(Value::Null),
        ),
        _ => Outcome::Failed,
    }
}
