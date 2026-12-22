//! `kn.recent-items` and `kn.favorites` (kn-dev spec p8/27 R5–R9, p2/22): the caller's recently
//! opened records and favorites as core blocks, so web and Apple draw one model.
//!
//! * **Recents** are the own setting `ui.recent` (an array of `{collection, id}`, newest first),
//!   read fresh from `GET /api/me/setting-values?filter[key]=ui.recent` when the block starts, and
//!   written by the record page itself: [`visited`] runs when a `kn.record-detail` of the page's
//!   own record (route params `collection` and `id`) has read it (R7).
//! * **Favorites** are the links of the caller's personal `ui-menus` row (`/api/me/ui-menus`), in
//!   stored order.
//!
//! Neither stores a title: each collection's titles are one read (`filter[id][in]`), labelled
//! `chip_title`; an entry that read does not return is hidden and stays stored. A `403` or `404`
//! of the source hides the block (`status: hidden`, spec R3: quiet, like a limited list).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::controller::{Catalog, Controller, Env, encode_component};
use crate::display::{collection_icon, message, record_route};
use crate::egress::Request;
use crate::fields::{chip_title, collection_label, object_permission};
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};
use crate::models::own_setting;
use crate::models::record_list::link;

/// `kn.recent-items`.
pub(crate) const RECENT: &str = "kn.recent-items";
/// `kn.favorites`.
pub(crate) const FAVORITES: &str = "kn.favorites";

/// The own setting recents are kept in.
pub(crate) const SETTING: &str = "ui.recent";
/// The platform setting that cuts the stored list.
const MAX_SETTING: &str = "ui.recent.max";
const DEFAULT_MAX: u64 = 10;
/// The own-setting write's step prefix on a record detail node.
const PREFIX: &str = "recent";

const SOURCE: &str = "source";
const TITLES: &str = "titles:";
const ME_MENUS: &str = "/api/me/ui-menus";
const SETTING_VALUES: &str = "/api/me/setting-values";
/// The route a record opens when no record page of its own is listed.
const RECORD_ROUTE: &str = "core.app.record";
/// A title read asks for at most this many ids (the server's `in` cap is larger).
const TITLE_IDS: usize = 50;

/// Whether `key` is one of these blocks.
pub(crate) fn is_key(key: &str) -> bool {
    key == RECENT || key == FAVORITES
}

fn state(status: &str) -> Value {
    object([("status", Value::from(status))])
}

fn is_recent(node_key: &str) -> bool {
    node_key == RECENT
}

/// The stored `{collection, id}` entries of a `ui.recent` value; anything malformed is dropped.
pub(crate) fn entries_of(value: &Value) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = Vec::new();
    for item in value.as_array().into_iter().flatten() {
        if let (Some(collection), Some(id)) = (
            str_of(item, "collection").filter(|c| !c.is_empty()),
            str_of(item, "id").filter(|i| !i.is_empty()),
        ) {
            let entry = (collection.to_owned(), id.to_owned());
            if !entries.contains(&entry) {
                entries.push(entry);
            }
        }
    }
    entries
}

/// The value to store after opening `entry`: it first, no duplicate, cut to `max`; `None` when it
/// is already first (R7: no `PATCH`).
pub(crate) fn moved_to_front(
    stored: &Value,
    entry: &(String, String),
    max: usize,
) -> Option<Value> {
    let entries = entries_of(stored);
    if entries.first() == Some(entry) {
        return None;
    }
    let mut next = vec![entry.clone()];
    next.extend(entries.into_iter().filter(|other| other != entry));
    next.truncate(max);
    Some(Value::Array(
        next.into_iter()
            .map(|(collection, id)| {
                object([
                    ("collection", Value::from(collection)),
                    ("id", Value::from(id)),
                ])
            })
            .collect(),
    ))
}

/// R6's cut: `ui.recent.max`, 1–50, default 10.
fn max_of(env: &Env<'_>) -> usize {
    let max = env
        .setting(MAX_SETTING)
        .and_then(Value::as_u64)
        .filter(|max| (1..=50).contains(max))
        .unwrap_or(DEFAULT_MAX);
    usize::try_from(max).unwrap_or(10)
}

// ---- R7: the record page records its record ----

/// A `kn.record-detail` read its record (`document`): when it is the page's own record, it moves
/// to the front of `ui.recent`. Once per node; a drawer, peek or card (another id), a read-only
/// session and a node without the page's collection record nothing.
pub(crate) fn visited(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    document: &Value,
) {
    if env.read_only || controller.local(node, "recentDone").is_some() {
        return;
    }
    let params = controller.route_params();
    let (Some(page_collection), Some(page_id)) =
        (str_of_map(params, "collection"), str_of_map(params, "id"))
    else {
        return;
    };
    let collection = props
        .get("collection")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let id = str_of(&document["data"], "id").unwrap_or_default();
    if collection.is_empty() || collection != page_collection || id != page_id {
        return;
    }
    controller.set_local(io, node, "recentDone", Value::Bool(true));
    let _ = own_setting::start(controller, io, node, PREFIX, SETTING);
}

fn str_of_map<'a>(map: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    map.get(name)
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
}

/// Whether `step` belongs to the recents write of a record detail node.
pub(crate) fn owns_write(step: &str) -> bool {
    own_setting::owns(PREFIX, step)
}

/// An answer of the recents write. A failure is dropped (R7): the next opening writes again.
pub(crate) fn write_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    let props = controller.block_props(node).cloned().unwrap_or_default();
    let collection = props
        .get("collection")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let id = str_of_map(controller.route_params(), "id")
        .unwrap_or_default()
        .to_owned();
    let entry = (collection, id);
    let max = max_of(env);
    let _ = own_setting::answered_if(
        controller,
        io,
        node,
        PREFIX,
        SETTING,
        step,
        reply,
        &|stored| moved_to_front(stored, &entry, max),
    );
}

// ---- the blocks ----

/// A newly shown block: its source read.
pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    _env: &Env<'_>,
    node: &str,
    key: &str,
) {
    controller.forget_failed_catalogs();
    controller.set_local(io, node, SOURCE, state("loading"));
    let request = if is_recent(key) {
        Request::get(
            SETTING_VALUES,
            vec![("filter[key]".to_owned(), SETTING.to_owned())],
            REQUEST_TIMEOUT_MS,
        )
    } else {
        Request::get(ME_MENUS, Vec::new(), REQUEST_TIMEOUT_MS)
    };
    if !controller.block_http(io, node, SOURCE, request) {
        controller.set_local(io, node, SOURCE, state("error"));
    }
}

/// One favorite link of the personal menu row.
struct Favorite {
    key: String,
    label: Option<String>,
    route: String,
    params: Map<String, Value>,
}

fn favorites_of(env: &Env<'_>, row: &Value) -> Vec<Favorite> {
    row["attributes"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let route = str_of(item, "route")?;
            if !crate::egress::route_listed(env.manifest, route) {
                return None;
            }
            let params = item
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
            Some(Favorite {
                key: str_of(item, "key")?.to_owned(),
                label: str_of(item, "label").map(str::to_owned),
                route: route.to_owned(),
                params,
            })
        })
        .collect()
}

pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    step: &str,
    reply: &Reply,
) {
    if step == SOURCE {
        source_answered(controller, io, env, node, key, reply);
    } else if let Some(collection) = step.strip_prefix(TITLES) {
        let schema = controller.schema_of(collection).cloned();
        let mut by_id = Map::new();
        let status = match reply.ok_body().and_then(|body| body["data"].as_array()) {
            Some(rows) => {
                for record in rows {
                    if let Some(id) = str_of(record, "id") {
                        by_id.insert(
                            id.to_owned(),
                            Value::from(chip_title(record, schema.as_ref())),
                        );
                    }
                }
                "ready"
            }
            None => "gone",
        };
        set_title_state(controller, io, node, collection, status, by_id);
    }
}

fn set_title_state(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    collection: &str,
    status: &str,
    by_id: Map<String, Value>,
) {
    let mut titles = controller
        .local(node, "titles")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    titles.insert(
        collection.to_owned(),
        object([
            ("status", Value::from(status)),
            ("byId", Value::Object(by_id)),
        ]),
    );
    controller.set_local(io, node, "titles", Value::Object(titles));
}

fn source_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    reply: &Reply,
) {
    let Some(document) = reply.ok_body() else {
        let hidden = matches!(reply.error_status(), Some(403 | 404));
        controller.set_local(
            io,
            node,
            SOURCE,
            state(if hidden { "hidden" } else { "error" }),
        );
        return;
    };
    // `want`: collection -> ids to title (favorites of a whole collection ask for its schema).
    let mut want: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let entries = if is_recent(key) {
        let stored = document["data"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|row| row["attributes"]["key"] == SETTING)
            .map_or(Value::Null, |row| row["attributes"]["value"].clone());
        let entries = entries_of(&stored);
        for (collection, id) in &entries {
            want.entry(collection.clone()).or_default().push(id.clone());
        }
        Value::Array(
            entries
                .into_iter()
                .map(|(collection, id)| {
                    object([
                        ("collection", Value::from(collection)),
                        ("id", Value::from(id)),
                    ])
                })
                .collect(),
        )
    } else {
        let row = document["data"]
            .as_array()
            .and_then(|rows| rows.first())
            .cloned()
            .unwrap_or(Value::Null);
        let favorites = favorites_of(env, &row);
        for favorite in &favorites {
            if let Some(collection) = str_of_map(&favorite.params, "collection") {
                let ids = want.entry(collection.to_owned()).or_default();
                if let Some(id) = str_of_map(&favorite.params, "id") {
                    ids.push(id.to_owned());
                }
            }
        }
        Value::Array(
            favorites
                .iter()
                .map(|favorite| {
                    object([
                        ("key", Value::from(favorite.key.as_str())),
                        (
                            "label",
                            favorite.label.as_deref().map_or(Value::Null, Value::from),
                        ),
                        ("route", Value::from(favorite.route.as_str())),
                        ("params", Value::Object(favorite.params.clone())),
                    ])
                })
                .collect(),
        )
    };
    let want_json = Value::Object(
        want.iter()
            .map(|(collection, ids)| {
                (
                    collection.clone(),
                    Value::Array(ids.iter().map(|id| Value::from(id.as_str())).collect()),
                )
            })
            .collect(),
    );
    controller.set_local(io, node, "entries", entries);
    controller.set_local(io, node, "want", want_json);
    controller.set_local(io, node, "titles", Value::Object(Map::new()));
    controller.hold_collections(io, node, want.keys().cloned().collect::<BTreeSet<_>>());
    controller.collection_schemas(io, want.keys().map(String::as_str));
    controller.set_local(io, node, SOURCE, state("ready"));
    advance(controller, io, env, node);
}

/// After the source or a definition answered: reads each collection's titles once its definition
/// is in. A collection the caller may not read, or whose definition failed, is gone.
pub(crate) fn advance(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    let want = controller
        .local(node, "want")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (collection, ids) in want {
        let started = controller
            .local(node, "titles")
            .is_some_and(|titles| titles.get(&collection).is_some());
        if started {
            continue;
        }
        if !object_permission(env, &collection).read {
            set_title_state(controller, io, node, &collection, "gone", Map::new());
            continue;
        }
        match controller.collection_schema(io, node, &collection) {
            Catalog::Pending => {}
            Catalog::Error(_) => {
                set_title_state(controller, io, node, &collection, "gone", Map::new());
            }
            Catalog::Ready(_) => {
                let ids: Vec<&str> = ids
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                read_titles(controller, io, node, &collection, &ids);
            }
        }
    }
}

fn read_titles(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    collection: &str,
    ids: &[&str],
) {
    if ids.is_empty() {
        set_title_state(controller, io, node, collection, "ready", Map::new());
        return;
    }
    let ids: BTreeSet<&str> = ids.iter().copied().take(TITLE_IDS).collect();
    let query = vec![
        (
            "filter[id][in]".to_owned(),
            ids.iter().copied().collect::<Vec<_>>().join(","),
        ),
        ("page[size]".to_owned(), ids.len().to_string()),
    ];
    let path = format!("/api/{}", encode_component(collection));
    let step = format!("{TITLES}{collection}");
    set_title_state(controller, io, node, collection, "loading", Map::new());
    if !controller.block_http(
        io,
        node,
        &step,
        Request::get(path, query, REQUEST_TIMEOUT_MS),
    ) {
        set_title_state(controller, io, node, collection, "gone", Map::new());
    }
}

/// A shared definition the block waited on answered.
pub(crate) fn resume(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    advance(controller, io, env, node);
}

/// A held collection changed: its titles are read again.
pub(crate) fn changed(controller: &mut Controller, io: &mut Io, node: &str, collection: &str) {
    let ids: Vec<String> = controller
        .local(node, "want")
        .and_then(|want| want.get(collection))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|id| id.as_str().map(str::to_owned))
        .collect();
    let started = controller
        .local(node, "titles")
        .is_some_and(|titles| titles.get(collection).is_some());
    if started {
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        read_titles(controller, io, node, collection, &ids);
    }
}

fn title_state<'a>(controller: &'a Controller, node: &str, collection: &str) -> Option<&'a Value> {
    controller
        .local(node, "titles")
        .and_then(|titles| titles.get(collection))
}

fn link_of(env: &Env<'_>, area: &str, collection: &str, id: &str) -> Value {
    record_route(env, area, collection, id).unwrap_or_else(|| {
        link(
            env,
            Some(RECORD_ROUTE),
            Map::from_iter([
                ("collection".to_owned(), Value::from(collection)),
                ("id".to_owned(), Value::from(id)),
            ]),
        )
    })
}

/// The render model (`render-models/kn.recent-items.v1`, `kn.favorites.v1`).
pub(crate) fn model(controller: &Controller, node: &str, key: &str, env: &Env<'_>) -> Value {
    let recent = is_recent(key);
    let title = message(
        env,
        if recent {
            "blocks.recentItems.title"
        } else {
            "blocks.favorites.title"
        },
        &[],
    );
    let mut model = object([
        ("status", Value::from("loading")),
        ("title", Value::from(title)),
    ]);
    let source = controller
        .local(node, SOURCE)
        .and_then(|source| source["status"].as_str())
        .unwrap_or("loading");
    match source {
        "loading" => return model,
        "hidden" => {
            model["status"] = Value::from("hidden");
            return model;
        }
        "error" => {
            model["status"] = Value::from("error");
            model["errorText"] = Value::from(message(
                env,
                if recent {
                    "blocks.recentItems.failed"
                } else {
                    "blocks.favorites.failed"
                },
                &[],
            ));
            model["retryLabel"] = Value::from(message(env, "blocks.view.retry", &[]));
            return model;
        }
        _ => {}
    }
    let entries = controller
        .local(node, "entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let want = controller
        .local(node, "want")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let pending = want.keys().any(|collection| {
        title_state(controller, node, collection).is_none_or(|state| state["status"] == "loading")
    });
    let area = controller.area;
    let mut items: Vec<Value> = Vec::new();
    for entry in &entries {
        let item = if recent {
            recent_item(controller, env, area, node, entry)
        } else {
            favorite_item(controller, env, area, node, entry)
        };
        items.extend(item);
    }
    if items.is_empty() && pending {
        return model;
    }
    model["status"] = Value::from("ready");
    if items.is_empty() {
        model["emptyText"] = Value::from(message(
            env,
            if recent {
                "blocks.recentItems.empty"
            } else {
                "blocks.favorites.empty"
            },
            &[],
        ));
    }
    model["items"] = Value::Array(items);
    model
}

fn title_of(controller: &Controller, node: &str, collection: &str, id: &str) -> Option<String> {
    title_state(controller, node, collection)
        .and_then(|state| state["byId"].get(id))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn recent_item(
    controller: &Controller,
    env: &Env<'_>,
    area: &str,
    node: &str,
    entry: &Value,
) -> Option<Value> {
    let (collection, id) = (str_of(entry, "collection")?, str_of(entry, "id")?);
    let label = title_of(controller, node, collection, id)?;
    let target = link_of(env, area, collection, id);
    if target.is_null() {
        return None;
    }
    let icon = collection_icon(controller.schema_of(collection));
    Some(object([
        ("key", Value::from(format!("{collection}:{id}"))),
        ("label", Value::from(label)),
        (
            "icon",
            icon.map_or_else(|| Value::from("file"), Value::from),
        ),
        ("link", target),
    ]))
}

fn favorite_item(
    controller: &Controller,
    env: &Env<'_>,
    area: &str,
    node: &str,
    entry: &Value,
) -> Option<Value> {
    let route = str_of(entry, "route")?;
    let params = entry["params"].as_object().cloned().unwrap_or_default();
    let (collection, id) = (str_of_map(&params, "collection"), str_of_map(&params, "id"));
    let (label, target) = match (collection, id) {
        // A record: hidden when the read does not return it; the favorite stays stored.
        (Some(collection), Some(id)) => (
            title_of(controller, node, collection, id)?,
            link_of(env, area, collection, id),
        ),
        _ => {
            let named = collection
                .and_then(|collection| controller.schema_of(collection))
                .map(collection_label);
            let routed = env.manifest["routes"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|row| str_of(row, "name") == Some(route))
                .and_then(|row| str_of(row, "title"))
                .map(str::to_owned);
            let label = str_of(entry, "label")
                .map(str::to_owned)
                .or(named)
                .or(routed)
                .or_else(|| str_of(entry, "key").map(str::to_owned))?;
            (label, link(env, Some(route), params))
        }
    };
    if target.is_null() {
        return None;
    }
    Some(object([
        ("key", entry["key"].clone()),
        ("label", Value::from(label)),
        ("icon", Value::from("star")),
        ("link", target),
    ]))
}

/// A block event; `true` when the block took it. `open {key}` follows the item's link.
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    name: &str,
    payload: &Value,
) -> bool {
    if name != "open" {
        return false;
    }
    let Some(wanted) = payload.get("key").and_then(Value::as_str) else {
        return true;
    };
    let model = model(controller, node, key, env);
    let target = model["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|item| item["key"] == wanted)
        .map(|item| item["link"].clone());
    if let Some(target) = target
        && let Some(route) = str_of(&target, "route")
    {
        let params = target["params"].as_object().cloned().unwrap_or_default();
        io.navigate(env.manifest, route, params, false);
    }
    true
}

#[cfg(test)]
mod tests;
