//! `kn.data-table`'s row actions (kn-dev spec p4/16 G2, G9; p2/46 R25, R29, R44). Each row lists
//! the actions it can take, by their index in `rowActions`:
//! - `navigate` when the row has every param (a non-empty text or a number at its path): the
//!   `navigate` effect names the route with them;
//! - `moduleRoute` when the manifest lists the route's method for this caller and the row has a
//!   value for each `*` of its path. `POST` (the default, `data.type` its `type`, else no body) and
//!   `DELETE` call it as `kn.module-route-button` does: after a `2xx` the view's sources read again,
//!   or a redirect answer opens its declared URL; a failure shows at the row's action. `save: true`
//!   is a `GET` whose file the host saves (`files.save`), named by its `Content-Disposition`, else
//!   the row's `fileName` path (default `attributes.name`), else `blocks.dataTable.fileName`.
//!
//! A row without a key has no actions (R29: a row event names the row by key). `rowAction {key,
//! action}` runs one, asking first when it has `confirm` (`confirmAction`, `cancelAction`).
//!
//! Kept per node: `asking` (`{key, action}`), `errors` (`"<key>/<action>"` → text), `calls`
//! (step → the route a call went to).

use serde_json::{Map, Value};

use crate::controller::{Controller, Env};
use crate::display::message;
use crate::io::{Io, Reply};
use crate::json::{object, path_value, str_of};
use crate::models::chart::SourceData;
use crate::models::data_table::{key_text, rows_of};
use crate::models::module_call::{Outcome, confirm_model, failure_text, outcome, send};

/// What one action does for one row.
enum Target {
    Navigate(String, Map<String, Value>),
    Call {
        route: Value,
        method: &'static str,
        path: String,
        body: Option<Value>,
    },
    Save {
        route: Value,
        path: String,
        name: String,
    },
}

fn path_of(value: Option<&Value>) -> Option<&[Value]> {
    value.and_then(Value::as_array).map(Vec::as_slice)
}

/// `safeFileName`: control characters, `/` and `\` dropped, trimmed; never empty, `.` or `..`.
fn safe_file_name(value: Option<&Value>) -> Option<String> {
    let name: String = value?
        .as_str()?
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .collect();
    let name = name.trim();
    (!name.is_empty() && name != "." && name != "..").then(|| name.to_owned())
}

fn target(env: &Env<'_>, action: &Value, row: &Value) -> Option<Target> {
    match str_of(action, "kind")? {
        "navigate" => {
            let route = str_of(action, "route")?;
            let mut params = Map::new();
            for (name, at) in action
                .get("params")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                // A param the row lacks: no link that would land on the wrong record.
                let value = key_text(path_of(Some(at)).and_then(|at| path_value(row, at)))?;
                params.insert(name.clone(), Value::from(value));
            }
            Some(Target::Navigate(route.to_owned(), params))
        }
        "moduleRoute" => {
            let save = action.get("save").and_then(Value::as_bool) == Some(true);
            let method = match str_of(action, "method") {
                None if save => "GET",
                None | Some("POST") => "POST",
                Some("GET") => "GET",
                Some("DELETE") => "DELETE",
                Some(_) => return None,
            };
            // A save is a `GET`, and a `GET` is only a save.
            if save != (method == "GET") {
                return None;
            }
            let route = env
                .module_route(str_of(action, "module")?, str_of(action, "route")?, method)?
                .clone();
            let mut params = Vec::new();
            for at in action
                .get("params")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                params.push(key_text(
                    path_of(Some(at)).and_then(|at| path_value(row, at)),
                )?);
            }
            let path = env.module_path(&route, &params);
            if save {
                let fallback = [Value::from("attributes"), Value::from("name")];
                let at = path_of(action.get("fileName")).unwrap_or(&fallback);
                let name = safe_file_name(path_value(row, at))
                    .unwrap_or_else(|| message(env, "blocks.dataTable.fileName", &[]));
                return Some(Target::Save { route, path, name });
            }
            let body = (method == "POST")
                .then(|| action.get("type").filter(|kind| kind.is_string()))
                .flatten()
                .map(|kind| object([("data", object([("type", kind.clone())]))]));
            Some(Target::Call {
                route,
                method,
                path,
                body,
            })
        }
        _ => None,
    }
}

fn actions(props: &Map<String, Value>) -> &[Value] {
    path_of(props.get("rowActions")).unwrap_or(&[])
}

fn slot(key: &str, index: usize) -> String {
    format!("{key}/{index}")
}

fn step(key: &str, index: usize) -> String {
    format!("action:{}", slot(key, index))
}

fn row_of<'r>(rows: &'r [Value], props: &Map<String, Value>, key: &str) -> Option<&'r Value> {
    let id = [Value::from("id")];
    let key_path = path_of(props.get("rowKey")).unwrap_or(&id);
    rows.iter()
        .find(|row| key_text(path_value(row, key_path)).as_deref() == Some(key))
}

fn set_error(controller: &mut Controller, io: &mut Io, node: &str, slot: &str, text: Value) {
    let mut errors = controller
        .local(node, "errors")
        .cloned()
        .unwrap_or_else(|| object([]));
    if text.is_null() {
        if let Some(map) = errors.as_object_mut() {
            map.remove(slot);
        }
    } else {
        errors[slot] = text;
    }
    controller.set_local(io, node, "errors", errors);
}

fn run(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    index: usize,
    target: Target,
) {
    let step = step(key, index);
    if controller.block_busy(node, &step) {
        return;
    }
    let slot = slot(key, index);
    set_error(controller, io, node, &slot, Value::Null);
    let (route, sent) = match target {
        Target::Navigate(route, params) => {
            io.navigate(env.manifest, &route, params, false);
            return;
        }
        Target::Call {
            route,
            method,
            path,
            body,
        } => {
            let sent = send(controller, io, node, &step, method, path, body);
            (route, sent)
        }
        Target::Save { route, path, name } => {
            let sent = controller.block_download(io, node, &step, &path, &name);
            (route, sent)
        }
    };
    if !sent {
        let text = message(env, "blocks.moduleRoute.failed", &[]);
        set_error(controller, io, node, &slot, Value::from(text));
        return;
    }
    let mut calls = controller
        .local(node, "calls")
        .cloned()
        .unwrap_or_else(|| object([]));
    calls[step.as_str()] = route;
    controller.set_local(io, node, "calls", calls);
}

/// The row action events; `true` when taken.
#[allow(clippy::too_many_arguments)]
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    rows: &[Value],
    name: &str,
    payload: &Value,
) -> bool {
    let chosen = |payload: &Value| -> Option<(String, usize)> {
        let key = payload.get("key").and_then(Value::as_str)?.to_owned();
        let index = usize::try_from(payload.get("action")?.as_u64()?).ok()?;
        Some((key, index))
    };
    let (key, index) = match name {
        "rowAction" => match chosen(payload) {
            Some(found) => found,
            None => return true,
        },
        "confirmAction" => match controller.local(node, "asking").and_then(chosen) {
            Some(found) => found,
            None => return true,
        },
        "cancelAction" => {
            controller.set_local(io, node, "asking", Value::Null);
            return true;
        }
        _ => return false,
    };
    let Some(action) = actions(props).get(index) else {
        return true;
    };
    let Some(target) = row_of(rows, props, &key).and_then(|row| target(env, action, row)) else {
        return true;
    };
    if name == "rowAction"
        && str_of(action, "confirm").is_some()
        && !matches!(target, Target::Navigate(..))
    {
        controller.set_local(
            io,
            node,
            "asking",
            object([("key", Value::from(key)), ("action", Value::from(index))]),
        );
        return true;
    }
    controller.set_local(io, node, "asking", Value::Null);
    run(controller, io, env, node, &key, index, target);
    true
}

/// A row action's answer.
pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    let Some(slot) = step.strip_prefix("action:") else {
        return;
    };
    let mut calls = controller
        .local(node, "calls")
        .cloned()
        .unwrap_or_else(|| object([]));
    let Some(route) = calls.as_object_mut().and_then(|calls| calls.remove(step)) else {
        return;
    };
    controller.set_local(io, node, "calls", calls);
    let module = str_of(&route, "module").unwrap_or_default().to_owned();
    if slot_is_save(controller, node, slot) {
        if reply.ok_body().is_none() {
            let text = failure_text(env, &module, reply);
            set_error(controller, io, node, slot, Value::from(text));
        }
        return;
    }
    match outcome(io, env, &route, reply, false) {
        Outcome::Left => {}
        Outcome::Done => controller.reread(io),
        Outcome::Failed(text) => set_error(controller, io, node, slot, Value::from(text)),
    }
}

/// Whether the action of `slot` (`<key>/<index>`) is a save.
fn slot_is_save(controller: &Controller, node: &str, slot: &str) -> bool {
    let Some(index) = slot
        .rsplit_once('/')
        .and_then(|(_, index)| index.parse::<usize>().ok())
    else {
        return false;
    };
    controller
        .block_props(node)
        .and_then(|props| actions(props).get(index))
        .and_then(|action| action.get("save"))
        .and_then(Value::as_bool)
        == Some(true)
}

/// Each ready row's `actions` and the table's `confirm`, added to the data table's model.
pub(crate) fn with_row_actions(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
    data: SourceData,
    model: &mut Map<String, Value>,
) {
    let SourceData::Ready(result) = data else {
        return;
    };
    let rows = rows_of(&result);
    let errors = controller.local(node, "errors");
    let list = actions(props);
    if let Some(shown) = model.get_mut("rows").and_then(Value::as_array_mut) {
        for (shown, row) in shown.iter_mut().zip(rows) {
            let key = shown.get("key").and_then(Value::as_str).map(str::to_owned);
            let usable: Vec<Value> = key
                .iter()
                .flat_map(|key| {
                    list.iter().enumerate().filter_map(move |(index, action)| {
                        target(env, action, row)?;
                        let slot = slot(key, index);
                        Some(object([
                            ("action", Value::from(index)),
                            ("label", action.get("label").cloned().unwrap_or(Value::Null)),
                            (
                                "busy",
                                Value::Bool(controller.block_busy(node, &step(key, index))),
                            ),
                            (
                                "error",
                                errors
                                    .and_then(|errors| errors.get(&slot))
                                    .cloned()
                                    .unwrap_or(Value::Null),
                            ),
                        ]))
                    })
                })
                .collect();
            shown["actions"] = Value::Array(usable);
        }
    }
    let confirm = controller
        .local(node, "asking")
        .and_then(|asking| {
            let action = list.get(usize::try_from(asking.get("action")?.as_u64()?).ok()?)?;
            let mut confirm = confirm_model(
                env,
                str_of(action, "label").unwrap_or_default(),
                str_of(action, "confirm")?,
            );
            confirm["key"] = asking["key"].clone();
            confirm["action"] = asking["action"].clone();
            Some(confirm)
        })
        .unwrap_or(Value::Null);
    model.insert("confirm".to_owned(), confirm);
}
