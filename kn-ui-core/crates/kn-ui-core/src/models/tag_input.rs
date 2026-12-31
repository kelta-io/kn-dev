//! `kn.tag-input`'s options and edits (kn-dev spec p2/45 R9–R11). Options come from exactly one
//! of `options`, the field's picklist (active options in order), `collection` with
//! `displayFields` (searched as `kn.record-input` searches: the first display field by
//! `icontains`, ten rows), or `free` text. Values keep the order chosen; a duplicate is not added;
//! at `maxItems` nothing more is added and the model says so. A value no option holds (an inactive
//! option, an unreadable record) shows its raw value until removed.
//!
//! Kept per node: `query` (the search text), `search` (`{status, options}` of a collection
//! search), `labels` (record id → label, from searches and the read of the chosen records), and
//! `announce` (the polite live region's last text).

use serde_json::{Map, Value};

use crate::controller::{Controller, Env, encode_component};
use crate::display::message;
use crate::egress::Request;
use crate::fields::field_value;
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};
use crate::models::value_input::{TAGS, Target, commit, form_field, target};

const OPTIONS: u64 = 10;
/// The most values a tag input holds (R9).
const MAX_ITEMS: u64 = 100;
const FREE_MAX: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Options,
    Picklist,
    Collection,
    Free,
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::Options => "options",
            Self::Picklist => "picklist",
            Self::Collection => "collection",
            Self::Free => "free",
        }
    }
}

fn collection(props: &Map<String, Value>) -> Option<&str> {
    props
        .get("collection")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
}

fn source(controller: &Controller, node: &str, props: &Map<String, Value>) -> Source {
    if props.get("options").is_some_and(Value::is_array) {
        Source::Options
    } else if collection(props).is_some() {
        Source::Collection
    } else if props.get("free") == Some(&Value::Bool(true)) {
        Source::Free
    } else if let Target::Field(name) = target(props)
        && form_field(controller, node, name)
            .is_some_and(|(_, field, _)| str_of(&field, "type") == Some("MULTI_PICKLIST"))
    {
        Source::Picklist
    } else {
        Source::Free
    }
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

fn chosen(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// Every option the source holds now, `(value, label)`, in order.
fn all_options(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
) -> Vec<(String, String)> {
    let pair = |option: &Value| {
        let value = str_of(option, "value")?;
        Some((
            value.to_owned(),
            str_of(option, "label").unwrap_or(value).to_owned(),
        ))
    };
    match source(controller, node, props) {
        Source::Options => props["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(pair)
            .collect(),
        Source::Picklist => {
            let Target::Field(name) = target(props) else {
                return Vec::new();
            };
            form_field(controller, node, name)
                .map(|(_, field, _)| {
                    field["picklist"]["values"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|option| option["active"] != Value::Bool(false))
                        .filter_map(pair)
                        .collect()
                })
                .unwrap_or_default()
        }
        Source::Collection => controller
            .local(node, "search")
            .and_then(|search| search["options"].as_array())
            .into_iter()
            .flatten()
            .filter_map(pair)
            .collect(),
        Source::Free => Vec::new(),
    }
}

/// The label a chosen value shows: its option's, a record's learned label, else the raw value.
fn label_of(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    value: &str,
) -> (String, bool) {
    if let Some((_, label)) = all_options(controller, node, props)
        .into_iter()
        .find(|(v, _)| v == value)
    {
        return (label, true);
    }
    if let Some(label) = controller
        .local(node, "labels")
        .and_then(|labels| labels.get(value))
        .and_then(Value::as_str)
    {
        return (label.to_owned(), true);
    }
    let free = source(controller, node, props) == Source::Free;
    (value.to_owned(), free)
}

/// `maxItems`: the prop, the entry's `maxItems`, at most 100.
fn max_items(controller: &Controller, props: &Map<String, Value>) -> u64 {
    let own = props.get("maxItems").and_then(Value::as_u64);
    let entry = match target(props) {
        Target::State(name) => controller
            .definition
            .get("state")
            .and_then(|state| state.get(name))
            .and_then(|entry| entry.pointer("/schema/maxItems"))
            .and_then(Value::as_u64),
        _ => None,
    };
    own.into_iter()
        .chain(entry)
        .chain([MAX_ITEMS])
        .min()
        .unwrap_or(MAX_ITEMS)
}

pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
    model: &mut Value,
) {
    let values = chosen(&model["value"]);
    let source = source(controller, node, props);
    let query = controller
        .local(node, "query")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let limit = max_items(controller, props);
    let full = values.len() as u64 >= limit;
    model["source"] = Value::from(source.name());
    model["chips"] = Value::Array(
        values
            .iter()
            .map(|value| {
                let (mut label, known) = label_of(controller, node, props, value);
                if !known && controller.local(node, "answered").is_some() {
                    label = message(env, "blocks.reference.unavailable", &[]);
                }
                object([
                    ("value", Value::from(value.as_str())),
                    ("label", Value::from(label.as_str())),
                    ("known", Value::Bool(known)),
                    (
                        "removeLabel",
                        Value::from(message(
                            env,
                            "kn.tag-input.remove",
                            &[("label", Value::from(label))],
                        )),
                    ),
                ])
            })
            .collect(),
    );
    let needle = query.trim().to_lowercase();
    let options: Vec<Value> = all_options(controller, node, props)
        .into_iter()
        .filter(|(_, label)| {
            source == Source::Collection
                || needle.is_empty()
                || label.to_lowercase().contains(&needle)
        })
        .map(|(value, label)| {
            let selected = values.contains(&value);
            object([
                ("value", Value::from(value)),
                ("label", Value::from(label)),
                ("selected", Value::Bool(selected)),
                ("disabled", Value::Bool(full && !selected)),
            ])
        })
        .collect();
    model["options"] = Value::Array(options);
    model["query"] = Value::from(query);
    model["search"] = controller
        .local(node, "search")
        .and_then(|search| search.get("status"))
        .cloned()
        .unwrap_or_else(|| Value::from("idle"));
    model["maxItems"] = Value::from(limit);
    model["full"] = Value::Bool(full);
    model["maxText"] = if full {
        Value::from(message(
            env,
            "kn.tag-input.max",
            &[("count", Value::from(limit))],
        ))
    } else {
        Value::Null
    };
    model["placeholder"] = props
        .get("placeholder")
        .cloned()
        .unwrap_or_else(|| Value::from(message(env, "kn.tag-input.placeholder", &[])));
    model["announce"] = controller
        .local(node, "announce")
        .cloned()
        .unwrap_or(Value::Null);
    model["sheetTitle"] = model["label"].clone();
    model["doneLabel"] = Value::from(message(env, "kn.tag-input.done", &[]));
}

/// The labels of the records chosen when the node shows (R10: an unreadable one stays raw).
pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    props: &Map<String, Value>,
    value: &Value,
) {
    let (Some(collection), ids) = (collection(props), chosen(value)) else {
        return;
    };
    if ids.is_empty() {
        return;
    }
    let path = format!("/api/{}", encode_component(collection));
    let query = vec![
        ("filter[id][in]".to_owned(), ids.join(",")),
        ("page[size]".to_owned(), ids.len().to_string()),
    ];
    let _ = controller.block_http(
        io,
        node,
        "labels",
        Request::get(path, query, REQUEST_TIMEOUT_MS),
    );
}

fn learn(controller: &mut Controller, io: &mut Io, node: &str, records: &[(String, String)]) {
    let mut labels = controller
        .local(node, "labels")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (id, label) in records {
        labels.insert(id.clone(), Value::from(label.as_str()));
    }
    controller.set_local(io, node, "labels", Value::Object(labels));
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
    let records: Option<Vec<(String, String)>> = reply.ok_body().map(|document| {
        document["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|record| {
                let id = record["id"].as_str()?.to_owned();
                let label = row_label(record, &fields);
                Some((id.clone(), if label.is_empty() { id } else { label }))
            })
            .collect()
    });
    match step {
        "labels" => {
            if let Some(records) = records {
                learn(controller, io, node, &records);
                if controller.report.is_some() {
                    // Kn-dev spec p11/02 R29: a record the answer left out is one the reader
                    // cannot open.
                    controller.set_local(io, node, "answered", Value::Bool(true));
                }
            }
        }
        "search" => {
            let search = match records {
                Some(records) => {
                    learn(controller, io, node, &records);
                    object([
                        ("status", Value::from("ready")),
                        (
                            "options",
                            Value::Array(
                                records
                                    .into_iter()
                                    .map(|(value, label)| {
                                        object([
                                            ("value", Value::from(value)),
                                            ("label", Value::from(label)),
                                        ])
                                    })
                                    .collect(),
                            ),
                        ),
                    ])
                }
                None => object([
                    ("status", Value::from("error")),
                    ("options", Value::Array(Vec::new())),
                ]),
            };
            controller.set_local(io, node, "search", search);
        }
        _ => {}
    }
}

fn search(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    props: &Map<String, Value>,
    text: &str,
) {
    controller.set_local(io, node, "query", Value::from(text));
    let Some(collection) = collection(props) else {
        return;
    };
    let text = text.trim();
    let mut query = Vec::new();
    if let Some(first) = display_fields(props).first().filter(|_| !text.is_empty()) {
        query.push((format!("filter[{first}][icontains]"), text.to_owned()));
    }
    query.push(("page[size]".to_owned(), OPTIONS.to_string()));
    let path = format!("/api/{}", encode_component(collection));
    let mut kept = controller
        .local(node, "search")
        .cloned()
        .unwrap_or_else(|| object([]));
    kept["status"] = Value::from("loading");
    controller.set_local(io, node, "search", kept);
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
            object([
                ("status", Value::from("error")),
                ("options", Value::Array(Vec::new())),
            ]),
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    let current = match target(props) {
        Target::State(entry) => chosen(controller.state_value(entry).unwrap_or(&Value::Null)),
        _ => {
            let model = crate::models::value_input::model(controller, node, TAGS, props, env);
            chosen(&model["value"])
        }
    };
    let value = payload
        .get("value")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let adding = match name {
        "search" => {
            let text = payload
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            search(controller, io, node, props, &text);
            return true;
        }
        "add" => true,
        "remove" => false,
        // The compact sheet's checklist: one option on or off.
        "toggle" => !current.iter().any(|each| each == value),
        _ => return false,
    };
    let mut next = current.clone();
    let (shown, said) = if adding {
        let value = if source(controller, node, props) == Source::Free {
            let trimmed = value.trim();
            if trimmed.is_empty() || trimmed.chars().count() > FREE_MAX {
                return true;
            }
            trimmed.to_owned()
        } else if all_options(controller, node, props)
            .iter()
            .any(|(v, _)| v == value)
        {
            value.to_owned()
        } else {
            return true;
        };
        if next.contains(&value) || next.len() as u64 >= max_items(controller, props) {
            return true;
        }
        next.push(value.clone());
        (value, "kn.tag-input.added")
    } else {
        if !next.iter().any(|each| each == value) {
            return true;
        }
        next.retain(|each| each != value);
        (value.to_owned(), "kn.tag-input.removed")
    };
    let (label, _) = label_of(controller, node, props, &shown);
    let written = Value::Array(next.into_iter().map(Value::from).collect());
    if commit(controller, io, env, node, TAGS, props, written) {
        controller.set_local(io, node, "query", Value::from(""));
        controller.set_local(
            io,
            node,
            "announce",
            Value::from(message(env, said, &[("label", Value::from(label))])),
        );
    }
    true
}
