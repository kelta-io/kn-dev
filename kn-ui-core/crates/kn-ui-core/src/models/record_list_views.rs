//! `kn.record-list` with `views: true` (kn-dev spec p2/28 → `kn.record-list`, p2/46 R25; the port of
//! `RecordListViews.tsx`): saved views (`list-views`, shared and the caller's own), the filter
//! builder, multi-sort, the column chooser, grouping with totals, and the board, calendar and
//! gallery modes. The list's state is the URL's (`list/state.ts`, `query::parse_url`): the
//! session's `query` seeds it, and a change is kept in the block (a route session writes it back
//! with `navigate {replace, query}` once R36's routes land).
//!
//! Kept per node besides `record_list`'s: `url`, `views`, `choices`, `modeFields`, `queuedMode`,
//! `builder`, `groups`, `lanes`, `calendar`, `calendarList`, `dialog`, `viewDelete`, `viewWrite`,
//! and `record_move`'s for the board's and the calendar's moves (kn-dev spec p8/31).

use std::collections::BTreeMap;

use core_views::relative::FieldKind;
use jiff::Timestamp;
use jiff::civil::Date;
use serde_json::{Map, Value};

use crate::controller::{Controller, Env, encode_component};
use crate::display::{field_display, message};
use crate::egress::Request;
use crate::fields::{
    chip_title, collection_label, field_label, field_named, is_queryable, is_sortable,
    list_columns, name_of, object_permission, readable_fields, renderer_of,
};
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};
use crate::models::own_setting::{self, Outcome};
use crate::models::record_list::{
    Allowed, Shown, add_condition, allowed, collection_of, deleting_model, error_of,
    fixed_conditions, link, link_params, local_map, merge, pagination_model,
    read_reference_targets, references, route_name, row_models, search_of, searched,
};
use crate::models::record_move;
use crate::query::{
    Criteria, FILTER_OPERATORS, QueryField, aggregate_pairs, condition_criteria, conditions_of,
    criteria_of, effective_state, filter_pairs, next_sort, parse_sort, parse_url, state_key,
    write_url,
};
use crate::report_from_list::Listed;

const SHARED: &str = "/api/list-views";
const PERSONAL: &str = "/api/me/list-views";
const MODE_CHOICES: &str = "ui.list.mode-choices";
/// `ui.list.mode-choices` holds at most this many views (its schema's `maxProperties`).
const MAX_CHOICES: usize = 500;
const MAX_COLUMNS: usize = 50;
const MAX_SORT: usize = 5;
const BUILDER_DELAY_MS: u64 = 300;
const MAX_CHIPS: usize = 3;
const MAX_PAGES: u64 = 100;
const NUMERIC: [&str; 3] = ["integer", "number", "percent"];
const LIST_OPERATORS: [&str; 3] = ["in", "containsAny", "containsAll"];
const FALLBACK_PAGE_SIZES: [u64; 4] = [10, 25, 50, 100];
const FALLBACK_MAX_HTTP: u64 = 200;

/// The node local holding the instant a load bound its relative tokens at (kn-dev spec p8/18 R16).
const BOUND_AT: &str = "boundAt";

fn needs(mode: &str) -> &'static [&'static str] {
    match mode {
        "kanban" => &["picklist"],
        "calendar" => &["date", "datetime"],
        "gallery" => &["url"],
        _ => &[],
    }
}

/// The modes that draw a line of rows and need no field: the table and the split list.
fn is_rows(mode: &str) -> bool {
    matches!(mode, "table" | "split")
}

fn positive(value: Option<&Value>) -> Option<u64> {
    value.and_then(Value::as_u64).filter(|n| *n > 0)
}

/// `query.page-size.max-http`: the most records one request may ask for.
pub(crate) fn max_page_size(env: &Env<'_>) -> u64 {
    positive(env.setting("query.page-size.max-http")).unwrap_or(FALLBACK_MAX_HTTP)
}

/// `ui.list.page-sizes`: the pager's options, ascending.
fn page_sizes(env: &Env<'_>) -> Vec<u64> {
    let sizes: Option<Vec<u64>> = env
        .setting("ui.list.page-sizes")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
        .and_then(|items| items.iter().map(|item| positive(Some(item))).collect());
    let mut sizes = sizes.unwrap_or_else(|| FALLBACK_PAGE_SIZES.to_vec());
    sizes.sort_unstable();
    sizes
}

fn default_page_size(env: &Env<'_>) -> Option<u64> {
    positive(env.setting("query.page-size.default"))
}

/// A `list-views` resource as a view; a malformed member reads as its default (`viewOf`).
fn view_of(resource: &Value, kind: &str) -> Value {
    let a = &resource["attributes"];
    let id = str_of(resource, "id").unwrap_or_default();
    let columns: Vec<Value> = a["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|name| name.is_string())
        .cloned()
        .collect();
    let sort_text = a["sort"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let field = item.get("field")?.as_str()?;
            Some(if item["direction"] == "desc" {
                format!("-{field}")
            } else {
                field.to_owned()
            })
        })
        .collect::<Vec<_>>()
        .join(",");
    // A malformed `filters` reads as a condition no field has: the view reads nothing.
    let filters = match &a["filters"] {
        Value::Null => Value::Array(Vec::new()),
        value => conditions_of(value).map_or_else(
            || serde_json::json!([{"field": "", "op": "", "value": ""}]),
            Value::Array,
        ),
    };
    let name = a["name"].as_str().unwrap_or(id);
    let mut view = object([
        ("id", Value::from(id)),
        ("kind", Value::from(kind)),
        ("name", Value::from(name)),
        (
            "displayName",
            a["displayName"]
                .as_str()
                .map_or_else(|| Value::from(name), Value::from),
        ),
        (
            "isDefault",
            Value::Bool(a["isDefault"] == Value::Bool(true)),
        ),
        ("columns", Value::Array(columns)),
        ("filters", filters),
        ("sort", Value::Array(parse_sort(&sort_text))),
        (
            "pageSize",
            a["pageSize"].as_u64().map_or(Value::Null, Value::from),
        ),
        (
            "groupBy",
            a["groupBy"].as_str().map_or(Value::Null, Value::from),
        ),
        ("mode", Value::from(a["mode"].as_str().unwrap_or("table"))),
        (
            "modeConfig",
            if a["modeConfig"].is_object() {
                a["modeConfig"].clone()
            } else {
                Value::Null
            },
        ),
    ]);
    // Kn-dev spec p8/14 R24: the view's per-column display, over each field's own.
    if a["columnDisplay"]
        .as_object()
        .is_some_and(|display| !display.is_empty())
    {
        view["columnDisplay"] = a["columnDisplay"].clone();
    }
    view
}

/// `viewName`: a slug of the display name, unique among `taken`.
fn view_name(display_name: &str, taken: &[String]) -> String {
    use unicode_normalization::UnicodeNormalization;
    let lower: String = display_name.to_lowercase().nfkd().collect();
    let mut slug = String::new();
    for c in lower.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-').to_owned();
    let prefixed = if slug.starts_with(|c: char| c.is_ascii_lowercase()) {
        slug
    } else {
        format!("view-{slug}")
    };
    let mut base: String = prefixed.trim_end_matches('-').chars().take(90).collect();
    if base.is_empty() {
        base = "view".to_owned();
    }
    let mut name = base.clone();
    let mut n = 2;
    while taken.contains(&name) {
        name = format!("{base}-{n}");
        n += 1;
    }
    name
}

/// `etagOf`: a record's `ETag`, its `updatedAt` as unpadded base64url.
pub(crate) fn etag_of(updated_at: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let bytes = updated_at.as_bytes();
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        let take = chunk.len() + 1;
        for index in 0..take {
            out.push(char::from(
                ALPHABET[((n >> (18 - 6 * index)) & 63) as usize],
            ));
        }
    }
    format!("\"{out}\"")
}

/// A group's key as the list compares it with a record's value (`groupKey`).
fn group_key(value: Option<&Value>) -> Option<String> {
    match value {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Number(number)) => Some(crate::json::js_number(number)),
        Some(other) => Some(other.to_string()),
    }
}

fn views_list<'a>(views: &'a Value, kind: &str) -> &'a [Value] {
    views[kind].as_array().map_or(&[], Vec::as_slice)
}

/// Where the list starts from (spec p2/28 → URL state, R5).
enum Base {
    None,
    Missing,
    View(Value),
}

/// What the list shows now: the URL over the view over the block's defaults, checked.
struct Effective {
    base: Base,
    view: Option<Value>,
    state: Value,
    readable: Vec<Value>,
    shown: Vec<Value>,
    criteria: Option<Criteria>,
    unavailable: bool,
    searchable: bool,
    sort: Vec<Value>,
    group: Option<String>,
    query_sort: Vec<String>,
    page: u64,
    page_size: Option<u64>,
    limit: u64,
    mode: String,
    fallback: bool,
    mode_field: Option<Value>,
    views_ready: bool,
    reads_records: bool,
}

fn effective(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    schema: &Value,
    types: &crate::fields::FieldTypes,
) -> Effective {
    let url = controller
        .local(node, "url")
        .cloned()
        .unwrap_or_else(|| object([]));
    let choices = local_map(controller, node, "choices");
    effective_with(controller, env, node, props, schema, types, &url, &choices)
}

/// `effective` for a URL state and mode choices the list does not hold yet: what a change would
/// show (kn-dev spec p8/36 R29).
#[allow(clippy::too_many_arguments)]
fn effective_with(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    schema: &Value,
    types: &crate::fields::FieldTypes,
    url: &Value,
    choices: &Map<String, Value>,
) -> Effective {
    let views = controller
        .local(node, "views")
        .cloned()
        .unwrap_or(Value::Null);
    let views_ready = matches!(str_of(&views, "status"), Some("ready" | "failed"));
    let shared = views_list(&views, "shared");
    let personal = views_list(&views, "personal");
    let pinned = props.get("view").and_then(Value::as_str);
    let base = match url.get("view") {
        Some(Value::Null) => Base::None,
        Some(Value::String(id)) => shared
            .iter()
            .chain(personal)
            .find(|view| view["id"] == *id.as_str())
            .map_or(Base::Missing, |view| Base::View(view.clone())),
        _ => match pinned {
            Some(name) => shared
                .iter()
                .find(|view| view["name"] == name)
                .or_else(|| personal.iter().find(|view| view["name"] == name))
                .map_or(Base::Missing, |view| Base::View(view.clone())),
            None if url.as_object().is_none_or(Map::is_empty) => personal
                .iter()
                .find(|view| view["isDefault"] == Value::Bool(true))
                .or_else(|| {
                    shared
                        .iter()
                        .find(|view| view["isDefault"] == Value::Bool(true))
                })
                .map_or(Base::None, |view| Base::View(view.clone())),
            None => Base::None,
        },
    };
    let view = match &base {
        Base::View(view) => Some(view.clone()),
        _ => None,
    };
    let mut defaults = Map::new();
    if let Some(columns) = props.get("columns").filter(|columns| columns.is_array()) {
        defaults.insert("columns".into(), columns.clone());
    }
    if let Some(sort) = props.get("defaultSort").and_then(Value::as_str) {
        defaults.insert("sort".into(), Value::Array(parse_sort(sort)));
    }
    let choice = view
        .as_ref()
        .and_then(|view| str_of(view, "id"))
        .and_then(|id| choices.get(id))
        .and_then(Value::as_str);
    let state = effective_state(
        url,
        view.as_ref().unwrap_or(&Value::Null),
        &Value::Object(defaults),
        choice,
    );
    let readable: Vec<Value> = readable_fields(schema, env).into_iter().cloned().collect();
    let by_name = |name: Option<&str>| {
        name.and_then(|name| readable.iter().find(|field| name_of(field) == name))
    };
    let names = |value: &Value| -> Option<Vec<String>> {
        value.as_array().map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
    };
    let picked: Vec<Value> = list_columns(schema, env, names(&state["columns"]).as_deref())
        .into_iter()
        .cloned()
        .collect();
    let shown = if picked.is_empty() {
        list_columns(
            schema,
            env,
            names(props.get("columns").unwrap_or(&Value::Null)).as_deref(),
        )
        .into_iter()
        .cloned()
        .collect()
    } else {
        picked
    };
    // Kn-dev spec p8/14 R24: a column's display in the view replaces the field's member by member.
    let column_display = view.as_ref().and_then(|view| view.get("columnDisplay"));
    let shown: Vec<Value> = match column_display {
        Some(display) => shown
            .into_iter()
            .map(|field| {
                crate::display::with_display(&field, display.get(name_of(&field))).into_owned()
            })
            .collect(),
        None => shown,
    };
    // Filters: one that cannot be sent stops the list (C4).
    let search_text = controller
        .local(node, "search")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let mut with_fixed: Criteria = Vec::new();
    if !search_text.is_empty()
        && let Some((field, operator)) = search_of(schema, types)
    {
        merge(&mut with_fixed, &field, operator, Value::from(search_text));
    }
    for (field, operations) in criteria_of(controller.local(node, "fixed")) {
        for (operator, value) in operations {
            merge(&mut with_fixed, &field, &operator, value);
        }
    }
    let query_fields: Vec<QueryField> = readable.iter().filter_map(QueryField::from_json).collect();
    // Kn-dev spec p8/18 R12, R15, R16: the view's relative tokens bound for this user, at the
    // instant of the list's first page read, so later pages and totals keep the same values.
    let at = controller
        .local(node, BOUND_AT)
        .and_then(Value::as_str)
        .unwrap_or(env.now)
        .to_owned();
    let who = crate::relative::Who::of(env.manifest);
    let kind = |name: &str| {
        by_name(Some(name)).map_or(
            core_views::relative::FieldKind::Other,
            crate::relative::kind_of,
        )
    };
    let criteria = state["filters"].as_array().and_then(|conditions| {
        crate::relative::bind_filters(conditions.clone(), kind, &at, env.time_zone, who)
            .ok()
            .and_then(|bound| condition_criteria(&bound, &query_fields, &with_fixed))
    });
    let unavailable = matches!(base, Base::Missing) || criteria.is_none();
    let display = str_of(schema, "displayField");
    let searchable = display.is_none()
        || is_queryable(by_name(display), Some("icontains")) && by_name(display).is_some();
    // Sort and group: a field the list cannot sort on is left out.
    let sort: Vec<Value> = state["sort"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|level| is_sortable(by_name(level["field"].as_str())))
        .cloned()
        .collect();
    // Kn-dev spec p8/36 R27: a stored `split` where the list cannot be split is the table.
    let mut mode = state["mode"].as_str().unwrap_or("table").to_owned();
    if mode == "split" && !controller.split_allowed(node, props) {
        mode = "table".to_owned();
    }
    // Grouping is the table's and the split's: a board, calendar or gallery reads the plain sort.
    let table = is_rows(&mode);
    let group = state["group"]
        .as_str()
        .filter(|name| table && is_sortable(by_name(Some(name))))
        .map(str::to_owned);
    let mut levels = sort.clone();
    if let Some(group) = &group {
        let first = sort
            .iter()
            .find(|level| level["field"] == group.as_str())
            .cloned()
            .unwrap_or_else(|| serde_json::json!({"field": group, "direction": "asc"}));
        levels = std::iter::once(first)
            .chain(
                sort.iter()
                    .filter(|level| level["field"] != group.as_str())
                    .cloned(),
            )
            .collect();
    }
    let query_sort: Vec<String> = levels
        .iter()
        .map(|level| {
            let field = level["field"].as_str().unwrap_or_default();
            if level["direction"] == "desc" {
                format!("-{field}")
            } else {
                field.to_owned()
            }
        })
        .collect();
    let limit = max_page_size(env);
    let page_size = state["pageSize"].as_u64().map(|size| size.clamp(1, limit));
    let page = state["page"].as_u64().unwrap_or(1);
    // The mode and the field it needs.
    let mut fallback = false;
    let mut mode_field = None;
    if !is_rows(&mode) {
        let usable = candidates(&readable, &mode, types);
        let mode_fields = local_map(controller, node, "modeFields");
        let configured = |config: &Value| match mode.as_str() {
            "kanban" => config["kanban"]["laneField"].as_str().map(str::to_owned),
            "calendar" => config["calendar"]["dateField"].as_str().map(str::to_owned),
            _ => config["gallery"]["imageField"].as_str().map(str::to_owned),
        };
        let wanted = mode_fields
            .get(&mode)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| configured(&state["modeConfig"]));
        mode_field = match &wanted {
            None => usable.first().cloned(),
            Some(name) => usable.iter().find(|field| name_of(field) == name).cloned(),
        };
        if wanted.is_some() && mode_field.is_none() {
            // A view's field that is gone, hidden or of another type: the table, with a notice.
            fallback = true;
            mode = "table".to_owned();
        }
    }
    let reads_records = views_ready
        && !unavailable
        && mode != "calendar"
        && (is_rows(&mode) || mode == "gallery" || mode_field.is_some());
    Effective {
        base,
        view,
        state,
        readable,
        shown,
        criteria,
        unavailable,
        searchable,
        sort,
        group,
        query_sort,
        page,
        page_size,
        limit,
        mode,
        fallback,
        mode_field,
        views_ready,
        reads_records,
    }
}

/// A node-bound user can read their collection schema even when the field-type catalog is
/// unavailable. The schema still identifies canonical date types for the calendar.
fn calendar_renderer(field: &Value, types: &crate::fields::FieldTypes) -> &'static str {
    match str_of(field, "type").filter(|key| !types.contains_key(*key)) {
        Some("DATE") => "date",
        Some("DATETIME") => "datetime",
        _ => renderer_of(field, types),
    }
}

fn candidates(readable: &[Value], mode: &str, types: &crate::fields::FieldTypes) -> Vec<Value> {
    readable
        .iter()
        .filter(|field| {
            let renderer = if mode == "calendar" {
                calendar_renderer(field, types)
            } else {
                renderer_of(field, types)
            };
            needs(mode).contains(&renderer) && field.get("computed") != Some(&Value::Bool(true))
        })
        .cloned()
        .collect()
}

fn sums_of(shown: &[Value], types: &crate::fields::FieldTypes) -> Vec<String> {
    shown
        .iter()
        .filter(|field| {
            NUMERIC.contains(&renderer_of(field, types))
                && field.get("computed") != Some(&Value::Bool(true))
        })
        .map(|field| name_of(field).to_owned())
        .collect()
}

fn schema_and_types(
    controller: &Controller,
    props: &Map<String, Value>,
) -> Option<(String, Value, crate::fields::FieldTypes)> {
    let collection = collection_of(props)?.to_owned();
    let schema = controller.schema_of(&collection)?.clone();
    Some((collection, schema, controller.known_field_types()))
}

/// After the fixed filters are checked: the URL state, the mode choices, then the views.
pub(crate) fn begin(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    let query = controller.route_query().clone();
    let url = parse_url(|name| query.get(name).and_then(Value::as_str).map(str::to_owned));
    controller.set_local(io, node, "url", Value::Object(url));
    let choices: Map<String, Value> = env
        .setting(MODE_CHOICES)
        .and_then(Value::as_object)
        .map(|choices| {
            choices
                .iter()
                .filter(|(_, mode)| {
                    mode.as_str()
                        .is_some_and(|mode| crate::query::LIST_MODES.contains(&mode))
                })
                .map(|(id, mode)| (id.clone(), mode.clone()))
                .collect()
        })
        .unwrap_or_default();
    controller.set_local(io, node, "choices", Value::Object(choices));
    controller.set_local(
        io,
        node,
        "views",
        object([("status", Value::from("loading"))]),
    );
    read_views(controller, io, env, node, props);
}

/// The collection's shared and personal views, every page of each.
fn read_views(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    let Some(collection) = collection_of(props) else {
        return;
    };
    let Some(id) = controller.collection_id(collection).map(str::to_owned) else {
        // The definition names no collection: the list goes on without saved views.
        views_failed(controller, io, env, node, props);
        return;
    };
    let mut views = controller
        .local(node, "views")
        .cloned()
        .unwrap_or_else(|| object([]));
    views["collectionId"] = Value::from(id.clone());
    views["pending"] = object([
        ("shared", Value::Array(Vec::new())),
        ("personal", Value::Array(Vec::new())),
    ]);
    views["fresh"] = object([]);
    controller.set_local(io, node, "views", views);
    for (kind, path) in [("shared", SHARED), ("personal", PERSONAL)] {
        let request = Request::get(
            path,
            vec![("filter[collectionId][eq]".to_owned(), id.clone())],
            REQUEST_TIMEOUT_MS,
        );
        if !controller.block_http(io, node, &format!("views:{kind}:1"), request) {
            views_failed(controller, io, env, node, props);
            return;
        }
    }
}

fn views_failed(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    for kind in ["shared", "personal"] {
        let steps: Vec<String> = (1..=MAX_PAGES)
            .map(|page| format!("views:{kind}:{page}"))
            .collect();
        for step in steps {
            controller.block_cancel(io, node, &step);
        }
    }
    let mut views = controller
        .local(node, "views")
        .cloned()
        .unwrap_or_else(|| object([]));
    views["status"] = Value::from("failed");
    views["shared"] = Value::Array(Vec::new());
    views["personal"] = Value::Array(Vec::new());
    controller.set_local(io, node, "views", views);
    views_settled(controller, io, env, node, props);
}

/// The views answered: a mode switched meanwhile applies now, then the list reads.
fn views_settled(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    if let Some(mode) = controller
        .local(node, "queuedMode")
        .and_then(Value::as_str)
        .map(str::to_owned)
    {
        controller.set_local(io, node, "queuedMode", Value::Null);
        switch_mode(controller, io, env, node, props, &mode);
        return;
    }
    read(controller, io, env, node, props);
}

/// The URL state with `patch`, kept on the view it started from; a change of the result goes to
/// page 1 (`change`).
fn change(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    patch: Map<String, Value>,
    keep_page: bool,
) {
    let Some((_, schema, types)) = schema_and_types(controller, props) else {
        return;
    };
    let view_id = effective(controller, env, node, props, &schema, &types)
        .view
        .and_then(|view| view.get("id").cloned());
    let mut url = local_map(controller, node, "url");
    for (name, value) in patch {
        url.insert(name, value);
    }
    if let Some(id) = view_id {
        url.insert("view".into(), id);
    }
    if !keep_page {
        url.remove("page");
    }
    set_url(controller, io, env, node, props, url);
}

fn set_url(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    url: Map<String, Value>,
) {
    let leaving = Leaving {
        url,
        mode: None,
        address: None,
    };
    leave(controller, io, env, node, props, leaving);
}

/// Keeps the list's URL state and, when it changed, writes it into the address (p8/34 R2).
fn store_url(controller: &mut Controller, io: &mut Io, node: &str, url: Map<String, Value>) {
    let changed = state_key(&url) != state_key(&local_map(controller, node, "url"));
    let query = write_url(&url);
    controller.set_local(io, node, "url", Value::Object(url));
    if changed {
        controller.write_list_query(io, node, query);
    }
}

/// A change of the list's state held while the record pane's unsaved work is asked about (kn-dev
/// spec p8/36 R29): the URL state and the mode choice it leads to, and whether the address's row
/// is taken with it.
#[derive(Debug, Clone)]
pub(crate) struct Leaving {
    url: Map<String, Value>,
    /// The mode the user switched to, kept as their choice for the view.
    mode: Option<String>,
    /// The list's parameters as an address change wrote them (`None`: not an address change).
    address: Option<Map<String, Value>>,
}

/// Whether showing `leaving` would drop the record pane's unsaved input: the list would leave the
/// split, or show another record.
fn drops_input(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    leaving: &Leaving,
) -> bool {
    if !controller.split_unsaved(node) {
        return false;
    }
    if leaving.address.is_some() && controller.row_moved(node) {
        return true;
    }
    let Some((_, schema, types)) = schema_and_types(controller, props) else {
        return false;
    };
    // A switched mode is in the URL state already, which wins over the kept choices.
    let choices = local_map(controller, node, "choices");
    let url = Value::Object(leaving.url.clone());
    effective_with(
        controller, env, node, props, &schema, &types, &url, &choices,
    )
    .mode
        != "split"
}

/// Shows `leaving`, after the question when it would drop unsaved input.
fn leave(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    leaving: Leaving,
) {
    if drops_input(controller, env, node, props, &leaving) {
        if leaving.address.is_some() {
            // The address goes back to what the list shows until the user answers.
            let query = write_url(&local_map(controller, node, "url"));
            controller.write_list_query(io, node, query);
        }
        controller.ask_leaving(io, env, node, leaving);
        return;
    }
    left(controller, io, env, node, leaving);
}

/// Carries out a held change (the user chose to discard, or nothing was unsaved).
pub(crate) fn left(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    leaving: Leaving,
) {
    let props = controller.block_props(node).cloned().unwrap_or_default();
    let Leaving { url, mode, address } = leaving;
    if let Some(address) = address {
        // The address is already this one, or is put there again after the question.
        controller.take_address(io, node, address);
        if state_key(&url) != state_key(&local_map(controller, node, "url")) {
            controller.set_local(io, node, "url", Value::Object(url));
            controller.set_local(io, node, "modeFields", Value::Null);
            controller.set_local(io, node, "queuedMode", Value::Null);
            reset_builder(controller, io, node);
            read(controller, io, env, node, &props);
        }
        return;
    }
    store_url(controller, io, node, url);
    read(controller, io, env, node, &props);
    if let Some(mode) = mode {
        keep_choice(controller, io, env, node, &props, &mode);
    }
}

/// The address changed outside the list (kn-dev spec p8/34 R3): back, forward or a link to the
/// same list. The URL state is read again, the mode field and the builder's rows reset, and the
/// list reads; search text stays. A state equal to the list's own does nothing.
pub(crate) fn route_changed(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    // A list that has not begun reads the session's query when it does.
    if controller.local(node, "url").is_none() {
        return;
    }
    let query = controller.route_query().clone();
    let url = parse_url(|name| query.get(name).and_then(Value::as_str).map(str::to_owned));
    if state_key(&url) == state_key(&local_map(controller, node, "url"))
        && !controller.row_moved(node)
    {
        return;
    }
    let leaving = Leaving {
        url,
        mode: None,
        address: Some(controller.list_query()),
    };
    leave(controller, io, env, node, props, leaving);
}

/// The builder's rows follow the state again, and a change still waiting is dropped.
fn reset_builder(controller: &mut Controller, io: &mut Io, node: &str) {
    controller.block_cancel(io, node, "builder");
    if let Some(mut builder) = controller.local(node, "builder").cloned() {
        builder["seen"] = Value::Null;
        builder["emitted"] = Value::Null;
        controller.set_local(io, node, "builder", builder);
    }
}

/// Whether the list's effective mode is the table (a selection exists only there).
pub(crate) fn is_table(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) -> bool {
    let Some((_, schema, types)) = schema_and_types(controller, props) else {
        return false;
    };
    effective(controller, env, node, props, &schema, &types).mode == "table"
}

/// Whether the list's effective mode draws one line of records (table or gallery).
pub(crate) fn is_line(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) -> bool {
    let Some((_, schema, types)) = schema_and_types(controller, props) else {
        return true;
    };
    matches!(
        effective(controller, env, node, props, &schema, &types)
            .mode
            .as_str(),
        "table" | "split" | "gallery"
    )
}

/// Whether the list's effective mode is the split (kn-dev spec p8/36 R22); `None` while its
/// definition or its views are read.
pub(crate) fn is_split(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) -> Option<bool> {
    let (_, schema, types) = schema_and_types(controller, props)?;
    let eff = effective(controller, env, node, props, &schema, &types);
    eff.views_ready.then(|| eff.mode == "split")
}

/// Puts the URL state back (and the address) after a page turn failed, without a read.
pub(crate) fn restore_url(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    url: Map<String, Value>,
) {
    store_url(controller, io, node, url);
}

/// What the list shows, for a report on it (kn-dev spec p11/07 R12): `None` for a view that cannot
/// be read.
pub(crate) fn listed(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) -> Option<Listed> {
    let (_, schema, types) = schema_and_types(controller, props)?;
    let eff = effective(controller, env, node, props, &schema, &types);
    if eff.unavailable || !eff.views_ready {
        return None;
    }
    let mut conditions = fixed_conditions(controller, props)?;
    for condition in eff.state["filters"].as_array().into_iter().flatten() {
        let (field, op) = (str_of(condition, "field")?, str_of(condition, "op")?);
        add_condition(&mut conditions, field, op, condition["value"].clone());
    }
    Some(Listed {
        month: eff.mode == "calendar",
        conditions,
        columns: eff
            .shown
            .iter()
            .map(|field| (name_of(field).to_owned(), field.clone()))
            .collect(),
        // A board's lanes are its groups.
        group: eff.group.or_else(|| {
            let lanes = eff.mode_field.filter(|_| eff.mode == "kanban")?;
            Some(name_of(&lanes).to_owned())
        }),
        sort: eff
            .sort
            .iter()
            .filter_map(|level| {
                let field = str_of(level, "field")?.to_owned();
                Some((field, level["direction"] == "desc"))
            })
            .collect(),
        search: searched(controller, node),
        picked: false,
    })
}

/// The reads of what the list shows: the page, the group or lane totals, or the month.
pub(crate) fn read(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    let Some((collection, schema, types)) = schema_and_types(controller, props) else {
        return;
    };
    let mut eff = effective(controller, env, node, props, &schema, &types);
    // R16: a load binds its tokens at its first page read; later pages keep that instant.
    if eff.page <= 1 || controller.local(node, BOUND_AT).is_none() {
        controller.set_local(io, node, BOUND_AT, Value::from(env.now));
        eff = effective(controller, env, node, props, &schema, &types);
    }
    sync_builder(controller, io, node, &eff);
    for step in ["list", "groups", "lanes", "calendar"] {
        controller.block_cancel(io, node, step);
    }
    controller.set_local(io, node, "fetching", Value::Bool(false));
    let path = format!("/api/{}", encode_component(&collection));
    let aggregate = format!("/api/{}/_aggregate", encode_component(&collection));
    let Some(criteria) = eff
        .criteria
        .clone()
        .filter(|_| eff.views_ready && !eff.unavailable)
    else {
        return;
    };
    if eff.mode == "calendar" {
        if let Some(field) = &eff.mode_field {
            read_month(
                controller, io, env, node, &path, &criteria, field, &eff, &types,
            );
        }
        return;
    }
    if !eff.reads_records {
        return;
    }
    let Some(mut query) = filter_pairs(&criteria) else {
        return;
    };
    let filters = query.clone();
    if !eff.query_sort.is_empty() {
        query.push(("sort".to_owned(), eff.query_sort.join(",")));
    }
    crate::models::list_selection::on_read(
        controller,
        io,
        node,
        &crate::models::list_selection::ListQuery {
            signature: serde_json::json!([
                eff.view.as_ref().map(|view| view["id"].clone()),
                controller.local(node, "search"),
                eff.state["filters"],
                eff.group,
                controller.local(node, "fixed")
            ])
            .to_string(),
            filters,
            sort: (!eff.query_sort.is_empty()).then(|| eff.query_sort.join(",")),
            columns: eff
                .shown
                .iter()
                .map(|field| name_of(field).to_owned())
                .collect(),
        },
    );
    query.push(("page[number]".to_owned(), eff.page.to_string()));
    if let Some(size) = eff.page_size {
        query.push(("page[size]".to_owned(), size.to_string()));
    }
    if controller.local(node, "list").is_none() {
        controller.set_local(io, node, "listStatus", Value::from("loading"));
    }
    controller.set_local(io, node, "fetching", Value::Bool(true));
    if !controller.block_http(
        io,
        node,
        "list",
        Request::get(path, query, REQUEST_TIMEOUT_MS),
    ) {
        controller.set_local(io, node, "fetching", Value::Bool(false));
        controller.set_local(io, node, "listStatus", Value::from("error"));
    }
    let totals = match (eff.mode.as_str(), &eff.group, &eff.mode_field) {
        ("table" | "split", Some(group), _) => {
            Some(("groups", group.clone(), sums_of(&eff.shown, &types)))
        }
        ("kanban", _, Some(field)) => Some(("lanes", name_of(field).to_owned(), Vec::new())),
        _ => None,
    };
    for name in ["groups", "lanes"] {
        if totals.as_ref().is_none_or(|(step, _, _)| *step != name) {
            controller.set_local(io, node, name, Value::Null);
        }
    }
    if let Some((step, group_by, sums)) = totals
        && let Some(pairs) = aggregate_pairs(&criteria, &group_by, &sums)
    {
        let request = Request::get(aggregate, pairs, REQUEST_TIMEOUT_MS);
        if !controller.block_http(io, node, step, request) {
            controller.set_local(io, node, step, object([("status", Value::from("error"))]));
        }
    }
}

// ---- the filter builder ----

/// The conditions of the builder's complete rows (`conditionOf`).
fn builder_conditions(
    rows: &[Value],
    readable: &[Value],
    types: &crate::fields::FieldTypes,
) -> Vec<Value> {
    rows.iter()
        .filter_map(|row| {
            let field = readable
                .iter()
                .find(|field| name_of(field) == row["field"].as_str().unwrap_or_default())?;
            let op = row["op"].as_str().filter(|op| !op.is_empty())?;
            // Kn-dev spec p8/18 Q1: a row in its relative mode sends its token.
            if let Some(token) = row.get("relative").filter(|token| token.is_object()) {
                return Some(
                    serde_json::json!({"field": name_of(field), "op": op, "value": token}),
                );
            }
            let text = row["text"].as_str().unwrap_or_default().trim().to_owned();
            let renderer = renderer_of(field, types);
            let operand = if takes_list(field, op) {
                Value::Array(
                    text.split(',')
                        .map(str::trim)
                        .filter(|item| !item.is_empty())
                        .map(Value::from)
                        .collect(),
                )
            } else if op == "isnull" || renderer == "checkbox" {
                match text.as_str() {
                    "true" => Value::Bool(true),
                    "false" => Value::Bool(false),
                    _ => Value::from(text),
                }
            } else if NUMERIC.contains(&renderer) && !text.is_empty() {
                match text.parse::<f64>() {
                    Ok(number) if number.is_finite() => crate::json::js_value(number),
                    _ => Value::from(text),
                }
            } else {
                Value::from(text)
            };
            let complete = match &operand {
                Value::String(text) => !text.trim().is_empty(),
                Value::Array(items) => !items.is_empty(),
                _ => true,
            };
            complete
                .then(|| serde_json::json!({"field": name_of(field), "op": op, "value": operand}))
        })
        .collect()
}

fn takes_list(field: &Value, op: &str) -> bool {
    LIST_OPERATORS.contains(&op)
        || field["operators"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|operator| operator["name"] == op && operator["operand"] == "string-array")
}

/// The operators a field takes: its type's, else every short form.
fn operators_of(field: &Value) -> Vec<String> {
    match field["operators"].as_array() {
        None => FILTER_OPERATORS.iter().map(|op| (*op).to_owned()).collect(),
        Some(operators) => operators
            .iter()
            .filter_map(|operator| operator["name"].as_str())
            .filter(|name| crate::query::is_filter_operator(name))
            .map(str::to_owned)
            .collect(),
    }
}

fn text_of(condition: &Value) -> String {
    match &condition["value"] {
        Value::Array(items) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map_or_else(|| item.to_string(), str::to_owned)
            })
            .collect::<Vec<_>>()
            .join(", "),
        Value::String(text) => text.clone(),
        Value::Number(number) => crate::json::js_number(number),
        other => other.to_string(),
    }
}

/// A new value from outside (another view, a link) replaces the builder's rows. Only a value that
/// changed does: every read passes the state's filters, which lag what the rows emitted while the
/// builder's debounce runs, and a read then must not drop the rows being written (gate run
/// 46718814366, the web's `FilterBuilder` alike).
fn sync_builder(controller: &mut Controller, io: &mut Io, node: &str, eff: &Effective) {
    let filters = eff.state["filters"].as_array().cloned().unwrap_or_default();
    let mut builder = controller
        .local(node, "builder")
        .cloned()
        .unwrap_or_else(|| {
            object([
                ("rows", Value::Array(Vec::new())),
                ("next", Value::from(0)),
                ("emitted", Value::Null),
                ("seen", Value::Null),
            ])
        });
    let value = Value::Array(filters.clone());
    if builder.get("seen") == Some(&value) {
        return;
    }
    builder["seen"] = value.clone();
    if builder["emitted"] == value {
        controller.set_local(io, node, "builder", builder);
        return;
    }
    let mut next = builder["next"].as_u64().unwrap_or(0);
    let rows: Vec<Value> = filters
        .iter()
        .map(|condition| {
            next += 1;
            if crate::relative::is_tagged(&condition["value"]) {
                return object([
                    ("key", Value::from(next)),
                    ("field", condition["field"].clone()),
                    ("op", condition["op"].clone()),
                    ("text", Value::from("")),
                    ("relative", condition["value"].clone()),
                ]);
            }
            object([
                ("key", Value::from(next)),
                ("field", condition["field"].clone()),
                ("op", condition["op"].clone()),
                ("text", Value::from(text_of(condition))),
            ])
        })
        .collect();
    builder["rows"] = Value::Array(rows);
    builder["next"] = Value::from(next);
    builder["emitted"] = Value::Array(filters);
    controller.set_local(io, node, "builder", builder);
}

fn builder_event(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
    name: &str,
    payload: &Value,
) {
    let Some((_, schema, types)) = schema_and_types(controller, props) else {
        return;
    };
    let readable: Vec<Value> = filterable(&schema, env);
    let mut builder = controller
        .local(node, "builder")
        .cloned()
        .unwrap_or_else(|| {
            object([
                ("rows", Value::Array(Vec::new())),
                ("next", Value::from(0)),
                ("emitted", Value::Array(Vec::new())),
                ("seen", Value::Array(Vec::new())),
            ])
        });
    let mut rows = builder["rows"].as_array().cloned().unwrap_or_default();
    let key = payload.get("key").cloned().unwrap_or(Value::Null);
    match name {
        "filterAdd" => {
            if readable.is_empty() {
                return;
            }
            let next = builder["next"].as_u64().unwrap_or(0) + 1;
            builder["next"] = Value::from(next);
            rows.push(object([
                ("key", Value::from(next)),
                ("field", Value::from("")),
                ("op", Value::from("")),
                ("text", Value::from("")),
            ]));
        }
        "filterRemove" => rows.retain(|row| row["key"] != key),
        "filterRelative" => {
            let Some(row) = rows.iter_mut().find(|row| row["key"] == key) else {
                return;
            };
            let value = payload.get("value").cloned().unwrap_or(Value::Null);
            let Some(map) = row.as_object_mut() else {
                return;
            };
            if value.is_null() {
                map.remove("relative");
            } else {
                // Kn-dev spec p8/18 R10, R11: only a token the row's field and operator take.
                let field = readable
                    .iter()
                    .find(|field| Some(name_of(field)) == map.get("field").and_then(Value::as_str));
                let kind = field.map_or(FieldKind::Other, crate::relative::kind_of);
                let op = map.get("op").and_then(Value::as_str).unwrap_or_default();
                if core_views::relative::problem(&value, kind, op).is_some() {
                    return;
                }
                map.insert("relative".into(), value);
            }
        }
        "filterField" | "filterOp" | "filterValue" => {
            let Some(row) = rows.iter_mut().find(|row| row["key"] == key) else {
                return;
            };
            let value = payload
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match name {
                "filterField" => {
                    if let Some(map) = row.as_object_mut() {
                        map.remove("relative");
                    }
                    row["field"] = Value::from(value);
                    let field = readable.iter().find(|field| name_of(field) == value);
                    let operators = field.map(operators_of).unwrap_or_default();
                    let op = if operators.iter().any(|op| op == "eq") {
                        "eq".to_owned()
                    } else {
                        operators.first().cloned().unwrap_or_default()
                    };
                    row["op"] = Value::from(op);
                }
                "filterOp" => {
                    row["op"] = Value::from(value);
                    let kind = readable
                        .iter()
                        .find(|field| Some(name_of(field)) == row["field"].as_str())
                        .map_or(FieldKind::Other, crate::relative::kind_of);
                    let refused = row.get("relative").is_some_and(|token| {
                        core_views::relative::problem(token, kind, value).is_some()
                    });
                    if let (true, Some(map)) = (refused, row.as_object_mut()) {
                        map.remove("relative");
                    }
                }
                _ => row["text"] = Value::from(value),
            }
        }
        _ => return,
    }
    builder["rows"] = Value::Array(rows.clone());
    let conditions = Value::Array(builder_conditions(&rows, &readable, &types));
    let changed = builder["emitted"] != conditions;
    if changed {
        builder["emitted"] = conditions;
    }
    controller.set_local(io, node, "builder", builder);
    if changed {
        controller.block_timer(io, node, "builder", BUILDER_DELAY_MS);
    }
}

fn filterable(schema: &Value, env: &Env<'_>) -> Vec<Value> {
    readable_fields(schema, env)
        .into_iter()
        .filter(|field| is_queryable(Some(field), None) && !operators_of(field).is_empty())
        .cloned()
        .collect()
}

pub(crate) fn fired(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    step: &str,
) {
    if step != "builder" {
        return;
    }
    let emitted = controller
        .local(node, "builder")
        .map(|builder| builder["emitted"].clone())
        .unwrap_or_else(|| Value::Array(Vec::new()));
    change(
        controller,
        io,
        env,
        node,
        props,
        Map::from_iter([("filter".to_owned(), emitted)]),
        false,
    );
}

// ---- the calendar ----

/// The visible month: the chosen one, else today's in the view's zone.
fn month_of(controller: &Controller, env: &Env<'_>, node: &str) -> (i16, i8) {
    let kept = controller.local(node, "calendar");
    if let Some((year, month)) =
        kept.and_then(|kept| Some((kept["year"].as_i64()?, kept["month"].as_i64()?)))
    {
        return (year as i16, month as i8);
    }
    let today = today(env);
    (today.year(), today.month())
}

fn today(env: &Env<'_>) -> Date {
    let zone = crate::daterange::time_zone(env.time_zone);
    env.now.parse::<Timestamp>().ok().zip(zone).map_or_else(
        || Date::constant(1970, 1, 1),
        |(now, zone)| now.to_zoned(zone).date(),
    )
}

/// The month's grid: whole weeks from the one holding the 1st to the one holding the last, each
/// starting on `calendar.week-start` (ISO 1–7).
fn month_grid(year: i16, month: i8, week_start: i64) -> Vec<Date> {
    let Ok(first) = Date::new(year, month, 1) else {
        return Vec::new();
    };
    let last = first.last_of_month();
    let offset = |date: Date| i64::from(date.weekday().to_monday_one_offset());
    let start = if (1..=7).contains(&week_start) {
        week_start
    } else {
        1
    };
    let lead = (offset(first) - start).rem_euclid(7);
    let trail = (start + 6 - offset(last)).rem_euclid(7);
    let mut days = Vec::new();
    let mut day = first;
    for _ in 0..lead {
        day = day.yesterday().unwrap_or(day);
    }
    let total = lead + i64::from(last.day()) + trail;
    for _ in 0..total {
        days.push(day);
        day = day.tomorrow().unwrap_or(day);
    }
    days
}

/// The day a value falls on: a `DATETIME` in the view's zone, a `DATE` as written.
fn day_of(value: Option<&Value>, zoned: bool, env: &Env<'_>) -> Option<String> {
    let text = value?.as_str().filter(|text| !text.is_empty())?;
    if !zoned {
        let day = text.get(..10)?;
        return day.parse::<Date>().ok().map(|_| day.to_owned());
    }
    let instant = crate::format::instant_of(&Value::from(text))?;
    let zone = crate::daterange::time_zone(env.time_zone)?;
    Some(instant.to_zoned(zone).date().to_string())
}

#[allow(clippy::too_many_arguments)]
fn read_month(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    path: &str,
    criteria: &Criteria,
    field: &Value,
    eff: &Effective,
    types: &crate::fields::FieldTypes,
) {
    let (year, month) = month_of(controller, env, node);
    let days = month_grid(year, month, env.week_start);
    let (Some(start), Some(end)) = (days.first(), days.last()) else {
        return;
    };
    let zoned = calendar_renderer(field, types) == "datetime";
    let range = if zoned {
        let Some(zone) = crate::daterange::time_zone(env.time_zone) else {
            return;
        };
        let instant = |date: Date, h: i8, m: i8, s: i8| {
            date.at(h, m, s, 0)
                .to_zoned(zone.clone())
                .map(|zoned| zoned.timestamp().to_string())
                .unwrap_or_default()
        };
        (instant(*start, 0, 0, 0), instant(*end, 23, 59, 59))
    } else {
        (start.to_string(), end.to_string())
    };
    // The range of the visible days, narrower than any of the list's on the same field.
    let name = name_of(field);
    let mut filter = criteria.clone();
    let current: Vec<(String, Value)> = filter
        .iter()
        .find(|(each, _)| each == name)
        .map(|(_, operations)| operations.clone())
        .unwrap_or_default();
    let bound = |op: &str| {
        current
            .iter()
            .find(|(each, _)| each == op)
            .and_then(|(_, value)| value.as_str())
    };
    let gte = match bound("gte") {
        Some(gte) if gte > range.0.as_str() => gte.to_owned(),
        _ => range.0.clone(),
    };
    let lte = match bound("lte") {
        Some(lte) if lte < range.1.as_str() => lte.to_owned(),
        _ => range.1.clone(),
    };
    merge(&mut filter, name, "gte", Value::from(gte));
    merge(&mut filter, name, "lte", Value::from(lte));
    let Some(mut query) = filter_pairs(&filter) else {
        return;
    };
    let sort = if eff.query_sort.is_empty() {
        name.to_owned()
    } else {
        eff.query_sort.join(",")
    };
    query.push(("sort".to_owned(), sort));
    query.push(("page[number]".to_owned(), "1".to_owned()));
    query.push(("page[size]".to_owned(), eff.limit.to_string()));
    controller.set_local(io, node, "calendarStatus", Value::from("loading"));
    if !controller.block_http(
        io,
        node,
        "calendar",
        Request::get(path, query, REQUEST_TIMEOUT_MS),
    ) {
        controller.set_local(io, node, "calendarStatus", Value::from("error"));
    }
}

// ---- answers ----

/// A views-mode answer; false when the step is `record_list`'s (a delete, a reference).
pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    step: &str,
    reply: &Reply,
) -> bool {
    if own_setting::owns("choice", step) {
        let wanted = controller
            .local(node, "choiceWrite")
            .cloned()
            .unwrap_or(Value::Null);
        let update = move |stored: &Value| with_choice(stored, &wanted);
        let outcome = own_setting::answered(
            controller,
            io,
            node,
            "choice",
            MODE_CHOICES,
            step,
            reply,
            &update,
        );
        if let Outcome::Stored(value) = &outcome {
            controller.store_setting(MODE_CHOICES, value.clone());
        }
        if outcome != Outcome::Running {
            controller.set_local(io, node, "choiceWrite", Value::Null);
        }
        return true;
    }
    if let Some(rest) = step.strip_prefix("views:") {
        views_answered(controller, io, env, node, props, rest, reply);
        return true;
    }
    if step.starts_with(record_move::STEP) {
        record_move::answered(controller, io, env, node, reply);
        read_again(controller, io, env, node, props);
        return true;
    }
    if record_move::search_answered(controller, io, node, step, reply) {
        return true;
    }
    if let Some(stage) = step.strip_prefix("viewWrite:") {
        view_write_answered(controller, io, env, node, props, stage, reply);
        return true;
    }
    match step {
        "list" => {
            controller.set_local(io, node, "fetching", Value::Bool(false));
            let Some(document) = reply
                .ok_body()
                .filter(|body| body["data"].is_array())
                .cloned()
            else {
                controller.set_local(io, node, "listError", error_of(reply));
                controller.set_local(io, node, "listStatus", Value::from("error"));
                return true;
            };
            let pages = document["meta"]["page"]["totalPages"].as_u64().unwrap_or(0);
            controller.set_local(io, node, "list", document.clone());
            controller.set_local(io, node, "listStatus", Value::from("ready"));
            let Some((_, schema, types)) = schema_and_types(controller, props) else {
                return true;
            };
            let eff = effective(controller, env, node, props, &schema, &types);
            // A page past the end (after a delete) moves back to the last page.
            if pages > 0 && eff.page > pages {
                let mut url = local_map(controller, node, "url");
                if let Some(id) = eff.view.as_ref().and_then(|view| view.get("id")) {
                    url.insert("view".into(), id.clone());
                }
                url.insert("page".into(), Value::from(pages));
                set_url(controller, io, env, node, props, url);
                return true;
            }
            read_reference_targets(controller, io, node, &eff.shown, &document);
            true
        }
        "groups" | "lanes" => {
            let value = match reply.ok_body() {
                Some(document) => object([
                    ("status", Value::from("ok")),
                    ("total", document["data"]["attributes"]["total"].clone()),
                    ("groups", document["data"]["attributes"]["groups"].clone()),
                ]),
                None if str_of(&error_of(reply), "code") == Some("AGGREGATE_TOO_LARGE") => {
                    object([("status", Value::from("too-large"))])
                }
                None => object([("status", Value::from("error"))]),
            };
            controller.set_local(io, node, step, value);
            true
        }
        "calendar" => {
            match reply.ok_body().filter(|body| body["data"].is_array()) {
                Some(document) => {
                    let document = document.clone();
                    controller.set_local(io, node, "calendarList", document);
                    controller.set_local(io, node, "calendarStatus", Value::from("ready"));
                }
                None => {
                    controller.set_local(io, node, "calendarError", error_of(reply));
                    controller.set_local(io, node, "calendarStatus", Value::from("error"));
                }
            }
            true
        }
        _ => false,
    }
}

fn views_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    rest: &str,
    reply: &Reply,
) {
    let mut parts = rest.split(':');
    let (Some(kind), Some(page)) = (
        parts.next(),
        parts.next().and_then(|page| page.parse::<u64>().ok()),
    ) else {
        return;
    };
    let mut views = controller
        .local(node, "views")
        .cloned()
        .unwrap_or_else(|| object([]));
    if str_of(&views, "status") != Some("loading") && views["refreshing"] != Value::Bool(true) {
        return;
    }
    let rows = match reply {
        // No such route on an older server reads as no views.
        _ if reply.error_status() == Some(404) => Some(Vec::new()),
        _ => reply
            .ok_body()
            .and_then(|body| body["data"].as_array().cloned()),
    };
    let Some(rows) = rows else {
        views_failed(controller, io, env, node, props);
        return;
    };
    let pending = views["pending"][kind].as_array_mut();
    let Some(pending) = pending else {
        return;
    };
    pending.extend(rows.iter().map(|row| view_of(row, kind)));
    let next = reply
        .ok_body()
        .and_then(|body| crate::controller::next_page_request(body, env.slug, REQUEST_TIMEOUT_MS));
    if let (Some(request), true) = (next, page < MAX_PAGES) {
        controller.set_local(io, node, "views", views);
        if !controller.block_http(io, node, &format!("views:{kind}:{}", page + 1), request) {
            views_failed(controller, io, env, node, props);
        }
        return;
    }
    views["fresh"][kind] = views["pending"][kind].take();
    if views["fresh"]["shared"].is_array() && views["fresh"]["personal"].is_array() {
        views["shared"] = views["fresh"]["shared"].take();
        views["personal"] = views["fresh"]["personal"].take();
        if let Some(map) = views.as_object_mut() {
            for name in ["pending", "fresh", "refreshing"] {
                map.remove(name);
            }
        }
        views["status"] = Value::from("ready");
        controller.set_local(io, node, "views", views);
        views_settled(controller, io, env, node, props);
    } else {
        controller.set_local(io, node, "views", views);
    }
}

/// The stored choices with `wanted`'s view set last; past the limit the oldest go.
fn with_choice(stored: &Value, wanted: &Value) -> Value {
    let (Some(id), Some(mode)) = (str_of(wanted, "view"), str_of(wanted, "mode")) else {
        return stored.clone();
    };
    let mut entries: Vec<(String, Value)> = stored
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(each, mode)| {
            *each != id
                && mode
                    .as_str()
                    .is_some_and(|mode| crate::query::LIST_MODES.contains(&mode))
        })
        .map(|(each, mode)| (each.clone(), mode.clone()))
        .collect();
    entries.push((id.to_owned(), Value::from(mode)));
    let skip = entries.len().saturating_sub(MAX_CHOICES);
    Value::Object(entries.into_iter().skip(skip).collect())
}

fn switch_mode(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    mode: &str,
) {
    let Some((_, schema, types)) = schema_and_types(controller, props) else {
        return;
    };
    let eff = effective(controller, env, node, props, &schema, &types);
    if !eff.views_ready {
        controller.set_local(io, node, "queuedMode", Value::from(mode));
        return;
    }
    let mut url = local_map(controller, node, "url");
    url.insert("mode".to_owned(), Value::from(mode));
    if let Some(view) = &eff.view {
        url.insert("view".to_owned(), view["id"].clone());
    }
    let leaving = Leaving {
        url,
        mode: Some(mode.to_owned()),
        address: None,
    };
    leave(controller, io, env, node, props, leaving);
}

/// Stores the mode the user switched to as their choice for the view.
fn keep_choice(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    mode: &str,
) {
    let Some((_, schema, types)) = schema_and_types(controller, props) else {
        return;
    };
    let eff = effective(controller, env, node, props, &schema, &types);
    // A switch is the user's choice for the view (spec p2/28 R7); the view's row never changes.
    if let Some(id) = eff.view.as_ref().and_then(|view| str_of(view, "id")) {
        let mut choices = local_map(controller, node, "choices");
        choices.insert(id.to_owned(), Value::from(mode));
        controller.set_local(io, node, "choices", Value::Object(choices));
        controller.set_local(
            io,
            node,
            "choiceWrite",
            object([("view", Value::from(id)), ("mode", Value::from(mode))]),
        );
        own_setting::start(controller, io, node, "choice", MODE_CHOICES);
    }
}

// ---- moves (kn-dev spec p8/31) ----

/// What the board or the calendar writes when a record is moved.
struct Surface {
    collection: String,
    schema: Value,
    types: crate::fields::FieldTypes,
    /// The fields a move may write: the board's lane, or the calendar's date and end date.
    fields: Vec<Value>,
    calendar: bool,
    /// Whether the caller may write every one of them.
    writable: bool,
}

/// The calendar's end field (R12): the view's `endDateField`, while the drawn date field is the
/// view's `dateField`. `Some(None)` when there is none; `None` when the configured one cannot be
/// read, so nothing may move.
fn end_field<'a>(eff: &Effective, schema: &'a Value, date: &Value) -> Option<Option<&'a Value>> {
    let calendar = &eff.state["modeConfig"]["calendar"];
    let Some(end) = calendar["endDateField"].as_str() else {
        return Some(None);
    };
    if calendar["dateField"].as_str() != Some(name_of(date)) {
        return Some(None);
    }
    field_named(schema, end).map(Some)
}

fn surface_of(
    env: &Env<'_>,
    collection: &str,
    schema: &Value,
    eff: &Effective,
) -> (Vec<Value>, bool) {
    let Some(field) = &eff.mode_field else {
        return (Vec::new(), false);
    };
    let mut fields = vec![field.clone()];
    let mut whole = true;
    if eff.mode == "calendar" {
        match end_field(eff, schema, field) {
            Some(Some(end)) => fields.push(end.clone()),
            Some(None) => {}
            None => whole = false,
        }
    }
    let writable =
        whole && record_move::writable(env, schema, collection, &fields.iter().collect::<Vec<_>>());
    (fields, writable)
}

fn surface(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) -> Option<Surface> {
    let (collection, schema, types) = schema_and_types(controller, props)?;
    let eff = effective(controller, env, node, props, &schema, &types);
    if eff.mode != "kanban" && eff.mode != "calendar" {
        return None;
    }
    let (fields, writable) = surface_of(env, &collection, &schema, &eff);
    Some(Surface {
        calendar: eff.mode == "calendar",
        collection,
        schema,
        types,
        fields,
        writable,
    })
}

/// The records the mode draws, as read.
fn drawn_records(controller: &Controller, node: &str, calendar: bool) -> Vec<Value> {
    if !calendar {
        return crate::models::record_list::records_of(controller, node);
    }
    controller
        .local(node, "calendarList")
        .and_then(|document| document["data"].as_array())
        .cloned()
        .unwrap_or_default()
}

/// The list reads again after a move, the month drawn meanwhile.
fn read_again(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    let month = controller.local(node, "calendarStatus") == Some(&Value::from("ready"));
    read(controller, io, env, node, props);
    if month && controller.block_busy(node, "calendar") {
        controller.set_local(io, node, "calendarStatus", Value::from("ready"));
    }
}

/// A calendar move to `day` (R11, R12): the date keeps its time of day in the viewer's zone, and
/// the end moves by the same difference.
fn day_values(
    env: &Env<'_>,
    types: &crate::fields::FieldTypes,
    fields: &[Value],
    record: &Value,
    day: &str,
) -> Option<Map<String, Value>> {
    let day: Date = day.parse().ok()?;
    let date = fields.first()?;
    let name = name_of(date);
    let stored = crate::fields::field_value(record, name)?.as_str()?;
    let end = fields.get(1).map(name_of).and_then(|end| {
        let value = crate::fields::field_value(record, end)?.as_str()?;
        Some((end, value))
    });
    let mut values = Map::new();
    if calendar_renderer(date, types) == "datetime" {
        let zone = crate::daterange::time_zone(env.time_zone)?;
        let old = crate::format::instant_of(&Value::from(stored))?;
        let time = old.to_zoned(zone.clone()).time();
        // `to_zoned` takes the next valid time for a gap and the earlier of two (compatible).
        let new = day.to_datetime(time).to_zoned(zone).ok()?.timestamp();
        values.insert(name.to_owned(), Value::from(new.to_string()));
        if let Some((end, value)) = end {
            let value = crate::format::instant_of(&Value::from(value))?;
            let moved = value.checked_add(new.duration_since(old)).ok()?;
            values.insert(end.to_owned(), Value::from(moved.to_string()));
        }
    } else {
        let old: Date = stored.get(..10)?.parse().ok()?;
        values.insert(name.to_owned(), Value::from(day.to_string()));
        if let Some((end, value)) = end {
            let value: Date = value.get(..10)?.parse().ok()?;
            let moved = value.checked_add(day.duration_since(old)).ok()?;
            values.insert(end.to_owned(), Value::from(moved.to_string()));
        }
    }
    Some(values)
}

/// Writes a move of `key` to `lane` (the board) or `day` (the calendar).
#[allow(clippy::too_many_arguments)]
fn move_to(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    surface: &Surface,
    key: &str,
    lane: Option<&Value>,
    day: Option<&str>,
) {
    if !surface.writable {
        return;
    }
    let Some(record) = drawn_records(controller, node, surface.calendar)
        .into_iter()
        .find(|record| str_of(record, "id") == Some(key))
    else {
        return;
    };
    let Some(first) = surface.fields.first() else {
        return;
    };
    let shown = record_move::overlaid(controller, node, &surface.fields, &record);
    let values = if surface.calendar {
        day.and_then(|day| day_values(env, &surface.types, &surface.fields, &shown, day))
    } else {
        lane.map(|lane| Map::from_iter([(name_of(first).to_owned(), lane.clone())]))
    };
    let Some(values) = values else {
        return;
    };
    record_move::start(
        controller,
        io,
        node,
        record_move::Move {
            collection: &surface.collection,
            fields: &surface.fields,
            record: &record,
            title: chip_title(&shown, Some(&surface.schema)),
            values,
            labels: Map::new(),
        },
    );
}

/// The board's lane keys the core projects: the active options, those the page holds and the
/// empty one.
fn lane_projected(controller: &Controller, node: &str, surface: &Surface, lane: &Value) -> bool {
    let Some(field) = surface.fields.first() else {
        return false;
    };
    let Some(lane) = lane.as_str() else {
        // The empty lane is drawn when a card or a total has no value.
        return lane.is_null()
            && (drawn_records(controller, node, false).iter().any(|record| {
                let shown = record_move::overlaid(controller, node, &surface.fields, record);
                group_key(crate::fields::field_value(&shown, name_of(field))).is_none()
            }) || controller
                .local(node, "lanes")
                .and_then(|totals| totals["groups"].as_array())
                .into_iter()
                .flatten()
                .any(|group| group_key(group["key"].get(name_of(field))).is_none()));
    };
    field["picklist"]["values"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|option| option["value"] == lane && option["active"] != Value::Bool(false))
        || drawn_records(controller, node, false).iter().any(|record| {
            group_key(crate::fields::field_value(record, name_of(field))).as_deref() == Some(lane)
        })
}

/// The calendar's dialog holds a day, whatever the date field's type.
fn dialog_fields(surface: &Surface) -> Vec<Value> {
    let Some(first) = surface.fields.first() else {
        return Vec::new();
    };
    let mut first = first.clone();
    if surface.calendar {
        first["type"] = Value::from("DATE");
    }
    vec![first]
}

/// The move dialog's searches that waited for a definition.
pub(crate) fn resume_moves(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    if record_move::dialog(controller, node).is_some()
        && let Some(surface) = surface(controller, env, node, props)
    {
        record_move::resume_searches(controller, io, node, &dialog_fields(&surface));
    }
}

fn move_event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) {
    let Some(surface) = surface(controller, env, node, props) else {
        // A dismissal is taken in any mode.
        record_move::common_event(controller, io, node, name, payload, &[]);
        return;
    };
    let fields = dialog_fields(&surface);
    if record_move::common_event(controller, io, node, name, payload, &fields) {
        return;
    }
    let key = str_of(payload, "key");
    match name {
        "move" => {
            let (Some(key), to) = (key, &payload["to"]) else {
                return;
            };
            if surface.calendar {
                let (year, month) = month_of(controller, env, node);
                let Some(day) = str_of(to, "day").filter(|day| {
                    month_grid(year, month, env.week_start)
                        .iter()
                        .any(|each| each.to_string() == *day)
                }) else {
                    return;
                };
                move_to(controller, io, env, node, &surface, key, None, Some(day));
            } else if let Some(lane) = to
                .get("lane")
                .filter(|lane| lane_projected(controller, node, &surface, lane))
            {
                move_to(controller, io, env, node, &surface, key, Some(lane), None);
            }
        }
        "undoMove" => {
            let records = drawn_records(controller, node, surface.calendar);
            record_move::undo(
                controller,
                io,
                node,
                &surface.collection,
                &surface.fields,
                &records,
            );
        }
        "moveOpen" => {
            let record = key.filter(|_| surface.writable).and_then(|key| {
                drawn_records(controller, node, surface.calendar)
                    .into_iter()
                    .find(|record| str_of(record, "id") == Some(key))
            });
            let Some((key, record)) = key.zip(record) else {
                return;
            };
            if record_move::updated_at(&record).is_none() {
                return;
            }
            let mut shown = record_move::overlaid(controller, node, &surface.fields, &record);
            // The day the calendar draws the record on, not the value's own.
            if surface.calendar
                && let Some(first) = surface.fields.first()
                && let Some(day) = day_of(
                    crate::fields::field_value(&shown, name_of(first)),
                    calendar_renderer(first, &surface.types) == "datetime",
                    env,
                )
            {
                shown["attributes"][name_of(first)] = Value::from(day);
            }
            record_move::open(
                controller,
                io,
                env,
                node,
                key,
                chip_title(&shown, Some(&surface.schema)),
                &fields,
                &surface.types,
                &shown,
            );
        }
        "moveConfirm" => {
            if record_move::in_flight(controller, node).is_some() {
                return;
            }
            let Some(mut dialog) = record_move::dialog(controller, node) else {
                return;
            };
            let (Some(key), Some(field)) = (
                str_of(&dialog, "key").map(str::to_owned),
                fields.first().cloned(),
            ) else {
                return;
            };
            let control = dialog["values"][name_of(&field)].clone();
            if control == dialog["initial"][name_of(&field)] {
                record_move::set_dialog(controller, io, node, Value::Null);
                return;
            }
            match record_move::converted(env, &field, &surface.types, &control) {
                Err(text) => {
                    dialog["errors"][name_of(&field)] = Value::from(text);
                    record_move::set_dialog(controller, io, node, dialog);
                }
                Ok(value) => {
                    record_move::set_dialog(controller, io, node, Value::Null);
                    let day = surface.calendar.then(|| value.as_str()).flatten();
                    let lane = (!surface.calendar).then_some(&value);
                    move_to(controller, io, env, node, &surface, &key, lane, day);
                }
            }
        }
        _ => {}
    }
}

// ---- saved views ----

fn path_of(view: &Value) -> String {
    let base = if str_of(view, "kind") == Some("personal") {
        PERSONAL
    } else {
        SHARED
    };
    format!(
        "{base}/{}",
        encode_component(str_of(view, "id").unwrap_or_default())
    )
}

fn view_body(
    attributes: Map<String, Value>,
    collection_id: Option<&str>,
    id: Option<&str>,
) -> Value {
    let mut data = object([
        ("type", Value::from("list-views")),
        ("attributes", Value::Object(attributes)),
    ]);
    if let Some(id) = id {
        data["id"] = Value::from(id);
    }
    if let Some(collection) = collection_id {
        data["relationships"] = object([(
            "collectionId",
            object([(
                "data",
                object([
                    ("type", Value::from("collections")),
                    ("id", Value::from(collection)),
                ]),
            )]),
        )]);
    }
    object([("data", data)])
}

/// The current state as a view's attributes (`attributesNow`).
fn attributes_now(
    eff: &Effective,
    display_name: &str,
    kind: &str,
    is_default: bool,
    views: &Value,
) -> Map<String, Value> {
    let taken: Vec<String> = views_list(views, kind)
        .iter()
        .filter_map(|view| str_of(view, "name"))
        .map(str::to_owned)
        .collect();
    let mode_config = match (&eff.mode_field, eff.mode.as_str()) {
        (Some(field), "kanban") => {
            Some(serde_json::json!({"kanban": {"laneField": name_of(field)}}))
        }
        (Some(field), "calendar") => {
            let mut calendar = serde_json::json!({"dateField": name_of(field)});
            let kept = &eff.state["modeConfig"]["calendar"];
            if kept["dateField"].as_str() == Some(name_of(field))
                && let Some(end) = kept["endDateField"].as_str()
            {
                calendar["endDateField"] = Value::from(end);
            }
            Some(serde_json::json!({"calendar": calendar}))
        }
        (Some(field), "gallery") => {
            Some(serde_json::json!({"gallery": {"imageField": name_of(field)}}))
        }
        _ => None,
    };
    let mut out = Map::new();
    out.insert("name".into(), Value::from(view_name(display_name, &taken)));
    out.insert("displayName".into(), Value::from(display_name));
    out.insert("isDefault".into(), Value::Bool(is_default));
    out.insert(
        "columns".into(),
        Value::Array(
            eff.shown
                .iter()
                .take(MAX_COLUMNS)
                .map(|field| Value::from(name_of(field)))
                .collect(),
        ),
    );
    out.insert(
        "filters".into(),
        eff.state["filters"].as_array().map_or_else(
            || Value::Array(Vec::new()),
            |items| Value::Array(items.clone()),
        ),
    );
    out.insert("sort".into(), Value::Array(eff.sort.clone()));
    if let Some(size) = eff.page_size {
        out.insert("pageSize".into(), Value::from(size));
    }
    if let Some(group) = &eff.group {
        out.insert("groupBy".into(), Value::from(group.as_str()));
    }
    out.insert("mode".into(), Value::from(eff.mode.as_str()));
    if let Some(config) = mode_config {
        out.insert("modeConfig".into(), config);
    }
    out
}

/// A write of a view: `create`, `update` (the current state), `default` (flip), `rename`; an
/// update reads the row first for its `ETag` (`updateListView`).
fn start_view_write(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    write: Value,
    request: Request,
    stage: &str,
) -> bool {
    controller.set_local(io, node, "viewWrite", write);
    controller.block_http(io, node, &format!("viewWrite:{stage}"), request)
}

fn view_error(env: &Env<'_>, views: &Value, reply: &Reply) -> String {
    let error = error_of(reply);
    if str_of(&error, "code") == Some("DEFAULT_VIEW_EXISTS") {
        let meta = match reply {
            Reply::Answer {
                body: Some(body), ..
            } => body["errors"][0]["meta"].to_string(),
            _ => String::new(),
        };
        let found = views_list(views, "shared")
            .iter()
            .chain(views_list(views, "personal"))
            .find(|view| str_of(view, "id").is_some_and(|id| meta.contains(id)))
            .and_then(|view| str_of(view, "displayName"))
            .unwrap_or_default()
            .to_owned();
        return message(
            env,
            "blocks.views.defaultExists",
            &[("view", Value::from(found))],
        );
    }
    str_of(&error, "detail").map_or_else(|| message(env, "blocks.views.failed", &[]), str::to_owned)
}

fn toast(io: &mut Io, severity: &str, text: String) {
    io.push(object([
        ("kind", Value::from("toast")),
        ("severity", Value::from(severity)),
        ("text", Value::from(text)),
    ]));
}

fn refresh_views(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    // The lists shown stay until both answer (the web's query cache keeps its data the same way).
    let mut views = controller
        .local(node, "views")
        .cloned()
        .unwrap_or_else(|| object([]));
    views["refreshing"] = Value::Bool(true);
    controller.set_local(io, node, "views", views);
    read_views(controller, io, env, node, props);
}

fn view_write_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    stage: &str,
    reply: &Reply,
) {
    let Some(write) = controller
        .local(node, "viewWrite")
        .cloned()
        .filter(Value::is_object)
    else {
        return;
    };
    let views = controller
        .local(node, "views")
        .cloned()
        .unwrap_or(Value::Null);
    let kind = str_of(&write, "kind").unwrap_or_default().to_owned();
    let failed = |controller: &mut Controller, io: &mut Io, text: String| {
        controller.set_local(io, node, "viewWrite", Value::Null);
        match kind.as_str() {
            "create" | "rename" => {
                let mut dialog = controller
                    .local(node, "dialog")
                    .cloned()
                    .unwrap_or(Value::Null);
                if dialog.is_object() {
                    dialog["error"] = Value::from(text);
                    controller.set_local(io, node, "dialog", dialog);
                }
            }
            "delete" => {
                let mut confirm = controller
                    .local(node, "viewDelete")
                    .cloned()
                    .unwrap_or(Value::Null);
                if confirm.is_object() {
                    confirm["error"] = Value::from(text);
                    controller.set_local(io, node, "viewDelete", confirm);
                }
            }
            _ => toast(io, "danger", text),
        }
    };
    match stage {
        "get" => {
            let (Some(_), Reply::Answer { headers, .. }) = (reply.ok_body(), reply) else {
                let text = view_error(env, &views, reply);
                return failed(controller, io, text);
            };
            let etag = headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("etag"))
                .and_then(|(_, value)| value.as_str())
                .map(str::to_owned);
            let view = write["view"].clone();
            let attributes = write["attributes"].as_object().cloned().unwrap_or_default();
            let mut request = Request::post(
                path_of(&view),
                view_body(attributes, None, str_of(&view, "id")),
                REQUEST_TIMEOUT_MS,
            );
            request.method = "PATCH";
            if let Some(etag) = etag {
                request.headers.insert("If-Match".into(), Value::from(etag));
            }
            if !controller.block_http(io, node, "viewWrite:patch", request) {
                let text = message(env, "blocks.views.failed", &[]);
                failed(controller, io, text);
            }
        }
        _ => {
            if reply.error_status().is_some() || matches!(reply, Reply::Failed(_)) {
                let text = view_error(env, &views, reply);
                return failed(controller, io, text);
            }
            controller.set_local(io, node, "viewWrite", Value::Null);
            let saved = reply
                .ok_body()
                .and_then(|body| str_of(&body["data"], "id"))
                .map(str::to_owned);
            match kind.as_str() {
                "create" => {
                    toast(io, "success", message(env, "blocks.views.saved", &[]));
                    // The new view is shown at once; the views' read brings its stored form.
                    let list = str_of(&write, "list").unwrap_or("personal");
                    if let (Some(data), Some(rows)) = (
                        reply
                            .ok_body()
                            .map(|body| &body["data"])
                            .filter(|data| data.is_object()),
                        controller.local(node, "views").cloned(),
                    ) {
                        let mut rows = rows;
                        if let Some(items) = rows[list].as_array_mut() {
                            items.push(view_of(data, list));
                        }
                        controller.set_local(io, node, "views", rows);
                    }
                    controller.set_local(io, node, "dialog", Value::Null);
                    controller.set_local(io, node, "modeFields", Value::Null);
                    let url = saved.map_or_else(Map::new, |id| {
                        Map::from_iter([("view".to_owned(), Value::from(id))])
                    });
                    store_url(controller, io, node, url);
                }
                "update" => {
                    toast(io, "success", message(env, "blocks.views.updated", &[]));
                    controller.set_local(io, node, "modeFields", Value::Null);
                    let url = saved.map_or_else(Map::new, |id| {
                        Map::from_iter([("view".to_owned(), Value::from(id))])
                    });
                    store_url(controller, io, node, url);
                }
                "rename" => controller.set_local(io, node, "dialog", Value::Null),
                "delete" => {
                    toast(io, "success", message(env, "blocks.views.deleted", &[]));
                    controller.set_local(io, node, "viewDelete", Value::Null);
                    store_url(controller, io, node, Map::new());
                }
                _ => {}
            }
            refresh_views(controller, io, env, node, props);
        }
    }
}

fn view_by_id(views: &Value, id: &str) -> Option<Value> {
    views_list(views, "shared")
        .iter()
        .chain(views_list(views, "personal"))
        .find(|view| str_of(view, "id") == Some(id))
        .cloned()
}

fn editable(env: &Env<'_>, view: &Value) -> bool {
    str_of(view, "kind") == Some("personal") || object_permission(env, "list-views").edit
}

fn removable(env: &Env<'_>, view: &Value) -> bool {
    str_of(view, "kind") == Some("personal") || object_permission(env, "list-views").delete
}

#[allow(clippy::too_many_lines)]
fn view_event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    let Some((_, schema, types)) = schema_and_types(controller, props) else {
        return true;
    };
    let eff = effective(controller, env, node, props, &schema, &types);
    let views = controller
        .local(node, "views")
        .cloned()
        .unwrap_or(Value::Null);
    let busy_write = controller
        .local(node, "viewWrite")
        .is_some_and(Value::is_object);
    match name {
        "viewUpdate" | "viewDefault" => {
            let Some(view) = eff.view.clone().filter(|view| editable(env, view)) else {
                return true;
            };
            if busy_write {
                return true;
            }
            let attributes = if name == "viewUpdate" {
                let mut rest = attributes_now(
                    &eff,
                    str_of(&view, "displayName").unwrap_or_default(),
                    str_of(&view, "kind").unwrap_or_default(),
                    false,
                    &views,
                );
                rest.remove("name");
                rest.remove("displayName");
                rest.remove("isDefault");
                rest.entry("pageSize").or_insert(Value::Null);
                rest.entry("groupBy").or_insert(Value::Null);
                rest.entry("modeConfig").or_insert(Value::Null);
                rest
            } else {
                Map::from_iter([(
                    "isDefault".to_owned(),
                    Value::Bool(view["isDefault"] != Value::Bool(true)),
                )])
            };
            let write = object([
                (
                    "kind",
                    Value::from(if name == "viewUpdate" {
                        "update"
                    } else {
                        "default"
                    }),
                ),
                ("view", view.clone()),
                ("attributes", Value::Object(attributes)),
            ]);
            let request = Request::get(path_of(&view), Vec::new(), REQUEST_TIMEOUT_MS);
            if !start_view_write(controller, io, node, write, request, "get") {
                controller.set_local(io, node, "viewWrite", Value::Null);
                toast(io, "danger", message(env, "blocks.views.failed", &[]));
            }
        }
        "viewSave" | "viewPublish" | "viewRename" => {
            let kind = match name {
                "viewSave" => "save",
                "viewPublish" => "publish",
                _ => "rename",
            };
            if views["collectionId"].is_null() || str_of(&views, "status") == Some("failed") {
                return true;
            }
            if kind == "publish" && !object_permission(env, "list-views").create {
                return true;
            }
            let mut dialog = object([
                ("kind", Value::from(kind)),
                ("name", Value::from("")),
                ("isDefault", Value::Bool(false)),
                ("error", Value::Null),
            ]);
            if kind == "rename" {
                let Some(view) = eff.view.clone().filter(|view| editable(env, view)) else {
                    return true;
                };
                dialog["name"] = view["displayName"].clone();
                dialog["view"] = view["id"].clone();
            }
            controller.set_local(io, node, "dialog", dialog);
        }
        "dialogName" | "dialogDefault" => {
            let Some(mut dialog) = controller
                .local(node, "dialog")
                .cloned()
                .filter(Value::is_object)
            else {
                return true;
            };
            if name == "dialogName" {
                let text: String = payload
                    .get("value")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .chars()
                    .take(100)
                    .collect();
                dialog["name"] = Value::from(text);
            } else {
                dialog["isDefault"] = Value::Bool(payload.get("value") == Some(&Value::Bool(true)));
            }
            controller.set_local(io, node, "dialog", dialog);
        }
        "dialogCancel" => {
            controller.block_cancel(io, node, "viewWrite:create");
            controller.block_cancel(io, node, "viewWrite:get");
            controller.block_cancel(io, node, "viewWrite:patch");
            controller.set_local(io, node, "viewWrite", Value::Null);
            controller.set_local(io, node, "dialog", Value::Null);
        }
        "dialogSubmit" => {
            let Some(mut dialog) = controller
                .local(node, "dialog")
                .cloned()
                .filter(Value::is_object)
            else {
                return true;
            };
            let trimmed = dialog["name"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_owned();
            if trimmed.is_empty() || busy_write {
                return true;
            }
            dialog["error"] = Value::Null;
            controller.set_local(io, node, "dialog", dialog.clone());
            if str_of(&dialog, "kind") == Some("rename") {
                let Some(view) = str_of(&dialog, "view").and_then(|id| view_by_id(&views, id))
                else {
                    return true;
                };
                let write = object([
                    ("kind", Value::from("rename")),
                    ("view", view.clone()),
                    (
                        "attributes",
                        object([("displayName", Value::from(trimmed))]),
                    ),
                ]);
                let request = Request::get(path_of(&view), Vec::new(), REQUEST_TIMEOUT_MS);
                start_view_write(controller, io, node, write, request, "get");
                return true;
            }
            let kind = if str_of(&dialog, "kind") == Some("publish") {
                "shared"
            } else {
                "personal"
            };
            let attributes = attributes_now(
                &eff,
                &trimmed,
                kind,
                dialog["isDefault"] == Value::Bool(true),
                &views,
            );
            let path = if kind == "personal" { PERSONAL } else { SHARED };
            let request = Request::post(
                path,
                view_body(attributes, str_of(&views, "collectionId"), None),
                REQUEST_TIMEOUT_MS,
            );
            let write = object([("kind", Value::from("create")), ("list", Value::from(kind))]);
            if !start_view_write(controller, io, node, write, request, "create") {
                controller.set_local(io, node, "viewWrite", Value::Null);
            }
        }
        "viewDelete" => {
            let Some(view) = eff.view.clone().filter(|view| removable(env, view)) else {
                return true;
            };
            controller.set_local(
                io,
                node,
                "viewDelete",
                object([("view", view["id"].clone()), ("error", Value::Null)]),
            );
        }
        "confirmViewDelete" => {
            let Some(confirm) = controller
                .local(node, "viewDelete")
                .cloned()
                .filter(Value::is_object)
            else {
                return true;
            };
            let Some(view) = str_of(&confirm, "view").and_then(|id| view_by_id(&views, id)) else {
                return true;
            };
            if busy_write {
                return true;
            }
            let mut request = Request::get(path_of(&view), Vec::new(), REQUEST_TIMEOUT_MS);
            request.method = "DELETE";
            start_view_write(
                controller,
                io,
                node,
                object([("kind", Value::from("delete"))]),
                request,
                "delete",
            );
        }
        "cancelViewDelete" => {
            controller.block_cancel(io, node, "viewWrite:delete");
            controller.set_local(io, node, "viewWrite", Value::Null);
            controller.set_local(io, node, "viewDelete", Value::Null);
        }
        _ => return false,
    }
    true
}

/// Views-mode events; false for `record_list`'s shared ones (`open`, the delete flow,
/// `retryList`).
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    if crate::models::record_list::phase(controller, node) != "ready" {
        return matches!(
            name,
            "selectView"
                | "mode"
                | "modeField"
                | "group"
                | "columns"
                | "sort"
                | "page"
                | "pageSize"
                | "search"
        );
    }
    let text = |name: &str| payload.get(name).and_then(Value::as_str).map(str::to_owned);
    match name {
        "selectView" => {
            controller.set_local(io, node, "modeFields", Value::Null);
            let url = match text("view") {
                Some(id) => Map::from_iter([("view".to_owned(), Value::from(id))]),
                None => Map::from_iter([("view".to_owned(), Value::Null)]),
            };
            set_url(controller, io, env, node, props, url);
        }
        "mode" => {
            if let Some(mode) =
                text("mode").filter(|mode| crate::query::LIST_MODES.contains(&mode.as_str()))
            {
                switch_mode(controller, io, env, node, props, &mode);
            }
        }
        "modeField" => {
            let Some((_, schema, types)) = schema_and_types(controller, props) else {
                return true;
            };
            let mode = effective(controller, env, node, props, &schema, &types).mode;
            if let (Some(field), false) = (text("field"), is_rows(&mode)) {
                let mut fields = local_map(controller, node, "modeFields");
                fields.insert(mode, Value::from(field));
                controller.set_local(io, node, "modeFields", Value::Object(fields));
                read(controller, io, env, node, props);
            }
        }
        "group" => {
            let group = text("field")
                .filter(|field| !field.is_empty())
                .map_or(Value::Null, Value::from);
            change(
                controller,
                io,
                env,
                node,
                props,
                Map::from_iter([("group".to_owned(), group)]),
                false,
            );
        }
        "columns" => {
            let names: Vec<Value> = payload
                .get("fields")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|name| name.as_str().is_some_and(crate::query::is_name))
                .cloned()
                .collect();
            if !names.is_empty() {
                change(
                    controller,
                    io,
                    env,
                    node,
                    props,
                    Map::from_iter([("cols".to_owned(), Value::Array(names))]),
                    true,
                );
            }
        }
        "sort" => {
            let Some(field) = text("field") else {
                return true;
            };
            let Some((_, schema, types)) = schema_and_types(controller, props) else {
                return true;
            };
            let sort = effective(controller, env, node, props, &schema, &types).sort;
            let add = payload.get("add") == Some(&Value::Bool(true));
            let next = next_sort(&sort, &field, add, MAX_SORT);
            change(
                controller,
                io,
                env,
                node,
                props,
                Map::from_iter([("sort".to_owned(), Value::Array(next))]),
                false,
            );
        }
        "page" => {
            if let Some(number) = positive(payload.get("number")) {
                change(
                    controller,
                    io,
                    env,
                    node,
                    props,
                    Map::from_iter([("page".to_owned(), Value::from(number))]),
                    true,
                );
            }
        }
        "pageSize" => {
            if let Some(size) = positive(payload.get("size")) {
                change(
                    controller,
                    io,
                    env,
                    node,
                    props,
                    Map::from_iter([("pageSize".to_owned(), Value::from(size))]),
                    false,
                );
            }
        }
        "search" => {
            controller.set_local(
                io,
                node,
                "search",
                Value::from(text("text").unwrap_or_default()),
            );
            change(controller, io, env, node, props, Map::new(), false);
        }
        "filterRemoveApplied" => {
            let Some((_, schema, types)) = schema_and_types(controller, props) else {
                return true;
            };
            let state = effective(controller, env, node, props, &schema, &types).state;
            let index = payload.get("key").and_then(Value::as_u64);
            if let (Some(filters), Some(index)) = (state["filters"].as_array(), index) {
                let mut left = filters.clone();
                let index = usize::try_from(index).unwrap_or(usize::MAX);
                if index < left.len() {
                    left.remove(index);
                    controller.block_cancel(io, node, "builder");
                    change(
                        controller,
                        io,
                        env,
                        node,
                        props,
                        Map::from_iter([("filter".to_owned(), Value::Array(left))]),
                        false,
                    );
                }
            }
        }
        "filterAdd" | "filterRemove" | "filterField" | "filterOp" | "filterValue"
        | "filterRelative" => {
            builder_event(controller, io, node, props, env, name, payload);
        }
        "move" | "undoMove" | "dismissUndo" | "dismissMoveError" | "moveOpen" | "moveChange"
        | "moveSearch" | "moveConfirm" | "moveCancel" => {
            move_event(controller, io, env, node, props, name, payload);
        }
        "calendarStep" | "calendarToday" => {
            let (year, month) = month_of(controller, env, node);
            let (year, month) = if name == "calendarToday" {
                let today = today(env);
                (today.year(), today.month())
            } else {
                let by = payload
                    .get("by")
                    .and_then(Value::as_i64)
                    .unwrap_or(0)
                    .clamp(-1200, 1200);
                let index = i64::from(year) * 12 + i64::from(month) - 1 + by;
                (
                    (index.div_euclid(12)) as i16,
                    (index.rem_euclid(12) + 1) as i8,
                )
            };
            controller.set_local(
                io,
                node,
                "calendar",
                object([
                    ("year", Value::from(year)),
                    ("month", Value::from(month)),
                    ("open", Value::Null),
                ]),
            );
            read(controller, io, env, node, props);
        }
        "calendarDay" => {
            let mut calendar = controller
                .local(node, "calendar")
                .cloned()
                .unwrap_or_else(|| {
                    let (year, month) = month_of(controller, env, node);
                    object([
                        ("year", Value::from(year)),
                        ("month", Value::from(month)),
                        ("open", Value::Null),
                    ])
                });
            let day = payload.get("day").cloned().unwrap_or(Value::Null);
            calendar["open"] = if calendar["open"] == day {
                Value::Null
            } else {
                day
            };
            controller.set_local(io, node, "calendar", calendar);
        }
        _ => return view_event(controller, io, env, node, props, name, payload),
    }
    true
}

// ---- the model ----

/// The model's move members (kn-dev spec p8/31): `undo`, `moveError`, `moving`, `moveLabel` and,
/// for a board over a lifecycle-bound field, `note`.
#[allow(clippy::too_many_arguments)]
fn move_members(
    controller: &Controller,
    node: &str,
    env: &Env<'_>,
    schema: &Value,
    types: &crate::fields::FieldTypes,
    eff: &Effective,
    collection: &str,
    model: &mut Value,
) {
    let drawn = eff.mode == "kanban" || eff.mode == "calendar";
    let surface = drawn.then(|| {
        let (fields, writable) = surface_of(env, collection, schema, eff);
        Surface {
            calendar: eff.mode == "calendar",
            collection: collection.to_owned(),
            schema: Value::Null,
            types: types.clone(),
            fields,
            writable,
        }
    });
    let movable = surface.as_ref().is_some_and(|surface| {
        surface.writable
            && drawn_records(controller, node, surface.calendar)
                .iter()
                .any(|record| record_move::updated_at(record).is_some())
    });
    let lifecycle = eff.mode == "kanban" && eff.mode_field.as_ref().is_some_and(record_move::bound);
    let fields = surface.as_ref().map(dialog_fields).unwrap_or_default();
    record_move::members(
        controller,
        env,
        node,
        &fields,
        types,
        "moveError",
        movable,
        lifecycle,
        model,
    );
}

/// A card's or a chip's `movable`, and `busy` while its move runs.
fn move_marks(
    controller: &Controller,
    node: &str,
    record: &Value,
    writable: bool,
    out: &mut Value,
) {
    out["movable"] = Value::Bool(writable && record_move::updated_at(record).is_some());
    if record_move::in_flight(controller, node) == str_of(record, "id") {
        out["busy"] = Value::Bool(true);
    }
}

fn option(value: &str, label: String) -> Value {
    object([("value", Value::from(value)), ("label", Value::from(label))])
}

/// The views-mode members of the model (`render-models/kn.record-list.v1`, `views`).
#[allow(clippy::too_many_lines)]
pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
    schema: &Value,
    mut model: Value,
) -> Value {
    let collection = collection_of(props).unwrap_or_default();
    let types = controller.known_field_types();
    let eff = effective(controller, env, node, props, schema, &types);
    let text = |key: &str| Value::from(message(env, key, &[]));
    let label = collection_label(schema);
    let permitted: Allowed = allowed(env, props, schema, collection);
    model["create"] = if permitted.create {
        let target = link(
            env,
            route_name(props, "new"),
            Map::from_iter([("collection".to_owned(), Value::from(collection))]),
        );
        if target.is_null() {
            Value::Null
        } else {
            object([("link", target), ("label", text("blocks.list.new"))])
        }
    } else {
        Value::Null
    };
    let views = controller
        .local(node, "views")
        .cloned()
        .unwrap_or(Value::Null);
    let failed = str_of(&views, "status") == Some("failed");
    let summary = |view: &Value| {
        object([
            ("id", view["id"].clone()),
            ("label", view["displayName"].clone()),
            ("isDefault", view["isDefault"].clone()),
        ])
    };
    let mut actions = Vec::new();
    if let Some(view) = &eff.view {
        if editable(env, view) {
            actions.push(option(
                "viewUpdate",
                message(env, "blocks.views.update", &[]),
            ));
            actions.push(option(
                "viewRename",
                message(env, "blocks.views.rename", &[]),
            ));
            actions.push(option(
                "viewDefault",
                message(
                    env,
                    if view["isDefault"] == Value::Bool(true) {
                        "blocks.views.unsetDefault"
                    } else {
                        "blocks.views.setDefault"
                    },
                    &[],
                ),
            ));
        }
        if removable(env, view) {
            let mut delete = option("viewDelete", message(env, "blocks.views.delete", &[]));
            delete["tone"] = Value::from("danger");
            actions.push(delete);
        }
    }
    let can_save = !views["collectionId"].is_null() && !failed && eff.views_ready;
    model["views"] = object([
        (
            "status",
            views
                .get("status")
                .cloned()
                .unwrap_or_else(|| Value::from("loading")),
        ),
        (
            "shared",
            Value::Array(views_list(&views, "shared").iter().map(summary).collect()),
        ),
        (
            "personal",
            Value::Array(views_list(&views, "personal").iter().map(summary).collect()),
        ),
        (
            "current",
            eff.view
                .as_ref()
                .map_or(Value::Null, |view| view["id"].clone()),
        ),
        ("actions", Value::Array(actions)),
        (
            "save",
            if can_save {
                text("blocks.views.saveAs")
            } else {
                Value::Null
            },
        ),
        (
            "publish",
            if can_save && object_permission(env, "list-views").create {
                text("blocks.views.publish")
            } else {
                Value::Null
            },
        ),
        (
            "error",
            if failed {
                text("blocks.views.loadFailed")
            } else {
                Value::Null
            },
        ),
        ("toolbarLabel", text("blocks.views.toolbar")),
    ]);
    // The options: group (the table), the mode's field (more than one candidate), the mode.
    let groupable: Vec<&Value> = eff
        .readable
        .iter()
        .filter(|field| is_sortable(Some(field)))
        .collect();
    if is_rows(&eff.mode) {
        let mut options = vec![option("", message(env, "blocks.list.noGroup", &[]))];
        options.extend(
            groupable
                .iter()
                .map(|field| option(name_of(field), field_label(field))),
        );
        model["group"] = object([
            ("label", text("blocks.list.groupBy")),
            ("value", Value::from(eff.group.clone().unwrap_or_default())),
            ("options", Value::Array(options)),
        ]);
    } else {
        let usable = candidates(&eff.readable, &eff.mode, &types);
        if usable.len() > 1 {
            model["modeField"] = object([
                (
                    "label",
                    Value::from(message(
                        env,
                        &format!("blocks.mode.{}.field", eff.mode),
                        &[],
                    )),
                ),
                (
                    "value",
                    eff.mode_field
                        .as_ref()
                        .map_or(Value::from(""), |field| Value::from(name_of(field))),
                ),
                (
                    "options",
                    Value::Array(
                        usable
                            .iter()
                            .map(|field| option(name_of(field), field_label(field)))
                            .collect(),
                    ),
                ),
            ]);
        }
    }
    let queued = controller.local(node, "queuedMode").and_then(Value::as_str);
    model["mode"] = object([
        ("value", Value::from(queued.unwrap_or(&eff.mode))),
        (
            "options",
            Value::Array(
                crate::query::LIST_MODES
                    .iter()
                    .filter(|mode| **mode != "split" || controller.split_allowed(node, props))
                    .map(|mode| option(mode, message(env, &format!("blocks.mode.{mode}"), &[])))
                    .collect(),
            ),
        ),
    ]);
    let shown_names: Vec<&str> = eff.shown.iter().map(name_of).collect();
    let chooser = object([
        (
            "shown",
            Value::Array(
                eff.shown
                    .iter()
                    .map(|field| option(name_of(field), field_label(field)))
                    .collect(),
            ),
        ),
        (
            "hidden",
            Value::Array(
                eff.readable
                    .iter()
                    .filter(|field| !shown_names.contains(&name_of(field)))
                    .map(|field| option(name_of(field), field_label(field)))
                    .collect(),
            ),
        ),
    ]);
    // Kn-dev spec p8/36 R24: a split row has no columns to choose.
    if eff.mode != "split" {
        model["columnChooser"] = chooser;
    }
    model["search"] = if eff.searchable {
        object([
            (
                "label",
                Value::from(message(
                    env,
                    "blocks.list.search",
                    &[("collection", Value::from(label.clone()))],
                )),
            ),
            ("placeholder", text("blocks.list.searchPlaceholder")),
            (
                "text",
                controller
                    .local(node, "search")
                    .cloned()
                    .unwrap_or_else(|| Value::from("")),
            ),
        ])
    } else {
        Value::Null
    };
    let builder = controller
        .local(node, "builder")
        .cloned()
        .unwrap_or(Value::Null);
    let filterable = filterable(schema, env);
    model["filterBuilder"] = object([
        ("label", text("blocks.filterBuilder.label")),
        (
            "fields",
            Value::Array(
                filterable
                    .iter()
                    .map(|field| {
                        let boolean = renderer_of(field, &types) == "checkbox";
                        let relative = match crate::relative::kind_of(field) {
                            FieldKind::Date => Some("date"),
                            FieldKind::DateTime => Some("datetime"),
                            FieldKind::UserLookup => Some("user"),
                            _ => None,
                        };
                        let mut entry = object([
                            ("value", Value::from(name_of(field))),
                            ("label", Value::from(field_label(field))),
                            (
                                "operators",
                                Value::Array(
                                    operators_of(field)
                                        .iter()
                                        .map(|op| {
                                            option(
                                                op,
                                                message(
                                                    env,
                                                    &format!("blocks.filterBuilder.op.{op}"),
                                                    &[],
                                                ),
                                            )
                                        })
                                        .collect(),
                                ),
                            ),
                            ("boolean", Value::Bool(boolean)),
                            (
                                "options",
                                Value::Array(
                                    field["picklist"]["values"]
                                        .as_array()
                                        .into_iter()
                                        .flatten()
                                        .filter(|option| option["active"] != Value::Bool(false))
                                        .map(|option| {
                                            object([
                                                ("value", option["value"].clone()),
                                                (
                                                    "label",
                                                    option
                                                        .get("label")
                                                        .cloned()
                                                        .unwrap_or_else(|| option["value"].clone()),
                                                ),
                                            ])
                                        })
                                        .collect(),
                                ),
                            ),
                        ]);
                        // Kn-dev spec p8/18 Q1: the relative value the field takes.
                        if let Some(relative) = relative {
                            entry["relative"] = Value::from(relative);
                        }
                        entry
                    })
                    .collect(),
            ),
        ),
        (
            "rows",
            builder
                .get("rows")
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new())),
        ),
    ]);
    model["chips"] = chips_model(env, &eff);
    if eff.fallback {
        let mode = eff.state["mode"].as_str().unwrap_or_default();
        model["notice"] = Value::from(message(env, &format!("blocks.mode.{mode}.fallback"), &[]));
    }
    move_members(
        controller, node, env, schema, &types, &eff, collection, &mut model,
    );
    if let Some(dialog) = controller
        .local(node, "dialog")
        .filter(|dialog| dialog.is_object())
    {
        let kind = str_of(dialog, "kind").unwrap_or("save");
        let (title, submit, default) = match kind {
            "publish" => (
                "blocks.views.publishTitle",
                "blocks.views.publishSubmit",
                Some("blocks.views.defaultShared"),
            ),
            "rename" => (
                "blocks.views.renameTitle",
                "blocks.views.renameSubmit",
                None,
            ),
            _ => (
                "blocks.views.saveTitle",
                "blocks.views.saveSubmit",
                Some("blocks.views.defaultMine"),
            ),
        };
        let trimmed = dialog["name"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .is_empty();
        let running = controller
            .local(node, "viewWrite")
            .is_some_and(Value::is_object);
        model["dialog"] = object([
            ("kind", Value::from(kind)),
            ("title", text(title)),
            ("nameLabel", text("blocks.views.name")),
            ("name", dialog["name"].clone()),
            (
                "default",
                default.map_or(Value::Null, |key| {
                    object([("label", text(key)), ("value", dialog["isDefault"].clone())])
                }),
            ),
            ("submit", text(submit)),
            ("cancel", text("blocks.views.cancel")),
            ("canSubmit", Value::Bool(!trimmed && !running)),
            ("busy", Value::Bool(running)),
            (
                "error",
                dialog["error"].as_str().map_or(Value::Null, |detail| {
                    object([
                        ("title", text("blocks.views.failed")),
                        ("detail", Value::from(detail)),
                    ])
                }),
            ),
        ]);
    }
    if let Some(confirm) = controller
        .local(node, "viewDelete")
        .filter(|confirm| confirm.is_object())
    {
        let view = str_of(confirm, "view")
            .and_then(|id| view_by_id(&views, id))
            .unwrap_or(Value::Null);
        model["viewDelete"] = object([
            (
                "title",
                Value::from(message(
                    env,
                    "blocks.views.deleteTitle",
                    &[("view", view["displayName"].clone())],
                )),
            ),
            ("description", text("blocks.views.deleteDescription")),
            ("confirmLabel", text("blocks.delete.confirm")),
            (
                "busy",
                Value::Bool(controller.block_busy(node, "viewWrite:delete")),
            ),
            (
                "error",
                confirm["error"].as_str().map_or(Value::Null, |detail| {
                    object([
                        ("title", text("blocks.error.title")),
                        ("detail", Value::from(detail)),
                    ])
                }),
            ),
        ]);
    }
    if let Some(deleting) = deleting_model(controller, env, node) {
        model["deleting"] = deleting;
    }
    model["body"] = body_model(
        controller, node, props, env, schema, &types, &eff, &permitted,
    );
    let table = model["body"]["kind"] == "table";
    crate::models::list_selection::extend_model(
        controller, env, node, props, schema, table, &mut model,
    );
    // No report on a view that cannot be read (kn-dev spec p11/07 R13).
    if let Some(model) = model.as_object_mut().filter(|_| eff.unavailable) {
        model.remove("report");
    }
    model
}

/// The applied conditions as chips (kn-dev spec ops/ui-ledger R25, p8/34 R5): field, operator and
/// value, each with its remove button. `key` is the condition's place.
fn chips_model(env: &Env<'_>, eff: &Effective) -> Value {
    let filters = eff.state["filters"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let chips = filters.iter().enumerate().map(|(index, condition)| {
        let name = condition["field"].as_str().unwrap_or_default();
        let field = eff.readable.iter().find(|field| name_of(field) == name);
        let label = field.map_or_else(|| name.to_owned(), field_label);
        let op = condition["op"].as_str().unwrap_or_default();
        let operator = message(env, &format!("blocks.filterBuilder.op.{op}"), &[]);
        let value = &condition["value"];
        let value = if crate::relative::is_tagged(value) {
            relative_words(env, value)
        } else {
            text_of(condition)
        };
        let text = format!("{label} {operator} {value}");
        let remove = message(
            env,
            "blocks.list.removeFilter",
            &[("filter", Value::from(text.clone()))],
        );
        object([
            ("key", Value::from(index)),
            ("label", Value::from(text)),
            ("removeLabel", Value::from(remove)),
        ])
    });
    Value::Array(chips.collect())
}

/// A relative value in words (`FilterBuilder.tsx`'s `relativeText`).
fn relative_words(env: &Env<'_>, value: &Value) -> String {
    use core_views::relative::Token;
    let Ok(token) = core_views::relative::parse(value) else {
        return value.to_string();
    };
    let base = match token {
        Token::User | Token::OrgNode => {
            return message(env, "blocks.filterBuilder.relative.me", &[]);
        }
        Token::Today(duration)
            if duration.years == 0 && duration.months == 0 && !duration.has_time() =>
        {
            let days = duration.signed(duration.weeks * 7 + duration.days);
            return match days {
                0 => message(env, "blocks.filterBuilder.relative.todayText", &[]),
                days if days > 0 => message(
                    env,
                    "blocks.filterBuilder.relative.after",
                    &[("days", Value::from(days))],
                ),
                days => message(
                    env,
                    "blocks.filterBuilder.relative.before",
                    &[("days", Value::from(-days))],
                ),
            };
        }
        Token::Today(_) => "blocks.filterBuilder.relative.todayText",
        Token::Now(_) => "blocks.filterBuilder.relative.nowText",
    };
    let duration = value
        .as_object()
        .and_then(|map| map.values().next())
        .and_then(Value::as_str)
        .unwrap_or_default();
    message(
        env,
        "blocks.filterBuilder.relative.duration",
        &[
            ("base", Value::from(message(env, base, &[]))),
            ("duration", Value::from(duration)),
        ],
    )
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn body_model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
    schema: &Value,
    types: &crate::fields::FieldTypes,
    eff: &Effective,
    permitted: &Allowed,
) -> Value {
    let text = |key: &str| Value::from(message(env, key, &[]));
    let kind = |name: &str| object([("kind", Value::from(name))]);
    if !eff.views_ready {
        let mut busy = kind("busy");
        busy["text"] = text("blocks.list.loading");
        return busy;
    }
    if eff.unavailable {
        let mut body = kind("unavailable");
        body["text"] = text(if matches!(eff.base, Base::Missing) {
            "blocks.views.missing"
        } else {
            "blocks.views.unavailable"
        });
        return body;
    }
    if !is_rows(&eff.mode) && eff.mode != "gallery" && eff.mode_field.is_none() {
        let mut body = kind("modeEmpty");
        body["text"] = Value::from(message(
            env,
            &format!("blocks.mode.{}.needs", eff.mode),
            &[],
        ));
        return body;
    }
    let collection = collection_of(props).unwrap_or_default();
    if eff.mode == "calendar" {
        return calendar_model(controller, node, props, env, schema, types, eff);
    }
    let status = controller
        .local(node, "listStatus")
        .and_then(Value::as_str)
        .unwrap_or("loading");
    if status == "error" {
        let mut body = kind("error");
        body["error"] = controller
            .local(node, "listError")
            .cloned()
            .unwrap_or(Value::Null);
        return body;
    }
    let Some(document) = controller
        .local(node, "list")
        .cloned()
        .filter(|_| status == "ready")
    else {
        let mut busy = kind("busy");
        busy["text"] = text("blocks.list.loading");
        return busy;
    };
    let records = document["data"].as_array().cloned().unwrap_or_default();
    if records.is_empty() {
        let filtered = controller
            .local(node, "search")
            .and_then(Value::as_str)
            .is_some_and(|text| !text.is_empty())
            || eff.state["filters"]
                .as_array()
                .is_some_and(|filters| !filters.is_empty());
        let mut body = kind("empty");
        body["text"] = text(if filtered {
            "blocks.list.emptyFiltered"
        } else {
            "blocks.list.empty"
        });
        return body;
    }
    let references = references(controller, node);
    let detail = route_name(props, "detail");
    let row_params = props.get("rowParams");
    let card_link = |record: &Value| link(env, detail, link_params(collection, record, row_params));
    let card = |record: &Value, fields: &[&Value]| {
        object([
            ("key", record["id"].clone()),
            ("title", Value::from(chip_title(record, Some(schema)))),
            ("link", card_link(record)),
            (
                "fields",
                Value::Array(
                    fields
                        .iter()
                        .map(|field| {
                            object([
                                ("label", Value::from(field_label(field))),
                                (
                                    "value",
                                    field_display(
                                        env,
                                        controller.area,
                                        field,
                                        record,
                                        types,
                                        &references,
                                        false,
                                        true,
                                        Some(schema),
                                    ),
                                ),
                            ])
                        })
                        .collect(),
                ),
            ),
        ])
    };
    let card_fields = |names: Option<&Value>, max: usize, skip: &[&str]| -> Vec<&Value> {
        let picked: Vec<&Value> = match names.and_then(Value::as_array) {
            None => eff.shown.iter().collect(),
            Some(names) => names
                .iter()
                .filter_map(Value::as_str)
                .flat_map(|name| {
                    eff.readable
                        .iter()
                        .filter(move |field| name_of(field) == name)
                })
                .collect(),
        };
        picked
            .into_iter()
            .filter(|field| !skip.contains(&name_of(field)))
            .take(max)
            .collect()
    };
    let display = str_of(schema, "displayField").unwrap_or_default();
    let mut body = match (eff.mode.as_str(), &eff.mode_field) {
        ("kanban", Some(lane_field)) => {
            let lane_name = name_of(lane_field);
            let (moved, movable_field) = surface_of(env, collection, schema, eff);
            let drawn: Vec<Value> = records
                .iter()
                .map(|record| record_move::overlaid(controller, node, &moved, record))
                .collect();
            let lane_of = |record: &Value| group_key(crate::fields::field_value(record, lane_name));
            let fields = card_fields(
                eff.state["modeConfig"]["kanban"].get("cardFields"),
                3,
                &[lane_name, display],
            );
            let options = lane_field["picklist"]["values"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let mut lanes: Vec<(Option<String>, String)> = options
                .iter()
                .filter(|option| option["active"] != Value::Bool(false))
                .filter_map(|option| {
                    let value = option["value"].as_str()?;
                    Some((
                        Some(value.to_owned()),
                        option["label"].as_str().unwrap_or(value).to_owned(),
                    ))
                })
                .collect();
            let lanes_total = controller
                .local(node, "lanes")
                .cloned()
                .unwrap_or(Value::Null);
            let mut empty = false;
            let mut extra: Vec<String> = Vec::new();
            for record in &drawn {
                match lane_of(record) {
                    None => empty = true,
                    Some(key)
                        if !lanes.iter().any(|(each, _)| each.as_deref() == Some(&key))
                            && !extra.contains(&key) =>
                    {
                        extra.push(key)
                    }
                    _ => {}
                }
            }
            let ok = str_of(&lanes_total, "status") == Some("ok");
            let groups = lanes_total["groups"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if ok
                && groups
                    .iter()
                    .any(|group| group_key(group["key"].get(lane_name)).is_none())
            {
                empty = true;
            }
            for key in extra {
                let label = options
                    .iter()
                    .find(|option| option["value"] == key.as_str())
                    .and_then(|option| option["label"].as_str())
                    .unwrap_or(&key)
                    .to_owned();
                lanes.push((Some(key), label));
            }
            if empty {
                lanes.push((None, message(env, "blocks.list.noValue", &[])));
            }
            let can_move = movable_field;
            object([
                ("kind", Value::from("kanban")),
                ("canMove", Value::Bool(can_move)),
                (
                    "lanes",
                    Value::Array(
                        lanes
                            .iter()
                            .map(|(key, label)| {
                                let count = if ok {
                                    Value::from(
                                        groups
                                            .iter()
                                            .find(|group| {
                                                group_key(group["key"].get(lane_name)) == *key
                                            })
                                            .and_then(|group| group["count"].as_u64())
                                            .unwrap_or(0),
                                    )
                                } else {
                                    Value::Null
                                };
                                object([
                                    ("key", key.clone().map_or(Value::Null, Value::from)),
                                    ("label", Value::from(label.as_str())),
                                    ("count", count),
                                    (
                                        "cards",
                                        Value::Array(
                                            drawn
                                                .iter()
                                                .zip(&records)
                                                .filter(|(shown, _)| lane_of(shown) == *key)
                                                .map(|(shown, record)| {
                                                    let mut out = card(shown, &fields);
                                                    move_marks(
                                                        controller, node, record, can_move,
                                                        &mut out,
                                                    );
                                                    out
                                                })
                                                .collect(),
                                        ),
                                    ),
                                ])
                            })
                            .collect(),
                    ),
                ),
            ])
        }
        ("gallery", image) => {
            let config = &eff.state["modeConfig"]["gallery"];
            let title_field = config["titleField"]
                .as_str()
                .and_then(|name| eff.readable.iter().find(|field| name_of(field) == name));
            let image_name = image.as_ref().map(name_of).unwrap_or_default();
            let title_name = title_field.map(name_of).unwrap_or(display);
            let fields = card_fields(config.get("cardFields"), 4, &[image_name, title_name]);
            let mut gallery = object([
                ("kind", Value::from("gallery")),
                ("label", text("blocks.gallery.label")),
                (
                    "cards",
                    Value::Array(
                        records
                            .iter()
                            .map(|record| {
                                let mut out = card(record, &fields);
                                let titled = title_field
                                    .and_then(|field| {
                                        crate::fields::field_value(record, name_of(field))
                                    })
                                    .filter(|value| !value.is_null() && **value != "");
                                if let Some(value) = titled {
                                    out["title"] = Value::from(crate::fields::as_text(Some(value)));
                                }
                                // Only an `https://` image (C7); anything else shows the title's initial.
                                let src = image
                                    .as_ref()
                                    .and_then(|field| {
                                        crate::fields::field_value(record, name_of(field))
                                    })
                                    .and_then(Value::as_str)
                                    .filter(|url| url.starts_with("https://"));
                                out["image"] = src.map_or(Value::Null, Value::from);
                                out
                            })
                            .collect(),
                    ),
                ),
            ]);
            crate::models::record_list::with_selection(controller, props, &mut gallery["cards"]);
            gallery
        }
        ("split", _) => split_body(
            controller,
            env,
            node,
            props,
            schema,
            types,
            eff,
            &references,
            &records,
            &|record, fields| card(record, fields),
            &|names, skip| card_fields(names, 3, skip).into_iter().cloned().collect(),
        ),
        _ => {
            let shown: Shown = eff
                .shown
                .iter()
                .map(|field| (name_of(field).to_owned(), field.clone(), None))
                .collect();
            let mut rows = row_models(
                controller,
                env,
                props,
                schema,
                types,
                &references,
                &shown,
                &records,
                &document,
                permitted,
            );
            crate::models::record_list::with_selection(controller, props, &mut rows);
            crate::models::list_selection::mark_rows(
                controller, env, node, props, schema, &records, &mut rows,
            );
            let mut table = object([
                ("kind", Value::from("table")),
                (
                    "columns",
                    Value::Array(
                        eff.shown
                            .iter()
                            .map(|field| {
                                let at = eff
                                    .sort
                                    .iter()
                                    .position(|level| level["field"] == name_of(field));
                                object([
                                    ("field", Value::from(name_of(field))),
                                    (
                                        "label",
                                        Value::from(crate::models::record_list::column_label(
                                            env,
                                            collection,
                                            name_of(field),
                                            field,
                                            None,
                                        )),
                                    ),
                                    ("sortable", Value::Bool(is_sortable(Some(field)))),
                                    (
                                        "sort",
                                        at.map_or(Value::Null, |at| {
                                            eff.sort[at]["direction"].clone()
                                        }),
                                    ),
                                    (
                                        "sortLevel",
                                        at.map_or(Value::Null, |at| Value::from(at + 1)),
                                    ),
                                ])
                            })
                            .collect(),
                    ),
                ),
                ("rows", rows.clone()),
            ]);
            if permitted.edit || permitted.delete {
                table["actionsLabel"] = text("blocks.list.actions");
            }
            if let Some(group) = &eff.group {
                table["groups"] = groups_model(
                    controller,
                    node,
                    env,
                    types,
                    &references,
                    eff,
                    group,
                    &records,
                    &rows,
                );
                if controller
                    .local(node, "groups")
                    .and_then(|groups| str_of(groups, "status"))
                    == Some("too-large")
                {
                    table["groupNotice"] = text("blocks.list.groupTooLarge");
                }
            }
            table
        }
    };
    body["fetching"] = Value::Bool(controller.local(node, "fetching") == Some(&Value::Bool(true)));
    if let Some(mut pagination) = pagination_model(&document) {
        let limit = eff.limit;
        pagination["sizes"] = Value::Array(
            page_sizes(env)
                .into_iter()
                .filter(|size| *size <= limit)
                .map(Value::from)
                .collect(),
        );
        pagination["size"] = eff
            .page_size
            .map(Value::from)
            .or_else(|| {
                document["meta"]["page"]
                    .get("size")
                    .cloned()
                    .filter(|size| !size.is_null())
            })
            .or_else(|| default_page_size(env).map(Value::from))
            .unwrap_or(Value::Null);
        body["pagination"] = pagination;
    }
    body
}

/// The named fields the caller may see, less the excluded ones.
type Pick<'a> = dyn Fn(Option<&Value>, &[&str]) -> Vec<Value> + 'a;

/// Kn-dev spec p8/36 R23, R24: the split list's rows. The display value with the stage field's
/// badge, then up to three more fields: `modeConfig.split.lineFields`, else the first visible
/// columns that are neither. The groups are the table's.
#[allow(clippy::too_many_arguments)]
fn split_body(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    schema: &Value,
    types: &crate::fields::FieldTypes,
    eff: &Effective,
    references: &crate::display::References,
    records: &[Value],
    card: &dyn Fn(&Value, &[&Value]) -> Value,
    pick: &Pick<'_>,
) -> Value {
    let display = str_of(schema, "displayField").unwrap_or_default();
    // A stage field the caller cannot read has no badge.
    let stage = crate::record_view::stage_field_of(schema).and_then(|stage| {
        eff.readable
            .iter()
            .find(|field| name_of(field) == name_of(stage))
    });
    let fields = pick(
        eff.state["modeConfig"]["split"].get("lineFields"),
        &[display, stage.map(name_of).unwrap_or_default()],
    );
    let fields: Vec<&Value> = fields.iter().collect();
    let mut rows = Value::Array(
        records
            .iter()
            .map(|record| {
                let mut row = card(record, &fields);
                let badge = stage.filter(|stage| {
                    crate::fields::field_value(record, name_of(stage))
                        .is_some_and(|value| !value.is_null())
                });
                if let Some(stage) = badge {
                    row["badge"] = field_display(
                        env,
                        controller.area,
                        stage,
                        record,
                        types,
                        references,
                        false,
                        true,
                        Some(schema),
                    );
                }
                row
            })
            .collect(),
    );
    crate::models::record_list::with_selection(controller, props, &mut rows);
    let mut body = object([
        ("kind", Value::from("split")),
        (
            "label",
            Value::from(message(env, "blocks.mode.split.label", &[])),
        ),
    ]);
    if let Some(group) = &eff.group {
        body["groups"] = groups_model(
            controller, node, env, types, references, eff, group, records, &rows,
        );
        if controller
            .local(node, "groups")
            .and_then(|groups| str_of(groups, "status"))
            == Some("too-large")
        {
            body["groupNotice"] = Value::from(message(env, "blocks.list.groupTooLarge", &[]));
        }
    }
    body["cards"] = rows;
    body
}

/// The table's group headers, in the page's order: a run of rows of one value is one group, with
/// its totals from `_aggregate` (`groupsOf`).
#[allow(clippy::too_many_arguments)]
fn groups_model(
    controller: &Controller,
    node: &str,
    env: &Env<'_>,
    types: &crate::fields::FieldTypes,
    references: &crate::display::References,
    eff: &Effective,
    group: &str,
    records: &[Value],
    rows: &Value,
) -> Value {
    let Some(field) = eff.readable.iter().find(|field| name_of(field) == group) else {
        return Value::Array(Vec::new());
    };
    let totals = controller
        .local(node, "groups")
        .cloned()
        .unwrap_or(Value::Null);
    let ok = str_of(&totals, "status") == Some("ok");
    let summed = sums_of(&eff.shown, types);
    let mut found: Vec<Value> = Vec::new();
    for (index, record) in records.iter().enumerate() {
        let key = group_key(crate::fields::field_value(record, group));
        if let Some(last) = found.last_mut()
            && last["key"] == key.clone().map_or(Value::Null, Value::from)
        {
            if let Some(keys) = last["rows"].as_array_mut() {
                keys.push(rows[index]["key"].clone());
            }
            continue;
        }
        let found_totals = ok
            .then(|| {
                totals["groups"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|candidate| group_key(candidate["key"].get(group)) == key)
            })
            .flatten();
        let target = crate::display::reference_of(references, field, record);
        let option = field["picklist"]["values"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|option| key.as_deref().is_some_and(|key| option["value"] == key));
        let label = match &key {
            None => message(env, "blocks.list.noValue", &[]),
            Some(key) => target
                .map(|target| target.label)
                .or_else(|| {
                    option
                        .and_then(|option| str_of(option, "label"))
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| key.clone()),
        };
        let sums: Value = found_totals.map_or(Value::Null, |totals| {
            Value::Array(
                summed
                    .iter()
                    .filter_map(|name| {
                        let sum = totals["sum"].get(name).filter(|sum| !sum.is_null())?;
                        let summed_field =
                            eff.readable.iter().find(|field| name_of(field) == name)?;
                        Some(object([
                            ("label", Value::from(field_label(summed_field))),
                            (
                                "value",
                                Value::from(crate::format::format_value(
                                    sum,
                                    Some(&serde_json::json!({"kind": "number"})),
                                    env.time_zone,
                                    env.locale,
                                )),
                            ),
                        ]))
                    })
                    .collect(),
            )
        });
        found.push(object([
            ("key", key.map_or(Value::Null, Value::from)),
            ("label", Value::from(label)),
            ("rows", Value::Array(vec![rows[index]["key"].clone()])),
            (
                "count",
                found_totals.map_or(Value::Null, |totals| totals["count"].clone()),
            ),
            ("sums", sums),
        ]));
    }
    Value::Array(found)
}

fn calendar_model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
    schema: &Value,
    types: &crate::fields::FieldTypes,
    eff: &Effective,
) -> Value {
    let Some(field) = &eff.mode_field else {
        return object([("kind", Value::from("calendar"))]);
    };
    let zoned = calendar_renderer(field, types) == "datetime";
    let (year, month) = month_of(controller, env, node);
    let days = month_grid(year, month, env.week_start);
    let status = controller
        .local(node, "calendarStatus")
        .and_then(Value::as_str)
        .unwrap_or("loading");
    let document = controller
        .local(node, "calendarList")
        .cloned()
        .unwrap_or(Value::Null);
    let records = document["data"].as_array().cloned().unwrap_or_default();
    let collection = collection_of(props).unwrap_or_default();
    let (moved, writable) = surface_of(env, collection, schema, eff);
    let shown_records: Vec<Value> = records
        .iter()
        .map(|record| record_move::overlaid(controller, node, &moved, record))
        .collect();
    let total = document["meta"]["page"]["total"]
        .as_u64()
        .unwrap_or(records.len() as u64);
    let mut by_day: BTreeMap<String, Vec<(&Value, &Value)>> = BTreeMap::new();
    for (record, read) in shown_records.iter().zip(&records) {
        if let Some(day) = day_of(
            crate::fields::field_value(record, name_of(field)),
            zoned,
            env,
        ) {
            by_day.entry(day).or_default().push((record, read));
        }
    }
    let detail = route_name(props, "detail");
    let open = controller
        .local(node, "calendar")
        .and_then(|calendar| calendar["open"].as_str())
        .map(str::to_owned);
    let today = today(env).to_string();
    let format = |date: &Date, style: &str| {
        env.locale.format(&object([
            ("kind", Value::from("date")),
            ("value", Value::from(date.to_string())),
            ("style", Value::from(style)),
        ]))
    };
    let first = Date::new(year, month, 1).ok();
    let weeks: Vec<Value> = days
        .chunks(7)
        .map(|week| {
            Value::Array(
                week.iter()
                    .map(|date| {
                        let key = date.to_string();
                        let entries = by_day.get(&key).cloned().unwrap_or_default();
                        let expanded = open.as_deref() == Some(key.as_str());
                        let shown = if expanded {
                            entries.len()
                        } else {
                            entries.len().min(MAX_CHIPS)
                        };
                        object([
                            ("day", Value::from(key.clone())),
                            ("number", Value::from(date.day())),
                            ("label", Value::from(format(date, "full"))),
                            ("inMonth", Value::Bool(date.month() == month)),
                            ("today", Value::Bool(key == today)),
                            (
                                "entries",
                                Value::Array(
                                    entries
                                        .iter()
                                        .take(shown)
                                        .map(|(record, read)| {
                                            let mut chip = object([
                                                ("key", record["id"].clone()),
                                                (
                                                    "title",
                                                    Value::from(chip_title(record, Some(schema))),
                                                ),
                                                (
                                                    "link",
                                                    link(
                                                        env,
                                                        detail,
                                                        link_params(
                                                            collection,
                                                            record,
                                                            props.get("rowParams"),
                                                        ),
                                                    ),
                                                ),
                                            ]);
                                            move_marks(controller, node, read, writable, &mut chip);
                                            chip
                                        })
                                        .collect(),
                                ),
                            ),
                            (
                                "more",
                                if entries.len() > MAX_CHIPS && !expanded {
                                    Value::from(message(
                                        env,
                                        "blocks.calendar.more",
                                        &[("count", Value::from(entries.len() - MAX_CHIPS))],
                                    ))
                                } else {
                                    Value::Null
                                },
                            ),
                        ])
                    })
                    .collect(),
            )
        })
        .collect();
    object([
        ("kind", Value::from("calendar")),
        ("status", Value::from(status)),
        (
            "error",
            if status == "error" {
                controller
                    .local(node, "calendarError")
                    .cloned()
                    .unwrap_or(Value::Null)
            } else {
                Value::Null
            },
        ),
        (
            "title",
            first.map_or(Value::Null, |first| {
                Value::from(format(&first, "monthYear"))
            }),
        ),
        (
            "weekdays",
            Value::Array(
                days.iter()
                    .take(7)
                    .map(|date| Value::from(format(date, "weekday")))
                    .collect(),
            ),
        ),
        ("weeks", Value::Array(weeks)),
        (
            "truncated",
            if status == "ready" && total > records.len() as u64 {
                Value::from(message(
                    env,
                    "blocks.calendar.truncated",
                    &[
                        ("shown", Value::from(records.len())),
                        ("total", Value::from(total)),
                    ],
                ))
            } else {
                Value::Null
            },
        ),
    ])
}

#[cfg(test)]
mod split_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_name_is_a_unique_slug() {
        let taken = vec!["open-orders".to_owned()];
        assert_eq!(view_name("Open orders", &taken), "open-orders-2");
        assert_eq!(view_name("Café", &[]), "cafe");
        assert_eq!(view_name("2024 plan", &[]), "view-2024-plan");
        assert_eq!(view_name("!!!", &[]), "view");
    }

    #[test]
    fn an_etag_is_updated_at_as_unpadded_base64url() {
        assert_eq!(
            etag_of("2026-01-01T00:00:00Z"),
            "\"MjAyNi0wMS0wMVQwMDowMDowMFo\""
        );
    }

    #[test]
    fn calendar_accepts_native_dates_without_a_field_types_catalog() {
        let business_date = serde_json::json!({"name": "businessDate", "type": "DATE"});
        let start_time = serde_json::json!({"name": "startsAt", "type": "DATETIME"});
        let fields = vec![
            business_date.clone(),
            start_time.clone(),
            serde_json::json!({"name": "label", "type": "STRING"}),
            serde_json::json!({"name": "calculated", "type": "DATE", "computed": true}),
        ];
        let types = crate::fields::FieldTypes::new();

        assert_eq!(
            candidates(&fields, "calendar", &types),
            vec![business_date, start_time.clone()]
        );
        assert_eq!(calendar_renderer(&start_time, &types), "datetime");
    }

    #[test]
    fn a_month_grid_is_whole_weeks_from_the_week_start() {
        // March 2026 starts on a Sunday; Monday weeks lead with six days of February.
        let days = month_grid(2026, 3, 1);
        assert_eq!(
            days.first().map(ToString::to_string).as_deref(),
            Some("2026-02-23")
        );
        assert_eq!(days.len() % 7, 0);
        assert_eq!(
            days.last().map(ToString::to_string).as_deref(),
            Some("2026-04-05")
        );
        let sunday = month_grid(2026, 3, 7);
        assert_eq!(
            sunday.first().map(ToString::to_string).as_deref(),
            Some("2026-03-01")
        );
    }

    #[test]
    fn choices_keep_the_newest_last() {
        let stored = serde_json::json!({"a": "kanban", "b": "bogus", "c": "table"});
        let next = with_choice(
            &stored,
            &serde_json::json!({"view": "a", "mode": "gallery"}),
        );
        assert_eq!(next, serde_json::json!({"c": "table", "a": "gallery"}));
    }

    // ---- moves (kn-dev spec p8/31) ----

    use crate::models::record_move::harness::{LIST, fixture, replay};

    fn closed() -> Value {
        serde_json::json!({"key": "r2", "to": {"lane": "closed"}})
    }

    #[test]
    fn move_writes_one_patch_with_if_match() {
        let mut board = replay(&fixture(LIST), None);
        let patches = board.patches("list", closed());
        assert_eq!(patches.len(), 1, "{patches:?}");
        assert_eq!(patches[0]["path"], "/api/items/r2");
        assert_eq!(
            patches[0]["headers"]["If-Match"],
            "\"MjAyNi0wMy0wMlQwOTowMDowMFo\""
        );
        assert_eq!(
            patches[0]["body"]["data"],
            serde_json::json!({"type": "items", "id": "r2", "attributes": {"state": "closed"}})
        );
        let busy: Vec<_> = board
            .cards()
            .into_iter()
            .filter(|card| card["busy"] == true)
            .collect();
        assert_eq!(busy.len(), 1);
        assert_eq!(busy[0]["key"], "r2");
    }

    #[test]
    fn unknown_key_or_lane_ignored() {
        let mut board = replay(&fixture(LIST), None);
        for payload in [
            serde_json::json!({"key": "r9", "to": {"lane": "closed"}}),
            serde_json::json!({"key": "r2", "to": {"lane": "nope"}}),
            serde_json::json!({"key": "r2", "to": {"lane": "open"}}),
            serde_json::json!({"key": "r2"}),
        ] {
            assert!(
                board.patches("list", payload.clone()).is_empty(),
                "{payload}"
            );
        }
    }

    #[test]
    fn not_movable_without_edit_or_updated_at() {
        let mut denied = fixture(LIST);
        denied["manifest"]["principal"]["permissions"]["objectPermissions"]["items"]["canEdit"] =
            Value::Bool(false);
        let mut unstamped = fixture(LIST);
        for step in unstamped["steps"].as_array_mut().into_iter().flatten() {
            let data = step.pointer_mut("/input/result/body/data");
            let rows = data.and_then(Value::as_array_mut);
            for row in rows.into_iter().flatten() {
                if row["type"] != "items" {
                    continue;
                }
                if let Some(attributes) = row["attributes"].as_object_mut() {
                    attributes.remove("updatedAt");
                }
            }
        }
        for file in [denied, unstamped] {
            let mut board = replay(&file, None);
            assert!(!board.cards().is_empty());
            assert!(board.cards().iter().all(|card| card["movable"] == false));
            assert!(board.model("list").get("moveLabel").is_none());
            assert!(board.patches("list", closed()).is_empty());
        }
    }

    #[test]
    fn bound_lane_field_is_not_movable() {
        let mut file = fixture(LIST);
        for step in file["steps"].as_array_mut().into_iter().flatten() {
            let fields = step.pointer_mut("/input/result/body/data/attributes/fields");
            for field in fields.and_then(Value::as_array_mut).into_iter().flatten() {
                if field["name"] == "state" {
                    field["lifecycle"] = Value::from("flow");
                }
            }
        }
        let mut board = replay(&file, None);
        assert!(board.cards().iter().all(|card| card["movable"] == false));
        assert_eq!(
            board.model("list")["note"],
            "This value changes only through a transition."
        );
        assert!(board.patches("list", closed()).is_empty());
    }

    /// R11: 09:00 in Berlin stays 09:00 over the change to summer time, and the end follows.
    #[test]
    fn datetime_keeps_wall_time_across_dst() {
        let mut month = replay(&fixture(LIST), Some("Beta to the 30th"));
        let patches = month.patches(
            "list",
            serde_json::json!({"key": "r2", "to": {"day": "2026-03-30"}}),
        );
        assert_eq!(
            patches[0]["body"]["data"]["attributes"],
            serde_json::json!({"startsAt": "2026-03-30T07:00:00Z", "endsAt": "2026-03-30T15:30:00Z"})
        );
    }
}
