//! `kn.favorite-toggle` (kn-dev spec p2/22 → Favorites, p2/46 R25): whether the caller's personal
//! menu holds a link to this route and params, and the toggle that adds or removes it. The port of
//! `favorites.ts`: the menu is one `ui-menus` row at `/api/me/ui-menus`, shown from the list alone
//! and written with `If-Match` (a write reads the row for its `ETag` first); the first favorite
//! creates it. A favorite stores route and params
//! only, never a record's title.

use serde_json::{Map, Value};

use crate::controller::{Controller, Env};
use crate::egress::Request;
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};

const PATH: &str = "/api/me/ui-menus";

/// The link of the node: its `route` and `params` (strings only); `None` without a route (the
/// shell's current page arrives with route sessions, R36).
fn link(props: &Map<String, Value>) -> Option<(String, Map<String, Value>)> {
    let route = props
        .get("route")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())?;
    let params = props
        .get("params")
        .and_then(Value::as_object)
        .map(|params| {
            params
                .iter()
                .filter(|(_, value)| value.is_string())
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default();
    Some((route.to_owned(), params))
}

fn same_link(item: &Value, route: &str, params: &Map<String, Value>) -> bool {
    let theirs = item
        .get("params")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    str_of(item, "route") == Some(route) && &theirs == params
}

/// `items` with the link added at the end, or removed when it is there (`toggled`).
pub(crate) fn toggled(items: &[Value], route: &str, params: &Map<String, Value>) -> Vec<Value> {
    if items.iter().any(|item| same_link(item, route, params)) {
        return items
            .iter()
            .filter(|item| !same_link(item, route, params))
            .cloned()
            .collect();
    }
    let keys: Vec<&str> = items
        .iter()
        .filter_map(|item| str_of(item, "key"))
        .collect();
    let mut next = items.len() + 1;
    while keys.contains(&format!("favorite-{next}").as_str()) {
        next += 1;
    }
    let mut item = Map::new();
    item.insert("key".into(), Value::from(format!("favorite-{next}")));
    item.insert("route".into(), Value::from(route));
    if !params.is_empty() {
        item.insert("params".into(), Value::Object(params.clone()));
    }
    let mut out = items.to_vec();
    out.push(Value::Object(item));
    out
}

pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    _env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    if link(props).is_none() {
        return;
    }
    controller.set_local(io, node, "status", Value::from("pending"));
    if !controller.block_http(
        io,
        node,
        "list",
        Request::get(PATH, Vec::new(), REQUEST_TIMEOUT_MS),
    ) {
        controller.set_local(io, node, "status", Value::from("error"));
    }
}

pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    let failed = |controller: &mut Controller, io: &mut Io| {
        controller.set_local(io, node, "status", Value::from("error"));
        if controller.local(node, "again") == Some(&Value::Bool(true)) {
            controller.set_local(io, node, "again", Value::Null);
            controller.set_local(io, node, "failed", Value::Bool(true));
        }
    };
    match step {
        "list" => {
            let Some(body) = reply.ok_body() else {
                return failed(controller, io);
            };
            let Some(list) = body.get("data").and_then(Value::as_array) else {
                return failed(controller, io);
            };
            let row = match list.first() {
                None => Value::Null,
                Some(first) => {
                    let Some(id) = str_of(first, "id") else {
                        return failed(controller, io);
                    };
                    // The list carries no `ETag`: a write reads the row for it.
                    object([
                        ("id", Value::from(id)),
                        ("etag", Value::Null),
                        ("items", items_of(first)),
                    ])
                }
            };
            controller.set_local(io, node, "row", row);
            controller.set_local(io, node, "status", Value::from("ready"));
            write_again(controller, io, node);
        }
        "one" => {
            let (Some(body), Reply::Answer { headers, .. }) = (reply.ok_body(), reply) else {
                return failed(controller, io);
            };
            let data = body.get("data").unwrap_or(&Value::Null);
            let Some(id) = str_of(data, "id") else {
                return failed(controller, io);
            };
            let etag = headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("etag"))
                .and_then(|(_, value)| value.as_str())
                .map_or(Value::Null, Value::from);
            let row = object([
                ("id", Value::from(id)),
                ("etag", etag),
                ("items", items_of(data)),
            ]);
            controller.set_local(io, node, "row", row);
            controller.set_local(io, node, "status", Value::from("ready"));
            write_again(controller, io, node);
        }
        "write" => {
            if reply.ok_body().is_none() {
                // A `409` (another tab won): read the row and apply the toggle once more.
                let stale = matches!(reply, Reply::Answer { status: 409, .. });
                if stale && controller.local(node, "retried") != Some(&Value::Bool(true)) {
                    controller.set_local(io, node, "retried", Value::Bool(true));
                    controller.set_local(io, node, "again", Value::Bool(true));
                    controller.set_local(io, node, "status", Value::from("pending"));
                    if !controller.block_http(
                        io,
                        node,
                        "list",
                        Request::get(PATH, Vec::new(), REQUEST_TIMEOUT_MS),
                    ) {
                        failed(controller, io);
                    }
                    return;
                }
                controller.set_local(io, node, "failed", Value::Bool(true));
                return;
            }
            // Read the row again, so the next write has its new ETag; then `change`.
            controller.set_local(io, node, "status", Value::from("pending"));
            if !controller.block_http(
                io,
                node,
                "list",
                Request::get(PATH, Vec::new(), REQUEST_TIMEOUT_MS),
            ) {
                failed(controller, io);
            }
            let changes = controller
                .node(node)
                .and_then(|definition| definition.get("events"))
                .and_then(|events| events.get("change"))
                .is_some();
            if changes {
                controller.dispatch(io, env, node, "change");
            }
        }
        _ => {}
    }
}

fn items_of(resource: &Value) -> Value {
    resource
        .get("attributes")
        .and_then(|attributes| attributes.get("items"))
        .filter(|items| items.is_array())
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()))
}

/// After a stale write's re-read, or the row's read for its `ETag`: the toggle applied to the row
/// as it is now.
fn write_again(controller: &mut Controller, io: &mut Io, node: &str) {
    if controller.local(node, "again") != Some(&Value::Bool(true)) {
        return;
    }
    controller.set_local(io, node, "again", Value::Null);
    let props = controller.block_props(node).cloned().unwrap_or_default();
    write(controller, io, node, &props);
}

fn active(controller: &Controller, node: &str, props: &Map<String, Value>) -> bool {
    let (Some((route, params)), Some(row)) = (link(props), controller.local(node, "row")) else {
        return false;
    };
    row["items"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|item| same_link(item, &route, &params))
}

/// The model (`render-models/kn.favorite-toggle.v1`): `shown` (false without a route), `status`
/// of the menu's read (`none` without a route), `active`, `pending` while a write runs, `failed` after one failed.
pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    _env: &Env<'_>,
) -> Value {
    let status = if link(props).is_none() {
        Value::from("none")
    } else {
        controller
            .local(node, "status")
            .cloned()
            .unwrap_or_else(|| Value::from("pending"))
    };
    object([
        ("shown", Value::Bool(link(props).is_some())),
        ("status", status),
        ("active", Value::Bool(active(controller, node, props))),
        (
            "pending",
            Value::Bool(
                controller.block_busy(node, "write")
                    || controller.local(node, "again") == Some(&Value::Bool(true)),
            ),
        ),
        (
            "failed",
            Value::Bool(controller.local(node, "failed") == Some(&Value::Bool(true))),
        ),
    ])
}

/// `toggle`: adds or removes the link; dropped before the menu is read or while a write runs.
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    _env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
) -> bool {
    if name != "toggle" {
        return false;
    }
    if link(props).is_none() {
        return true;
    }
    if controller.local(node, "status").and_then(Value::as_str) != Some("ready")
        || controller.block_busy(node, "write")
    {
        return true;
    }
    controller.set_local(io, node, "failed", Value::Bool(false));
    controller.set_local(io, node, "retried", Value::Bool(false));
    write(controller, io, node, props);
    true
}

/// The write of the toggle against the row as read: a `POST` of a new row, else a `PATCH` with
/// `If-Match`.
fn write(controller: &mut Controller, io: &mut Io, node: &str, props: &Map<String, Value>) {
    let Some((route, params)) = link(props) else {
        return;
    };
    let row = controller
        .local(node, "row")
        .cloned()
        .unwrap_or(Value::Null);
    let request = if row.is_null() {
        let attributes = object([
            ("name", Value::from("favorites")),
            ("displayName", Value::from("Favorites")),
            ("items", Value::Array(toggled(&[], &route, &params))),
        ]);
        Request::post(
            PATH,
            object([(
                "data",
                object([
                    ("type", Value::from("ui-menus")),
                    ("attributes", attributes),
                ]),
            )]),
            REQUEST_TIMEOUT_MS,
        )
    } else if row["etag"].is_null() {
        // The list's row has no `ETag`: read the row, then write (`write_again`).
        let id = str_of(&row, "id").unwrap_or_default();
        controller.set_local(io, node, "again", Value::Bool(true));
        let one = Request::get(format!("{PATH}/{id}"), Vec::new(), REQUEST_TIMEOUT_MS);
        if !controller.block_http(io, node, "one", one) {
            controller.set_local(io, node, "again", Value::Null);
            controller.set_local(io, node, "failed", Value::Bool(true));
        }
        return;
    } else {
        let id = str_of(&row, "id").unwrap_or_default();
        let items = row["items"].as_array().map_or(&[][..], Vec::as_slice);
        let body = object([(
            "data",
            object([
                ("type", Value::from("ui-menus")),
                ("id", Value::from(id)),
                (
                    "attributes",
                    object([("items", Value::Array(toggled(items, &route, &params)))]),
                ),
            ]),
        )]);
        let mut request = Request::post(format!("{PATH}/{id}"), body, REQUEST_TIMEOUT_MS);
        request.method = "PATCH";
        if let Some(etag) = str_of(&row, "etag") {
            request.headers.insert("If-Match".into(), Value::from(etag));
        }
        request
    };
    if !controller.block_http(io, node, "write", request) {
        controller.set_local(io, node, "failed", Value::Bool(true));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggling_adds_at_the_end_and_removes_exactly() {
        let params: Map<String, Value> =
            serde_json::from_value(serde_json::json!({"id": "7"})).unwrap_or_default();
        let items = vec![serde_json::json!({"key": "favorite-2", "route": "home"})];
        let added = toggled(&items, "orders.detail", &params);
        assert_eq!(
            added[1],
            serde_json::json!({"key": "favorite-3", "route": "orders.detail", "params": {"id": "7"}})
        );
        let removed = toggled(&added, "orders.detail", &params);
        assert_eq!(removed, items);
        // Other params are another link.
        let other: Map<String, Value> =
            serde_json::from_value(serde_json::json!({"id": "8"})).unwrap_or_default();
        assert_eq!(toggled(&added, "orders.detail", &other).len(), 3);
        // A taken key is skipped.
        let taken = vec![serde_json::json!({"key": "favorite-2", "route": "a"})];
        assert_eq!(toggled(&taken, "b", &Map::new())[1]["key"], "favorite-3");
    }
}
