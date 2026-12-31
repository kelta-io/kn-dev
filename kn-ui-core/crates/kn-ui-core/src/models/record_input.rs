//! `kn.record-input`'s reads (kn-dev spec p6/06 C17, p2/46 R25; the port of `RecordInput.tsx`): a
//! record lookup that writes the chosen record's id to its view state entry (the core's `change`,
//! as every view input). `search {text}` reads the collection as the signed-in user: the first
//! display field by `icontains`, each fixed filter by `eq`, ten rows. The chosen record's label
//! is its display fields' text and number values joined, from the search that offered it or a
//! read of the record the entry held when the block started.
//!
//! Kept per node: `search` (`{text, status, options}`), `selected` (`{id, label}`).

use serde_json::{Map, Value};

use crate::controller::{Controller, Env, encode_component};
use crate::display::message;
use crate::egress::Request;
use crate::fields::field_value;
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::object;

const OPTIONS: u64 = 10;

fn collection(props: &Map<String, Value>) -> Option<&str> {
    props
        .get("collection")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
}

fn display_fields(props: &Map<String, Value>) -> Vec<String> {
    props
        .get("displayFields")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn state_id(controller: &Controller, props: &Map<String, Value>) -> Option<String> {
    props
        .get("state")
        .and_then(Value::as_str)
        .and_then(|state| controller.state_value(state))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

/// `rowLabel`: the display fields' values that are non-empty text or numbers, joined by a space.
fn row_label(record: &Value, fields: &[String]) -> String {
    fields
        .iter()
        .filter_map(|name| match field_value(record, name) {
            Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
            Some(Value::Number(number)) => Some(number.to_string()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    props: &Map<String, Value>,
) {
    let (Some(collection), Some(id)) = (collection(props), state_id(controller, props)) else {
        return;
    };
    let path = format!(
        "/api/{}/{}",
        encode_component(collection),
        encode_component(&id)
    );
    controller.set_local(
        io,
        node,
        "selected",
        object([("id", Value::from(id.as_str()))]),
    );
    let _ = controller.block_http(
        io,
        node,
        "selected",
        Request::get(path, Vec::new(), REQUEST_TIMEOUT_MS),
    );
}

pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    let props = controller.block_props(node).cloned().unwrap_or_default();
    let fields = display_fields(&props);
    match step {
        "selected" => {
            let mut selected = controller
                .local(node, "selected")
                .cloned()
                .unwrap_or_else(|| object([]));
            if let Some(record) = reply
                .ok_body()
                .map(|body| body["data"].clone())
                .filter(Value::is_object)
            {
                let label = row_label(&record, &fields);
                if !label.is_empty() {
                    selected["label"] = Value::from(label);
                }
            } else if controller.report.is_some() {
                // A report's address may name a record the reader cannot open (kn-dev spec p11/02
                // R29): the input says so, and an id is no name.
                selected["unavailable"] = Value::Bool(true);
            }
            controller.set_local(io, node, "selected", selected);
        }
        "search" => {
            let mut search = controller
                .local(node, "search")
                .cloned()
                .unwrap_or_else(|| object([]));
            match reply.ok_body() {
                Some(document) => {
                    let options: Vec<Value> = document["data"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|record| {
                            let label = row_label(record, &fields);
                            let id = record["id"].clone();
                            object([
                                (
                                    "label",
                                    if label.is_empty() {
                                        id.clone()
                                    } else {
                                        Value::from(label)
                                    },
                                ),
                                ("value", id),
                            ])
                        })
                        .collect();
                    search["options"] = Value::Array(options);
                    search["status"] = Value::from("ready");
                }
                None => search["status"] = Value::from("error"),
            }
            controller.set_local(io, node, "search", search);
        }
        _ => {}
    }
}

pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    if name != "search" {
        return false;
    }
    let Some(collection) = collection(props) else {
        return true;
    };
    let text = payload
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let mut query = Vec::new();
    if let Some(first) = display_fields(props).first().filter(|_| !text.is_empty()) {
        query.push((format!("filter[{first}][icontains]"), text.clone()));
    }
    for (name, wanted) in props
        .get("filters")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        if let Some(wanted) = wanted.as_str() {
            query.push((format!("filter[{name}][eq]"), wanted.to_owned()));
        }
    }
    query.push(("page[size]".to_owned(), OPTIONS.to_string()));
    controller.block_cancel(io, node, "search");
    let mut search = controller
        .local(node, "search")
        .cloned()
        .unwrap_or_else(|| object([]));
    search["text"] = Value::from(text);
    search["status"] = Value::from("loading");
    controller.set_local(io, node, "search", search);
    let path = format!("/api/{}", encode_component(collection));
    if !controller.block_http(
        io,
        node,
        "search",
        Request::get(path, query, REQUEST_TIMEOUT_MS),
    ) {
        controller.set_local(
            io,
            node,
            "search",
            object([("status", Value::from("error"))]),
        );
    }
    true
}

pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let value = state_id(controller, props);
    let search = controller.local(node, "search");
    let options = search
        .and_then(|search| search.get("options"))
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()));
    let selected_label = value.as_ref().map(|id| {
        options
            .as_array()
            .into_iter()
            .flatten()
            .find(|option| option["value"] == id.as_str())
            .and_then(|option| option["label"].as_str().map(str::to_owned))
            .or_else(|| {
                controller
                    .local(node, "selected")
                    .filter(|selected| selected["id"] == id.as_str())
                    .and_then(|selected| {
                        if selected["unavailable"] == true {
                            return Some(message(env, "blocks.reference.unavailable", &[]));
                        }
                        selected["label"].as_str().map(str::to_owned)
                    })
            })
            .unwrap_or_else(|| id.clone())
    });
    object([
        (
            "selectedLabel",
            selected_label.map_or(Value::Null, Value::from),
        ),
        ("options", options),
        (
            "status",
            search
                .and_then(|search| search.get("status"))
                .cloned()
                .unwrap_or(Value::from("idle")),
        ),
        (
            "placeholder",
            Value::from(message(env, "blocks.recordInput.search", &[])),
        ),
    ])
}
