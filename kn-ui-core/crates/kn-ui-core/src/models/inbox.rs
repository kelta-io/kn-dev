//! `kn.inbox` (kn-dev spec p8/27 R30, `render-models/kn.inbox.v1`): the caller's in-app inbox, the
//! `notifications` collection of kn-notify (spec p10/13), newest first, archived rows left out.
//!
//! Props: `limit` (1–20: the first rows only, with "View all" to `core.app.inbox`) and
//! `unreadOnly`. Without a `limit` the list pages by `links.next` ("Show more"). A row's `open`
//! `PATCH`es `readAt` when it is null, then navigates to the row's `route` with its `params` when
//! the manifest lists that route; "Mark all read" is one `POST /api/notify/inbox-reads` with
//! `before` the newest `createdAt` shown. Opening the page marks nothing read. A `403` or `404`
//! of the read draws nothing (`status: hidden`); any other failure is the block's retryable
//! error. A frame of `notifications` reads the first page again.

use serde_json::{Map, Value};

use crate::controller::{Controller, Env, next_page_request};
use crate::display::message;
use crate::egress::Request;
use crate::format::format_value;
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};
use crate::models::record_list::link;

/// The block's key.
pub(crate) const KEY: &str = "kn.inbox";

const COLLECTION: &str = "notifications";
const PATH: &str = "/api/notifications";
const READS: &str = "/api/notify/inbox-reads";
/// The inbox page a limited block links to.
const INBOX_ROUTE: &str = "core.app.inbox";
const DEFAULT_PAGE: u64 = 25;

const LIST: &str = "list";
const MORE: &str = "more";
const OPEN_PREFIX: &str = "open:";
const ALL: &str = "all";

pub(crate) fn limit_of(props: &Map<String, Value>) -> Option<u64> {
    props
        .get("limit")
        .and_then(Value::as_u64)
        .filter(|limit| (1..=20).contains(limit))
}

fn unread_only(props: &Map<String, Value>) -> bool {
    props.get("unreadOnly") == Some(&Value::Bool(true))
}

fn state(status: &str) -> Value {
    object([("status", Value::from(status))])
}

fn first_page(props: &Map<String, Value>) -> Request {
    let mut query = vec![
        ("sort".to_owned(), "-createdAt".to_owned()),
        ("filter[archivedAt][isnull]".to_owned(), "true".to_owned()),
        (
            "page[size]".to_owned(),
            limit_of(props).unwrap_or(DEFAULT_PAGE).to_string(),
        ),
    ];
    if unread_only(props) {
        query.push(("filter[readAt][isnull]".to_owned(), "true".to_owned()));
    }
    Request::get(PATH, query, REQUEST_TIMEOUT_MS)
}

pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    _env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    controller.hold_collections(
        io,
        node,
        std::collections::BTreeSet::from([COLLECTION.to_owned()]),
    );
    controller.set_local(io, node, LIST, state("loading"));
    if !controller.block_http(io, node, LIST, first_page(props)) {
        controller.set_local(io, node, LIST, state("error"));
    }
}

/// A frame of `notifications`: the first page again, the rows in place until it answers.
pub(crate) fn changed(
    controller: &mut Controller,
    io: &mut Io,
    _env: &Env<'_>,
    node: &str,
    collection: &str,
) {
    if collection != COLLECTION {
        return;
    }
    let props = controller.block_props(node).cloned().unwrap_or_default();
    let status = controller
        .local(node, LIST)
        .and_then(|list| list["status"].as_str())
        .unwrap_or_default()
        .to_owned();
    if status == "ready" || status == "error" {
        controller.block_http(io, node, LIST, first_page(&props));
    }
}

fn rows_of(controller: &Controller, node: &str) -> Vec<Value> {
    controller
        .local(node, LIST)
        .and_then(|list| list["rows"].as_array())
        .cloned()
        .unwrap_or_default()
}

fn set_list(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    rows: Vec<Value>,
    next: Option<Value>,
    hidden_all: Option<bool>,
) {
    let hidden_all = hidden_all.unwrap_or_else(|| {
        controller
            .local(node, LIST)
            .is_some_and(|list| list["noMarkAll"] == true)
    });
    controller.set_local(
        io,
        node,
        LIST,
        object([
            ("status", Value::from("ready")),
            ("rows", Value::Array(rows)),
            ("next", next.unwrap_or(Value::Null)),
            ("noMarkAll", Value::Bool(hidden_all)),
        ]),
    );
}

fn next_of(body: &Value) -> Option<Value> {
    let link = body["links"]["next"]
        .as_str()
        .or_else(|| body["links"]["next"]["href"].as_str())
        .filter(|link| !link.is_empty())?;
    Some(Value::from(link))
}

pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    match step {
        LIST => match reply.ok_body().filter(|body| body["data"].is_array()) {
            Some(body) => {
                let rows = body["data"].as_array().cloned().unwrap_or_default();
                set_list(controller, io, node, rows, next_of(body), None);
            }
            None => {
                let hidden = matches!(reply.error_status(), Some(403 | 404));
                controller.set_local(
                    io,
                    node,
                    LIST,
                    state(if hidden { "hidden" } else { "error" }),
                );
            }
        },
        MORE => {
            controller.set_local(
                io,
                node,
                "moreFailed",
                Value::Bool(reply.ok_body().is_none()),
            );
            if let Some(body) = reply.ok_body().filter(|body| body["data"].is_array()) {
                let mut rows = rows_of(controller, node);
                for row in body["data"].as_array().into_iter().flatten() {
                    if !rows.iter().any(|have| have["id"] == row["id"]) {
                        rows.push(row.clone());
                    }
                }
                set_list(controller, io, node, rows, next_of(body), None);
            }
        }
        ALL => match reply.ok_body() {
            Some(_) => {
                controller.set_local(io, node, "markError", Value::Bool(false));
                let now = env.now.to_owned();
                let before = controller
                    .local(node, "markedBefore")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                // Every row shown at or before the stamp is read now.
                let rows: Vec<Value> = rows_of(controller, node)
                    .into_iter()
                    .map(|mut row| {
                        let created = str_of(&row["attributes"], "createdAt").unwrap_or_default();
                        if row["attributes"]["readAt"].is_null() && created <= before.as_str() {
                            row["attributes"]["readAt"] = Value::from(now.as_str());
                        }
                        row
                    })
                    .collect();
                let next = controller
                    .local(node, LIST)
                    .map(|list| list["next"].clone());
                set_list(controller, io, node, rows, next, None);
            }
            None => {
                // `404`: the inbox does not exist here, so the action goes away.
                let gone = reply.error_status() == Some(404);
                controller.set_local(io, node, "markError", Value::Bool(!gone));
                if gone {
                    let rows = rows_of(controller, node);
                    let next = controller
                        .local(node, LIST)
                        .map(|list| list["next"].clone());
                    set_list(controller, io, node, rows, next, Some(true));
                }
            }
        },
        _ => {
            if let Some(id) = step.strip_prefix(OPEN_PREFIX) {
                opened(controller, io, env, node, id, reply);
            }
        }
    }
}

/// A row's `readAt` write answered (or failed): the row shows read when it was stored, and the
/// navigation the press asked for runs either way.
fn opened(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    id: &str,
    reply: &Reply,
) {
    let rows = rows_of(controller, node);
    let read_at = reply.ok_body().and_then(|body| {
        body["data"]["attributes"]["readAt"]
            .as_str()
            .map(str::to_owned)
    });
    let rows: Vec<Value> = rows
        .into_iter()
        .map(|mut row| {
            if row["id"] == id
                && row["attributes"]["readAt"].is_null()
                && let Some(at) = &read_at
            {
                row["attributes"]["readAt"] = Value::from(at.as_str());
            }
            row
        })
        .collect();
    let next = controller
        .local(node, LIST)
        .map(|list| list["next"].clone());
    set_list(controller, io, node, rows.clone(), next, None);
    navigate(io, env, rows.iter().find(|row| row["id"] == id));
}

fn target_of(env: &Env<'_>, row: &Value) -> Value {
    let attributes = &row["attributes"];
    let params: Map<String, Value> = attributes["params"]
        .as_object()
        .map(|params| {
            params
                .iter()
                .filter(|(_, value)| value.is_string())
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default();
    link(env, str_of(attributes, "route"), params)
}

fn navigate(io: &mut Io, env: &Env<'_>, row: Option<&Value>) {
    let Some(row) = row else { return };
    let target = target_of(env, row);
    if let Some(route) = str_of(&target, "route") {
        let params = target["params"].as_object().cloned().unwrap_or_default();
        io.navigate(env.manifest, route, params, false);
    }
}

/// A block event; `true` when the block took it.
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    match name {
        "open" => {
            let Some(id) = payload.get("key").and_then(Value::as_str) else {
                return true;
            };
            let rows = rows_of(controller, node);
            let Some(row) = rows.iter().find(|row| row["id"] == id) else {
                return true;
            };
            if row["attributes"]["readAt"].is_null() && !env.read_only {
                let body = object([(
                    "data",
                    object([
                        ("type", Value::from(COLLECTION)),
                        ("id", Value::from(id)),
                        ("attributes", object([("readAt", Value::from(env.now))])),
                    ]),
                )]);
                let mut request = Request::post(
                    format!("{PATH}/{}", crate::controller::encode_component(id)),
                    body,
                    REQUEST_TIMEOUT_MS,
                );
                request.method = "PATCH";
                if controller.block_http(io, node, &format!("{OPEN_PREFIX}{id}"), request) {
                    return true;
                }
            }
            navigate(io, env, Some(row));
            true
        }
        "more" => {
            let next = controller
                .local(node, LIST)
                .map(|list| list["next"].clone())
                .filter(Value::is_string);
            if let Some(next) = next
                && limit_of(props).is_none()
            {
                let document = object([("links", object([("next", next)]))]);
                if let Some(request) = next_page_request(&document, env.slug, REQUEST_TIMEOUT_MS) {
                    controller.block_http(io, node, MORE, request);
                }
            }
            true
        }
        "markAll" => {
            let rows = rows_of(controller, node);
            if env.read_only || controller.block_busy(node, ALL) {
                return true;
            }
            let before = rows
                .iter()
                .filter_map(|row| str_of(&row["attributes"], "createdAt"))
                .max()
                .map(str::to_owned);
            let has_unread = rows.iter().any(|row| row["attributes"]["readAt"].is_null());
            let Some(before) = before.filter(|_| has_unread) else {
                return true;
            };
            controller.set_local(io, node, "markedBefore", Value::from(before.as_str()));
            let body = object([(
                "data",
                object([
                    ("type", Value::from("inbox-reads")),
                    ("attributes", object([("before", Value::from(before))])),
                ]),
            )]);
            controller.block_http(
                io,
                node,
                ALL,
                Request::post(READS, body, REQUEST_TIMEOUT_MS),
            );
            true
        }
        _ => false,
    }
}

/// The render model (`render-models/kn.inbox.v1`).
pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let text = |key: &str| Value::from(message(env, key, &[]));
    let mut model = object([
        ("status", Value::from("loading")),
        ("title", text("blocks.inbox.title")),
    ]);
    let list = controller.local(node, LIST).cloned().unwrap_or(Value::Null);
    match list["status"].as_str().unwrap_or("loading") {
        "hidden" => {
            model["status"] = Value::from("hidden");
            return model;
        }
        "error" => {
            model["status"] = Value::from("error");
            model["errorText"] = text("blocks.inbox.failed");
            model["retryLabel"] = text("blocks.view.retry");
            return model;
        }
        "ready" => {}
        _ => return model,
    }
    model["status"] = Value::from("ready");
    let rows = list["rows"].as_array().map_or(&[][..], Vec::as_slice);
    let items: Vec<Value> = rows
        .iter()
        .map(|row| {
            let attributes = &row["attributes"];
            let created = attributes["createdAt"].clone();
            object([
                ("key", row["id"].clone()),
                ("title", attributes["title"].clone()),
                ("body", attributes["body"].clone()),
                ("unread", Value::Bool(attributes["readAt"].is_null())),
                ("createdAt", created.clone()),
                (
                    "createdText",
                    Value::from(format_value(
                        &created,
                        Some(&object([("kind", Value::from("datetime"))])),
                        env.time_zone,
                        env.locale,
                    )),
                ),
                ("opens", Value::Bool(!target_of(env, row).is_null())),
                (
                    "unreadLabel",
                    if attributes["readAt"].is_null() {
                        text("blocks.inbox.unread")
                    } else {
                        Value::Null
                    },
                ),
            ])
        })
        .collect();
    if items.is_empty() {
        model["emptyText"] = text("blocks.inbox.empty");
    }
    let unread = rows.iter().any(|row| row["attributes"]["readAt"].is_null());
    model["items"] = Value::Array(items);
    let limit = limit_of(props);
    model["viewAll"] = match limit {
        Some(_) => object([
            ("label", text("blocks.inbox.viewAll")),
            ("link", link(env, Some(INBOX_ROUTE), Map::new())),
        ]),
        None => Value::Null,
    };
    model["more"] = if limit.is_none() && list["next"].is_string() {
        object([
            ("label", text("blocks.inbox.more")),
            ("busy", Value::Bool(controller.block_busy(node, MORE))),
            (
                "failed",
                Value::Bool(controller.local(node, "moreFailed") == Some(&Value::Bool(true))),
            ),
        ])
    } else {
        Value::Null
    };
    model["markAll"] = if unread && list["noMarkAll"] != true && !env.read_only {
        object([
            ("label", text("blocks.inbox.markAll")),
            ("busy", Value::Bool(controller.block_busy(node, ALL))),
            (
                "failed",
                Value::Bool(controller.local(node, "markError") == Some(&Value::Bool(true))),
            ),
        ])
    } else {
        Value::Null
    };
    model
}

#[cfg(test)]
mod tests;
