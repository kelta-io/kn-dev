//! `kn.record-composer` (kn-dev spec p8/25 R23, R24, R26): a note, a task or a file added to a
//! record from its page. The record is its `collection` and `record` props, else its nearest
//! `kn.record-detail`'s. The types are the collection's `composer` (R9) that the caller may
//! create (R10: update the record); `file` is the attach control, kn-files' two module routes
//! and `KN_FILES__USE`. A read-only session draws nothing.
//!
//! `submit` is one `POST /api/record-entries`; `attach` is `kn.upload-button`'s chain with the
//! record as parent. A success clears the form and reads the record's timelines again; a failure
//! keeps the draft and shows the server's `detail`; a press while one runs is ignored. The draft
//! is node state: it lasts while the block is mounted, never past a reload.
//!
//! Kept per node: `draft` (`{type, open, values, errors}`), `submitting`, `failure`, the
//! upload's `busy`, `uploadFailure`, `done`, `file` and `created`, and `search:assignee`.

use jiff::ToSpan;
use serde_json::{Map, Value};

use crate::controller::{Catalog, Controller, Env, JSON_API};
use crate::display::message;
use crate::egress::Request;
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};
use crate::models::entry_form::{self, COLLECTION, TYPES};
use crate::models::record_detail::{self, KEY as DETAIL_KEY};
use crate::models::{activity, record_form, upload_button};

pub(crate) const KEY: &str = "kn.record-composer";
const SUBMIT_STEP: &str = "submit";
const PICK_STEP: &str = "pick";
const FILES: &str = "kn-files";

struct Target {
    collection: String,
    id: String,
}

/// The record the composer writes to.
fn target_of(controller: &Controller, node: &str, props: &Map<String, Value>) -> Option<Target> {
    let detail = controller
        .ancestor(node, &[DETAIL_KEY])
        .and_then(|detail| controller.block_props(&detail));
    let text = |name: &str| {
        props
            .get(name)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
    };
    let collection = text("collection")
        .or_else(|| detail.and_then(record_detail::collection_of))?
        .to_owned();
    let id = text("record")
        .or_else(|| {
            detail
                .and_then(|detail| detail.get("id"))
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
        })?
        .to_owned();
    Some(Target { collection, id })
}

/// What the composer offers on a record.
struct Offer {
    types: Vec<&'static str>,
    attach: bool,
}

/// `file` in the collection's `composer`, the permission, and kn-files' two routes.
fn may_attach(env: &Env<'_>, schema: &Value) -> bool {
    entry_form::enabled(schema, "file")
        && entry_form::holds(env, "KN_FILES__USE")
        && env.module_route(FILES, "attachments", "POST").is_some()
        && env.module_route(FILES, "completions", "POST").is_some()
}

fn offer(env: &Env<'_>, schema: &Value, collection: &str) -> Option<Offer> {
    if env.read_only
        || schema["systemCollection"] == Value::Bool(true)
        || !entry_form::may_update(env, schema, collection)
    {
        return None;
    }
    let offer = Offer {
        types: TYPES
            .into_iter()
            .filter(|entry| entry_form::enabled(schema, entry))
            .collect(),
        attach: may_attach(env, schema),
    };
    (!offer.types.is_empty() || offer.attach).then_some(offer)
}

/// Whether `collection` takes an entry of `entry` from this caller (R27's gate).
pub(crate) fn may_create(env: &Env<'_>, schema: &Value, collection: &str, entry: &str) -> bool {
    !env.read_only
        && entry_form::enabled(schema, entry)
        && entry_form::may_update(env, schema, collection)
}

fn draft(controller: &Controller, node: &str) -> Value {
    controller
        .local(node, "draft")
        .cloned()
        .unwrap_or_else(|| empty_draft(None))
}

/// Whether the user put anything in the form.
pub(crate) fn typed(draft: &Value) -> bool {
    draft["values"].is_object() && draft["values"] != blank_values()
}

fn empty_draft(entry: Option<&str>) -> Value {
    object([
        ("type", entry.map_or(Value::Null, Value::from)),
        ("open", Value::Bool(false)),
        ("values", blank_values()),
        ("errors", object([])),
    ])
}

fn blank_values() -> Value {
    object([
        ("title", Value::Null),
        ("body", Value::from("")),
        ("assignee", Value::Null),
        ("dueDate", Value::Null),
    ])
}

/// The draft's type while it is offered, else the first offered.
fn active<'a>(draft: &Value, types: &'a [&'static str]) -> Option<&'a &'static str> {
    types
        .iter()
        .find(|entry| draft["type"] == **entry)
        .or_else(|| types.first())
}

fn values_of(draft: &Value) -> Map<String, Value> {
    draft["values"].as_object().cloned().unwrap_or_default()
}

fn busy(controller: &Controller, node: &str, name: &str) -> bool {
    controller.local(node, name) == Some(&Value::Bool(true))
}

pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    resume(controller, io, env, node, props);
}

/// The record's definition and the field types, then a search that waited for `users`.
pub(crate) fn resume(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    if env.read_only {
        return;
    }
    let Some(target) = target_of(controller, node, props) else {
        return;
    };
    if !matches!(
        controller.collection_schema(io, node, &target.collection),
        Catalog::Ready(_)
    ) {
        return;
    }
    let _ = controller.field_types(io, node);
    let fields = [entry_form::field(env, "assignee", "task")];
    for (field, text, found) in record_form::waiting_searches(controller, node, &fields) {
        record_form::reference_search(
            controller,
            io,
            node,
            (&found, None),
            &field,
            &text,
            &Value::Null,
        );
    }
}

/// The props `kn.upload-button`'s chain takes, the record as the file's parent.
fn upload_props(target: &Target) -> Map<String, Value> {
    Map::from_iter([
        ("module".to_owned(), Value::from(FILES)),
        ("route".to_owned(), Value::from("attachments")),
        ("complete".to_owned(), Value::from("completions")),
        ("type".to_owned(), Value::from("attachments")),
        (
            "attributes".to_owned(),
            object([
                ("collection", Value::from(target.collection.as_str())),
                ("record", Value::from(target.id.as_str())),
            ]),
        ),
    ])
}

pub(crate) fn picked(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    files: &[Value],
) {
    let props = controller.block_props(node).cloned().unwrap_or_default();
    if let Some(target) = target_of(controller, node, &props) {
        upload_button::picked_with(controller, io, env, node, &upload_props(&target), files);
    }
}

fn submit(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    if busy(controller, node, "submitting") {
        return;
    }
    let Some(target) = target_of(controller, node, props) else {
        return;
    };
    let Some(schema) = controller.schema_of(&target.collection) else {
        return;
    };
    let Some(offer) = offer(env, schema, &target.collection) else {
        return;
    };
    let draft = draft(controller, node);
    let Some(entry) = active(&draft, &offer.types).copied() else {
        return;
    };
    let values = values_of(&draft);
    if !entry_form::complete(entry, &values) || controller.record_action_inert(io) {
        return;
    }
    // Only the fields the form shows: a title typed for a task is not sent with a note.
    let drawn: Map<String, Value> = values
        .into_iter()
        .filter(|(name, _)| entry_form::fields_of_type(entry).contains(&name.as_str()))
        .collect();
    let request = create_request(&target.collection, &target.id, entry, &drawn);
    controller.set_local(io, node, "failure", Value::Null);
    controller.set_local(io, node, "submitting", Value::Bool(true));
    if !controller.block_http(io, node, SUBMIT_STEP, request) {
        controller.set_local(io, node, "submitting", Value::Bool(false));
    }
}

/// `POST /api/record-entries` of a draft: the type's fields that have a value.
pub(crate) fn create_request(
    collection: &str,
    id: &str,
    entry: &str,
    values: &Map<String, Value>,
) -> Request {
    let mut attributes = Map::from_iter([("entryType".to_owned(), Value::from(entry))]);
    let mut relationships = Map::from_iter([(
        "record".to_owned(),
        object([(
            "data",
            object([("type", Value::from(collection)), ("id", Value::from(id))]),
        )]),
    )]);
    for name in ["title", "assignee", "dueDate", "body"] {
        if entry != "task" && matches!(name, "assignee" | "dueDate") {
            continue;
        }
        match name {
            "assignee" => {
                if let Some(user) = entry_form::text_of(values, name) {
                    relationships
                        .insert("assignee".to_owned(), entry_form::user_linkage(Some(user)));
                }
            }
            "body" => {
                if let Some(body) = entry_form::body_of(values.get("body")) {
                    attributes.insert("body".to_owned(), body);
                }
            }
            _ => {
                if let Some(text) = entry_form::text_of(values, name) {
                    attributes.insert(name.to_owned(), Value::from(text));
                }
            }
        }
    }
    let body = object([(
        "data",
        object([
            ("type", Value::from(COLLECTION)),
            ("attributes", Value::Object(attributes)),
            ("relationships", Value::Object(relationships)),
        ]),
    )]);
    let mut request = Request::post(format!("/api/{COLLECTION}"), body, REQUEST_TIMEOUT_MS);
    request
        .headers
        .insert("Content-Type".into(), Value::from(JSON_API));
    request
        .headers
        .insert("Accept".into(), Value::from(JSON_API));
    request
}

fn toast(io: &mut Io, severity: &str, text: String) {
    io.push(object([
        ("kind", Value::from("toast")),
        ("severity", Value::from(severity)),
        ("text", Value::from(text)),
    ]));
}

/// Q9: an entry saved with an assignee who cannot read the record: the author is told.
pub(crate) fn notice(io: &mut Io, env: &Env<'_>, reply: &Reply) {
    if reply
        .ok_body()
        .is_some_and(|body| body["data"]["meta"]["assigneeCanRead"] == Value::Bool(false))
    {
        toast(
            io,
            "warning",
            message(env, "blocks.composer.assigneeCannotRead", &[]),
        );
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
    if record_form::is_search_step(step) {
        record_form::search_answered(controller, io, node, step, reply);
        return;
    }
    let props = controller.block_props(node).cloned().unwrap_or_default();
    let Some(target) = target_of(controller, node, &props) else {
        return;
    };
    if step != SUBMIT_STEP {
        upload_button::answered_with(
            controller,
            io,
            env,
            node,
            &upload_props(&target),
            step,
            reply,
        );
        if step == "complete" && reply.ok_body().is_some() {
            activity::refresh_record(controller, io, &target.collection, &target.id);
        }
        return;
    }
    controller.set_local(io, node, "submitting", Value::Bool(false));
    let draft_now = draft(controller, node);
    if reply.ok_body().is_some() {
        let kept = draft_now["type"].as_str().map(str::to_owned);
        controller.set_local(io, node, "draft", empty_draft(kept.as_deref()));
        controller.set_local(io, node, "search:assignee", Value::Null);
        notice(io, env, reply);
        activity::refresh_record(controller, io, &target.collection, &target.id);
        controller.reread(io);
        return;
    }
    let (errors, failure) =
        entry_form::refusal(env, reply, &["title", "body", "assignee", "dueDate"]);
    let mut draft = draft_now;
    draft["errors"] = Value::Object(errors);
    controller.set_local(io, node, "draft", draft);
    controller.set_local(
        io,
        node,
        "failure",
        failure.map_or(Value::Null, Value::from),
    );
}

/// The form opened on `entry` with `values` filled in (R27: a `log-activity` with no title and no
/// body). `false` when no composer of the record shows that type.
pub(crate) fn open(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    collection: &str,
    id: &str,
    entry: &str,
    values: &Map<String, Value>,
) -> bool {
    let Some(node) = composer_of(controller, env, collection, id, entry) else {
        return false;
    };
    let mut draft = empty_draft(Some(entry));
    draft["open"] = Value::Bool(true);
    for (name, value) in values {
        draft["values"][name.as_str()] = entry_form::kept(name, value);
    }
    controller.set_local(io, &node, "draft", draft);
    controller.set_local(io, &node, "failure", Value::Null);
    true
}

/// The mounted composer of the record that offers `entry`.
pub(crate) fn composer_of(
    controller: &Controller,
    env: &Env<'_>,
    collection: &str,
    id: &str,
    entry: &str,
) -> Option<String> {
    controller.mounted_of(KEY).into_iter().find(|node| {
        let empty = Map::new();
        let props = controller.block_props(node).unwrap_or(&empty);
        target_of(controller, node, props)
            .filter(|target| target.collection == collection && target.id == id)
            .and_then(|_| controller.schema_of(collection))
            .is_some_and(|schema| may_create(env, schema, collection, entry))
    })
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
    let mut draft = draft(controller, node);
    let submitting = busy(controller, node, "submitting");
    match name {
        "expand" => {
            draft["open"] = Value::Bool(true);
            controller.set_local(io, node, "draft", draft);
        }
        "setType" => {
            if let Some(entry) = payload.get("type").and_then(Value::as_str)
                && TYPES.contains(&entry)
                && !submitting
            {
                draft["type"] = Value::from(entry);
                draft["open"] = Value::Bool(true);
                draft["errors"] = object([]);
                controller.set_local(io, node, "draft", draft);
                controller.set_local(io, node, "failure", Value::Null);
            }
        }
        "change" => {
            if let Some(field) = payload.get("field").and_then(Value::as_str)
                && draft["values"].get(field).is_some()
                && !submitting
            {
                let value = payload.get("value").cloned().unwrap_or(Value::Null);
                draft["values"][field] = entry_form::kept(field, &value);
                draft["open"] = Value::Bool(true);
                if let Some(errors) = draft["errors"].as_object_mut() {
                    errors.remove(field);
                }
                controller.set_local(io, node, "draft", draft);
            }
        }
        "search" => {
            if payload.get("field").and_then(Value::as_str) == Some("assignee") {
                record_form::reference_search(
                    controller,
                    io,
                    node,
                    ("users", None),
                    "assignee",
                    payload.get("text").and_then(Value::as_str).unwrap_or(""),
                    &Value::Null,
                );
            }
        }
        "submit" => submit(controller, io, env, node, props),
        "attach" => {
            let offered = target_of(controller, node, props).and_then(|target| {
                let schema = controller.schema_of(&target.collection)?;
                offer(env, schema, &target.collection)
            });
            if offered.is_some_and(|offer| offer.attach)
                && !busy(controller, node, "busy")
                && !controller.record_action_inert(io)
            {
                controller.block_pick(io, node, PICK_STEP, None);
            }
        }
        "cancel" => {
            if !submitting {
                controller.set_local(io, node, "draft", empty_draft(None));
                controller.set_local(io, node, "failure", Value::Null);
                controller.set_local(io, node, "uploadFailure", Value::Null);
                controller.set_local(io, node, "search:assignee", Value::Null);
            }
        }
        _ => return false,
    }
    true
}

/// The model (`render-models/kn.record-composer.v1`).
pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let hidden = object([("shown", Value::Bool(false))]);
    let Some(target) = target_of(controller, node, props) else {
        return hidden;
    };
    let Some(schema) = controller.schema_of(&target.collection) else {
        return hidden;
    };
    let Some(offer) = offer(env, schema, &target.collection) else {
        return hidden;
    };
    let draft = draft(controller, node);
    let entry = active(&draft, &offer.types).copied();
    let values = values_of(&draft);
    let submitting = busy(controller, node, "submitting");
    let expanded = entry.is_some() && draft["open"] == true;
    let fields = match entry {
        Some(entry) if expanded => entry_form::controls(
            controller,
            env,
            node,
            entry,
            &controller.known_field_types(),
            &values,
            &draft["errors"].as_object().cloned().unwrap_or_default(),
            submitting,
            None,
        ),
        _ => Vec::new(),
    };
    let text = |key: &str| Value::from(message(env, key, &[]));
    let local = |name: &str| controller.local(node, name).cloned().unwrap_or(Value::Null);
    object([
        ("shown", Value::Bool(true)),
        ("label", text("blocks.composer.label")),
        ("expanded", Value::Bool(expanded)),
        ("placeholder", text("blocks.composer.placeholder")),
        (
            "types",
            Value::Array(
                offer
                    .types
                    .iter()
                    .map(|entry| {
                        object([
                            ("value", Value::from(*entry)),
                            ("label", text(&format!("blocks.composer.{entry}"))),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("type", entry.map_or(Value::Null, Value::from)),
        ("fields", Value::Array(fields)),
        ("busy", Value::Bool(submitting)),
        (
            "canSubmit",
            Value::Bool(
                !submitting && entry.is_some_and(|entry| entry_form::complete(entry, &values)),
            ),
        ),
        ("submitLabel", text("blocks.composer.submit")),
        ("cancelLabel", text("blocks.composer.cancel")),
        ("failure", local("failure")),
        (
            "attach",
            if offer.attach {
                object([
                    ("label", text("blocks.composer.attach")),
                    ("busy", Value::Bool(busy(controller, node, "busy"))),
                    ("failure", local("uploadFailure")),
                    ("done", local("done")),
                ])
            } else {
                Value::Null
            },
        ),
    ])
}

/// `today` in the user's zone plus `days` (R27's `dueInDays`).
pub(crate) fn due_date(env: &Env<'_>, days: i64) -> Option<String> {
    let zone = crate::daterange::time_zone(env.time_zone)?;
    let today = env
        .now
        .parse::<jiff::Timestamp>()
        .ok()?
        .to_zoned(zone)
        .date();
    let date = today.checked_add(days.clamp(-36_500, 36_500).days()).ok()?;
    Some(date.to_string())
}

/// A `log-activity` config's `entryType`, when it is one.
pub(crate) fn entry_type_of(config: &Value) -> Option<&str> {
    str_of(config, "entryType").filter(|entry| TYPES.contains(entry))
}

#[cfg(test)]
mod tests;
