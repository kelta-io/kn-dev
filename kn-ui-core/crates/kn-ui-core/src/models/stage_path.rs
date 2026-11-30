//! `kn.stage-path` (kn-dev spec p2/44 R25–R31): where the record in context is in an ordered set
//! of stages and, when the caller may edit the field, a move to another one. The record is the
//! `kn.record-detail` ancestor's; the stages are a picklist field's active options, or a lookup
//! field's target rows (`stageFilter`, `stageSort`, at most 30) read as the caller. A move is one
//! `PATCH` of the field with the detail's `If-Match`; success reads the record again, a stale
//! write opens the detail's conflict dialog, a refusal shows its errors under the path. The path
//! model (`stage_path`) is pure, on kn-protocol `ui/conformance/stage-path/model.json`.

use serde_json::{Map, Value};

use crate::controller::{Catalog, Controller, Env, encode_component};
use crate::display::message;
use crate::egress::Request;
use crate::fields::{field_label, field_named, field_value, fields_of, is_editable, name_of};
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};
use crate::models::record_detail;
use crate::models::record_write::{self, SaveError};
use crate::query::{criteria_of, filter_pairs};

const STAGES_STEP: &str = "stages";
const MOVE_STEP: &str = "move";
/// R26: a lookup shows at most this many stages.
const MAX_STAGES: usize = 30;

/// One stage: its key (an option's value or a row's id) and its label.
pub(crate) struct Stage {
    pub(crate) key: String,
    pub(crate) label: String,
}

/// R27: the steps with their status and the current step's index.
pub(crate) fn stage_path(
    stages: &[Stage],
    current: Option<&str>,
    current_label: Option<&str>,
    terminal: &[String],
) -> Value {
    let is_terminal = |key: &str| terminal.iter().any(|each| each == key);
    let known = current.is_some_and(|current| stages.iter().any(|stage| stage.key == current));
    let terminal_current = current.is_some_and(|current| known && is_terminal(current));
    let mut ordered: Vec<&Stage> = stages
        .iter()
        .filter(|stage| !is_terminal(&stage.key))
        .collect();
    ordered.extend(stages.iter().filter(|stage| is_terminal(&stage.key)));
    let mut steps = Vec::new();
    if let (Some(current), false) = (current, known) {
        steps.push(step(current, current_label.unwrap_or(current), "current"));
    }
    let position = current
        .filter(|_| known && !terminal_current)
        .and_then(|current| ordered.iter().position(|stage| stage.key == current));
    for (index, stage) in ordered.iter().enumerate() {
        let status = if Some(stage.key.as_str()) == current && known {
            "current"
        } else if is_terminal(&stage.key) {
            "terminal"
        } else if terminal_current || position.is_some_and(|position| index < position) {
            "complete"
        } else {
            "upcoming"
        };
        steps.push(step(&stage.key, &stage.label, status));
    }
    let index = steps.iter().position(|step| step["status"] == "current");
    object([
        ("steps", Value::Array(steps)),
        ("currentIndex", index.map_or(Value::Null, Value::from)),
    ])
}

fn step(key: &str, label: &str, status: &str) -> Value {
    object([
        ("key", Value::from(key)),
        ("label", Value::from(label)),
        ("status", Value::from(status)),
    ])
}

/// The record detail this path shows the record of, with its props.
fn detail_of(controller: &Controller, node: &str) -> Option<(String, Map<String, Value>)> {
    let detail = controller.ancestor(node, &[record_detail::KEY])?;
    let props = controller
        .block_props(&detail)
        .cloned()
        .or_else(|| {
            controller
                .node(&detail)
                .and_then(|definition| definition["props"].as_object().cloned())
        })
        .unwrap_or_default();
    Some((detail, props))
}

fn field_of<'a>(schema: &'a Value, props: &Map<String, Value>) -> Option<&'a Value> {
    field_named(schema, props.get("field").and_then(Value::as_str)?)
}

fn target_of(field: &Value) -> Option<&str> {
    str_of(&field["reference"], "target")
}

fn is_picklist(field: &Value) -> bool {
    field["picklist"]["values"].is_array()
}

fn fail(controller: &mut Controller, io: &mut Io, node: &str, code: &str, status: Option<u64>) {
    controller.set_local(
        io,
        node,
        "stages",
        object([
            ("status", Value::from("error")),
            ("code", Value::from(code)),
            ("httpStatus", status.map_or(Value::Null, Value::from)),
        ]),
    );
}

/// Reads what the path needs: the record's definition, then a lookup's target and its stages.
pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    _env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    if controller.local(node, "stages").is_some() {
        return;
    }
    let Some((_, detail_props)) = detail_of(controller, node) else {
        return fail(controller, io, node, "noRecord", None);
    };
    let Some(collection) = record_detail::collection_of(&detail_props).map(str::to_owned) else {
        return;
    };
    let schema = match controller.collection_schema(io, node, &collection) {
        Catalog::Pending => return,
        Catalog::Error(status) => return fail(controller, io, node, "read", status),
        Catalog::Ready(schema) => schema,
    };
    let Some(field) = field_of(&schema, props).cloned() else {
        return fail(controller, io, node, "notAStage", None);
    };
    if is_picklist(&field) {
        controller.set_local(
            io,
            node,
            "stages",
            object([("status", Value::from("ready"))]),
        );
        return;
    }
    let Some(target) = target_of(&field).map(str::to_owned) else {
        return fail(controller, io, node, "notAStage", None);
    };
    match controller.collection_schema(io, node, &target) {
        Catalog::Pending => return,
        Catalog::Error(status) => return fail(controller, io, node, "read", status),
        Catalog::Ready(_) => {}
    }
    let mut query = vec![("page[size]".to_owned(), (MAX_STAGES + 1).to_string())];
    if let Some(sort) = props.get("stageSort").and_then(Value::as_str) {
        query.push(("sort".to_owned(), sort.to_owned()));
    }
    let Some(pairs) = filter_pairs(&criteria_of(props.get("stageFilter"))) else {
        return fail(controller, io, node, "read", None);
    };
    query.extend(pairs);
    controller.set_local(
        io,
        node,
        "stages",
        object([("status", Value::from("loading"))]),
    );
    let request = Request::get(
        format!("/api/{}", encode_component(&target)),
        query,
        REQUEST_TIMEOUT_MS,
    );
    if !controller.block_http(io, node, STAGES_STEP, request) {
        fail(controller, io, node, "read", None);
    }
}

/// A definition the path waited on answered.
pub(crate) fn resume(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    start(controller, io, env, node, props);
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
        STAGES_STEP => match reply.ok_body() {
            Some(document) => {
                let rows = document["data"].as_array().cloned().unwrap_or_default();
                if rows.len() > MAX_STAGES {
                    return fail(controller, io, node, "tooMany", None);
                }
                controller.set_local(
                    io,
                    node,
                    "stages",
                    object([
                        ("status", Value::from("ready")),
                        ("rows", Value::Array(rows)),
                    ]),
                );
            }
            None => fail(controller, io, node, "read", reply.error_status()),
        },
        MOVE_STEP => move_answered(controller, io, env, node, reply),
        _ => {}
    }
}

fn move_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    reply: &Reply,
) {
    let Some((detail, detail_props)) = detail_of(controller, node) else {
        return;
    };
    if reply.ok_body().is_some() {
        let target = controller
            .local(node, "selected")
            .cloned()
            .unwrap_or(Value::Null);
        controller.set_local(io, node, "selected", Value::Null);
        controller.set_local(io, node, "errors", Value::Null);
        controller.set_local(io, node, "moved", target);
        record_detail::read(controller, io, env, &detail, &detail_props);
        controller.dispatch(io, env, node, "change");
        return;
    }
    let schema = record_detail::collection_of(&detail_props)
        .and_then(|collection| controller.schema_of(collection))
        .cloned()
        .unwrap_or(Value::Null);
    let errors: Vec<Value> = match record_write::save_error(reply) {
        SaveError::Stale => {
            controller.set_local(io, &detail, "conflict", Value::Bool(true));
            Vec::new()
        }
        SaveError::Fields { fields, summary } => {
            let mut lines: Vec<Value> = fields
                .iter()
                .flat_map(|(name, messages)| {
                    let label =
                        field_named(&schema, name).map_or_else(|| name.clone(), field_label);
                    messages
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .filter_map(move |text| {
                            text.as_str()
                                .map(|text| Value::from(format!("{label}: {text}")))
                        })
                })
                .collect();
            lines.extend(summary.into_iter().map(Value::from));
            lines
        }
        SaveError::ReadOnly | SaveError::Other(None) => {
            vec![Value::from(message(env, "blocks.error.title", &[]))]
        }
        SaveError::Other(Some(detail)) => vec![Value::from(detail)],
    };
    controller.set_local(io, node, "errors", Value::Array(errors));
}

/// A picklist field's stages: its active options in their order (R26).
fn picklist_stages(field: &Value) -> Vec<Stage> {
    field["picklist"]["values"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|option| option["active"] != Value::Bool(false))
        .filter_map(|option| {
            let key = crate::fields::as_text(option.get("value"));
            (!key.is_empty()).then(|| Stage {
                label: str_of(option, "label").map_or_else(|| key.clone(), str::to_owned),
                key,
            })
        })
        .collect()
}

/// A stage row's label: its display field, else its first text field, else its id.
fn row_label(row: &Value, schema: Option<&Value>) -> String {
    let display = schema
        .and_then(|schema| str_of(schema, "displayField"))
        .and_then(|name| field_value(row, name))
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty());
    let text = display.or_else(|| {
        schema
            .map(fields_of)
            .unwrap_or_default()
            .iter()
            .filter(|field| {
                str_of(field, "type").is_some_and(|kind| {
                    kind.eq_ignore_ascii_case("string") || kind.eq_ignore_ascii_case("text")
                })
            })
            .find_map(|field| field_value(row, name_of(field)).and_then(Value::as_str))
            .filter(|text| !text.is_empty())
    });
    text.map_or_else(
        || str_of(row, "id").unwrap_or_default().to_owned(),
        str::to_owned,
    )
}

pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let stages_state = controller
        .local(node, "stages")
        .cloned()
        .unwrap_or(Value::Null);
    let error = |code: &str| {
        let key = match code {
            "tooMany" => "blocks.stagePath.tooMany",
            "notAStage" => "blocks.stagePath.notAStage",
            _ => "blocks.error.title",
        };
        object([
            ("status", Value::from("error")),
            ("errorText", Value::from(message(env, key, &[]))),
            (
                "retryLabel",
                Value::from(message(env, "blocks.view.retry", &[])),
            ),
            (
                "label",
                Value::from(message(env, "blocks.stagePath.label", &[])),
            ),
        ])
    };
    if stages_state["status"] == "error" {
        return error(stages_state["code"].as_str().unwrap_or("read"));
    }
    let loading = || object([("status", Value::from("loading"))]);
    let Some((detail, detail_props)) = detail_of(controller, node) else {
        return error("noRecord");
    };
    let (Some(schema), Some(record)) = (
        record_detail::collection_of(&detail_props)
            .and_then(|collection| controller.schema_of(collection)),
        record_detail::record_of(controller, &detail),
    ) else {
        return loading();
    };
    if stages_state["status"] != "ready" {
        return loading();
    }
    let Some(field) = field_of(schema, props) else {
        return error("notAStage");
    };
    let field_name = name_of(field).to_owned();
    let (stages, guidance) = if is_picklist(field) {
        (picklist_stages(field), Map::new())
    } else {
        let rows = stages_state["rows"].as_array().cloned().unwrap_or_default();
        let target_schema = target_of(field).and_then(|target| controller.schema_of(target));
        let guidance_field = props.get("guidance").and_then(Value::as_str);
        let mut guidance = Map::new();
        let stages = rows
            .iter()
            .filter_map(|row| {
                let key = str_of(row, "id")?.to_owned();
                if let Some(name) = guidance_field
                    && let Some(Value::String(text)) = field_value(row, name)
                {
                    guidance.insert(key.clone(), Value::from(text.clone()));
                }
                Some(Stage {
                    label: row_label(row, target_schema),
                    key,
                })
            })
            .collect();
        (stages, guidance)
    };
    let current = field_value(&record, &field_name)
        .filter(|value| !value.is_null())
        .map(|value| crate::fields::as_text(Some(value)))
        .filter(|text| !text.is_empty());
    let terminal: Vec<String> = props
        .get("terminal")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|value| crate::fields::as_text(Some(value)))
        .collect();
    let mut model = stage_path(&stages, current.as_deref(), None, &terminal);
    let collection = record_detail::collection_of(&detail_props).unwrap_or_default();
    let editable = props.get("editable") != Some(&Value::Bool(false))
        && record_detail::can_edit(env, schema, collection, &record)
        && is_editable(field, schema, env, true);
    let selected = controller
        .local(node, "selected")
        .and_then(Value::as_str)
        .filter(|key| {
            editable
                && stages.iter().any(|stage| stage.key == *key)
                && Some(*key) != current.as_deref()
        })
        .map(str::to_owned);
    let selected_label = selected
        .as_deref()
        .and_then(|key| stages.iter().find(|stage| stage.key == key))
        .map(|stage| stage.label.clone());
    let count = model["steps"].as_array().map_or(0, Vec::len);
    let position = model["currentIndex"].as_u64().map_or(0, |index| index + 1);
    let current_label = model["currentIndex"]
        .as_u64()
        .and_then(|index| model["steps"][usize::try_from(index).unwrap_or(0)]["label"].as_str())
        .unwrap_or_default()
        .to_owned();
    let shown_guidance = selected
        .as_deref()
        .or(current.as_deref())
        .and_then(|key| guidance.get(key))
        .cloned()
        .unwrap_or(Value::Null);
    let moved = controller
        .local(node, "moved")
        .and_then(Value::as_str)
        .and_then(|key| stages.iter().find(|stage| stage.key == key))
        .map_or(Value::Null, |stage| {
            Value::from(message(
                env,
                "blocks.stagePath.moved",
                &[("stage", Value::from(stage.label.clone()))],
            ))
        });
    model["status"] = Value::from("ready");
    model["editable"] = Value::Bool(editable);
    model["busy"] = Value::Bool(controller.block_busy(node, MOVE_STEP));
    model["selected"] = selected.map_or(Value::Null, Value::from);
    model["moveLabel"] = selected_label.map_or(Value::Null, |label| {
        Value::from(message(
            env,
            "blocks.stagePath.move",
            &[("stage", Value::from(label))],
        ))
    });
    model["label"] = Value::from(message(env, "blocks.stagePath.label", &[]));
    model["stepOf"] = Value::from(message(
        env,
        "blocks.stagePath.stepOf",
        &[
            ("stage", Value::from(current_label)),
            ("step", Value::from(position)),
            ("count", Value::from(count)),
        ],
    ));
    model["statusTexts"] = object([
        (
            "complete",
            Value::from(message(env, "blocks.stagePath.status.complete", &[])),
        ),
        (
            "current",
            Value::from(message(env, "blocks.stagePath.status.current", &[])),
        ),
        (
            "upcoming",
            Value::from(message(env, "blocks.stagePath.status.upcoming", &[])),
        ),
        (
            "terminal",
            Value::from(message(env, "blocks.stagePath.status.upcoming", &[])),
        ),
    ]);
    model["guidance"] = shown_guidance;
    model["errors"] = controller
        .local(node, "errors")
        .cloned()
        .unwrap_or(Value::Null);
    model["announcement"] = moved;
    model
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
    let shown = model(controller, node, props, env);
    if shown["editable"] != Value::Bool(true) {
        return matches!(name, "choose" | "move");
    }
    match name {
        "choose" => {
            let key = payload.get("key").cloned().unwrap_or(Value::Null);
            controller.set_local(io, node, "selected", key);
            controller.set_local(io, node, "errors", Value::Null);
            true
        }
        "move" => {
            let Some(target) = shown["selected"].as_str().map(str::to_owned) else {
                return true;
            };
            if controller.block_busy(node, MOVE_STEP) {
                return true;
            }
            let Some((detail, detail_props)) = detail_of(controller, node) else {
                return true;
            };
            let (Some(collection), Some(record)) = (
                record_detail::collection_of(&detail_props).map(str::to_owned),
                record_detail::record_of(controller, &detail),
            ) else {
                return true;
            };
            let Some(field) = controller
                .schema_of(&collection)
                .and_then(|schema| field_of(schema, props))
                .cloned()
            else {
                return true;
            };
            let id = str_of(&record, "id").unwrap_or_default().to_owned();
            let values = Map::from_iter([(name_of(&field).to_owned(), Value::from(target))]);
            let mut request = Request::post(
                format!(
                    "/api/{}/{}",
                    encode_component(&collection),
                    encode_component(&id)
                ),
                record_write::body(&collection, Some(&id), &[field], &values),
                REQUEST_TIMEOUT_MS,
            );
            request.method = "PATCH";
            if let Some(etag) = controller.local(&detail, "etag").and_then(Value::as_str) {
                request.headers.insert("If-Match".into(), Value::from(etag));
            }
            controller.set_local(io, node, "moved", Value::Null);
            if !controller.block_http(io, node, MOVE_STEP, request) {
                controller.set_local(
                    io,
                    node,
                    "errors",
                    Value::Array(vec![Value::from(message(env, "blocks.error.title", &[]))]),
                );
            }
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::models::tests::vectors;

    #[test]
    fn stage_path_vectors() {
        for case in vectors("stage-path/model.json") {
            let stages: Vec<Stage> = case["stages"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|stage| Stage {
                    key: stage["key"].as_str().unwrap_or_default().to_owned(),
                    label: stage["label"].as_str().unwrap_or_default().to_owned(),
                })
                .collect();
            let terminal: Vec<String> = case["terminal"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            let got = stage_path(
                &stages,
                case["current"].as_str(),
                case["currentLabel"].as_str(),
                &terminal,
            );
            assert_eq!(got, case["expect"], "{}", case["name"]);
        }
    }
}
