//! `kn.menu-tree` (kn-dev spec p2/22 → Editor, p2/46 R25): edits one `ui-menus` row's `items`.
//! The port of `MenuTree.tsx` and `menuTree.ts`. The block reads the row with its `ETag`, the route
//! catalog and the collections itself; every edit changes a draft, and `save` PATCHes the draft
//! with `If-Match`. A refusal's errors show at the item their pointer names. Row events name the
//! item by `key` (R29); a key the draft does not hold is dropped.

use serde_json::{Map, Value};

use crate::controller::{Controller, Env, JSON_API, encode_component};
use crate::egress::Request;
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};

const KINDS: [&str; 4] = ["link", "group", "source", "action"];
pub(crate) const SOURCES: [&str; 2] = ["collections", "setup-categories"];
pub(crate) const ACTIONS: [&str; 6] = [
    "shell.sign-out",
    "shell.switch-workspace",
    "shell.switch-assignment",
    "shell.theme-mode",
    "shell.density",
    "shell.api-tokens",
];
const PAGE: [(&str, &str); 3] = [
    ("page[number]", "1"),
    ("page[size]", "200"),
    ("sort", "name"),
];

/// An item's place: `[i]` at the top, `[i, j]` in a group (groups hold one level).
type Place = Vec<usize>;

pub(crate) fn kind_of(item: &Value) -> &'static str {
    if item.get("children").is_some() {
        "group"
    } else if item.get("source").is_some() {
        "source"
    } else if item.get("action").is_some() {
        "action"
    } else {
        "link"
    }
}

fn children(item: &Value) -> &[Value] {
    item.get("children")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn free_key(items: &[Value]) -> String {
    let keys: Vec<&str> = items
        .iter()
        .flat_map(|item| std::iter::once(item).chain(children(item)))
        .filter_map(|item| str_of(item, "key"))
        .collect();
    let mut next = keys.len() + 1;
    while keys.contains(&format!("item-{next}").as_str()) {
        next += 1;
    }
    format!("item-{next}")
}

/// A new item of a kind; keys stay unique in the menu.
pub(crate) fn new_item(items: &[Value], kind: &str, key: Option<&str>) -> Value {
    let key = key.map_or_else(|| free_key(items), str::to_owned);
    match kind {
        "group" => object([
            ("key", Value::from(key.clone())),
            ("label", Value::from(key)),
            ("children", Value::Array(Vec::new())),
        ]),
        "source" => object([
            ("key", Value::from(key)),
            ("source", Value::from("collections")),
        ]),
        "action" => object([
            ("key", Value::from(key)),
            ("action", Value::from("shell.sign-out")),
        ]),
        _ => object([("key", Value::from(key)), ("route", Value::from(""))]),
    }
}

/// Where the item with `key` stands.
pub(crate) fn place_of(items: &[Value], key: &str) -> Option<Place> {
    for (i, item) in items.iter().enumerate() {
        if str_of(item, "key") == Some(key) {
            return Some(vec![i]);
        }
        if let Some(j) = children(item)
            .iter()
            .position(|child| str_of(child, "key") == Some(key))
        {
            return Some(vec![i, j]);
        }
    }
    None
}

fn item_at<'a>(items: &'a [Value], place: &[usize]) -> Option<&'a Value> {
    let top = items.get(place[0])?;
    match place.get(1) {
        None => Some(top),
        Some(j) => children(top).get(*j),
    }
}

/// The list that holds the item, replaced by `change`.
fn with_siblings(
    items: &[Value],
    place: &[usize],
    change: impl FnOnce(Vec<Value>, usize) -> Vec<Value>,
) -> Vec<Value> {
    let Some(&j) = place.get(1) else {
        return change(items.to_vec(), place[0]);
    };
    let mut out = items.to_vec();
    if let Some(Value::Object(group)) = out.get_mut(place[0]) {
        let siblings = group
            .get("children")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        group.insert("children".into(), Value::Array(change(siblings, j)));
    }
    out
}

pub(crate) fn replace_at(items: &[Value], place: &[usize], item: Value) -> Vec<Value> {
    with_siblings(items, place, |mut siblings, index| {
        if let Some(slot) = siblings.get_mut(index) {
            *slot = item;
        }
        siblings
    })
}

pub(crate) fn remove_at(items: &[Value], place: &[usize]) -> Vec<Value> {
    with_siblings(items, place, |mut siblings, index| {
        if index < siblings.len() {
            siblings.remove(index);
        }
        siblings
    })
}

/// Moves the item one place among its siblings; at either end nothing changes.
pub(crate) fn move_by(items: &[Value], place: &[usize], up: bool) -> Vec<Value> {
    with_siblings(items, place, |mut siblings, index| {
        let target = if up {
            index.checked_sub(1)
        } else {
            Some(index + 1)
        };
        if let Some(target) = target.filter(|t| *t < siblings.len())
            && index < siblings.len()
        {
            siblings.swap(index, target);
        }
        siblings
    })
}

/// True when the item can go into the group just above it.
pub(crate) fn can_indent(items: &[Value], place: &[usize]) -> bool {
    if place.len() != 1 || place[0] == 0 {
        return false;
    }
    match (items.get(place[0]), items.get(place[0] - 1)) {
        (Some(item), Some(above)) => kind_of(above) == "group" && kind_of(item) != "group",
        _ => false,
    }
}

/// The item joins the end of the group above it.
pub(crate) fn indent(items: &[Value], place: &[usize]) -> Vec<Value> {
    if !can_indent(items, place) {
        return items.to_vec();
    }
    let mut out = items.to_vec();
    let item = out.remove(place[0]);
    if let Some(Value::Object(group)) = out.get_mut(place[0] - 1) {
        let mut list = group
            .get("children")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        list.push(item);
        group.insert("children".into(), Value::Array(list));
    }
    out
}

/// The item leaves its group and stands right after it.
pub(crate) fn outdent(items: &[Value], place: &[usize]) -> Vec<Value> {
    if place.len() != 2 {
        return items.to_vec();
    }
    let Some(item) = item_at(items, place).cloned() else {
        return items.to_vec();
    };
    let mut out = remove_at(items, place);
    out.insert(place[0] + 1, item);
    out
}

/// A route path's `:parameters`, in order.
pub(crate) fn route_params(path: &str) -> Vec<String> {
    path.split('/')
        .filter_map(|segment| segment.strip_prefix(':'))
        .map(str::to_owned)
        .collect()
}

/// The place an error pointer names: `[3]`, `[3, 1]`, `[]` for the whole tree; `None` for a
/// pointer outside `/data/attributes/items`.
pub(crate) fn error_place(pointer: Option<&str>) -> Option<Place> {
    let rest = pointer
        .unwrap_or_default()
        .strip_prefix("/data/attributes/items")?;
    let index = |text: &str| -> Option<usize> {
        let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
        (!digits.is_empty()).then(|| digits.parse().ok()).flatten()
    };
    let Some(after) = rest.strip_prefix('/') else {
        return Some(Vec::new());
    };
    let Some(i) = index(after) else {
        return Some(Vec::new());
    };
    let tail = &after[i.to_string().len()..];
    match tail.strip_prefix("/children/").and_then(index) {
        Some(j) => Some(vec![i, j]),
        None => Some(vec![i]),
    }
}

fn items_of(controller: &Controller, node: &str) -> Vec<Value> {
    if let Some(Value::Array(draft)) = controller.local(node, "draft") {
        return draft.clone();
    }
    controller
        .local(node, "row")
        .and_then(|row| row.get("items"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn menu_id(props: &Map<String, Value>) -> Option<&str> {
    props
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
}

/// A failed row read as other models' errors are (`status`, `code`, `detail`, `requestId`, or
/// `kind` without an answer), with `retryable`: no answer, `408`, `429` or a `5xx`.
fn load_error(reply: &Reply) -> Value {
    let mut error = crate::models::record_list::error_of(reply);
    let retryable = match reply {
        Reply::Answer { status, .. } => matches!(status, 408 | 429 | 500..),
        Reply::Failed(_) => true,
    };
    error["retryable"] = Value::Bool(retryable);
    error
}

/// Reads the row; `quiet` after a save, so the editor keeps showing while it reads again.
fn read_row(controller: &mut Controller, io: &mut Io, node: &str, id: &str, quiet: bool) {
    controller.set_local(io, node, "error", Value::Null);
    if !quiet {
        controller.set_local(io, node, "status", Value::from("pending"));
    }
    let path = format!("/api/ui-menus/{}", encode_component(id));
    if !controller.block_http(
        io,
        node,
        "row",
        Request::get(path, Vec::new(), REQUEST_TIMEOUT_MS),
    ) {
        controller.set_local(io, node, "status", Value::from("error"));
    }
}

pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    props: &Map<String, Value>,
) {
    let Some(id) = menu_id(props) else {
        controller.set_local(io, node, "status", Value::from("error"));
        return;
    };
    read_row(controller, io, node, id, false);
    for (step, path) in [
        ("routes", "/api/ui-routes"),
        ("collections", "/api/collections"),
    ] {
        let query = PAGE
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        controller.block_http(
            io,
            node,
            step,
            Request::get(path, query, REQUEST_TIMEOUT_MS),
        );
    }
}

/// A save's refusal as messages by item key (`""` for the whole tree, or a place no item holds).
fn errors_of(body: Option<&Value>, saved: &[Value]) -> Value {
    let mut errors = Map::new();
    for entry in body
        .and_then(|body| body.get("errors"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let pointer = entry
            .get("source")
            .and_then(|source| source.get("pointer"))
            .and_then(Value::as_str);
        let key = error_place(pointer)
            .filter(|place| !place.is_empty())
            .and_then(|place| item_at(saved, &place))
            .and_then(|item| str_of(item, "key"))
            .unwrap_or_default()
            .to_owned();
        let message = str_of(entry, "detail")
            .or_else(|| str_of(entry, "title"))
            .unwrap_or_default();
        if let Value::Array(list) = errors
            .entry(key)
            .or_insert_with(|| Value::Array(Vec::new()))
        {
            list.push(Value::from(message));
        }
    }
    if errors.is_empty() {
        errors.insert("".into(), Value::Array(Vec::new()));
    }
    Value::Object(errors)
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
        "row" => {
            let (Some(body), Reply::Answer { headers, .. }) = (reply.ok_body(), reply) else {
                controller.set_local(io, node, "error", load_error(reply));
                controller.set_local(io, node, "status", Value::from("error"));
                return;
            };
            let data = body.get("data").unwrap_or(&Value::Null);
            let etag = headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("etag"))
                .and_then(|(_, value)| value.as_str())
                .map_or(Value::Null, Value::from);
            let items = data
                .get("attributes")
                .and_then(|attributes| attributes.get("items"))
                .filter(|items| items.is_array())
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new()));
            controller.set_local(io, node, "row", object([("etag", etag), ("items", items)]));
            controller.set_local(io, node, "status", Value::from("ready"));
        }
        "routes" | "collections" => {
            let list = reply
                .ok_body()
                .and_then(|body| body.get("data"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            controller.set_local(io, node, step, Value::Array(list));
        }
        "save" => {
            controller.set_local(io, node, "saving", Value::Bool(false));
            if reply.ok_body().is_none() {
                let body = match reply {
                    Reply::Answer { body, .. } => body.as_ref(),
                    Reply::Failed(_) => None,
                };
                let saved = controller
                    .local(node, "saved")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                controller.set_local(io, node, "errors", errors_of(body, &saved));
                return;
            }
            // The saved items stand as the row until it reads again with its new ETag.
            let saved = controller
                .local(node, "saved")
                .cloned()
                .unwrap_or(Value::Null);
            if let Some(Value::Object(row)) = controller.local(node, "row").cloned() {
                let mut row = row;
                row.insert("items".into(), saved);
                controller.set_local(io, node, "row", Value::Object(row));
            }
            controller.set_local(io, node, "draft", Value::Null);
            controller.set_local(io, node, "errors", Value::Null);
            let text = env
                .message("blocks.menu.saved", &Map::new())
                .unwrap_or_else(|| "blocks.menu.saved".to_owned());
            io.push(object([
                ("kind", Value::from("toast")),
                ("severity", Value::from("success")),
                ("text", Value::from(text)),
            ]));
            if let Some(id) = controller
                .block_props(node)
                .and_then(menu_id)
                .map(str::to_owned)
            {
                read_row(controller, io, node, &id, true);
            }
            let declared = controller
                .node(node)
                .and_then(|definition| definition.get("events"))
                .and_then(|events| events.get("saved"))
                .is_some();
            if declared {
                controller.dispatch(io, env, node, "saved");
            }
        }
        _ => {}
    }
}

fn save(controller: &mut Controller, io: &mut Io, node: &str, props: &Map<String, Value>) {
    let (Some(id), Some(Value::Array(draft))) =
        (menu_id(props), controller.local(node, "draft").cloned())
    else {
        return;
    };
    if controller.local(node, "saving") == Some(&Value::Bool(true)) {
        return;
    }
    let body = object([(
        "data",
        object([
            ("type", Value::from("ui-menus")),
            ("id", Value::from(id)),
            (
                "attributes",
                object([("items", Value::Array(draft.clone()))]),
            ),
        ]),
    )]);
    let path = format!("/api/ui-menus/{}", encode_component(id));
    let mut request = Request::post(path, body, REQUEST_TIMEOUT_MS);
    request.method = "PATCH";
    request
        .headers
        .insert("Content-Type".into(), Value::from(JSON_API));
    if let Some(etag) = controller
        .local(node, "row")
        .and_then(|row| row.get("etag"))
        .filter(|etag| etag.is_string())
    {
        request.headers.insert("If-Match".into(), etag.clone());
    }
    controller.set_local(io, node, "errors", Value::Null);
    controller.set_local(io, node, "saved", Value::Array(draft));
    if controller.block_http(io, node, "save", request) {
        controller.set_local(io, node, "saving", Value::Bool(true));
    }
}

/// An edit to the item `key` names; `None` for an event this block does not take.
fn edited(items: &[Value], name: &str, payload: &Value) -> Option<Vec<Value>> {
    if name == "add" {
        let kind = str_of(payload, "kind").filter(|kind| matches!(*kind, "link" | "group"))?;
        let mut out = items.to_vec();
        out.push(new_item(items, kind, None));
        return Some(out);
    }
    let key = str_of(payload, "key")?;
    let place = place_of(items, key)?;
    let item = item_at(items, &place)?.clone();
    let text = |member: &str| str_of(payload, member).map(str::to_owned);
    let put = |mut item: Value, apply: &dyn Fn(&mut Map<String, Value>)| {
        if let Some(map) = item.as_object_mut() {
            apply(map);
        }
        replace_at(items, &place, item)
    };
    Some(match name {
        "setKind" => {
            let kind = text("kind").filter(|kind| KINDS.contains(&kind.as_str()))?;
            replace_at(items, &place, new_item(items, &kind, Some(key)))
        }
        "setLabel" if kind_of(&item) != "source" => {
            let label = text("label")?;
            put(item, &|map| {
                if label.is_empty() {
                    map.remove("label");
                } else {
                    map.insert("label".into(), Value::from(label.clone()));
                }
            })
        }
        "setRoute" if kind_of(&item) == "link" => {
            let route = text("route")?;
            put(item, &|map| {
                map.remove("params");
                map.insert("route".into(), Value::from(route.clone()));
            })
        }
        "setParam" if kind_of(&item) == "link" => {
            let (param, value) = (text("name")?, text("value")?);
            put(item, &|map| {
                let mut params = map
                    .get("params")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                params.insert(param.clone(), Value::from(value.clone()));
                map.insert("params".into(), Value::Object(params));
            })
        }
        "setSource" if kind_of(&item) == "source" => {
            let source = text("source").filter(|s| SOURCES.contains(&s.as_str()))?;
            put(item, &|map| {
                map.insert("source".into(), Value::from(source.clone()));
            })
        }
        "setAction" if kind_of(&item) == "action" => {
            let action = text("action").filter(|a| ACTIONS.contains(&a.as_str()))?;
            put(item, &|map| {
                map.insert("action".into(), Value::from(action.clone()));
            })
        }
        "moveUp" => move_by(items, &place, true),
        "moveDown" => move_by(items, &place, false),
        "indent" => indent(items, &place),
        "outdent" => outdent(items, &place),
        "remove" => remove_at(items, &place),
        _ => return None,
    })
}

/// The editor's events: `add {kind}`, the row edits by `{key}`, and `save`. `true` when taken.
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    if controller.local(node, "status").and_then(Value::as_str) != Some("ready") {
        return true;
    }
    if name == "save" {
        save(controller, io, node, props);
        return true;
    }
    let items = items_of(controller, node);
    if let Some(next) = edited(&items, name, payload) {
        if next != items {
            controller.set_local(io, node, "draft", Value::Array(next));
        }
        return true;
    }
    false
}

fn row_model(items: &[Value], place: &[usize], routes: &[Value], errors: &Value) -> Value {
    let item = item_at(items, place).unwrap_or(&Value::Null);
    let kind = kind_of(item);
    let key = str_of(item, "key").unwrap_or_default();
    let last = if place.len() == 1 {
        items.len()
    } else {
        children(&items[place[0]]).len()
    };
    let index = place[place.len() - 1];
    let route = str_of(item, "route");
    let params: Vec<Value> = if kind == "link" {
        let path = routes
            .iter()
            .find(|row| {
                route.is_some() && row.get("attributes").and_then(|a| str_of(a, "name")) == route
            })
            .and_then(|row| row.get("attributes"))
            .and_then(|a| str_of(a, "path"))
            .unwrap_or_default();
        route_params(path)
            .into_iter()
            .map(|name| {
                let value = item
                    .get("params")
                    .and_then(|params| params.get(&name))
                    .cloned()
                    .unwrap_or_else(|| Value::from(""));
                object([("name", Value::from(name)), ("value", value)])
            })
            .collect()
    } else {
        Vec::new()
    };
    let member = |name: &str| item.get(name).cloned().unwrap_or(Value::Null);
    object([
        ("key", Value::from(key)),
        ("level", Value::from(place.len())),
        ("kind", Value::from(kind)),
        ("label", member("label")),
        ("route", member("route")),
        ("params", Value::Array(params)),
        ("source", member("source")),
        ("action", member("action")),
        ("canMoveUp", Value::Bool(index > 0)),
        ("canMoveDown", Value::Bool(index + 1 < last)),
        ("canIndent", Value::Bool(can_indent(items, place))),
        ("canOutdent", Value::Bool(place.len() == 2)),
        (
            "errors",
            errors
                .get(key)
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new())),
        ),
    ])
}

/// The model (`render-models/kn.menu-tree.v1`).
pub(crate) fn model(controller: &Controller, node: &str) -> Value {
    let status = controller
        .local(node, "status")
        .cloned()
        .unwrap_or_else(|| Value::from("pending"));
    if status == "error" {
        let error = controller
            .local(node, "error")
            .filter(|error| error.is_object())
            .cloned()
            .unwrap_or_else(|| object([("retryable", Value::Bool(false))]));
        return object([("data", status), ("error", error)]);
    }
    if status != "ready" {
        return object([("data", status)]);
    }
    let items = items_of(controller, node);
    let list = |name: &str| {
        controller
            .local(node, name)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let routes = list("routes");
    let errors = controller
        .local(node, "errors")
        .cloned()
        .unwrap_or(Value::Null);
    let mut rows = Vec::new();
    for (i, item) in items.iter().enumerate() {
        rows.push(row_model(&items, &[i], &routes, &errors));
        if kind_of(item) == "group" {
            for j in 0..children(item).len() {
                rows.push(row_model(&items, &[i, j], &routes, &errors));
            }
        }
    }
    let catalog = |list: Vec<Value>, title: &str| -> Vec<Value> {
        list.iter()
            .filter_map(|row| {
                let attributes = row.get("attributes")?;
                let name = str_of(attributes, "name")?;
                let shown = str_of(attributes, title).unwrap_or(name);
                Some(object([
                    ("name", Value::from(name)),
                    ("title", Value::from(shown)),
                ]))
            })
            .collect()
    };
    let strings = |list: &[&str]| Value::Array(list.iter().map(|s| Value::from(*s)).collect());
    object([
        ("data", Value::from("ready")),
        ("rows", Value::Array(rows)),
        (
            "summary",
            errors
                .get("")
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new())),
        ),
        (
            "dirty",
            Value::Bool(controller.local(node, "draft").is_some_and(Value::is_array)),
        ),
        (
            "saving",
            Value::Bool(controller.local(node, "saving") == Some(&Value::Bool(true))),
        ),
        ("routes", Value::Array(catalog(routes, "title"))),
        (
            "collections",
            Value::Array(catalog(list("collections"), "displayName")),
        ),
        ("kinds", strings(&KINDS)),
        ("sources", strings(&SOURCES)),
        ("actions", strings(&ACTIONS)),
    ])
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn keys(items: &[Value]) -> Value {
        Value::Array(
            items
                .iter()
                .map(|item| {
                    if kind_of(item) == "group" {
                        json!({ str_of(item, "key").unwrap(): children(item).iter().map(|c| c["key"].clone()).collect::<Vec<_>>() })
                    } else {
                        item["key"].clone()
                    }
                })
                .collect(),
        )
    }

    #[test]
    fn moves_indents_and_outdents() {
        let items = vec![
            json!({"key": "a", "route": "x"}),
            json!({"key": "g", "label": "G", "children": [{"key": "b", "route": "y"}]}),
            json!({"key": "c", "action": "shell.sign-out"}),
        ];
        assert_eq!(
            keys(&move_by(&items, &[0], true)),
            json!(["a", {"g": ["b"]}, "c"])
        );
        assert_eq!(
            keys(&move_by(&items, &[0], false)),
            json!([{"g": ["b"]}, "a", "c"])
        );
        assert!(can_indent(&items, &[2]));
        assert!(!can_indent(&items, &[1]));
        assert_eq!(keys(&indent(&items, &[2])), json!(["a", {"g": ["b", "c"]}]));
        assert_eq!(
            keys(&outdent(&items, &[1, 0])),
            json!(["a", {"g": []}, "b", "c"])
        );
        assert_eq!(
            keys(&remove_at(&items, &[1, 0])),
            json!(["a", {"g": []}, "c"])
        );
        assert_eq!(place_of(&items, "b"), Some(vec![1, 0]));
        assert_eq!(new_item(&items, "link", None)["key"], "item-5");
    }

    #[test]
    fn error_pointers_name_a_place() {
        assert_eq!(
            error_place(Some("/data/attributes/items/3/route")),
            Some(vec![3])
        );
        assert_eq!(
            error_place(Some("/data/attributes/items/3/children/1/params")),
            Some(vec![3, 1])
        );
        assert_eq!(error_place(Some("/data/attributes/items")), Some(vec![]));
        assert_eq!(error_place(Some("/data/attributes/name")), None);
        assert_eq!(route_params("/r/:collection/:id"), ["collection", "id"]);
    }
}
