//! `kn.record-list` without `views` (kn-dev spec p1/11 → Record list, p2/46 R25; the port of
//! `RecordList.tsx`'s `RecordListBody`): a collection's records with server-side search, the
//! route's filters, one sort level, pages, row links and the delete confirmation. Its fixed
//! filters go with every read; one that cannot be sent shows `misconfigured` and reads nothing. A
//! `{"$user": "id"}` value with nobody signed in shows the list empty and reads nothing. It holds
//! its collection on the socket (R40), so a change reads the page again.
//!
//! In a read-only session (kn-dev spec p8/17 R17, `read_only.rs`) a `views: true` list is this one
//! too, its writes are off, and a reference target whose read is refused shows its ids.
//!
//! Kept per node (`Controller::local`): `phase`, `search`, `filterState`, `filterInput`,
//! `filterText`, `sort`, `page`, `fixed`, `list`, `listStatus`, `listError`, `refs`, `refsAsked`
//! (read-only: each reference read's ids), `deleting`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::controller::{Catalog, Controller, Env, encode_component};
use crate::display::{Reference, References, field_display, message};
use crate::egress::{Request, route_listed};
use crate::fields::{
    collection_label, display_value, field_label, field_named, field_value, fields_of,
    is_queryable, is_sortable, list_columns, name_of, object_permission, operand_of,
    readable_fields, renderer_of,
};
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};
use crate::models::record_list_views;
use crate::query::{
    Criteria, QueryField, criteria_json, criteria_of, filter_pairs, fixed_criteria,
    is_filter_operator, route_filters, user_filters,
};
use crate::relative;
use crate::report_from_list::Listed;

/// The delay before a filter's typed text is applied (`TextFilter`'s 300 ms).
const FILTER_DELAY_MS: u64 = 300;
const LIST_STEP: &str = "list";
const DELETE_STEP: &str = "delete";
/// A `reference` filter's options: `options:<field>` (kn-dev spec p11/02 R33).
const OPTIONS_STEP: &str = "options:";
/// How many records of its collection a `reference` filter offers.
const MAX_OPTIONS: &str = "200";
/// The `meta` member of a reference row whose target's read was refused (`refs_answered`).
const REFUSED: &str = "refused";

pub(crate) fn collection_of(props: &Map<String, Value>) -> Option<&str> {
    props
        .get("collection")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
}

pub(crate) fn strings(value: Option<&Value>) -> Option<Vec<String>> {
    value.and_then(Value::as_array).map(|items| {
        items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    })
}

/// `columnLayout`'s fields, else `columns`.
pub(crate) fn column_names(props: &Map<String, Value>) -> Option<Vec<String>> {
    match props.get("columnLayout").and_then(Value::as_array) {
        Some(layout) => Some(
            layout
                .iter()
                .filter_map(|column| str_of(column, "field"))
                .map(str::to_owned)
                .collect(),
        ),
        None => strings(props.get("columns")),
    }
}

fn filters_of(props: &Map<String, Value>) -> &[Value] {
    props
        .get("filters")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

pub(crate) fn local_map(controller: &Controller, node: &str, name: &str) -> Map<String, Value> {
    controller
        .local(node, name)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

pub(crate) fn phase<'a>(controller: &'a Controller, node: &str) -> &'a str {
    controller
        .local(node, "phase")
        .and_then(Value::as_str)
        .unwrap_or("loading")
}

pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    controller.forget_failed_catalogs();
    let Some(collection) = collection_of(props).map(str::to_owned) else {
        controller.set_local(io, node, "phase", Value::from("misconfigured"));
        return;
    };
    controller.hold_collections(io, node, BTreeSet::from([collection.clone()]));
    controller.set_local(io, node, "page", Value::from(1));
    let sort = props
        .get("defaultSort")
        .and_then(Value::as_str)
        .map_or(Value::Null, |text| match text.strip_prefix('-') {
            Some(field) => object([("field", Value::from(field)), ("desc", Value::Bool(true))]),
            None => object([("field", Value::from(text)), ("desc", Value::Bool(false))]),
        });
    controller.set_local(io, node, "sort", sort);
    let mut state = Map::new();
    for filter in filters_of(props) {
        let field = str_of(filter, "field").unwrap_or_default().to_owned();
        let value = match str_of(filter, "control") {
            Some("toggle") => Value::Bool(false),
            Some("select" | "reference") => filter["options"][0]
                .get("value")
                .cloned()
                .unwrap_or_else(|| Value::from("")),
            _ => Value::from(""),
        };
        state.insert(field, value);
    }
    controller.set_local(io, node, "filterState", Value::Object(state));
    resume(controller, io, env, node, props);
}

/// The fixed filters with the route's and the user's values; `None` when one needs a user and
/// nobody is signed in.
pub(crate) fn fixed_filters(
    controller: &Controller,
    env: &Env<'_>,
    props: &Map<String, Value>,
) -> Option<Vec<Value>> {
    let filters = props
        .get("fixedFilters")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let params = Value::Object(controller.route_params().clone());
    let routed = route_filters(filters, Some(&params));
    user_filters(routed, relative::Who::of(env.manifest))
}

/// The fixed filters with the route's values and every relative token bound for the user, by
/// each field's kind in `schema` (kn-dev spec p8/18 R14, R15). Bound once per load, so its later
/// pages and totals reuse the load's instant (R16).
fn bound_fixed(
    controller: &Controller,
    env: &Env<'_>,
    props: &Map<String, Value>,
    schema: &Value,
) -> Result<Vec<Value>, relative::Bound> {
    let filters = props
        .get("fixedFilters")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let params = Value::Object(controller.route_params().clone());
    let routed = route_filters(filters, Some(&params));
    let collection = props
        .get("collection")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let kind = |name: &str| {
        relative::kind_named(collection, name, crate::fields::field_named(schema, name))
    };
    let who = relative::Who::of(env.manifest);
    relative::bind_filters(routed, kind, env.now, env.time_zone, who)
}

/// The related columns (`relationship.field` on a to-one reference): path → (relationship, target
/// collection, the target's field). `None` while a target's definition is read.
pub(crate) fn related_columns(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    schema: &Value,
    columns: Option<&[String]>,
) -> Option<BTreeMap<String, (String, String, Value)>> {
    let mut found = BTreeMap::new();
    let mut waiting = false;
    for path in columns.unwrap_or_default() {
        let parts: Vec<&str> = path.split('.').collect();
        let [relationship, field] = parts[..] else {
            continue;
        };
        if relationship.is_empty() || field.is_empty() {
            continue;
        }
        let target = readable_fields(schema, env)
            .into_iter()
            .find(|each| name_of(each) == relationship)
            .and_then(|each| each.get("reference"))
            .and_then(|reference| str_of(reference, "target"))
            .map(str::to_owned);
        let Some(target) = target else { continue };
        if !object_permission(env, &target).read {
            continue;
        }
        match controller.collection_schema(io, node, &target) {
            Catalog::Pending => waiting = true,
            Catalog::Error(_) => {}
            Catalog::Ready(target_schema) => {
                let column = readable_fields(&target_schema, env)
                    .into_iter()
                    .find(|each| name_of(each) == field && each.get("reference").is_none())
                    .cloned();
                if let Some(column) = column {
                    found.insert(path.clone(), (relationship.to_owned(), target, column));
                }
            }
        }
    }
    (!waiting).then_some(found)
}

/// Once the definition and the field types are read: the fixed filters checked, then the first
/// page. A block waiting on a catalog comes back here.
pub(crate) fn resume(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    // A move dialog's reference search that waited for its target's definition (p8/31 R9).
    crate::models::record_list_views::resume_moves(controller, io, env, node, props);
    if phase(controller, node) != "loading" {
        return;
    }
    let Some(collection) = collection_of(props).map(str::to_owned) else {
        return;
    };
    if fixed_filters(controller, env, props).is_none() {
        controller.set_local(io, node, "phase", Value::from("noUser"));
        return;
    }
    let schema = controller.collection_schema(io, node, &collection);
    let types = controller.field_types(io, node);
    let schema = match schema {
        Catalog::Pending => return,
        Catalog::Error(status) => {
            controller.set_local(
                io,
                node,
                "schemaError",
                status.map_or(Value::Null, Value::from),
            );
            controller.set_local(io, node, "phase", Value::from("error"));
            return;
        }
        Catalog::Ready(schema) => schema,
    };
    if types.is_none() {
        return;
    }
    let columns = column_names(props);
    if related_columns(controller, io, env, node, &schema, columns.as_deref()).is_none() {
        return;
    }
    let fields: Vec<QueryField> = fields_of(&schema)
        .iter()
        .filter_map(QueryField::from_json)
        .collect();
    let fixed = match bound_fixed(controller, env, props, &schema) {
        Ok(fixed) => fixed,
        Err(relative::Bound::Nothing) => {
            controller.set_local(io, node, "phase", Value::from("noUser"));
            return;
        }
        Err(_) => {
            controller.set_local(io, node, "phase", Value::from("misconfigured"));
            return;
        }
    };
    let Some(criteria) = fixed_criteria(&fixed, &fields) else {
        controller.set_local(io, node, "phase", Value::from("misconfigured"));
        return;
    };
    controller.set_local(io, node, "fixed", criteria_json(&criteria));
    controller.set_local(io, node, "phase", Value::from("ready"));
    crate::models::list_selection::start(controller, io, env, node, props);
    read_filter_options(controller, io, node, props, &schema);
    if views_on(env, props) {
        record_list_views::begin(controller, io, env, node, props);
    } else {
        read(controller, io, env, node, props);
    }
}

/// The records each `reference` filter offers (kn-dev spec p11/02 R33): the filter's field names
/// the collection, whose display field labels and sorts them.
fn read_filter_options(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    props: &Map<String, Value>,
    schema: &Value,
) {
    for filter in filters_of(props) {
        if str_of(filter, "control") != Some("reference") {
            continue;
        }
        let name = str_of(filter, "field").unwrap_or_default();
        let Some(target) = field_named(schema, name)
            .and_then(|field| field.get("reference"))
            .and_then(|reference| str_of(reference, "target"))
        else {
            continue;
        };
        let query = vec![
            ("page[number]".to_owned(), "1".to_owned()),
            ("page[size]".to_owned(), MAX_OPTIONS.to_owned()),
        ];
        let path = format!("/api/{}", encode_component(target));
        let _ = controller.collection_schema(io, node, target);
        let _ = controller.block_http(
            io,
            node,
            &format!("{OPTIONS_STEP}{name}"),
            Request::get(path, query, REQUEST_TIMEOUT_MS),
        );
    }
}

/// A filter's options: its own, then a `reference` filter's records by label. A refused or failed
/// read leaves the filter with its own options.
fn filter_options(controller: &Controller, node: &str, filter: &Value) -> Vec<Value> {
    let own = filter["options"].as_array().into_iter().flatten().cloned();
    if str_of(filter, "control") != Some("reference") {
        return own.collect();
    }
    let read = local_map(controller, node, "filterOptions");
    let rows = str_of(filter, "field").and_then(|name| read.get(name));
    let mut records: Vec<(String, Value)> = rows
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|row| {
            let label = display_value(
                row,
                str_of(row, "type").and_then(|kind| controller.schema_of(kind)),
            );
            let id = row.get("id").cloned().unwrap_or(Value::Null);
            let option = object([
                ("value", id.clone()),
                ("label", Value::from(label.clone())),
                ("filterValue", id),
            ]);
            (label.to_lowercase(), option)
        })
        .collect();
    records.sort_by(|a, b| a.0.cmp(&b.0));
    own.chain(records.into_iter().map(|(_, option)| option))
        .collect()
}

/// The `servedColumns` prop's columns (kn-dev spec p11/02 R33): attributes the server computes,
/// which are no fields of the collection, so none sorts or filters. Each is shown as the built-in
/// type its `type` names; a `choice` as its option's label.
fn served_columns(props: &Map<String, Value>) -> Vec<(String, Value, Option<String>)> {
    props
        .get("servedColumns")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|column| {
            let name = str_of(column, "attribute")?;
            let kind = match str_of(column, "type") {
                Some("datetime") => "DATETIME",
                Some("choice") => "PICKLIST",
                _ => "STRING",
            };
            let field = object([
                ("name", Value::from(name)),
                (
                    "displayName",
                    column.get("label").cloned().unwrap_or(Value::Null),
                ),
                ("type", Value::from(kind)),
                ("operators", Value::Array(Vec::new())),
                (
                    "picklist",
                    object([(
                        "values",
                        column.get("options").cloned().unwrap_or(Value::Null),
                    )]),
                ),
            ]);
            Some((name.to_owned(), field, None))
        })
        .collect()
}

/// `views: true`: saved views and list modes (spec p2/28), `record_list_views`; never in a
/// read-only session (kn-dev spec p8/17 R17, `read_only::list_views`).
pub(crate) fn views_on(env: &Env<'_>, props: &Map<String, Value>) -> bool {
    limit_of(props).is_none()
        && crate::read_only::list_views(env, props.get("views") == Some(&Value::Bool(true)))
}

/// Kn-dev spec p8/27 R3: the `limit` prop (1–20) of a home-page list: the first `limit` rows, no
/// toolbar, filters, pager or favorite toggle, a "View all" link, and a `403` or `404` draws
/// nothing. Anything else is no limit.
pub(crate) fn limit_of(props: &Map<String, Value>) -> Option<u64> {
    props
        .get("limit")
        .and_then(Value::as_u64)
        .filter(|limit| (1..=20).contains(limit))
}

/// Whether a limited list's failed read is one it hides: `403` or `404`.
fn quiet_status(status: &Value) -> bool {
    matches!(status.as_u64(), Some(403 | 404))
}

/// Whether the list draws its table now (a selection exists only there): always without views,
/// and in views mode when the effective mode is `table`.
pub(crate) fn table_mode(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) -> bool {
    !views_on(env, props) || record_list_views::is_table(controller, env, node, props)
}

/// The list's current read again: the page, and in views mode its totals or month.
pub(crate) fn reread(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    if views_on(env, props) {
        record_list_views::read(controller, io, env, node, props);
    } else {
        read(controller, io, env, node, props);
    }
}

/// Whether the list's effective mode draws one line of records: table or gallery (kn-dev spec
/// p8/30 R10).
pub(crate) fn is_line(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) -> bool {
    !views_on(env, props) || record_list_views::is_line(controller, env, node, props)
}

/// What a page turn puts back when its read fails: the page's number, or a views list's URL state.
pub(crate) fn page_mark(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) -> Value {
    if views_on(env, props) {
        Value::Object(local_map(controller, node, "url"))
    } else {
        controller
            .local(node, "page")
            .cloned()
            .unwrap_or(Value::from(1))
    }
}

/// Puts back what [`page_mark`] read, without a read: the list keeps showing its error.
pub(crate) fn page_restore(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    mark: &Value,
) {
    if views_on(env, props) {
        let url = mark.as_object().cloned().unwrap_or_default();
        record_list_views::restore_url(controller, io, node, url);
    } else {
        controller.set_local(io, node, "page", mark.clone());
    }
}

/// The search of the list: the display field by `icontains` when it is text, `id` by `eq`
/// without a display field, else none.
pub(crate) fn search_of(
    schema: &Value,
    types: &crate::fields::FieldTypes,
) -> Option<(String, &'static str)> {
    match str_of(schema, "displayField") {
        None => Some(("id".to_owned(), "eq")),
        Some(name) => {
            let field = field_named(schema, name)?;
            (is_queryable(Some(field), Some("icontains"))
                && matches!(renderer_of(field, types), "text" | "textarea"))
            .then(|| (name.to_owned(), "icontains"))
        }
    }
}

/// A JSON array of strings, as `string-array` operands are typed.
pub(crate) fn string_array(text: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(text).ok()?;
    value
        .as_array()?
        .iter()
        .all(Value::is_string)
        .then_some(value)
}

pub(crate) fn merge(criteria: &mut Criteria, field: &str, operator: &str, value: Value) {
    match criteria.iter_mut().find(|(name, _)| name == field) {
        Some((_, operations)) => match operations.iter_mut().find(|(name, _)| name == operator) {
            Some((_, current)) => *current = value,
            None => operations.push((operator.to_owned(), value)),
        },
        None => criteria.push((field.to_owned(), vec![(operator.to_owned(), value)])),
    }
}

/// The criteria of the filters' current values (`filterCriteria`).
fn filter_criteria(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    schema: &Value,
) -> Criteria {
    let state = local_map(controller, node, "filterState");
    let text = local_map(controller, node, "filterText");
    let mut found: Criteria = Vec::new();
    for filter in filters_of(props) {
        let (Some(name), Some(operator)) = (str_of(filter, "field"), str_of(filter, "op")) else {
            continue;
        };
        let field = field_named(schema, name);
        if !is_filter_operator(operator) || !is_queryable(field, Some(operator)) {
            continue;
        }
        let value = match str_of(filter, "control") {
            Some("text") => text
                .get(name)
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .map(Value::from),
            Some("select" | "reference") => filter_options(controller, node, filter)
                .iter()
                .find(|option| option.get("value") == state.get(name))
                .and_then(|option| option.get("filterValue"))
                .cloned(),
            Some("toggle") => (state.get(name) != Some(&Value::Bool(true)))
                .then(|| filter.get("whenOff").cloned())
                .flatten(),
            _ => None,
        };
        let Some(value) = value else { continue };
        let shown = match &value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        if operand_of(field, operator) == Some("string-array") {
            if let Some(parsed) = string_array(&shown) {
                merge(&mut found, name, operator, parsed);
            }
            continue;
        }
        if operator == "in" {
            let mut items: Vec<Value> = found
                .iter()
                .find(|(each, _)| each == name)
                .and_then(|(_, operations)| operations.iter().find(|(op, _)| op == "in"))
                .and_then(|(_, value)| value.as_array().cloned())
                .unwrap_or_default();
            items.extend(
                shown
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(Value::from),
            );
            merge(&mut found, name, operator, Value::Array(items));
        } else {
            merge(&mut found, name, operator, value);
        }
    }
    found
}

/// The page's read: search, the filters, then the fixed filters (which win), one sort, the page.
fn read(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    let Some(collection) = collection_of(props).map(str::to_owned) else {
        return;
    };
    let Some(schema) = controller.schema_of(&collection).cloned() else {
        return;
    };
    let types = controller.known_field_types();
    let mut criteria: Criteria = Vec::new();
    let search = controller
        .local(node, "search")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if let (Some((field, operator)), false) = (search_of(&schema, &types), search.is_empty()) {
        merge(&mut criteria, &field, operator, Value::from(search));
    }
    let fixed = criteria_of(controller.local(node, "fixed"));
    for (field, operations) in filter_criteria(controller, node, props, &schema)
        .into_iter()
        .chain(fixed)
    {
        for (operator, value) in operations {
            merge(&mut criteria, &field, &operator, value);
        }
    }
    let Some(mut query) = filter_pairs(&criteria) else {
        controller.set_local(io, node, "phase", Value::from("misconfigured"));
        return;
    };
    let filters = query.clone();
    let columns = column_names(props);
    let related =
        related_columns(controller, io, env, node, &schema, columns.as_deref()).unwrap_or_default();
    if let Some(sort) = controller
        .local(node, "sort")
        .filter(|sort| sort.is_object())
    {
        let name = str_of(sort, "field").unwrap_or_default();
        let field = related
            .get(name)
            .map(|(_, _, field)| field)
            .or_else(|| field_named(&schema, name));
        if is_sortable(field) {
            let desc = sort["desc"] == Value::Bool(true);
            query.push((
                "sort".to_owned(),
                if desc {
                    format!("-{name}")
                } else {
                    name.to_owned()
                },
            ));
        }
    }
    let sort_text = query
        .iter()
        .find(|(name, _)| name == "sort")
        .map(|(_, value)| value.clone());
    crate::models::list_selection::on_read(
        controller,
        io,
        node,
        &crate::models::list_selection::ListQuery {
            signature: serde_json::json!([
                controller.local(node, "search"),
                controller.local(node, "filterState"),
                controller.local(node, "fixed")
            ])
            .to_string(),
            filters,
            sort: sort_text,
            columns: list_columns(&schema, env, columns.as_deref())
                .iter()
                .map(|field| name_of(field).to_owned())
                .collect(),
        },
    );
    let page = controller
        .local(node, "page")
        .and_then(Value::as_u64)
        .unwrap_or(1);
    query.push(("page[number]".to_owned(), page.to_string()));
    if let Some(limit) = limit_of(props) {
        query.push(("page[size]".to_owned(), limit.to_string()));
    }
    let include: BTreeSet<&str> = related
        .values()
        .map(|(relationship, _, _)| relationship.as_str())
        .collect();
    if !include.is_empty() {
        query.push((
            "include".to_owned(),
            include.into_iter().collect::<Vec<_>>().join(","),
        ));
    }
    if controller.local(node, "list").is_none() {
        controller.set_local(io, node, "listStatus", Value::from("loading"));
    }
    controller.set_local(io, node, "fetching", Value::Bool(true));
    let path = format!("/api/{}", encode_component(&collection));
    if !controller.block_http(
        io,
        node,
        LIST_STEP,
        Request::get(path, query, REQUEST_TIMEOUT_MS),
    ) {
        controller.set_local(io, node, "fetching", Value::Bool(false));
        controller.set_local(io, node, "listStatus", Value::from("error"));
    }
}

/// What the plain list shows, for a report on it (kn-dev spec p11/07 R12).
pub(crate) fn listed(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    schema: &Value,
) -> Option<Listed> {
    let names = column_names(props);
    let related = related_columns(controller, io, env, node, schema, names.as_deref())?;
    let direct = list_columns(schema, env, names.as_deref());
    let path = |field: &&Value| (name_of(field).to_owned(), (*field).clone());
    let mut columns: Vec<(String, Value)> = match &names {
        Some(names) => names
            .iter()
            .filter_map(|name| match related.get(name) {
                Some((_, _, field)) => Some((name.clone(), field.clone())),
                None => direct.iter().find(|field| name_of(field) == name).map(path),
            })
            .collect(),
        None => direct.iter().map(path).collect(),
    };
    columns.extend(
        served_columns(props)
            .into_iter()
            .map(|(name, field, _)| (name, field)),
    );
    let mut conditions = fixed_conditions(controller, props)?;
    for (field, operations) in filter_criteria(controller, node, props, schema) {
        for (op, value) in operations {
            add_condition(&mut conditions, &field, &op, value);
        }
    }
    let sort = controller.local(node, "sort").cloned();
    Some(Listed {
        month: false,
        conditions,
        columns,
        group: None,
        sort: sort
            .into_iter()
            .filter(Value::is_object)
            .map(|sort| {
                (
                    str_of(&sort, "field").unwrap_or_default().to_owned(),
                    sort["desc"] == Value::Bool(true),
                )
            })
            .collect(),
        search: searched(controller, node),
        picked: false,
    })
}

/// The text searched for now.
pub(crate) fn searched(controller: &Controller, node: &str) -> String {
    controller
        .local(node, "search")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The fixed filters as conditions, with the route's values in and the relative ones as written.
pub(crate) fn fixed_conditions(
    controller: &Controller,
    props: &Map<String, Value>,
) -> Option<Vec<Value>> {
    let filters = props
        .get("fixedFilters")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let params = Value::Object(controller.route_params().clone());
    let filters = route_filters(filters, Some(&params));
    filters
        .iter()
        .all(|filter| filter.get("value").is_some())
        .then_some(filters)
}

/// Adds a condition unless one on the same field and operator stands: a fixed filter wins.
pub(crate) fn add_condition(conditions: &mut Vec<Value>, field: &str, op: &str, value: Value) {
    if !conditions
        .iter()
        .any(|each| each["field"] == field && each["op"] == op)
    {
        conditions.push(object([
            ("field", Value::from(field)),
            ("op", Value::from(op)),
            ("value", value),
        ]));
    }
}

/// An error answer's parts the renderer shows: its status, code, detail and request id.
pub(crate) fn error_of(reply: &Reply) -> Value {
    match reply {
        Reply::Answer { status, body, .. } => {
            let first = body
                .as_ref()
                .and_then(|body| body.get("errors"))
                .and_then(|errors| errors.get(0))
                .cloned()
                .unwrap_or(Value::Null);
            object([
                ("status", Value::from(*status)),
                ("code", first.get("code").cloned().unwrap_or(Value::Null)),
                (
                    "detail",
                    first.get("detail").cloned().unwrap_or(Value::Null),
                ),
                (
                    "requestId",
                    first
                        .get("meta")
                        .and_then(|meta| meta.get("requestId"))
                        .cloned()
                        .unwrap_or(Value::Null),
                ),
            ])
        }
        Reply::Failed(failure) => object([(
            "kind",
            Value::from(match failure {
                crate::io::Failure::Timeout => "timeout",
                _ => "network",
            }),
        )]),
    }
}

/// Whether an error is `busy` (`classifyError`): a timeout, the network, or a `503`.
pub(crate) fn busy(error: &Value) -> bool {
    error.get("kind").is_some() || error["status"] == 503
}

pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    let props = controller.block_props(node).cloned().unwrap_or_default();
    if crate::models::list_selection::owns_step(step) {
        crate::models::list_selection::answered(controller, io, env, node, &props, step, reply);
        return;
    }
    if views_on(env, &props)
        && record_list_views::answered(controller, io, env, node, &props, step, reply)
    {
        return;
    }
    match step {
        LIST_STEP => {
            controller.set_local(io, node, "fetching", Value::Bool(false));
            let Some(document) = reply
                .ok_body()
                .filter(|body| body["data"].is_array())
                .cloned()
            else {
                controller.set_local(io, node, "listError", error_of(reply));
                controller.set_local(io, node, "listStatus", Value::from("error"));
                return;
            };
            let pages = document["meta"]["page"]["totalPages"].as_u64().unwrap_or(0);
            let page = controller
                .local(node, "page")
                .and_then(Value::as_u64)
                .unwrap_or(1);
            controller.set_local(io, node, "list", document);
            controller.set_local(io, node, "listStatus", Value::from("ready"));
            // A page past the end (after a delete) moves back to the last page.
            if pages > 0 && page > pages {
                controller.set_local(io, node, "page", Value::from(pages));
                read(controller, io, env, node, &props);
                return;
            }
            read_references(controller, io, env, node, &props);
        }
        DELETE_STEP => delete_answered(controller, io, env, node, &props, reply),
        _ if step.starts_with(OPTIONS_STEP) => {
            if let Some(rows) = reply.ok_body().and_then(|body| body["data"].as_array()) {
                let mut read = local_map(controller, node, "filterOptions");
                read.insert(
                    step[OPTIONS_STEP.len()..].to_owned(),
                    Value::Array(rows.clone()),
                );
                controller.set_local(io, node, "filterOptions", Value::Object(read));
            }
        }
        _ => refs_answered(controller, io, node, step, reply),
    }
}

/// A `refs:<target>:<batch>` read's rows, kept by target and id. In a read-only session a refused
/// read keeps each asked id as refused (kn-dev spec p8/17 R17), which shows as the id.
pub(crate) fn refs_answered(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    let Some(target) = step
        .strip_prefix("refs:")
        .and_then(|rest| rest.rsplit_once(':'))
    else {
        return;
    };
    let refused = crate::read_only::reference_refused(controller.read_only(), reply);
    let mut asked = local_map(controller, node, "refsAsked");
    let ids = asked.remove(step);
    if ids.is_some() {
        controller.set_local(io, node, "refsAsked", Value::Object(asked));
    }
    let refused_rows: Vec<Value>;
    let rows = if refused {
        refused_rows = ids
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|id| {
                object([
                    ("id", id.clone()),
                    ("meta", object([(REFUSED, Value::Bool(true))])),
                ])
            })
            .collect();
        &refused_rows
    } else {
        let Some(rows) = reply.ok_body().and_then(|body| body["data"].as_array()) else {
            return;
        };
        rows
    };
    let mut refs = local_map(controller, node, "refs");
    let entry = refs
        .entry(target.0.to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(entry) = entry.as_object_mut() {
        for row in rows {
            if let Some(id) = str_of(row, "id") {
                entry.insert(id.to_owned(), row.clone());
            }
        }
    }
    controller.set_local(io, node, "refs", Value::Object(refs));
}

/// The reference columns' targets not labelled by the server, read in batches by target
/// collection (`useReferenceLabels`): `filter[id][in]`, one page of the batch's size.
fn read_references(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    let Some(collection) = collection_of(props) else {
        return;
    };
    let Some(schema) = controller.schema_of(collection).cloned() else {
        return;
    };
    let document = controller
        .local(node, "list")
        .cloned()
        .unwrap_or(Value::Null);
    let columns = column_names(props);
    let fields: Vec<Value> = list_columns(&schema, env, columns.as_deref())
        .into_iter()
        .cloned()
        .collect();
    read_reference_targets(controller, io, node, &fields, &document);
}

/// The reads of `fields`' reference targets on `document`'s rows that no label covers yet.
pub(crate) fn read_reference_targets(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    fields: &[Value],
    document: &Value,
) {
    let records = document["data"].as_array().map_or(&[][..], Vec::as_slice);
    let included = document["included"].as_array();
    let known = local_map(controller, node, "refs");
    let mut targets: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for field in fields {
        if field.get("reference").is_none() {
            continue;
        }
        for record in records {
            let Some((target, id)) = crate::display::linkage_of(field, record) else {
                continue;
            };
            let in_included = included.is_some_and(|rows| {
                rows.iter().any(|row| {
                    str_of(row, "type") == Some(&target) && str_of(row, "id") == Some(&id)
                })
            });
            if crate::display::projected_label(field, record).is_some()
                || in_included
                || known.get(&target).and_then(|ids| ids.get(&id)).is_some()
            {
                continue;
            }
            targets.entry(target).or_default().insert(id);
        }
    }
    // The definitions the labels need, in one read when there are several.
    let kinds: Vec<&str> = included
        .into_iter()
        .flatten()
        .filter(|row| row["meta"]["displayLabel"].is_null())
        .filter_map(|row| str_of(row, "type"))
        .chain(targets.keys().map(String::as_str))
        .collect();
    controller.collection_schemas(io, kinds);
    // The included rows a label needs the definition of.
    for row in included.into_iter().flatten() {
        if row["meta"]["displayLabel"].is_null()
            && let Some(kind) = str_of(row, "type")
        {
            let _ = controller.collection_schema(io, node, kind);
        }
    }
    let size = records.len().max(1);
    for (target, ids) in targets {
        let _ = controller.collection_schema(io, node, &target);
        let ids: Vec<String> = ids.into_iter().collect();
        for (index, batch) in ids.chunks(size).enumerate() {
            let query = vec![
                ("filter[id][in]".to_owned(), batch.join(",")),
                ("page[number]".to_owned(), "1".to_owned()),
                ("page[size]".to_owned(), batch.len().to_string()),
            ];
            let path = format!("/api/{}", encode_component(&target));
            let step = format!("refs:{target}:{index}");
            if controller.read_only() {
                // The ids a refusal shows (kn-dev spec p8/17 R17).
                let mut asked = local_map(controller, node, "refsAsked");
                asked.insert(
                    step.clone(),
                    Value::Array(batch.iter().cloned().map(Value::from).collect()),
                );
                controller.set_local(io, node, "refsAsked", Value::Object(asked));
            }
            let _ = controller.block_http(
                io,
                node,
                &step,
                Request::get(path, query, REQUEST_TIMEOUT_MS),
            );
        }
    }
}

/// The labels of the references the page shows: the server's, the included rows', the reads'.
pub(crate) fn references(controller: &Controller, node: &str) -> References {
    let document = controller
        .local(node, "list")
        .cloned()
        .unwrap_or(Value::Null);
    references_in(controller, node, &document)
}

/// The labels of `document`'s references: its included rows', then the node's `refs` reads'.
pub(crate) fn references_in(controller: &Controller, node: &str, document: &Value) -> References {
    let mut labels: References = BTreeMap::new();
    for row in document["included"].as_array().into_iter().flatten() {
        let (Some(kind), Some(id)) = (str_of(row, "type"), str_of(row, "id")) else {
            continue;
        };
        let schema = controller.schema_of(kind);
        let label = match row["meta"]["displayLabel"].as_str() {
            Some(label) => label.to_owned(),
            None => display_value(row, schema),
        };
        labels.entry(kind.to_owned()).or_default().insert(
            id.to_owned(),
            Reference {
                label,
                collection: kind.to_owned(),
                id: id.to_owned(),
                label_only: false,
                icon: crate::display::collection_icon(schema),
                refused: false,
            },
        );
    }
    for (target, rows) in local_map(controller, node, "refs") {
        let schema = controller.schema_of(&target);
        for (id, row) in rows.as_object().into_iter().flatten() {
            let refused = row["meta"][REFUSED] == Value::Bool(true);
            labels.entry(target.clone()).or_default().insert(
                id.clone(),
                Reference {
                    label: if refused {
                        id.clone()
                    } else {
                        display_value(row, schema)
                    },
                    collection: target.clone(),
                    id: id.clone(),
                    label_only: refused,
                    icon: crate::display::collection_icon(schema),
                    refused,
                },
            );
        }
    }
    labels
}

/// A row's link parameters (`rowLinkParams`): `collection` and `id`, then each `rowParams` entry
/// from a field of the row; an unset field fills `''`.
pub(crate) fn link_params(
    collection: &str,
    record: &Value,
    row_params: Option<&Value>,
) -> Map<String, Value> {
    let id = str_of(record, "id").unwrap_or_default();
    let mut params = Map::from_iter([
        ("collection".to_owned(), Value::from(collection)),
        ("id".to_owned(), Value::from(id)),
    ]);
    for (param, field) in row_params.and_then(Value::as_object).into_iter().flatten() {
        let Some(field) = field.as_str() else {
            continue;
        };
        let own = field_value(record, field)
            .or_else(|| record["relationships"][field]["data"].get("id"))
            .filter(|value| !value.is_null());
        let value = match own {
            None if field == "id" => Value::from(id),
            None => Value::from(""),
            Some(Value::String(text)) => Value::from(text.clone()),
            Some(other) => Value::from(other.to_string()),
        };
        params.insert(param.clone(), value);
    }
    params
}

/// A column's heading: the `columnLayout` label, else the app's message
/// `tenant.record-list.<collection>.<column>`, else the field's label.
pub(crate) fn column_label(
    env: &Env<'_>,
    collection: &str,
    column: &str,
    field: &Value,
    heading: Option<&str>,
) -> String {
    heading
        .map(str::to_owned)
        .or_else(|| {
            env.message(
                &format!("tenant.record-list.{collection}.{column}"),
                &Map::new(),
            )
        })
        .unwrap_or_else(|| field_label(field))
}

/// The list's own page for the header's favorite toggle: `routes.list` with the collection.
pub(crate) fn favorite_of(env: &Env<'_>, props: &Map<String, Value>, collection: &str) -> Value {
    link(
        env,
        route_name(props, "list"),
        Map::from_iter([("collection".to_owned(), Value::from(collection))]),
    )
}

/// The New link's parameters: the collection, and each route-bound `eq` fixed filter's value
/// under its field's name, so a list scoped to a record (a node's people) opens a form that
/// starts there (kn-dev spec p9/13 R13, R15). A route path takes only the names it declares.
fn new_params(
    route: &Map<String, Value>,
    props: &Map<String, Value>,
    collection: &str,
) -> Map<String, Value> {
    let mut params = Map::from_iter([("collection".to_owned(), Value::from(collection))]);
    let filters = props
        .get("fixedFilters")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let routed = crate::query::route_filters(filters, Some(&Value::Object(route.clone())));
    for (filter, filled) in filters.iter().zip(routed) {
        let bound = filter
            .get("value")
            .is_some_and(|value| value.get("$route").is_some());
        let (Some(field), Some(op), Some(value)) = (
            str_of(&filled, "field"),
            str_of(&filled, "op"),
            filled.get("value").and_then(Value::as_str),
        ) else {
            continue;
        };
        if bound && op == "eq" && field != "collection" && !field.contains('.') {
            params.insert(field.to_owned(), Value::from(value));
        }
    }
    params
}

pub(crate) fn route_name<'a>(props: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    props
        .get("routes")
        .and_then(|routes| routes.get(name))
        .and_then(Value::as_str)
}

pub(crate) fn link(env: &Env<'_>, route: Option<&str>, params: Map<String, Value>) -> Value {
    match route.filter(|route| route_listed(env.manifest, route)) {
        Some(route) => object([
            ("route", Value::from(route)),
            ("params", Value::Object(params)),
        ]),
        None => Value::Null,
    }
}

/// `link` with the destination page's query (`kn.record-list.v1` `$defs/link` `query`).
pub(crate) fn link_with_query(
    env: &Env<'_>,
    route: Option<&str>,
    params: Map<String, Value>,
    query: Map<String, Value>,
) -> Value {
    let mut target = link(env, route, params);
    if target.is_object() && !query.is_empty() {
        target["query"] = Value::Object(query);
    }
    target
}

pub(crate) struct Allowed {
    pub(crate) create: bool,
    pub(crate) edit: bool,
    pub(crate) delete: bool,
}

pub(crate) fn allowed(
    env: &Env<'_>,
    props: &Map<String, Value>,
    schema: &Value,
    collection: &str,
) -> Allowed {
    let permission = object_permission(env, collection);
    let writable = schema.get("readOnly") != Some(&Value::Bool(true));
    let actions = strings(props.get("rowActions")).unwrap_or_default();
    Allowed {
        create: writable && permission.create && route_name(props, "new").is_some(),
        edit: writable
            && permission.edit
            && actions.iter().any(|action| action == "edit")
            && route_name(props, "edit").is_some(),
        delete: writable && permission.delete && actions.iter().any(|action| action == "delete"),
    }
}

pub(crate) fn records_of(controller: &Controller, node: &str) -> Vec<Value> {
    controller
        .local(node, "list")
        .and_then(|list| list["data"].as_array())
        .cloned()
        .unwrap_or_default()
}

/// The model (`render-models/kn.record-list.v1`).
pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let collection = collection_of(props).unwrap_or_default();
    let schema = controller.schema_of(collection);
    let label = schema.map(collection_label).unwrap_or_default();
    let title = props
        .get("title")
        .and_then(Value::as_str)
        .map_or_else(|| label.clone(), str::to_owned);
    let status = phase(controller, node);
    let mut model = object([
        ("status", Value::from(status)),
        ("title", Value::from(title.clone())),
    ]);
    let text = |key: &str| Value::from(message(env, key, &[]));
    match status {
        "loading" => {
            model["loadingText"] = text("blocks.list.loading");
            return model;
        }
        "noUser" => {
            model["emptyText"] = text("blocks.list.empty");
            return model;
        }
        "misconfigured" => {
            model["errorText"] = text("blocks.list.misconfigured");
            return model;
        }
        "error" => {
            let schema_status = controller
                .local(node, "schemaError")
                .cloned()
                .unwrap_or(Value::Null);
            if limit_of(props).is_some() && quiet_status(&schema_status) {
                model["status"] = Value::from("hidden");
                return model;
            }
            model["error"] = object([("status", schema_status)]);
            return model;
        }
        _ => {}
    }
    let Some(schema) = schema else {
        return model;
    };
    let limit = limit_of(props);
    if limit.is_none() {
        model["favorite"] = favorite_of(env, props, collection);
    }
    crate::read_only::record_list(env, &mut model);
    if views_on(env, props) {
        return record_list_views::model(controller, node, props, env, schema, model);
    }
    let types = controller.known_field_types();
    let mut permitted = allowed(env, props, schema, collection);
    if limit.is_some() {
        permitted = Allowed {
            create: false,
            edit: false,
            delete: false,
        };
    }
    model["create"] = if permitted.create {
        let target = link(
            env,
            route_name(props, "new"),
            new_params(controller.route_params(), props, collection),
        );
        if target.is_null() {
            Value::Null
        } else {
            object([("link", target), ("label", text("blocks.list.new"))])
        }
    } else {
        Value::Null
    };
    model["search"] = match search_of(schema, &types) {
        Some(_) => object([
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
        ]),
        None => Value::Null,
    };
    let state = local_map(controller, node, "filterState");
    let input = local_map(controller, node, "filterInput");
    model["filters"] = Value::Array(
        filters_of(props)
            .iter()
            .filter(|filter| {
                is_queryable(
                    field_named(schema, str_of(filter, "field").unwrap_or_default()),
                    str_of(filter, "op"),
                )
            })
            .map(|filter| {
                let name = str_of(filter, "field").unwrap_or_default();
                let typed = input.get(name).and_then(Value::as_str).unwrap_or_default();
                let takes_array = operand_of(
                    field_named(schema, name),
                    str_of(filter, "op").unwrap_or_default(),
                ) == Some("string-array");
                let invalid =
                    takes_array && !typed.trim().is_empty() && string_array(typed.trim()).is_none();
                let options: Vec<Value> = filter_options(controller, node, filter)
                    .iter()
                    .map(|option| {
                        object([
                            ("value", option.get("value").cloned().unwrap_or(Value::Null)),
                            ("label", option.get("label").cloned().unwrap_or(Value::Null)),
                        ])
                    })
                    .collect();
                object([
                    ("field", Value::from(name)),
                    (
                        "control",
                        match str_of(filter, "control") {
                            Some("reference") => Value::from("select"),
                            _ => filter.get("control").cloned().unwrap_or(Value::Null),
                        },
                    ),
                    ("label", filter.get("label").cloned().unwrap_or(Value::Null)),
                    ("options", Value::Array(options)),
                    (
                        "value",
                        state.get(name).cloned().unwrap_or_else(|| Value::from("")),
                    ),
                    ("text", Value::from(typed)),
                    (
                        "error",
                        if invalid {
                            text("blocks.filter.stringArray")
                        } else {
                            Value::Null
                        },
                    ),
                ])
            })
            .collect(),
    );
    model["filtersLabel"] = text("blocks.list.filters");
    let list_status = controller
        .local(node, "listStatus")
        .and_then(Value::as_str)
        .unwrap_or("loading");
    if let Some(limit) = limit {
        // Kn-dev spec p8/27 R3: no toolbar, filters or favorite; "View all" instead.
        model["search"] = Value::Null;
        model["filters"] = Value::Array(Vec::new());
        model["limit"] = Value::from(limit);
        model["viewAll"] = object([
            ("label", text("blocks.list.viewAll")),
            (
                "link",
                link(
                    env,
                    route_name(props, "list"),
                    Map::from_iter([("collection".to_owned(), Value::from(collection))]),
                ),
            ),
        ]);
        if list_status == "error"
            && quiet_status(
                &controller
                    .local(node, "listError")
                    .map_or(Value::Null, |e| e["status"].clone()),
            )
        {
            model["status"] = Value::from("hidden");
            return model;
        }
    }
    model["list"] = object([
        ("status", Value::from(list_status)),
        (
            "fetching",
            Value::Bool(controller.local(node, "fetching") == Some(&Value::Bool(true))),
        ),
        (
            "error",
            if list_status == "error" {
                controller
                    .local(node, "listError")
                    .cloned()
                    .unwrap_or(Value::Null)
            } else {
                Value::Null
            },
        ),
    ]);
    if list_status != "ready" {
        return model;
    }
    let records = records_of(controller, node);
    let filtered = !controller
        .local(node, "search")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .is_empty()
        || !filter_criteria(controller, node, props, schema).is_empty();
    if records.is_empty() {
        model["emptyText"] = text(if filtered {
            "blocks.list.emptyFiltered"
        } else {
            "blocks.list.empty"
        });
        if !filtered && let Some(empty) = props.get("emptyState") {
            if let Some(title) = str_of(empty, "title") {
                model["emptyText"] = Value::from(title);
            }
            let permitted = str_of(empty, "hintPermission")
                .is_none_or(|name| crate::display::holds_permission(env, name));
            if let Some(hint) = str_of(empty, "hint").filter(|_| permitted) {
                model["emptyHint"] = Value::from(hint);
            }
        }
    }
    let columns = column_names(props);
    let headings: BTreeMap<String, String> = props
        .get("columnLayout")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|column| {
            Some((
                str_of(column, "field")?.to_owned(),
                str_of(column, "label")?.to_owned(),
            ))
        })
        .collect();
    let direct = list_columns(schema, env, columns.as_deref());
    let related = related_known(controller, env, schema, columns.as_deref());
    // `(name, field, related relationship)` in the columns' order.
    let mut shown: Vec<(String, Value, Option<String>)> = match &columns {
        Some(columns) if !related.is_empty() => columns
            .iter()
            .flat_map(|name| match related.get(name) {
                Some((relationship, field)) => {
                    vec![(name.clone(), field.clone(), Some(relationship.clone()))]
                }
                None => direct
                    .iter()
                    .filter(|field| name_of(field) == name)
                    .map(|field| (name.clone(), (*field).clone(), None))
                    .collect(),
            })
            .collect(),
        _ => direct
            .iter()
            .map(|field| (name_of(field).to_owned(), (*field).clone(), None))
            .collect(),
    };
    shown.extend(served_columns(props));
    let sort = controller
        .local(node, "sort")
        .cloned()
        .unwrap_or(Value::Null);
    model["columns"] = Value::Array(
        shown
            .iter()
            .map(|(name, field, _)| {
                let direction = if str_of(&sort, "field") == Some(name) {
                    Value::from(if sort["desc"] == Value::Bool(true) {
                        "desc"
                    } else {
                        "asc"
                    })
                } else {
                    Value::Null
                };
                object([
                    ("field", Value::from(name.clone())),
                    (
                        "label",
                        Value::from(column_label(
                            env,
                            collection,
                            name,
                            field,
                            headings.get(name).map(String::as_str),
                        )),
                    ),
                    (
                        "sortable",
                        Value::Bool(limit.is_none() && is_sortable(Some(field))),
                    ),
                    ("sort", direction),
                ])
            })
            .collect(),
    );
    let references = references(controller, node);
    let document = controller
        .local(node, "list")
        .cloned()
        .unwrap_or(Value::Null);
    model["rows"] = row_models(
        controller,
        env,
        props,
        schema,
        &types,
        &references,
        &shown,
        &records,
        &document,
        &permitted,
    );
    with_selection(controller, props, &mut model["rows"]);
    crate::models::list_selection::mark_rows(
        controller,
        env,
        node,
        props,
        schema,
        &records,
        &mut model["rows"],
    );
    if permitted.edit || permitted.delete {
        model["actionsLabel"] = text("blocks.list.actions");
    }
    if limit.is_some() {
        return model;
    }
    if let Some(pagination) = pagination_model(&document) {
        model["pagination"] = pagination;
    }
    if let Some(deleting) = deleting_model(controller, env, node) {
        model["deleting"] = deleting;
    }
    crate::models::list_selection::extend_model(
        controller, env, node, props, schema, true, &mut model,
    );
    model
}

/// The related columns whose target definitions are read: path → (relationship, field).
fn related_known(
    controller: &Controller,
    env: &Env<'_>,
    schema: &Value,
    columns: Option<&[String]>,
) -> BTreeMap<String, (String, Value)> {
    let mut found = BTreeMap::new();
    for path in columns.unwrap_or_default() {
        let parts: Vec<&str> = path.split('.').collect();
        let [relationship, field] = parts[..] else {
            continue;
        };
        let target = readable_fields(schema, env)
            .into_iter()
            .find(|each| name_of(each) == relationship)
            .and_then(|each| each.get("reference"))
            .and_then(|reference| str_of(reference, "target"));
        let Some(target) = target.filter(|target| object_permission(env, target).read) else {
            continue;
        };
        let Some(target_schema) = controller.schema_of(target) else {
            continue;
        };
        if let Some(column) = readable_fields(target_schema, env)
            .into_iter()
            .find(|each| name_of(each) == field && each.get("reference").is_none())
        {
            found.insert(path.clone(), (relationship.to_owned(), column.clone()));
        }
    }
    found
}

/// The record a row's event names by `key`.
pub(crate) fn record_by_key(controller: &Controller, node: &str, payload: &Value) -> Option<Value> {
    let key = payload.get("key")?.as_str()?;
    records_of(controller, node)
        .into_iter()
        .find(|record| str_of(record, "id") == Some(key))
}

/// With `selectState` (spec p2/45 R38; a views-mode list's table rows and gallery cards too,
/// kn-dev spec p8/28 R4a) a row is chosen, not followed: it has no link, and
/// `selected` says whether its id is the entry's value.
pub(crate) fn with_selection(
    controller: &Controller,
    props: &Map<String, Value>,
    rows: &mut Value,
) {
    let Some(state) = props.get("selectState").and_then(Value::as_str) else {
        return;
    };
    let chosen = controller.state_value(state);
    for row in rows.as_array_mut().into_iter().flatten() {
        let selected = chosen.is_some_and(|chosen| !chosen.is_null() && *chosen == row["key"]);
        row["link"] = Value::Null;
        row["selected"] = Value::Bool(selected);
    }
}

pub(crate) fn first_page(controller: &mut Controller, io: &mut Io, node: &str) {
    controller.set_local(io, node, "page", Value::from(1));
}

/// Events: `search {text}`, `filter {field, value}`, `filterText {field, text}`, `sort {field}`,
/// `page {number}`, `open {key}`, `delete {key}`, `confirmDelete`, `cancelDelete`, `retryList`.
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
    let ready = phase(controller, node) == "ready";
    if crate::models::list_selection::event(controller, io, env, node, props, name, payload) {
        return true;
    }
    if views_on(env, props) {
        if record_list_views::event(controller, io, env, node, props, name, payload) {
            return true;
        }
        if matches!(name, "search" | "filter" | "filterText" | "sort" | "page") {
            return false;
        }
    }
    match name {
        "search" => {
            if !ready {
                return true;
            }
            let text = payload
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default();
            controller.set_local(io, node, "search", Value::from(text));
            first_page(controller, io, node);
            read(controller, io, env, node, props);
        }
        "filter" => {
            let Some(field) = payload.get("field").and_then(Value::as_str) else {
                return true;
            };
            if !ready {
                return true;
            }
            let mut state = local_map(controller, node, "filterState");
            state.insert(
                field.to_owned(),
                payload.get("value").cloned().unwrap_or(Value::Null),
            );
            controller.set_local(io, node, "filterState", Value::Object(state));
            first_page(controller, io, node);
            read(controller, io, env, node, props);
        }
        "filterText" => {
            let Some(field) = payload.get("field").and_then(Value::as_str) else {
                return true;
            };
            if !ready {
                return true;
            }
            let typed = payload
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let mut input = local_map(controller, node, "filterInput");
            input.insert(field.to_owned(), Value::from(typed));
            controller.set_local(io, node, "filterInput", Value::Object(input));
            let step = format!("filter:{field}");
            controller.block_cancel(io, node, &step);
            let schema = collection_of(props)
                .and_then(|name| controller.schema_of(name))
                .cloned();
            let operator = filters_of(props)
                .iter()
                .find(|filter| str_of(filter, "field") == Some(field))
                .and_then(|filter| str_of(filter, "op"))
                .unwrap_or_default();
            let takes_array = schema.as_ref().is_some_and(|schema| {
                operand_of(field_named(schema, field), operator) == Some("string-array")
            });
            let trimmed = typed.trim();
            let invalid = takes_array && !trimmed.is_empty() && string_array(trimmed).is_none();
            let applied = local_map(controller, node, "filterText");
            if invalid
                || applied
                    .get(field)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    == trimmed
            {
                return true;
            }
            controller.block_timer(io, node, &step, FILTER_DELAY_MS);
        }
        "sort" => {
            let Some(field) = payload.get("field").and_then(Value::as_str) else {
                return true;
            };
            if !ready {
                return true;
            }
            let current = controller
                .local(node, "sort")
                .cloned()
                .unwrap_or(Value::Null);
            let desc =
                str_of(&current, "field") == Some(field) && current["desc"] != Value::Bool(true);
            controller.set_local(
                io,
                node,
                "sort",
                object([("field", Value::from(field)), ("desc", Value::Bool(desc))]),
            );
            first_page(controller, io, node);
            read(controller, io, env, node, props);
        }
        "page" => {
            let Some(number) = payload
                .get("number")
                .and_then(Value::as_u64)
                .filter(|n| *n > 0)
            else {
                return true;
            };
            if !ready {
                return true;
            }
            controller.set_local(io, node, "page", Value::from(number));
            read(controller, io, env, node, props);
        }
        "open" if props.get("selectState").and_then(Value::as_str).is_some() => {
            // Spec p2/45 R38: choosing a row writes its id instead of navigating.
            if let (Some(record), Some(state)) = (
                record_by_key(controller, node, payload),
                props.get("selectState").and_then(Value::as_str),
            ) && let Some(id) = record.get("id").cloned()
            {
                controller.choose(io, env, node, state, id);
            }
        }
        "open" => {
            let (Some(record), Some(route)) = (
                record_by_key(controller, node, payload),
                route_name(props, "detail"),
            ) else {
                return true;
            };
            let collection = collection_of(props).unwrap_or_default();
            let params = link_params(collection, &record, props.get("rowParams"));
            io.navigate(env.manifest, route, params, false);
        }
        "delete" => {
            let Some(record) = record_by_key(controller, node, payload) else {
                return true;
            };
            let collection = collection_of(props).unwrap_or_default();
            let Some(schema) = controller.schema_of(collection) else {
                return true;
            };
            if !allowed(env, props, schema, collection).delete {
                return true;
            }
            controller.set_local(
                io,
                node,
                "deleting",
                object([
                    ("id", record.get("id").cloned().unwrap_or(Value::Null)),
                    ("stage", Value::from("confirm")),
                ]),
            );
        }
        "confirmDelete" => {
            let Some(deleting) = controller
                .local(node, "deleting")
                .filter(|value| value.is_object())
                .cloned()
            else {
                return true;
            };
            if controller.block_busy(node, DELETE_STEP) {
                return true;
            }
            let collection = collection_of(props).unwrap_or_default();
            let id = str_of(&deleting, "id").unwrap_or_default();
            let mut kept = deleting.clone();
            kept["error"] = Value::Null;
            controller.set_local(io, node, "deleting", kept);
            let mut request = Request::get(
                format!(
                    "/api/{}/{}",
                    encode_component(collection),
                    encode_component(id)
                ),
                if str_of(&deleting, "stage") == Some("cascade") {
                    vec![("confirmDestructive".to_owned(), "true".to_owned())]
                } else {
                    Vec::new()
                },
                REQUEST_TIMEOUT_MS,
            );
            request.method = "DELETE";
            if !controller.block_http(io, node, DELETE_STEP, request) {
                let mut failed = deleting;
                failed["error"] = object([("kind", Value::from("network"))]);
                controller.set_local(io, node, "deleting", failed);
            }
        }
        "cancelDelete" => {
            controller.block_cancel(io, node, DELETE_STEP);
            controller.set_local(io, node, "deleting", Value::Null);
        }
        "retryList" => {
            if ready {
                reread(controller, io, env, node, props);
            }
        }
        _ => return false,
    }
    true
}

pub(crate) fn delete_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    reply: &Reply,
) {
    let Some(deleting) = controller
        .local(node, "deleting")
        .filter(|value| value.is_object())
        .cloned()
    else {
        return;
    };
    if reply.ok_body().is_some() {
        controller.set_local(io, node, "deleting", Value::Null);
        io.push(object([
            ("kind", Value::from("toast")),
            ("severity", Value::from("success")),
            ("text", Value::from(message(env, "blocks.delete.done", &[]))),
        ]));
        reread(controller, io, env, node, props);
        return;
    }
    let error = error_of(reply);
    let code = str_of(&error, "code");
    if error["status"] == 409
        && code == Some("CONFIRMATION_REQUIRED")
        && str_of(&deleting, "stage") == Some("confirm")
    {
        let count = match reply {
            Reply::Answer {
                body: Some(body), ..
            } => body["errors"][0]["meta"]["records"].as_u64().unwrap_or(0),
            _ => 0,
        };
        let mut next = deleting;
        next["stage"] = Value::from("cascade");
        next["count"] = Value::from(count);
        controller.set_local(io, node, "deleting", next);
        return;
    }
    if error["status"] == 403 && code == Some("READ_ONLY_COLLECTION") {
        controller.set_local(io, node, "deleting", Value::Null);
        let text = str_of(&error, "detail")
            .map(str::to_owned)
            .unwrap_or_else(|| message(env, "blocks.error.title", &[]));
        io.push(object([
            ("kind", Value::from("toast")),
            ("severity", Value::from("danger")),
            ("text", Value::from(text)),
        ]));
        return;
    }
    let mut failed = deleting;
    failed["error"] = error;
    controller.set_local(io, node, "deleting", failed);
}

/// A filter's typed text, applied after its delay.
pub(crate) fn fired(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
) {
    let props = controller.block_props(node).cloned().unwrap_or_default();
    if crate::models::list_selection::owns_step(step) {
        crate::models::list_selection::fired(controller, io, node, step);
        return;
    }
    if views_on(env, &props) {
        record_list_views::fired(controller, io, env, node, &props, step);
        return;
    }
    let Some(field) = step.strip_prefix("filter:") else {
        return;
    };
    let typed = local_map(controller, node, "filterInput")
        .get(field)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let mut applied = local_map(controller, node, "filterText");
    applied.insert(field.to_owned(), Value::from(typed));
    controller.set_local(io, node, "filterText", Value::Object(applied));
    controller.set_local(io, node, "page", Value::from(1));
    read(controller, io, env, node, &props);
}

/// The held collection changed: the page is read again (realtime, R40).
pub(crate) fn changed(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    collection: &str,
) {
    if crate::models::list_selection::changed(controller, io, node, collection) {
        return;
    }
    if phase(controller, node) != "ready" {
        return;
    }
    let props = controller.block_props(node).cloned().unwrap_or_default();
    reread(controller, io, env, node, &props);
}

/// A list's shown columns: `(name, field, the related column's relationship)`.
pub(crate) type Shown = Vec<(String, Value, Option<String>)>;

/// The rows of a page: each record's key, link, cells and row actions.
#[allow(clippy::too_many_arguments)]
pub(crate) fn row_models(
    controller: &Controller,
    env: &Env<'_>,
    props: &Map<String, Value>,
    schema: &Value,
    types: &crate::fields::FieldTypes,
    references: &References,
    shown: &Shown,
    records: &[Value],
    document: &Value,
    permitted: &Allowed,
) -> Value {
    let collection = collection_of(props).unwrap_or_default();
    let included: BTreeMap<(String, String), &Value> = document["included"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            Some((
                (
                    str_of(row, "type")?.to_owned(),
                    str_of(row, "id")?.to_owned(),
                ),
                row,
            ))
        })
        .collect();
    let detail = route_name(props, "detail");
    let row_params = props.get("rowParams");
    Value::Array(
        records
            .iter()
            .map(|record| {
                let params = link_params(collection, record, row_params);
                let name = display_value(record, Some(schema));
                let cells: Vec<Value> = shown
                    .iter()
                    .enumerate()
                    .map(|(index, (_, field, relationship))| match relationship {
                        None => field_display(
                            env,
                            controller.area,
                            field,
                            record,
                            types,
                            references,
                            false,
                            index != 0,
                            Some(schema),
                        ),
                        Some(relationship) => {
                            let linkage = &record["relationships"][relationship]["data"];
                            let source = match (str_of(linkage, "type"), str_of(linkage, "id")) {
                                (Some(kind), Some(id)) => {
                                    included.get(&(kind.to_owned(), id.to_owned())).copied()
                                }
                                _ => None,
                            };
                            let row = source
                                .cloned()
                                .unwrap_or_else(|| object([("attributes", object([]))]));
                            field_display(
                                env,
                                controller.area,
                                field,
                                &row,
                                types,
                                references,
                                false,
                                index != 0,
                                None,
                            )
                        }
                    })
                    .collect();
                let mut row = object([
                    ("key", record.get("id").cloned().unwrap_or(Value::Null)),
                    ("link", link(env, detail, params.clone())),
                    ("cells", Value::Array(cells)),
                ]);
                if permitted.edit {
                    let target = link(env, route_name(props, "edit"), params);
                    if !target.is_null() {
                        row["edit"] = object([
                            ("link", target),
                            (
                                "label",
                                Value::from(message(
                                    env,
                                    "blocks.list.edit",
                                    &[("name", Value::from(name.clone()))],
                                )),
                            ),
                        ]);
                    }
                }
                if permitted.delete {
                    row["delete"] = object([(
                        "label",
                        Value::from(message(
                            env,
                            "blocks.list.delete",
                            &[("name", Value::from(name))],
                        )),
                    )]);
                }
                row
            })
            .collect(),
    )
}

/// The pager of a page's `meta.page`.
pub(crate) fn pagination_model(document: &Value) -> Option<Value> {
    let page = &document["meta"]["page"];
    page.is_object().then(|| {
        object([
            ("page", page.get("number").cloned().unwrap_or(Value::Null)),
            (
                "pages",
                page.get("totalPages").cloned().unwrap_or(Value::Null),
            ),
            ("total", page.get("total").cloned().unwrap_or(Value::Null)),
            (
                "clampedSize",
                if page["clamped"] == Value::Bool(true) {
                    page.get("size").cloned().unwrap_or(Value::Null)
                } else {
                    Value::Null
                },
            ),
        ])
    })
}

/// The delete confirmation, while one is open.
pub(crate) fn deleting_model(controller: &Controller, env: &Env<'_>, node: &str) -> Option<Value> {
    let text = |key: &str| Value::from(message(env, key, &[]));
    let deleting = controller
        .local(node, "deleting")
        .filter(|value| value.is_object())?;
    let cascade = str_of(deleting, "stage") == Some("cascade");
    let error = &deleting["error"];
    Some(object([
        ("key", deleting.get("id").cloned().unwrap_or(Value::Null)),
        (
            "stage",
            deleting.get("stage").cloned().unwrap_or(Value::Null),
        ),
        (
            "title",
            text(if cascade {
                "blocks.delete.cascadeTitle"
            } else {
                "blocks.delete.title"
            }),
        ),
        (
            "description",
            if cascade {
                Value::from(message(
                    env,
                    "blocks.delete.cascade",
                    &[(
                        "count",
                        deleting.get("count").cloned().unwrap_or(Value::from(0)),
                    )],
                ))
            } else {
                text("blocks.delete.description")
            },
        ),
        ("confirmLabel", text("blocks.delete.confirm")),
        (
            "busy",
            Value::Bool(controller.block_busy(node, DELETE_STEP)),
        ),
        (
            "error",
            if error.is_object() {
                object([
                    (
                        "title",
                        text(if busy(error) {
                            "blocks.error.busy"
                        } else {
                            "blocks.error.title"
                        }),
                    ),
                    (
                        "detail",
                        error.get("detail").cloned().unwrap_or(Value::Null),
                    ),
                    (
                        "requestId",
                        error.get("requestId").cloned().unwrap_or(Value::Null),
                    ),
                ])
            } else {
                Value::Null
            },
        ),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    mod limit_tests;
    mod served_tests;

    #[test]
    fn row_params_fill_from_attributes_relationships_and_the_id() {
        let record = serde_json::json!({
            "id": "r1",
            "attributes": {"code": 7, "empty": null},
            "relationships": {"parent": {"data": {"type": "things", "id": "p9"}}}
        });
        let params = link_params(
            "items",
            &record,
            Some(
                &serde_json::json!({"code": "code", "parent": "parent", "self": "id", "gone": "empty"}),
            ),
        );
        assert_eq!(
            Value::Object(params),
            serde_json::json!({"collection": "items", "id": "r1", "code": "7", "parent": "p9", "self": "r1", "gone": ""})
        );
    }

    /// Kn-dev spec p9/13 R13, R15: a node's people list opens New at that node. Only a
    /// route-bound `eq` filter on a plain field carries; a literal, another operator, a user
    /// token or an unfilled parameter does not.
    #[test]
    fn new_link_carries_route_bound_eq_filters() {
        let props = serde_json::json!({"fixedFilters": [
            {"field": "orgNode", "op": "eq", "value": {"$route": "id"}},
            {"field": "status", "op": "eq", "value": "ACTIVE"},
            {"field": "profile", "op": "neq", "value": {"$route": "id"}},
            {"field": "user", "op": "eq", "value": {"$user": "id"}},
            {"field": "owner", "op": "eq", "value": {"$route": "missing"}},
            {"field": "collection", "op": "eq", "value": {"$route": "id"}}
        ]});
        let route = serde_json::json!({"id": "n1"});
        let params = new_params(
            route.as_object().expect("route"),
            props.as_object().expect("props"),
            "org-assignments",
        );
        assert_eq!(
            Value::Object(params),
            serde_json::json!({"collection": "org-assignments", "orgNode": "n1"})
        );
    }

    #[test]
    fn a_string_array_operand_is_json_strings_only() {
        assert!(string_array("[\"a,b\", \"ü\"]").is_some());
        assert!(string_array("[1]").is_none());
        assert!(string_array("a,b").is_none());
    }

    // Kn-dev spec p8/26 R2–R5: the selection, on the views list of `list_selection::tests`.
    use crate::models::list_selection::tests::{Harness, Setup, job_handler, selected};
    use serde_json::json;

    #[test]
    fn page_select_survives_paging() {
        let mut h = Harness::open(Setup::default(), None);
        h.event("selectPage", Value::Null);
        h.event("page", json!({"number": 2}));
        assert_eq!(h.model()["selection"]["count"], 2, "{}", h.model());
        assert!(selected(&h).is_empty(), "page 2's rows are not chosen");
        h.event("select", json!({"key": "r3"}));
        assert_eq!(h.model()["selection"]["count"], 3);
        // A sort and a page back leave it.
        h.event("sort", json!({"field": "name"}));
        h.event("page", json!({"number": 1}));
        assert_eq!(h.model()["selection"]["count"], 3);
        assert_eq!(selected(&h), ["r1", "r2"]);
    }

    #[test]
    fn filter_selection_uses_total_and_search() {
        let sent = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let mut h = Harness::open(Setup::default(), Some(job_handler(0, sent.clone())));
        // "a" matches four of five names: two pages.
        h.event("search", json!({"text": "a"}));
        h.event("selectPage", Value::Null);
        let bar = h.model()["bar"].clone();
        assert_eq!(bar["selectAll"]["label"], "blocks.selection.all", "{bar}");
        h.event("selectAllMatching", Value::Null);
        let model = h.model();
        assert_eq!(model["selection"]["mode"], "filter", "{model}");
        assert_eq!(model["selection"]["count"], 4);
        assert!(h.rows().iter().all(|row| row["selected"] == true));
        h.event("barAction", json!({"key": "publish"}));
        h.event("confirmBulk", Value::Null);
        let body = sent.borrow()[0].clone();
        let query = body["data"]["attributes"]["source"]["query"]
            .as_str()
            .expect("a query source");
        assert!(
            query.contains("filter%5Bname%5D%5Bicontains%5D=a"),
            "{query}"
        );
        assert!(body["data"]["attributes"]["source"].get("ids").is_none());
    }

    #[test]
    fn over_cap_is_refused() {
        let mut h = Harness::open(
            Setup {
                max: Some(3),
                ..Setup::default()
            },
            None,
        );
        h.event("selectPage", Value::Null);
        // All five matching is more than three: no offer, a notice, and no request on pressing it.
        let before = h.requests.len();
        let bar = h.model()["bar"].clone();
        assert!(bar["selectAll"].is_null(), "{bar}");
        assert_eq!(bar["notice"], "blocks.selection.overCap");
        h.event("selectAllMatching", Value::Null);
        assert_eq!(h.model()["selection"]["mode"], "ids");
        assert_eq!(h.model()["selection"]["count"], 2);
        // A row beyond the cap is refused too: 2 chosen, 3 allowed; page 2 holds two more.
        h.event("page", json!({"number": 2}));
        h.event("selectPage", Value::Null);
        assert_eq!(h.model()["selection"]["count"], 2);
        assert_eq!(h.model()["bar"]["notice"], "blocks.selection.overCap");
        assert!(h.writes().is_empty());
        assert!(h.requests.len() >= before);
    }

    #[test]
    fn cleared_by_filter_change() {
        let mut h = Harness::open(Setup::default(), None);
        for (name, payload) in [("search", json!({"text": "a"})), ("filterAdd", Value::Null)] {
            h.event("selectPage", json!({"on": true}));
            assert_eq!(h.model()["selection"]["count"], 2, "{name}");
            h.event(name, payload);
            if name == "filterAdd" {
                h.event("group", json!({"field": "state"}));
            }
            assert_eq!(
                h.model()["selection"]["count"],
                0,
                "{name}: {}",
                h.model()["selection"]
            );
        }
    }
}
