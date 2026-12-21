//! `kn.timeline` with `activity: true` (kn-dev spec p8/25 R20–R22, R26; p2/30 R21–R24, C11, C12):
//! the record of the nearest `kn.record-detail` on one timeline, from the caller's
//! `activity-sources`. The core reads the sources, merges them, words the entries and runs a
//! note's or a task's `edit`, `remove` and `toggleDone`; a renderer only draws.
//!
//! - **Sources** (`/api/activity-sources`, every page by name, one read per session): kinds
//!   `versions`, `entries` and `notes` (`record-entries`); another kind is left out. `versions`
//!   only for a collection that tracks history, else the record's stamps. A source whose
//!   operation's system gate the caller lacks is not asked (`ui/activity-gates.json`).
//! - **Pages** by each answer's `links.next` (the same path only), twenty rows. The timeline shows
//!   only entries at or after the low-water mark (the newest last entry among sources with more),
//!   five, then five more on `more`, which also reads the mark's source on.
//! - **Failures**: `401`, `403`, `404` and `424` are silent; another is the source's, named, with
//!   its own `retry`.
//! - **Writes** (R10–R13; the server decides): the generic record API on `record-entries`. A
//!   success reads every timeline of that record again, the rows drawn until the new ones answer.
//!
//! Kept per node: `for` (`collection/id`), `sources`, `source:<name>` (`{status, rows, next,
//! pages, fresh, failed}`), `users` (id → name), `shown`, `edit`, `removing`, `writing`.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use jiff::Timestamp;
use serde_json::{Map, Value};

use crate::controller::{Catalog, Controller, Env, JSON_API, encode_component, next_page_request};
use crate::display::message;
use crate::egress::Request;
use crate::fields::{as_text, field_value};
use crate::format::format_value;
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};
use crate::models::entry_form::{self, COLLECTION};
use crate::models::record_detail::{self, KEY as DETAIL_KEY, record_ref};
use crate::models::record_form;

pub(crate) const SOURCES: &str = "activity-sources";
const KEY: &str = "kn.timeline";
const PAGE_SIZE: u64 = 20;
const STEP: u64 = 5;
const USERS_STEP: &str = "users";
const WRITE_STEP: &str = "write";
const SAVE_STEP: &str = "save";
const DOWNLOAD_STEP: &str = "download";
const SOURCE_STEP: &str = "source:";
const MAX_LABELS: usize = 100;

/// The system gate of each `GET` operation, by path with every placeholder as `{}` (kn-dev spec
/// p8/23 R23, p8/25 R22), from the contract's `agent-surface.json` (`activity_gates` test).
static GATES: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../../../kn-protocol/ui/activity-gates.json"
    ))
    .unwrap_or(Value::Null)
});

fn shape(path: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in path.chars() {
        match c {
            '{' => {
                inside = true;
                out.push('{');
            }
            '}' => {
                inside = false;
                out.push('}');
            }
            c if !inside => out.push(c),
            _ => {}
        }
    }
    out
}

fn local_path(path: &str) -> bool {
    path.starts_with("/api/") || path.starts_with("/modules/")
}

/// A row of `activity-sources` as the timeline keeps it; `None` for one it does not know.
fn source_of(row: &Value) -> Option<Value> {
    let attributes = &row["attributes"];
    let text = |name: &str| str_of(attributes, name).filter(|text| !text.is_empty());
    let name = text("name")?;
    let path = text("path").filter(|path| local_path(path))?;
    let kind = text("kind").filter(|kind| ["versions", "entries", "notes"].contains(kind))?;
    let mut source = object([
        ("name", Value::from(name)),
        (
            "order",
            Value::from(attributes["order"].as_i64().unwrap_or(0)),
        ),
        ("kind", Value::from(kind)),
        ("path", Value::from(path)),
        (
            "params",
            attributes["params"]
                .as_object()
                .map_or_else(|| object([]), |map| Value::Object(map.clone())),
        ),
    ]);
    for member in [
        "timeField",
        "actorField",
        "titleField",
        "titleMessage",
        "titleVariant",
        "detailField",
    ] {
        if let Some(value) = text(member) {
            source[member] = Value::from(value);
        }
    }
    if let Some(link) = text("link").filter(|link| local_path(link)) {
        source["link"] = Value::from(link);
    }
    Some(source)
}

fn fill(template: &str, collection: &str, id: &str, encode: bool) -> String {
    let part = |text: &str| {
        if encode {
            encode_component(text)
        } else {
            text.to_owned()
        }
    };
    template
        .replace("{collection}", &part(collection))
        .replace("{id}", &part(id))
}

// ---- the record in context ----

struct Parent {
    detail: String,
    collection: String,
    id: String,
}

fn parent_of(controller: &Controller, node: &str) -> Option<Parent> {
    let detail = controller.ancestor(node, &[DETAIL_KEY])?;
    let props = controller.block_props(&detail)?;
    let collection = record_detail::collection_of(props)?.to_owned();
    let id = str_of_map(props, "id")?.to_owned();
    Some(Parent {
        detail,
        collection,
        id,
    })
}

fn str_of_map<'a>(map: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    map.get(name)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

fn activity(controller: &Controller, node: &str) -> bool {
    controller
        .block_props(node)
        .is_some_and(|props| props.get("activity") == Some(&Value::Bool(true)))
}

/// The definition of a record's collection; `None` for a system collection, which has no timeline.
fn schema_of<'a>(controller: &'a Controller, collection: &str) -> Option<&'a Value> {
    controller
        .schema_of(collection)
        .filter(|schema| schema["systemCollection"] != Value::Bool(true))
}

fn sources(controller: &Controller, node: &str) -> Vec<Value> {
    controller
        .local(node, SOURCES)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn state_of(controller: &Controller, node: &str, name: &str) -> Value {
    controller
        .local(node, &format!("{SOURCE_STEP}{name}"))
        .cloned()
        .unwrap_or(Value::Null)
}

fn keep(controller: &mut Controller, io: &mut Io, node: &str, name: &str, state: Value) {
    controller.set_local(io, node, &format!("{SOURCE_STEP}{name}"), state);
}

// ---- reading ----

pub(crate) fn start(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    if activity(controller, node) {
        advance(controller, io, env, node);
    }
}

/// What the block waits on has answered, or it has just started: the sources are chosen once the
/// definition and the list of sources are read, and each reads its first page.
pub(crate) fn advance(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    if !activity(controller, node) {
        return;
    }
    if controller.local(node, SOURCES).is_some() {
        resume_edit_search(controller, io, env, node);
        return;
    }
    let Some(parent) = parent_of(controller, node) else {
        return;
    };
    controller.set_local(
        io,
        node,
        "for",
        Value::from(format!("{}/{}", parent.collection, parent.id)),
    );
    let schema = controller.collection_schema(io, node, &parent.collection);
    let list = controller.activity_sources(io, node);
    let _ = controller.field_types(io, node);
    let Catalog::Ready(schema) = schema else {
        return;
    };
    if schema["systemCollection"] == Value::Bool(true) {
        return;
    }
    let Catalog::Ready(rows) = list else {
        return;
    };
    controller.hold_collections(io, node, BTreeSet::from([parent.collection.clone()]));
    let tracked = schema["trackHistory"] == Value::Bool(true);
    let chosen: Vec<Value> = rows
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(source_of)
        .filter(|source| source["kind"] != "versions" || tracked)
        .filter(|source| {
            let path = shape(str_of(source, "path").unwrap_or_default());
            str_of(&GATES, &path).is_none_or(|gate| entry_form::holds(env, gate))
        })
        .collect();
    controller.set_local(io, node, SOURCES, Value::Array(chosen.clone()));
    for source in &chosen {
        read_first(controller, io, node, &parent, source);
    }
}

fn first_request(source: &Value, parent: &Parent) -> Request {
    let path = fill(
        str_of(source, "path").unwrap_or_default(),
        &parent.collection,
        &parent.id,
        true,
    );
    let mut query: Vec<(String, String)> = source["params"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, value)| {
            (
                name.clone(),
                fill(&as_text(Some(value)), &parent.collection, &parent.id, false),
            )
        })
        .collect();
    // Sorted, so an effect does not depend on the map's order.
    query.sort();
    query.push(("page[size]".to_owned(), PAGE_SIZE.to_string()));
    Request::get(path, query, REQUEST_TIMEOUT_MS)
}

fn send(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    name: &str,
    request: Request,
) -> bool {
    controller.block_http(io, node, &format!("{SOURCE_STEP}{name}"), request)
}

/// Page one of a source, into a buffer when rows are drawn already, so they stay until it is
/// whole.
fn read_first(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    parent: &Parent,
    source: &Value,
) {
    let name = str_of(source, "name").unwrap_or_default().to_owned();
    let mut state = state_of(controller, node, &name);
    if state.is_null() {
        state = object([
            ("status", Value::from("loading")),
            ("rows", Value::Array(Vec::new())),
            ("next", Value::Null),
            ("pages", Value::from(0)),
        ]);
    }
    state["failed"] = Value::Null;
    state["fresh"] = object([
        ("rows", Value::Array(Vec::new())),
        ("pages", Value::from(0)),
    ]);
    keep(controller, io, node, &name, state.clone());
    if !send(controller, io, node, &name, first_request(source, parent)) {
        state["status"] = Value::from("failed");
        state["fresh"] = Value::Null;
        keep(controller, io, node, &name, state);
    }
}

/// The next page's request, only of the source's own path (`links.next` elsewhere ends it).
fn next_request(source: &Value, parent: &Parent, link: &str, env: &Env<'_>) -> Option<Request> {
    let document = object([("links", object([("next", Value::from(link))]))]);
    let request = next_page_request(&document, env.slug, REQUEST_TIMEOUT_MS)?;
    (request.path == first_request(source, parent).path).then_some(request)
}

fn silent(reply: &Reply) -> bool {
    matches!(reply.error_status(), Some(401 | 403 | 404 | 424))
}

fn source_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    name: &str,
    reply: &Reply,
) {
    let Some(parent) = parent_of(controller, node) else {
        return;
    };
    let Some(source) = sources(controller, node)
        .into_iter()
        .find(|source| source["name"] == name)
    else {
        return;
    };
    let mut state = state_of(controller, node, name);
    let Some(rows) = reply.ok_body().and_then(|body| body["data"].as_array()) else {
        if silent(reply) {
            state = object([
                ("status", Value::from("silent")),
                ("rows", Value::Array(Vec::new())),
                ("next", Value::Null),
                ("pages", Value::from(0)),
            ]);
        } else {
            // What to ask again: a refresh from the start, else the page that failed.
            let again = if state["fresh"].is_object() {
                Value::from("first")
            } else {
                state["next"].clone()
            };
            state["status"] = Value::from("failed");
            state["fresh"] = Value::Null;
            state["failed"] = again;
        }
        keep(controller, io, node, name, state);
        return;
    };
    let rows = rows.clone();
    let next = reply
        .ok_body()
        .and_then(|body| {
            let next = &body["links"]["next"];
            next.as_str()
                .or_else(|| next["href"].as_str())
                .filter(|link| next_request(&source, &parent, link, env).is_some())
        })
        .map_or(Value::Null, Value::from);
    let refreshing = state["fresh"].is_object();
    let target = if refreshing {
        &mut state["fresh"]
    } else {
        &mut state
    };
    let mut held = target["rows"].as_array().cloned().unwrap_or_default();
    for row in rows {
        if !held.iter().any(|one| one["id"] == row["id"]) {
            held.push(row);
        }
    }
    let pages = target["pages"].as_u64().unwrap_or(0) + 1;
    target["rows"] = Value::Array(held);
    target["pages"] = Value::from(pages);
    if refreshing {
        // A refresh reads as many pages as were drawn.
        let wanted = state["pages"].as_u64().unwrap_or(0);
        let request = next
            .as_str()
            .filter(|_| pages < wanted)
            .and_then(|link| next_request(&source, &parent, link, env));
        if let Some(request) = request {
            keep(controller, io, node, name, state);
            send(controller, io, node, name, request);
            return;
        }
        state["rows"] = state["fresh"]["rows"].clone();
        state["pages"] = Value::from(pages);
        state["fresh"] = Value::Null;
    }
    state["next"] = next;
    state["status"] = Value::from("ready");
    state["failed"] = Value::Null;
    keep(controller, io, node, name, state);
    read_labels(controller, io, node);
}

/// The users its rows name, asked once each.
fn wanted_users(controller: &Controller, node: &str) -> Vec<String> {
    let known = controller.local(node, "users");
    let mut ids = BTreeSet::new();
    for source in sources(controller, node) {
        let name = str_of(&source, "name").unwrap_or_default();
        let actor = match str_of(&source, "kind") {
            Some("versions") => Some("changedBy"),
            Some("notes") => Some("createdBy"),
            _ => str_of(&source, "actorField"),
        };
        for row in state_of(controller, node, name)["rows"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let assignee = (source["kind"] == "notes").then_some("assignee");
            for member in actor.into_iter().chain(assignee) {
                if let Some(id) = field_value(row, member).and_then(Value::as_str) {
                    ids.insert(id.to_owned());
                }
            }
        }
    }
    if let Some(parent) = parent_of(controller, node)
        && schema_of(controller, &parent.collection)
            .is_some_and(|schema| schema["trackHistory"] != Value::Bool(true))
        && let Some(record) = record_ref(controller, &parent.detail)
    {
        for member in ["createdBy", "updatedBy"] {
            if let Some(id) = field_value(record, member).and_then(Value::as_str) {
                ids.insert(id.to_owned());
            }
        }
    }
    ids.into_iter()
        .filter(|id| !id.is_empty() && known.is_none_or(|known| known.get(id).is_none()))
        .take(MAX_LABELS)
        .collect()
}

fn read_labels(controller: &mut Controller, io: &mut Io, node: &str) {
    let ids = wanted_users(controller, node);
    if ids.is_empty() {
        return;
    }
    controller.set_local(
        io,
        node,
        "usersAsked",
        Value::Array(ids.iter().map(|id| Value::from(id.as_str())).collect()),
    );
    let query = vec![
        ("filter[id][in]".to_owned(), ids.join(",")),
        ("page[size]".to_owned(), ids.len().to_string()),
    ];
    controller.block_http(
        io,
        node,
        USERS_STEP,
        Request::get("/api/users", query, REQUEST_TIMEOUT_MS),
    );
}

fn user_name(row: &Value) -> Option<String> {
    let attributes = &row["attributes"];
    let name = ["firstName", "lastName"]
        .iter()
        .filter_map(|part| str_of(attributes, part))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if name.is_empty() {
        str_of(attributes, "email").map(str::to_owned)
    } else {
        Some(name)
    }
}

fn labels_answered(controller: &mut Controller, io: &mut Io, node: &str, reply: &Reply) {
    let mut known = controller
        .local(node, "users")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    // Every id asked is answered: a name, else null (shown as an unknown user).
    for id in controller
        .local(node, "usersAsked")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        known.insert(id.to_owned(), Value::Null);
    }
    for row in reply
        .ok_body()
        .and_then(|body| body["data"].as_array())
        .into_iter()
        .flatten()
    {
        if let (Some(id), Some(name)) = (str_of(row, "id"), user_name(row)) {
            known.insert(id.to_owned(), Value::from(name));
        }
    }
    controller.set_local(io, node, "users", Value::Object(known));
    read_labels(controller, io, node);
}

/// Every source of the timeline reads again, what it draws staying until it answers.
fn refresh(controller: &mut Controller, io: &mut Io, node: &str) {
    let Some(parent) = parent_of(controller, node) else {
        return;
    };
    for source in sources(controller, node) {
        let name = str_of(&source, "name").unwrap_or_default();
        if state_of(controller, node, name)["status"] != "silent" {
            read_first(controller, io, node, &parent, &source);
        }
    }
}

/// A write of the user's (R26): every timeline of the record reads again.
pub(crate) fn refresh_record(controller: &mut Controller, io: &mut Io, collection: &str, id: &str) {
    for node in controller.mounted_of(KEY) {
        if activity(controller, &node)
            && parent_of(controller, &node)
                .is_some_and(|parent| parent.collection == collection && parent.id == id)
        {
            refresh(controller, io, &node);
        }
    }
}

/// A held collection changed (p2/30 C12).
pub(crate) fn changed(controller: &mut Controller, io: &mut Io, node: &str, record: Option<&str>) {
    if activity(controller, node)
        && parent_of(controller, node)
            .is_some_and(|parent| record.is_none_or(|record| record == parent.id))
    {
        refresh(controller, io, node);
    }
}

/// The detail started again (another record, a `$retry`): its timelines start again too.
pub(crate) fn detail_started(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    detail: &str,
) {
    for node in controller.mounted_of(KEY) {
        let Some(parent) = parent_of(controller, &node) else {
            continue;
        };
        if parent.detail != detail {
            continue;
        }
        let shown = controller.local(&node, "for").and_then(Value::as_str);
        if shown.is_some_and(|shown| shown != format!("{}/{}", parent.collection, parent.id)) {
            controller.restart_block(io, env, &node, KEY);
        }
    }
}

/// The detail's record arrived: an untracked record's stamps name users too.
pub(crate) fn record_read(controller: &mut Controller, io: &mut Io, detail: &str) {
    for node in controller.mounted_of(KEY) {
        if activity(controller, &node)
            && parent_of(controller, &node).is_some_and(|parent| parent.detail == detail)
        {
            read_labels(controller, io, &node);
        }
    }
}

// ---- entries ----

struct Entry {
    key: String,
    order: i64,
    at: Timestamp,
    source: usize,
    row: Value,
    stamp: Option<&'static str>,
}

/// The rows the reader may see, newest first, and the source to read on (p2/30's low-water mark).
fn merge(
    controller: &Controller,
    node: &str,
    parent: &Parent,
    schema: &Value,
    list: &[Value],
) -> (Vec<Entry>, Option<String>) {
    let mut entries = Vec::new();
    let mut mark: Option<(Timestamp, String)> = None;
    for (index, source) in list.iter().enumerate() {
        let name = str_of(source, "name").unwrap_or_default();
        let order = source["order"].as_i64().unwrap_or(0);
        let time_field = match str_of(source, "kind") {
            Some("versions") | Some("notes") => Some("createdAt"),
            _ => str_of(source, "timeField"),
        };
        let state = state_of(controller, node, name);
        let mut last = None;
        for row in state["rows"].as_array().into_iter().flatten() {
            let Some(at) = time_field
                .and_then(|field| field_value(row, field))
                .and_then(Value::as_str)
                .and_then(|text| text.parse::<Timestamp>().ok())
            else {
                continue;
            };
            last = Some(at);
            entries.push(Entry {
                key: format!("{name}:{}", str_of(row, "id").unwrap_or_default()),
                order,
                at,
                source: index,
                row: row.clone(),
                stamp: None,
            });
        }
        if let Some(last) = last
            && !state["next"].is_null()
            && mark.as_ref().is_none_or(|(held, _)| last > *held)
        {
            mark = Some((last, name.to_owned()));
        }
    }
    if schema["trackHistory"] != Value::Bool(true)
        && let Some(record) = record_ref(controller, &parent.detail)
    {
        let text = |field: &str| field_value(record, field).and_then(Value::as_str);
        let created = text("createdAt");
        for (stamp, field) in [("created", "createdAt"), ("updated", "updatedAt")] {
            let time = text(field).filter(|time| stamp == "created" || Some(*time) != created);
            if let Some(at) = time.and_then(|time| time.parse::<Timestamp>().ok()) {
                entries.push(Entry {
                    key: format!("stamp:{stamp}"),
                    order: 0,
                    at,
                    source: usize::MAX,
                    row: record.clone(),
                    stamp: Some(stamp),
                });
            }
        }
    }
    if let Some((mark, _)) = &mark {
        entries.retain(|entry| entry.at >= *mark);
    }
    entries.sort_by(|a, b| b.at.cmp(&a.at).then(a.order.cmp(&b.order)));
    (entries, mark.map(|(_, holder)| holder))
}

fn shown_of(controller: &Controller, node: &str) -> u64 {
    controller
        .local(node, "shown")
        .and_then(Value::as_u64)
        .unwrap_or(STEP)
}

/// What the caller may do with a `record-entries` row (R10–R13).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct May {
    edit: bool,
    toggle: bool,
}

fn may(env: &Env<'_>, schema: &Value, collection: &str, row: &Value) -> May {
    if env.read_only {
        return May::default();
    }
    let me = crate::relative::Who::of(env.manifest).user;
    let mine = |field: &str| me.is_some() && field_value(row, field).and_then(Value::as_str) == me;
    let update = entry_form::may_update(env, schema, collection);
    let manage = entry_form::manages(env);
    let task = field_value(row, "entryType").and_then(Value::as_str) == Some("task");
    May {
        edit: manage || (update && mine("createdBy")),
        toggle: task && (manage || update || mine("assignee")),
    }
}

fn kind_name(entry_type: Option<&Value>) -> &'static str {
    if entry_type.and_then(Value::as_str) == Some("task") {
        "task"
    } else {
        "note"
    }
}

fn datetime(env: &Env<'_>, at: Timestamp) -> String {
    format_value(
        &Value::from(at.to_string()),
        Some(&object([("kind", Value::from("datetime"))])),
        env.time_zone,
        env.locale,
    )
}

fn name_of_user(controller: &Controller, env: &Env<'_>, node: &str, id: Option<&Value>) -> Value {
    let Some(id) = id.and_then(Value::as_str).filter(|id| !id.is_empty()) else {
        return Value::Null;
    };
    match controller
        .local(node, "users")
        .and_then(|users| users.get(id))
    {
        Some(Value::String(name)) => Value::from(name.as_str()),
        Some(_) => Value::from(message(env, "blocks.reference.unknownUser", &[])),
        None => Value::Null,
    }
}

fn source_label(env: &Env<'_>, name: &str) -> String {
    let key = format!("blocks.activity.source.{name}");
    env.message(&key, &Map::new()).unwrap_or_else(|| {
        let words = name.replace('-', " ");
        let mut chars = words.chars();
        chars.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(chars).collect()
        })
    })
}

/// An `entries` row's title (p3/12 C9): the variant's message, the message, `titleField`, else the
/// source's name; a message's `{name}` takes the row's attribute as text.
fn title_of(env: &Env<'_>, source: &Value, row: &Value) -> String {
    if let Some(key) = str_of(source, "titleMessage") {
        let values: Map<String, Value> = row["attributes"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, value)| value.is_string() || value.is_number() || value.is_boolean())
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        let variant = str_of(source, "titleVariant")
            .and_then(|field| field_value(row, field))
            .filter(|value| value.is_string() || value.is_number() || value.is_boolean())
            .map(|value| format!("{key}.{}", as_text(Some(value))));
        if let Some(text) = variant
            .into_iter()
            .chain([key.to_owned()])
            .find_map(|key| env.message(&key, &values))
        {
            return text;
        }
    }
    str_of(source, "titleField")
        .and_then(|field| field_value(row, field))
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map_or_else(
            || str_of(source, "name").unwrap_or_default().to_owned(),
            str::to_owned,
        )
}

fn version_title(env: &Env<'_>, row: &Value) -> String {
    let attributes = &row["attributes"];
    match str_of(attributes, "changeType") {
        Some("UPDATED") => {
            let fields: Vec<&str> = attributes["changedFields"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let key = if fields.len() == 1 {
                "blocks.activity.updatedOne"
            } else {
                "blocks.activity.updatedMany"
            };
            message(
                env,
                key,
                &[
                    ("count", Value::from(fields.len())),
                    ("fields", Value::from(fields.join(", "))),
                ],
            )
        }
        Some("CREATED") => message(env, "blocks.activity.created", &[]),
        _ => message(env, "blocks.activity.deleted", &[]),
    }
}

/// A note's or task's own members (R21).
fn note_model(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    entry: &Entry,
    may: May,
) -> Value {
    let row = &entry.row;
    let id = str_of(row, "id").unwrap_or_default();
    let body = field_value(row, "body")
        .filter(|body| !body.is_null())
        .map(crate::rich_text::control)
        .and_then(|body| entry_form::body_of(Some(&body)))
        .filter(Value::is_object);
    let edited = field_value(row, "editedAt").is_some_and(|at| !at.is_null());
    let entry_type = kind_name(field_value(row, "entryType"));
    let task = (entry_type == "task").then(|| {
        let done = field_value(row, "status").and_then(Value::as_str) == Some("done");
        let due = field_value(row, "dueDate").and_then(Value::as_str);
        let today = env
            .now
            .parse::<Timestamp>()
            .ok()
            .zip(crate::daterange::time_zone(env.time_zone))
            .map(|(now, zone)| now.to_zoned(zone).date().to_string());
        let overdue = !done
            && due
                .zip(today.as_deref())
                .is_some_and(|(due, today)| due < today);
        let due_text = due.map(|due| {
            let date = format_value(
                &Value::from(due),
                Some(&object([("kind", Value::from("date"))])),
                env.time_zone,
                env.locale,
            );
            let key = if overdue {
                "blocks.activity.overdue"
            } else {
                "blocks.activity.due"
            };
            message(env, key, &[("date", Value::from(date))])
        });
        object([
            ("done", Value::Bool(done)),
            ("dueDate", due.map_or(Value::Null, Value::from)),
            ("dueText", due_text.map_or(Value::Null, Value::from)),
            ("overdue", Value::Bool(overdue)),
            (
                "assignee",
                name_of_user(controller, env, node, field_value(row, "assignee")),
            ),
        ])
    });
    let label = |shown: bool, key: &str| {
        if shown {
            Value::from(message(env, key, &[]))
        } else {
            Value::Null
        }
    };
    let toggle_key = if task.as_ref().is_some_and(|task| task["done"] == true) {
        "blocks.activity.reopen"
    } else {
        "blocks.activity.markDone"
    };
    let local = |name: &str| controller.local(node, name).and_then(Value::as_str);
    let confirm = if may.edit && local("removing") == Some(entry.key.as_str()) {
        object([
            (
                "title",
                Value::from(message(env, "blocks.activity.removeConfirm.title", &[])),
            ),
            (
                "confirm",
                Value::from(message(env, "blocks.activity.removeConfirm.confirm", &[])),
            ),
            (
                "cancel",
                Value::from(message(env, "blocks.activity.cancel", &[])),
            ),
        ])
    } else {
        Value::Null
    };
    object([
        ("id", Value::from(id)),
        ("body", body.unwrap_or(Value::Null)),
        ("editedText", label(edited, "blocks.activity.edited")),
        ("task", task.unwrap_or(Value::Null)),
        (
            "actions",
            object([
                ("edit", label(may.edit, "blocks.activity.edit")),
                ("remove", label(may.edit, "blocks.activity.remove")),
                ("toggleDone", label(may.toggle, toggle_key)),
            ]),
        ),
        (
            "busy",
            Value::Bool(local("writing") == Some(entry.key.as_str())),
        ),
        ("confirm", confirm),
        (
            "editing",
            editing_model(controller, env, node, &entry.key, entry_type, row, may),
        ),
    ])
}

fn entry_model(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    parent: &Parent,
    schema: &Value,
    list: &[Value],
    entry: &Entry,
) -> Value {
    let row = &entry.row;
    let source = list.get(entry.source);
    let name = source
        .and_then(|source| str_of(source, "name"))
        .unwrap_or("stamps");
    let mut model = object([
        ("key", Value::from(entry.key.as_str())),
        ("source", Value::from(name)),
        ("time", Value::from(entry.at.to_string())),
        ("timeText", Value::from(datetime(env, entry.at))),
        ("actor", Value::Null),
        ("title", Value::Null),
        ("detail", Value::Null),
        ("version", Value::Null),
        ("download", Value::Null),
        ("note", Value::Null),
    ]);
    let actor = |field: Option<&str>| {
        name_of_user(
            controller,
            env,
            node,
            field.and_then(|field| field_value(row, field)),
        )
    };
    if let Some(stamp) = entry.stamp {
        model["kind"] = Value::from("stamp");
        model["title"] = Value::from(message(env, &format!("blocks.activity.{stamp}"), &[]));
        model["actor"] = actor(Some(if stamp == "created" {
            "createdBy"
        } else {
            "updatedBy"
        }));
        return model;
    }
    let Some(source) = source else {
        return model;
    };
    match str_of(source, "kind") {
        Some("versions") => {
            model["kind"] = Value::from("version");
            model["actor"] = actor(Some("changedBy"));
            model["title"] = Value::from(version_title(env, row));
            if let Some(number) = row["attributes"]["versionNumber"].as_u64() {
                model["version"] = object([("number", Value::from(number))]);
            }
        }
        Some("notes") => {
            let may = may(env, schema, &parent.collection, row);
            let note = note_model(controller, env, node, entry, may);
            model["kind"] = Value::from(kind_name(field_value(row, "entryType")));
            model["actor"] = actor(Some("createdBy"));
            model["title"] = field_value(row, "title")
                .and_then(Value::as_str)
                .filter(|title| !title.is_empty())
                .map_or(Value::Null, Value::from);
            model["note"] = note;
        }
        _ => {
            model["kind"] = Value::from("entry");
            model["actor"] = actor(str_of(source, "actorField"));
            model["title"] = Value::from(title_of(env, source, row));
            model["detail"] = str_of(source, "detailField")
                .and_then(|field| field_value(row, field))
                .and_then(Value::as_str)
                .filter(|detail| !detail.is_empty())
                .map_or(Value::Null, Value::from);
            if !env.read_only && str_of(source, "link").is_some() {
                model["download"] = object([(
                    "label",
                    Value::from(message(env, "blocks.activity.download", &[])),
                )]);
            }
        }
    }
    model
}

/// The activity mode's model (`render-models/kn.timeline.v1`).
pub(crate) fn model(controller: &Controller, env: &Env<'_>, node: &str) -> Value {
    let mut model = object([
        ("mode", Value::from("activity")),
        (
            "label",
            Value::from(message(env, "blocks.timeline.label", &[])),
        ),
        ("data", Value::from("none")),
    ]);
    let Some(parent) = parent_of(controller, node) else {
        return model;
    };
    if controller
        .schema_of(&parent.collection)
        .is_some_and(|schema| schema["systemCollection"] == Value::Bool(true))
    {
        return model;
    }
    let listed = controller.catalog_status(SOURCES);
    let list_failed = match listed {
        Some(Catalog::Error(status)) if !matches!(status, Some(401 | 403 | 404 | 424)) => object([
            (
                "text",
                Value::from(message(env, "blocks.activity.partial", &[])),
            ),
            (
                "retryLabel",
                Value::from(message(env, "blocks.activity.retry", &[])),
            ),
        ]),
        _ => Value::Null,
    };
    let list = sources(controller, node);
    let schema = schema_of(controller, &parent.collection);
    let (entries, holder) = schema.map_or_else(Default::default, |schema| {
        merge(controller, node, &parent, schema, &list)
    });
    let shown = usize::try_from(shown_of(controller, node)).unwrap_or(usize::MAX);
    let mut failures = Vec::new();
    let mut loading = false;
    for source in &list {
        let name = str_of(source, "name").unwrap_or_default();
        let state = state_of(controller, node, name);
        loading |= state["status"] == "loading";
        if state["status"] == "failed" {
            failures.push(object([
                ("source", Value::from(name)),
                (
                    "text",
                    Value::from(message(
                        env,
                        "blocks.activity.sourceFailed",
                        &[("source", Value::from(source_label(env, name)))],
                    )),
                ),
                (
                    "retryLabel",
                    Value::from(message(env, "blocks.activity.retry", &[])),
                ),
            ]));
        }
    }
    let waiting = controller.local(node, SOURCES).is_none()
        && !matches!(listed, Some(Catalog::Error(_)))
        && !matches!(
            controller.catalog_status(&format!("collection:{}", parent.collection)),
            Some(Catalog::Error(_))
        );
    let pending = entries.is_empty() && (waiting || loading);
    let drawn: Vec<Value> = schema.map_or_else(Vec::new, |schema| {
        entries
            .iter()
            .take(shown)
            .map(|entry| entry_model(controller, env, node, &parent, schema, &list, entry))
            .collect()
    });
    model["data"] = Value::from(if pending { "pending" } else { "ready" });
    model["empty"] = Value::Bool(!pending && drawn.is_empty());
    model["emptyText"] = Value::from(message(env, "blocks.activity.empty", &[]));
    model["listFailed"] = list_failed;
    model["failures"] = Value::Array(failures);
    model["more"] = Value::Bool(entries.len() > shown || holder.is_some());
    model["moreLabel"] = Value::from(message(env, "blocks.activity.more", &[]));
    model["entries"] = Value::Array(drawn);
    model
}

// ---- inline edit (R11) ----

fn edit_of(controller: &Controller, node: &str) -> Option<Value> {
    controller
        .local(node, "edit")
        .filter(|edit| edit.is_object())
        .cloned()
}

fn object_of(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

fn editing_model(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    key: &str,
    entry_type: &str,
    row: &Value,
    may: May,
) -> Value {
    let Some(edit) = edit_of(controller, node).filter(|edit| edit["key"] == key && may.edit) else {
        return Value::Null;
    };
    let types = controller.known_field_types();
    let values = object_of(&edit["values"]);
    let assignee = field_value(row, "assignee");
    let label = (values.get("assignee") == assignee)
        .then(|| name_of_user(controller, env, node, assignee))
        .and_then(|name| name.as_str().map(str::to_owned));
    let busy = edit["busy"] == true;
    object([
        (
            "fields",
            Value::Array(entry_form::controls(
                controller,
                env,
                node,
                entry_type,
                &types,
                &values,
                &object_of(&edit["errors"]),
                busy,
                label,
            )),
        ),
        ("busy", Value::Bool(busy)),
        (
            "canSave",
            Value::Bool(!busy && entry_form::complete(entry_type, &values)),
        ),
        (
            "failure",
            edit.get("failure").cloned().unwrap_or(Value::Null),
        ),
        (
            "saveLabel",
            Value::from(message(env, "blocks.activity.save", &[])),
        ),
        (
            "cancelLabel",
            Value::from(message(env, "blocks.activity.cancel", &[])),
        ),
    ])
}

fn resume_edit_search(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    if edit_of(controller, node).is_none() {
        return;
    }
    let fields = [entry_form::field(env, "assignee", "task")];
    for (field, text, target) in record_form::waiting_searches(controller, node, &fields) {
        record_form::reference_search(
            controller,
            io,
            node,
            (&target, None),
            &field,
            &text,
            &Value::Null,
        );
    }
}

/// The note row of the entry `key` with what the caller may do to it now.
fn row_of(controller: &Controller, env: &Env<'_>, node: &str, key: &str) -> Option<(Value, May)> {
    let parent = parent_of(controller, node)?;
    let schema = schema_of(controller, &parent.collection)?;
    let (name, id) = key.split_once(':')?;
    sources(controller, node)
        .iter()
        .find(|source| source["name"] == name && source["kind"] == "notes")?;
    let row = state_of(controller, node, name)["rows"]
        .as_array()?
        .iter()
        .find(|row| row["id"] == id)?
        .clone();
    let may = may(env, schema, &parent.collection, &row);
    Some((row, may))
}

/// The draft of an edit: the stored values as the controls hold them.
fn draft_of(row: &Value) -> Map<String, Value> {
    let mut values = Map::new();
    for name in ["title", "dueDate", "assignee"] {
        values.insert(
            name.to_owned(),
            field_value(row, name).cloned().unwrap_or(Value::Null),
        );
    }
    values.insert(
        "body".to_owned(),
        field_value(row, "body")
            .filter(|body| !body.is_null())
            .map_or_else(|| Value::from(""), crate::rich_text::control),
    );
    values
}

// ---- writes ----

fn entry_path(id: &str) -> String {
    format!("/api/{COLLECTION}/{}", encode_component(id))
}

fn json_api(mut request: Request) -> Request {
    if request.body.is_some() {
        request
            .headers
            .insert("Content-Type".into(), Value::from(JSON_API));
    }
    request
        .headers
        .insert("Accept".into(), Value::from(JSON_API));
    request
}

/// A `PATCH` of the changed members of an entry.
fn patch(id: &str, attributes: Map<String, Value>, relationships: Map<String, Value>) -> Request {
    let mut data = object([
        ("type", Value::from(COLLECTION)),
        ("id", Value::from(id)),
        ("attributes", Value::Object(attributes)),
    ]);
    if !relationships.is_empty() {
        data["relationships"] = Value::Object(relationships);
    }
    let mut request = Request::post(entry_path(id), object([("data", data)]), REQUEST_TIMEOUT_MS);
    request.method = "PATCH";
    json_api(request)
}

fn write(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    step: &str,
    key: &str,
    request: Request,
) -> bool {
    controller.set_local(io, node, "writing", Value::from(key));
    let sent = controller.block_http(io, node, step, request);
    if !sent {
        controller.set_local(io, node, "writing", Value::Null);
    }
    sent
}

fn save(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    let Some(mut edit) = edit_of(controller, node) else {
        return;
    };
    let key = str_of(&edit, "key").unwrap_or_default().to_owned();
    let Some((row, may)) = row_of(controller, env, node, &key) else {
        return;
    };
    let entry_type = kind_name(field_value(&row, "entryType"));
    let values = object_of(&edit["values"]);
    if !may.edit || edit["busy"] == true || !entry_form::complete(entry_type, &values) {
        return;
    }
    if controller.record_action_inert(io) {
        return;
    }
    let stored = draft_of(&row);
    let mut attributes = Map::new();
    let mut relationships = Map::new();
    for name in entry_form::fields_of_type(entry_type) {
        let value = values.get(*name).cloned().unwrap_or(Value::Null);
        if stored.get(*name).unwrap_or(&Value::Null) == &value {
            continue;
        }
        match *name {
            "assignee" => {
                let id = value.as_str().filter(|id| !id.is_empty());
                relationships.insert("assignee".to_owned(), entry_form::user_linkage(id));
            }
            "body" => {
                let body = entry_form::body_of(Some(&value)).unwrap_or(Value::Null);
                attributes.insert("body".to_owned(), body);
            }
            _ => {
                let value = if value == "" { Value::Null } else { value };
                attributes.insert((*name).to_owned(), value);
            }
        }
    }
    if attributes.is_empty() && relationships.is_empty() {
        controller.set_local(io, node, "edit", Value::Null);
        return;
    }
    let id = str_of(&row, "id").unwrap_or_default();
    let request = patch(id, attributes, relationships);
    edit["busy"] = Value::Bool(true);
    edit["errors"] = object([]);
    edit["failure"] = Value::Null;
    controller.set_local(io, node, "edit", edit.clone());
    if !write(controller, io, node, SAVE_STEP, &key, request) {
        edit["busy"] = Value::Bool(false);
        controller.set_local(io, node, "edit", edit);
    }
}

fn toast(io: &mut Io, severity: &str, text: String) {
    io.push(object([
        ("kind", Value::from("toast")),
        ("severity", Value::from(severity)),
        ("text", Value::from(text)),
    ]));
}

fn written(controller: &mut Controller, io: &mut Io, node: &str) {
    if let Some(parent) = parent_of(controller, node) {
        refresh_record(controller, io, &parent.collection, &parent.id);
        controller.reread(io);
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
    if let Some(name) = step.strip_prefix(SOURCE_STEP) {
        source_answered(controller, io, env, node, name, reply);
        return;
    }
    match step {
        USERS_STEP => labels_answered(controller, io, node, reply),
        WRITE_STEP => {
            controller.set_local(io, node, "writing", Value::Null);
            if reply.ok_body().is_some() {
                written(controller, io, node);
            } else {
                let (_, text) = entry_form::refusal(env, reply, &[]);
                toast(io, "error", text.unwrap_or_default());
            }
        }
        SAVE_STEP => {
            controller.set_local(io, node, "writing", Value::Null);
            if reply.ok_body().is_some() {
                controller.set_local(io, node, "edit", Value::Null);
                written(controller, io, node);
                return;
            }
            if let Some(mut edit) = edit_of(controller, node) {
                let (errors, failure) =
                    entry_form::refusal(env, reply, &["title", "body", "assignee", "dueDate"]);
                edit["busy"] = Value::Bool(false);
                edit["errors"] = Value::Object(errors);
                edit["failure"] = failure.map_or(Value::Null, Value::from);
                controller.set_local(io, node, "edit", edit);
            }
        }
        DOWNLOAD_STEP => {
            if reply.ok_body().is_none() {
                toast(
                    io,
                    "error",
                    message(env, "blocks.activity.downloadFailed", &[]),
                );
            }
        }
        _ if record_form::is_search_step(step) => {
            record_form::search_answered(controller, io, node, step, reply);
        }
        _ => {}
    }
}

// ---- events ----

fn retry(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str, name: Option<&str>) {
    let Some(name) = name else {
        controller.forget_failed_catalogs();
        controller.set_local(io, node, SOURCES, Value::Null);
        controller.restart_block(io, env, node, KEY);
        return;
    };
    let Some(parent) = parent_of(controller, node) else {
        return;
    };
    let Some(source) = sources(controller, node)
        .into_iter()
        .find(|source| source["name"] == name)
    else {
        return;
    };
    let mut state = state_of(controller, node, name);
    if state["status"] != "failed" {
        return;
    }
    let request = state["failed"]
        .as_str()
        .filter(|link| *link != "first")
        .and_then(|link| next_request(&source, &parent, link, env));
    match request {
        Some(request) => {
            state["status"] = Value::from("loading");
            state["failed"] = Value::Null;
            keep(controller, io, node, name, state);
            send(controller, io, node, name, request);
        }
        None => {
            state["status"] = Value::from("loading");
            keep(controller, io, node, name, state);
            read_first(controller, io, node, &parent, &source);
        }
    }
}

/// `more`: five more entries, and the next page of the source holding the mark when every read
/// entry shows.
fn more(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    let shown = shown_of(controller, node);
    let Some(parent) = parent_of(controller, node) else {
        return;
    };
    let list = sources(controller, node);
    if let Some(schema) = schema_of(controller, &parent.collection) {
        let (entries, holder) = merge(controller, node, &parent, schema, &list);
        if u64::try_from(entries.len()).unwrap_or(u64::MAX) <= shown
            && let Some(holder) = holder
            && let Some(source) = list.iter().find(|source| source["name"] == holder.as_str())
            && !controller.block_busy(node, &format!("{SOURCE_STEP}{holder}"))
        {
            let mut state = state_of(controller, node, &holder);
            if let Some(request) = state["next"]
                .as_str()
                .and_then(|link| next_request(source, &parent, link, env))
            {
                state["status"] = Value::from("loading");
                keep(controller, io, node, &holder, state);
                send(controller, io, node, &holder, request);
            }
        }
    }
    controller.set_local(io, node, "shown", Value::from(shown.saturating_add(STEP)));
}

pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    name: &str,
    payload: &Value,
) -> bool {
    let key = payload.get("key").and_then(Value::as_str);
    let writing = controller
        .local(node, "writing")
        .is_some_and(|writing| !writing.is_null());
    match name {
        "more" => more(controller, io, env, node),
        "retry" => retry(
            controller,
            io,
            env,
            node,
            payload.get("source").and_then(Value::as_str),
        ),
        "edit" => {
            if let Some(key) = key
                && let Some((row, may)) = row_of(controller, env, node, key)
                && may.edit
                && !writing
            {
                let _ = controller.field_types(io, node);
                controller.set_local(io, node, "removing", Value::Null);
                controller.set_local(
                    io,
                    node,
                    "edit",
                    object([
                        ("key", Value::from(key)),
                        ("values", Value::Object(draft_of(&row))),
                        ("errors", object([])),
                        ("busy", Value::Bool(false)),
                    ]),
                );
            }
        }
        "cancel" => {
            if !writing {
                controller.set_local(io, node, "edit", Value::Null);
            }
        }
        "change" => {
            if let Some(mut edit) = edit_of(controller, node)
                && let Some(field) = payload.get("field").and_then(Value::as_str)
                && edit["busy"] != true
                && edit["values"].get(field).is_some()
            {
                let value = payload.get("value").cloned().unwrap_or(Value::Null);
                edit["values"][field] = entry_form::kept(field, &value);
                if let Some(errors) = edit["errors"].as_object_mut() {
                    errors.remove(field);
                }
                controller.set_local(io, node, "edit", edit);
            }
        }
        "search" => {
            if edit_of(controller, node).is_some()
                && payload.get("field").and_then(Value::as_str) == Some("assignee")
            {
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
        "save" => save(controller, io, env, node),
        "toggleDone" => {
            if let Some(key) = key
                && let Some((row, may)) = row_of(controller, env, node, key)
                && may.toggle
                && !writing
                && !controller.record_action_inert(io)
            {
                let done = field_value(&row, "status").and_then(Value::as_str) == Some("done");
                let attributes = Map::from_iter([(
                    "status".to_owned(),
                    Value::from(if done { "open" } else { "done" }),
                )]);
                let id = str_of(&row, "id").unwrap_or_default();
                let request = patch(id, attributes, Map::new());
                write(controller, io, node, WRITE_STEP, key, request);
            }
        }
        "remove" => {
            if let Some(key) = key
                && row_of(controller, env, node, key).is_some_and(|(_, may)| may.edit)
                && !writing
            {
                controller.set_local(io, node, "edit", Value::Null);
                controller.set_local(io, node, "removing", Value::from(key));
            }
        }
        "cancelRemove" => controller.set_local(io, node, "removing", Value::Null),
        "confirmRemove" => {
            if let Some(key) = key
                && controller.local(node, "removing").and_then(Value::as_str) == Some(key)
                && let Some((row, may)) = row_of(controller, env, node, key)
                && may.edit
                && !writing
                && !controller.record_action_inert(io)
            {
                controller.set_local(io, node, "removing", Value::Null);
                let mut request = Request::get(
                    entry_path(str_of(&row, "id").unwrap_or_default()),
                    Vec::new(),
                    REQUEST_TIMEOUT_MS,
                );
                request.method = "DELETE";
                write(controller, io, node, WRITE_STEP, key, json_api(request));
            }
        }
        "download" => {
            if !env.read_only
                && let Some(key) = key
                && let Some((source_name, id)) = key.split_once(':')
                && let Some(source) = sources(controller, node)
                    .into_iter()
                    .find(|source| source["name"] == source_name)
                && let Some(link) = str_of(&source, "link")
                && let Some(row) = state_of(controller, node, source_name)["rows"]
                    .as_array()
                    .and_then(|rows| rows.iter().find(|row| row["id"] == id).cloned())
            {
                let path = link.replace("{id}", &encode_component(id));
                let name = str_of(&source, "titleField")
                    .and_then(|field| field_value(&row, field))
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
                    .unwrap_or(id)
                    .to_owned();
                controller.block_download(io, node, DOWNLOAD_STEP, &path, &name);
            }
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests;
