//! The parts of a `record-entries` entry that the composer and the timeline's inline edit share
//! (kn-dev spec p8/25 R2, R10–R13, R21, R23): who may write, the fields of a type, their controls
//! (the `kn.record-control` shape, so a renderer draws them as a form's), and the request
//! members. The server decides every write; these gates only say what is drawn.

use serde_json::{Map, Value};

use crate::controller::{Controller, Env};
use crate::display::message;
use crate::fields::{FieldTypes, object_permission};
use crate::json::{object, str_of};
use crate::models::record_form::{self, Control};

/// The entry types a collection may enable, in the order the composer offers them.
pub(crate) const TYPES: [&str; 2] = ["note", "task"];
/// The permission that writes anyone's entry (R11, R13).
const MANAGE: &str = "MANAGE_RECORD_ENTRIES";
/// The collection every entry is written to.
pub(crate) const COLLECTION: &str = "record-entries";

/// Whether the caller holds the system permission `name`.
pub(crate) fn holds(env: &Env<'_>, name: &str) -> bool {
    env.manifest["principal"]["permissions"]["systemPermissions"][name] == Value::Bool(true)
}

pub(crate) fn manages(env: &Env<'_>) -> bool {
    !env.read_only && holds(env, MANAGE)
}

/// Whether the caller may update a record of `collection` (R10): the collection's own answer,
/// never an approval lock, which does not stop an entry. A read-only session may not.
pub(crate) fn may_update(env: &Env<'_>, schema: &Value, collection: &str) -> bool {
    schema["readOnly"] != Value::Bool(true) && object_permission(env, collection).edit
}

/// Whether the collection's `composer` lists `entry` (R9).
pub(crate) fn enabled(schema: &Value, entry: &str) -> bool {
    schema["composer"]
        .as_array()
        .is_some_and(|list| list.iter().any(|item| item == entry))
}

/// The fields a type's form shows, in order (R2).
pub(crate) fn fields_of_type(entry: &str) -> &'static [&'static str] {
    if entry == "task" {
        &["title", "assignee", "dueDate", "body"]
    } else {
        &["body"]
    }
}

/// One form field as a collection definition would serve it, so the form's control builder draws
/// it. The fields of a system collection are fixed: a member need not read its definition.
pub(crate) fn field(env: &Env<'_>, name: &str, entry: &str) -> Value {
    let mut field = object([
        ("name", Value::from(name)),
        (
            "displayName",
            Value::from(message(env, &format!("blocks.composer.field.{name}"), &[])),
        ),
        (
            "type",
            Value::from(match name {
                "body" => "RICH_TEXT",
                "assignee" => "LOOKUP",
                "dueDate" => "DATE",
                _ => "STRING",
            }),
        ),
        (
            "required",
            Value::Bool(matches!(
                (entry, name),
                ("task", "title") | ("note", "body")
            )),
        ),
    ]);
    if name == "assignee" {
        field["reference"] = object([("target", Value::from("users"))]);
    }
    field
}

/// The controls of `names`, the values and errors by field name; `node` keeps the reference
/// search (`search:assignee`). `assignee_label` names the stored assignee.
#[allow(clippy::too_many_arguments)]
pub(crate) fn controls(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    entry: &str,
    types: &FieldTypes,
    values: &Map<String, Value>,
    errors: &Map<String, Value>,
    busy: bool,
    assignee_label: Option<String>,
) -> Vec<Value> {
    fields_of_type(entry)
        .iter()
        .map(|name| {
            record_form::control_of(
                controller,
                env,
                node,
                &field(env, name, entry),
                types,
                &Control {
                    values,
                    error: errors.get(*name).and_then(Value::as_str),
                    busy,
                    stored_record: false,
                    stored_label: (*name == "assignee")
                        .then(|| assignee_label.clone())
                        .flatten(),
                },
            )
        })
        .collect()
}

/// The control's value as the draft keeps it: a body in canonical rich text.
pub(crate) fn kept(name: &str, value: &Value) -> Value {
    if name == "body" {
        crate::rich_text::control(value)
    } else {
        value.clone()
    }
}

/// A draft's body as the document to send; `None` when there is no text.
pub(crate) fn body_of(value: Option<&Value>) -> Option<Value> {
    let document = match value? {
        Value::String(text) if text.trim().is_empty() => return None,
        Value::String(text) => serde_json::from_str::<Value>(text)
            .ok()
            .filter(Value::is_object)
            .unwrap_or_else(|| Value::from(text.clone())),
        Value::Object(map) => Value::Object(map.clone()),
        _ => return None,
    };
    let blank = document.is_object() && kn_rich_text::value_text(&document).trim().is_empty();
    (!blank).then_some(document)
}

pub(crate) fn text_of<'a>(values: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    str_of_value(values.get(name))
}

fn str_of_value(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
}

/// Whether the draft of `entry` may be saved (R2): a task needs a title, a note a body.
pub(crate) fn complete(entry: &str, values: &Map<String, Value>) -> bool {
    if entry == "task" {
        text_of(values, "title").is_some()
    } else {
        body_of(values.get("body")).is_some()
    }
}

/// A `users` to-one linkage, or `{data: null}`.
pub(crate) fn user_linkage(id: Option<&str>) -> Value {
    object([(
        "data",
        id.map_or(Value::Null, |id| {
            object([("type", Value::from("users")), ("id", Value::from(id))])
        }),
    )])
}

/// A refused write's messages: each drawn field's own, and the rest as one text.
pub(crate) fn refusal(
    env: &Env<'_>,
    reply: &crate::io::Reply,
    drawn: &[&str],
) -> (Map<String, Value>, Option<String>) {
    use crate::models::record_write::{SaveError, save_error};
    let mut errors = Map::new();
    let mut rest = Vec::new();
    match save_error(reply) {
        SaveError::Fields { fields, summary } => {
            for (name, messages) in fields {
                let text = messages
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ");
                if drawn.contains(&name.as_str()) {
                    errors.insert(name, Value::from(text));
                } else {
                    rest.push(text);
                }
            }
            rest.extend(summary);
        }
        _ => {
            if let Some(detail) =
                str_of(&crate::models::record_list::error_of(reply), "detail").map(str::to_owned)
            {
                rest.push(detail);
            }
        }
    }
    let text = if rest.is_empty() {
        errors
            .is_empty()
            .then(|| message(env, "blocks.composer.failed", &[]))
    } else {
        Some(rest.join(" "))
    };
    (errors, text)
}
