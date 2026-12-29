//! The line grid (kn-dev spec p8/15): a `kn.related-list` with `edit`, `create`, `delete`,
//! `orderField`, `parentField` or `totals`. Rows nest under their parent row (one read per level,
//! R5), a totals row is read with `_aggregate` (R6), cells edit in place with the record form's
//! controls (R8–R11), a row saves as one write (R12–R15), rows are added, deleted and moved
//! (R16–R21).
//!
//! Kept on the node, beside the related list's own locals: `levels` (per level below the roots,
//! `{parents: [[id]], docs: [document|null]}`), `totals` (the `_aggregate` document),
//! `totalsStatus`, `draft` (the open row draft: `key`, `isNew`, `under`, `values`, `dirty`,
//! `errors`, `rowErrors`, `notices`, `field`, `etag`), `pendingOpen` (what opens once the open
//! draft saved), `conflict` (the row key of a `409 STALE_WRITE`), `deleting`, `renumber`
//! (the writes still to send), `moveError` and `drafts` (the count of new rows so far).

use std::collections::{BTreeMap, BTreeSet};

use num_bigint::BigInt;
use serde_json::{Map, Value};

use crate::controller::{Controller, Env, encode_component};
use crate::display::{References, field_display, message};
use crate::egress::Request;
use crate::fields::{
    FieldTypes, field_named, field_value, field_visibility, fields_of, is_editable, name_of,
    object_permission, renderer_of, storage_of, to_control_value,
};
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};
use crate::models::record_form::{
    self, Control, applying, check, control_of, failed_rules, not_applying, rule_values, write_of,
};
use crate::models::record_list::{self, deleting_model, error_of};
use crate::models::record_list_views::{etag_of, max_page_size};
use crate::models::record_page::Related;
use crate::models::record_write::{self, SaveError};

/// The gap between two positions (R19).
const GAP: u32 = 1024;
const SAVE_STEP: &str = "save";
const DELETE_STEP: &str = "delete";
const MOVE_STEP: &str = "move";
const RELOAD_STEP: &str = "reload";
const TOTALS_STEP: &str = "totals";
const LEVEL_STEP: &str = "level:";
const SEARCH_STEP: &str = "search:";
const MEASURES: [&str; 4] = ["sum", "avg", "min", "max"];

/// The grid's props (R1–R3: literal, checked on save, trusted here).
#[derive(Debug, Clone, Default)]
pub(crate) struct Grid {
    pub(crate) edit: bool,
    pub(crate) create: bool,
    pub(crate) delete: bool,
    pub(crate) order: Option<String>,
    pub(crate) parent: Option<String>,
    pub(crate) max_depth: u64,
    pub(crate) totals: Vec<(String, Option<String>)>,
    pub(crate) totals_roots: bool,
    /// Kn-dev spec p8/32 R2: the fewest lines a create takes; only a draft grid reads it.
    pub(crate) min_rows: u64,
}

impl Grid {
    pub(crate) fn of(props: &Map<String, Value>) -> Self {
        let flag = |name: &str| props.get(name) == Some(&Value::Bool(true));
        let text = |name: &str| {
            props
                .get(name)
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        };
        let parent = text("parentField");
        Self {
            edit: flag("edit"),
            create: flag("create"),
            delete: flag("delete"),
            order: text("orderField"),
            max_depth: props
                .get("maxDepth")
                .and_then(Value::as_u64)
                .filter(|n| (1..=5).contains(n))
                .unwrap_or(3),
            totals_roots: parent.is_some()
                && props.get("totalsOf").and_then(Value::as_str) == Some("roots"),
            min_rows: props
                .get("minRows")
                .and_then(Value::as_u64)
                .filter(|n| *n <= 20)
                .unwrap_or(0),
            parent,
            totals: props
                .get("totals")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(8)
                .filter_map(|entry| {
                    let measure = str_of(entry, "measure")?;
                    let field = str_of(entry, "field").map(str::to_owned);
                    match measure {
                        "count" => Some(("count".to_owned(), None)),
                        "sum" | "avg" | "min" | "max" => Some((measure.to_owned(), Some(field?))),
                        _ => None,
                    }
                })
                .collect(),
        }
    }

    /// Whether any p8/15 prop is on.
    pub(crate) fn active(&self) -> bool {
        self.edit
            || self.create
            || self.delete
            || self.order.is_some()
            || self.parent.is_some()
            || !self.totals.is_empty()
    }
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

// ---- reads (R4–R7) ----

/// The query of a page of roots (R4): sorted by the order field, then id; with a parent field,
/// only the rows whose parent is empty.
pub(crate) fn page_query(related: &Related, query: &mut Vec<(String, String)>) {
    if let Some(order) = &related.grid.order {
        query.retain(|(name, _)| name != "sort");
        query.push(("sort".to_owned(), format!("{order},id")));
    }
    if let Some(parent) = &related.grid.parent {
        query.push((format!("filter[{parent}][isnull]"), "true".to_owned()));
    }
}

/// Drops the levels read so far (a page read starts them again). The last complete levels stay
/// drawn (`shownLevels`) until the new ones are all in, so a re-read never flickers.
pub(crate) fn reset_levels(controller: &mut Controller, io: &mut Io, node: &str) {
    let levels = controller
        .local(node, "levels")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for (level, entry) in levels.iter().enumerate() {
        for batch in 0..entry["docs"].as_array().map_or(0, Vec::len) {
            controller.block_cancel(io, node, &format!("{LEVEL_STEP}{}:{batch}", level + 1));
        }
    }
    if !levels.is_empty() {
        if controller.local(node, "levelsDone") == Some(&Value::Bool(true)) {
            controller.set_local(io, node, "shownLevels", Value::Array(levels));
        }
        controller.set_local(io, node, "levels", Value::Array(Vec::new()));
    }
    controller.set_local(io, node, "levelsDone", Value::Bool(false));
}

/// Every level is in: they are drawn from now on.
fn levels_done(controller: &mut Controller, io: &mut Io, node: &str) {
    controller.set_local(io, node, "levelsDone", Value::Bool(true));
    controller.set_local(io, node, "shownLevels", Value::Null);
}

/// The levels drawn: the last complete ones while a re-read is under way, else those read.
fn drawn_levels<'a>(controller: &'a Controller, node: &str) -> Option<&'a Vec<Value>> {
    controller
        .local(node, "shownLevels")
        .and_then(Value::as_array)
        .or_else(|| controller.local(node, "levels").and_then(Value::as_array))
}

/// One level below the rows of `parents` (R5): one read per batch of `limit` parent ids, each
/// at most `query.page-size.max-http` rows, sorted as the page.
#[allow(clippy::too_many_arguments)]
fn read_level(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    related: &Related,
    record: &str,
    include: Option<&str>,
    level: usize,
    parents: &[String],
) {
    let Some(parent_field) = &related.grid.parent else {
        return;
    };
    let batches: Vec<Vec<String>> = parents
        .chunks(usize::try_from(related.limit.max(1)).unwrap_or(1))
        .map(<[String]>::to_vec)
        .collect();
    let mut levels = controller
        .local(node, "levels")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    levels.truncate(level - 1);
    levels.push(object([
        (
            "parents",
            Value::Array(
                batches
                    .iter()
                    .map(|batch| Value::from(batch.clone()))
                    .collect(),
            ),
        ),
        ("docs", Value::Array(vec![Value::Null; batches.len()])),
    ]));
    controller.set_local(io, node, "levels", Value::Array(levels));
    let path = format!("/api/{}", encode_component(&related.collection));
    for (index, batch) in batches.iter().enumerate() {
        let mut query = vec![
            (format!("filter[{}][eq]", related.field), record.to_owned()),
            (format!("filter[{parent_field}][in]"), batch.join(",")),
        ];
        match &related.grid.order {
            Some(order) => query.push(("sort".to_owned(), format!("{order},id"))),
            None => {
                if let Some((field, desc)) = &related.sort {
                    query.push((
                        "sort".to_owned(),
                        if *desc {
                            format!("-{field}")
                        } else {
                            field.clone()
                        },
                    ));
                }
            }
        }
        query.push(("page[size]".to_owned(), max_page_size(env).to_string()));
        if let Some(include) = include {
            query.push(("include".to_owned(), include.to_owned()));
        }
        let step = format!("{LEVEL_STEP}{level}:{index}");
        if !controller.block_http(
            io,
            node,
            &step,
            Request::get(path.clone(), query, REQUEST_TIMEOUT_MS),
        ) {
            set_level_doc(
                controller,
                io,
                node,
                level,
                index,
                object([("data", Value::Array(Vec::new()))]),
            );
        }
    }
}

fn set_level_doc(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    level: usize,
    batch: usize,
    doc: Value,
) {
    let mut levels = controller
        .local(node, "levels")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if let Some(slot) = levels
        .get_mut(level - 1)
        .and_then(|entry| entry["docs"].as_array_mut())
        .and_then(|docs| docs.get_mut(batch))
    {
        *slot = doc;
        controller.set_local(io, node, "levels", Value::Array(levels));
    }
}

/// The page of roots answered: the first level below it reads (R5).
pub(crate) fn roots_read(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    related: &Related,
    record: &str,
    include: Option<&str>,
) {
    reset_levels(controller, io, node);
    if related.grid.parent.is_none() {
        levels_done(controller, io, node);
        return;
    }
    let ids: Vec<String> = controller
        .local(node, "rows")
        .map(|document| ids_of(&document["data"]))
        .unwrap_or_default();
    if ids.is_empty() {
        levels_done(controller, io, node);
    } else {
        read_level(controller, io, env, node, related, record, include, 1, &ids);
    }
}

fn ids_of(data: &Value) -> Vec<String> {
    data.as_array()
        .into_iter()
        .flatten()
        .filter_map(|record| str_of(record, "id").map(str::to_owned))
        .collect()
}

/// A level's batch answered: once every batch of the level is in, the next level reads, up to
/// `maxDepth` levels or until one is empty. A row already drawn is not read under another.
#[allow(clippy::too_many_arguments)]
fn level_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    related: &Related,
    record: &str,
    include: Option<&str>,
    level: usize,
    batch: usize,
    reply: &Reply,
) -> bool {
    if include.is_some() && record_write::include_refused(reply) {
        // Read everything again without `include` (the record blocks' rule).
        return false;
    }
    let doc = reply
        .ok_body()
        .filter(|body| body["data"].is_array())
        .cloned()
        .unwrap_or_else(|| {
            object([
                ("data", Value::Array(Vec::new())),
                ("failed", Value::Bool(true)),
            ])
        });
    set_level_doc(controller, io, node, level, batch, doc);
    let levels = controller
        .local(node, "levels")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let Some(entry) = levels.get(level - 1) else {
        return true;
    };
    let docs = entry["docs"].as_array().cloned().unwrap_or_default();
    if docs.iter().any(Value::is_null) {
        return true;
    }
    if level as u64 >= related.grid.max_depth {
        levels_done(controller, io, node);
        return true;
    }
    let mut seen: BTreeSet<String> = controller
        .local(node, "rows")
        .map(|document| ids_of(&document["data"]))
        .unwrap_or_default()
        .into_iter()
        .collect();
    for earlier in &levels[..level - 1] {
        for doc in earlier["docs"].as_array().into_iter().flatten() {
            seen.extend(ids_of(&doc["data"]));
        }
    }
    let mut next = Vec::new();
    for doc in &docs {
        for id in ids_of(&doc["data"]) {
            if seen.insert(id.clone()) {
                next.push(id);
            }
        }
    }
    if next.is_empty() {
        levels_done(controller, io, node);
    } else {
        read_level(
            controller,
            io,
            env,
            node,
            related,
            record,
            include,
            level + 1,
            &next,
        );
    }
    true
}

/// The totals read (R6): one `_aggregate` with the measures of the entries the caller may read.
pub(crate) fn read_totals(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    related: &Related,
    record: &str,
) {
    if related.grid.totals.is_empty() {
        return;
    }
    let mut query = vec![(format!("filter[{}][eq]", related.field), record.to_owned())];
    if related.grid.totals_roots
        && let Some(parent) = &related.grid.parent
    {
        query.push((format!("filter[{parent}][isnull]"), "true".to_owned()));
    }
    for measure in MEASURES {
        let fields: Vec<&str> = measured(env, related, measure);
        if !fields.is_empty() {
            query.push((format!("{measure}Of"), fields.join(",")));
        }
    }
    if controller.local(node, "totals").is_none_or(Value::is_null) {
        controller.set_local(io, node, "totalsStatus", Value::from("loading"));
    }
    let path = format!("/api/{}/_aggregate", encode_component(&related.collection));
    if !controller.block_http(
        io,
        node,
        TOTALS_STEP,
        Request::get(path, query, REQUEST_TIMEOUT_MS),
    ) {
        controller.set_local(io, node, "totalsStatus", Value::from("error"));
    }
}

/// The fields of `measure`'s entries the caller may read, each once, in entry order.
fn measured<'a>(env: &Env<'_>, related: &'a Related, measure: &str) -> Vec<&'a str> {
    let mut out: Vec<&str> = Vec::new();
    for (each, field) in &related.grid.totals {
        if let Some(field) = field.as_deref()
            && each == measure
            && field_visibility(env, &related.collection, field) != "HIDDEN"
            && !out.contains(&field)
        {
            out.push(field);
        }
    }
    out
}

fn totals_answered(controller: &mut Controller, io: &mut Io, node: &str, reply: &Reply) {
    match reply.ok_body() {
        Some(body) => {
            let body = body.clone();
            controller.set_local(io, node, "totals", body);
            controller.set_local(io, node, "totalsStatus", Value::from("ready"));
        }
        None => controller.set_local(io, node, "totalsStatus", Value::from("error")),
    }
}

// ---- the drawn rows ----

/// One row as the grid draws it.
pub(crate) struct Drawn {
    pub(crate) record: Value,
    pub(crate) depth: u64,
    pub(crate) parent: Option<String>,
    pub(crate) truncated: bool,
}

/// The rows in drawing order: each root, then its descendants depth first, each row once (a
/// cycle in the data is drawn once, R5). Without a parent field, the page as read.
pub(crate) fn drawn(
    controller: &Controller,
    node: &str,
    related: &Related,
    roots: &[Value],
) -> Vec<Drawn> {
    let Some(parent_field) = &related.grid.parent else {
        return roots
            .iter()
            .map(|record| Drawn {
                record: record.clone(),
                depth: 0,
                parent: None,
                truncated: false,
            })
            .collect();
    };
    let mut children: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
    let mut truncated: BTreeSet<String> = BTreeSet::new();
    let levels = drawn_levels(controller, node);
    for entry in levels.into_iter().flatten() {
        let parents = entry["parents"].as_array();
        for (batch, doc) in entry["docs"].as_array().into_iter().flatten().enumerate() {
            if doc["meta"]["page"]["totalPages"].as_u64().unwrap_or(1) > 1 {
                truncated.extend(
                    parents
                        .and_then(|parents| parents.get(batch))
                        .map(strings)
                        .unwrap_or_default(),
                );
            }
            for record in doc["data"].as_array().into_iter().flatten() {
                if let Some(parent) = parent_of(record, parent_field) {
                    children.entry(parent).or_default().push(record);
                }
            }
        }
    }
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    fn walk(
        record: &Value,
        depth: u64,
        parent: Option<String>,
        children: &BTreeMap<String, Vec<&Value>>,
        truncated: &BTreeSet<String>,
        seen: &mut BTreeSet<String>,
        out: &mut Vec<Drawn>,
    ) {
        let id = str_of(record, "id").unwrap_or_default().to_owned();
        if !seen.insert(id.clone()) {
            return;
        }
        out.push(Drawn {
            record: record.clone(),
            depth,
            parent,
            truncated: truncated.contains(&id),
        });
        for child in children.get(&id).into_iter().flatten() {
            walk(
                child,
                depth + 1,
                Some(id.clone()),
                children,
                truncated,
                seen,
                out,
            );
        }
    }
    for root in roots {
        walk(root, 0, None, &children, &truncated, &mut seen, &mut out);
    }
    out
}

/// The parent id a row's self lookup names.
fn parent_of(record: &Value, parent_field: &str) -> Option<String> {
    field_value(record, parent_field)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| str_of(&record["relationships"][parent_field]["data"], "id").map(str::to_owned))
}

/// The page and every level as one document, for reference labels.
pub(crate) fn merged(controller: &Controller, node: &str, document: &Value) -> Value {
    let levels = drawn_levels(controller, node);
    let Some(levels) = levels.filter(|levels| !levels.is_empty()) else {
        return document.clone();
    };
    let mut included = document["included"].as_array().cloned().unwrap_or_default();
    for entry in levels {
        for doc in entry["docs"].as_array().into_iter().flatten() {
            included.extend(doc["included"].as_array().cloned().unwrap_or_default());
        }
    }
    let mut out = document.clone();
    out["included"] = Value::Array(included);
    out
}

// ---- which cells edit (R8, R16, R17) ----

/// Whether `field` is a column whose cells edit in place for the caller (R8); `create` judges a
/// new row's cells.
pub(crate) fn cell_editable(
    env: &Env<'_>,
    schema: &Value,
    related: &Related,
    field: &Value,
    create: bool,
) -> bool {
    let name = name_of(field);
    let permission = object_permission(env, &related.collection);
    let allowed = if create {
        permission.create
    } else {
        permission.edit && related.grid.edit
    };
    allowed
        && name != related.field
        && Some(name) != related.grid.parent.as_deref()
        && is_editable(field, schema, env, !create)
}

/// Whether the model offers `add` (R16, R17).
pub(crate) fn can_add(env: &Env<'_>, schema: &Value, related: &Related) -> bool {
    related.grid.create
        && object_permission(env, &related.collection).create
        && field_named(schema, &related.field)
            .is_some_and(|field| is_editable(field, schema, env, false))
}

/// The fields of a row that do not apply (p8/13), on its values as stored.
fn row_not_applying(
    env: &Env<'_>,
    schema: &Value,
    types: &FieldTypes,
    record: &Value,
) -> Vec<String> {
    if !record_form::has_conditions(schema) {
        return Vec::new();
    }
    let values = rule_values(env, schema, types, Some(record), &[], &Map::new());
    not_applying(env, schema, types, &values)
}

// ---- drafts (R10–R15) ----

fn draft(controller: &Controller, node: &str) -> Option<Map<String, Value>> {
    controller
        .local(node, "draft")
        .and_then(Value::as_object)
        .cloned()
}

/// The open row's reference searches that waited for their target's definition go now.
pub(crate) fn resume_searches(controller: &mut Controller, io: &mut Io, node: &str) {
    if draft_key(controller, node).is_none() {
        return;
    }
    let Some(collection) = controller
        .block_props(node)
        .and_then(|props| props.get("collection"))
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return;
    };
    let names: Vec<String> = controller
        .schema_of(&collection)
        .map(|schema| {
            fields_of(schema)
                .iter()
                .map(|field| name_of(field).to_owned())
                .collect()
        })
        .unwrap_or_default();
    for field in names {
        let step = format!("{SEARCH_STEP}{field}");
        let Some(search) = controller.local(node, &step) else {
            continue;
        };
        if str_of(search, "status") != Some("loading") || controller.block_busy(node, &step) {
            continue;
        }
        let (Some(target), text) = (
            str_of(search, "target").map(str::to_owned),
            str_of(search, "text").unwrap_or_default().to_owned(),
        ) else {
            continue;
        };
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

fn draft_key(controller: &Controller, node: &str) -> Option<String> {
    controller
        .local(node, "draft")
        .and_then(|draft| str_of(draft, "key"))
        .map(str::to_owned)
}

/// The row `key` names among the drawn rows.
fn row_record(controller: &Controller, node: &str, related: &Related, key: &str) -> Option<Value> {
    let roots = controller
        .local(node, "rows")
        .and_then(|document| document["data"].as_array())
        .cloned()
        .unwrap_or_default();
    drawn(controller, node, related, &roots)
        .into_iter()
        .find(|row| str_of(&row.record, "id") == Some(key))
        .map(|row| row.record)
}

/// The fields a draft holds a control for: the columns editable for it, in column order.
fn draft_fields(
    env: &Env<'_>,
    schema: &Value,
    related: &Related,
    columns: &[Value],
    create: bool,
) -> Vec<Value> {
    columns
        .iter()
        .filter(|column| cell_editable(env, schema, related, column, create))
        .cloned()
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn open_draft(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    related: &Related,
    schema: &Value,
    types: &FieldTypes,
    columns: &[Value],
    key: &str,
    field: Option<&str>,
) -> bool {
    let Some(record) = row_record(controller, node, related, key) else {
        return false;
    };
    let fields = draft_fields(env, schema, related, columns, false);
    let off = row_not_applying(env, schema, types, &record);
    if let Some(field) = field
        && (!fields.iter().any(|each| name_of(each) == field)
            || off.iter().any(|name| name == field))
    {
        return false;
    }
    if fields.is_empty() {
        return false;
    }
    controller.need_currencies(io, &fields, types);
    let zone = str_of(schema, "formulaTimeZone").unwrap_or(env.time_zone);
    let mut values = Map::new();
    for each in &fields {
        let name = name_of(each);
        let value = field_value(&record, name).cloned().unwrap_or(Value::Null);
        let companions = crate::fields::companion_values(
            each,
            crate::fields::companions_of(each, types),
            &record,
        );
        values.insert(
            name.to_owned(),
            to_control_value(renderer_of(each, types), &value, &companions, zone),
        );
    }
    let etag = record["attributes"]["updatedAt"]
        .as_str()
        .map_or(Value::Null, |updated| Value::from(etag_of(updated)));
    controller.set_local(
        io,
        node,
        "draft",
        object([
            ("key", Value::from(key)),
            ("isNew", Value::Bool(false)),
            ("values", Value::Object(values)),
            ("dirty", Value::Array(Vec::new())),
            ("errors", object([])),
            ("rowErrors", Value::Array(Vec::new())),
            ("notices", Value::Array(Vec::new())),
            ("field", field.map_or(Value::Null, Value::from)),
            ("etag", etag),
        ]),
    );
    true
}

/// The node local of a stored row's draft that waits for its row to be read again.
pub(crate) const RETURNING: &str = "returning";

/// The row that was open when the view was rebuilt (kn-dev spec p2/46 R40a) opens again once it is
/// read: the fresh row, the cells typed over it, and the version they were typed on.
pub(crate) fn give_draft(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    ctx: &Ctx<'_>,
) {
    let Some(kept) = controller
        .local(node, RETURNING)
        .filter(|kept| kept.is_object())
        .cloned()
    else {
        return;
    };
    if draft_key(controller, node).is_some() {
        // The user opened another row meanwhile.
        controller.set_local(io, node, RETURNING, Value::Null);
        return;
    }
    let key = str_of(&kept, "key").unwrap_or_default();
    if !open_draft(
        controller,
        io,
        env,
        node,
        ctx.related,
        &ctx.schema,
        &ctx.types,
        &ctx.columns,
        key,
        None,
    ) {
        return;
    }
    controller.set_local(io, node, RETURNING, Value::Null);
    let Some(mut current) = draft(controller, node) else {
        return;
    };
    let mut dirty = Vec::new();
    for name in kept["dirty"].as_array().into_iter().flatten() {
        let field = name.as_str().unwrap_or_default();
        if let (Some(value), Some(held)) =
            (kept["values"].get(field), current["values"].get_mut(field))
        {
            held.clone_from(value);
            dirty.push(name.clone());
        }
    }
    if dirty.is_empty() {
        close_draft(controller, io, node);
        return;
    }
    current.insert("dirty".to_owned(), Value::Array(dirty));
    current.insert("field".to_owned(), kept["field"].clone());
    current.insert("etag".to_owned(), kept["etag"].clone());
    controller.set_local(io, node, "draft", Value::Object(current));
}

#[allow(clippy::too_many_arguments)]
fn open_new(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    related: &Related,
    schema: &Value,
    types: &FieldTypes,
    columns: &[Value],
    under: Option<&str>,
) {
    let count = controller
        .local(node, "drafts")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        + 1;
    controller.set_local(io, node, "drafts", Value::from(count));
    let zone = str_of(schema, "formulaTimeZone").unwrap_or(env.time_zone);
    let mut values = Map::new();
    let fields = draft_fields(env, schema, related, columns, true);
    controller.need_currencies(io, &fields, types);
    for each in fields {
        let default = each.get("default").cloned().unwrap_or(Value::Null);
        values.insert(
            name_of(&each).to_owned(),
            to_control_value(renderer_of(&each, types), &default, &Map::new(), zone),
        );
    }
    let first = draft_fields(env, schema, related, columns, true)
        .first()
        .map(|field| Value::from(name_of(field)))
        .unwrap_or(Value::Null);
    controller.set_local(
        io,
        node,
        "draft",
        object([
            ("key", Value::from(format!("new:{count}"))),
            ("isNew", Value::Bool(true)),
            ("under", under.map_or(Value::Null, Value::from)),
            ("values", Value::Object(values)),
            ("dirty", Value::Array(Vec::new())),
            ("errors", object([])),
            ("rowErrors", Value::Array(Vec::new())),
            ("notices", Value::Array(Vec::new())),
            ("field", first),
            ("etag", Value::Null),
        ]),
    );
}

fn close_draft(controller: &mut Controller, io: &mut Io, node: &str) {
    let fields: Vec<String> = draft(controller, node)
        .and_then(|draft| {
            draft
                .get("values")
                .and_then(Value::as_object)
                .map(|values| values.keys().cloned().collect())
        })
        .unwrap_or_default();
    for field in fields {
        let step = format!("{SEARCH_STEP}{field}");
        controller.block_cancel(io, node, &step);
        if controller.local(node, &step).is_some() {
            controller.set_local(io, node, &step, Value::Null);
        }
    }
    controller.set_local(io, node, "draft", Value::Null);
    controller.set_local(io, node, "conflict", Value::Null);
}

/// The record stage 8a sees for the draft: the row as read merged with the draft's values, and
/// the fields that do not apply cleared.
pub(crate) struct Judged {
    pub(crate) fields: Vec<Value>,
    pub(crate) off: Vec<String>,
    clears: Vec<String>,
}

pub(crate) fn judge(
    env: &Env<'_>,
    schema: &Value,
    types: &FieldTypes,
    record: Option<&Value>,
    fields: &[Value],
    values: &Map<String, Value>,
) -> Judged {
    if !record_form::has_conditions(schema) {
        return Judged {
            fields: fields.to_vec(),
            off: Vec::new(),
            clears: Vec::new(),
        };
    }
    let live = rule_values(env, schema, types, record, fields, values);
    let off = not_applying(env, schema, types, &live);
    let clears = match record {
        Some(record) => fields
            .iter()
            .map(name_of)
            .filter(|name| off.iter().any(|each| each == name))
            .filter(|name| !record_form::is_blank(field_value(record, name)))
            .map(str::to_owned)
            .collect(),
        None => Vec::new(),
    };
    Judged {
        fields: applying(fields, &off),
        off,
        clears,
    }
}

/// The open draft's cell change.
#[allow(clippy::too_many_arguments)]
fn cell_change(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    related: &Related,
    schema: &Value,
    types: &FieldTypes,
    columns: &[Value],
    key: &str,
    field: &str,
    value: Value,
) {
    let Some(mut current) = draft(controller, node)
        .filter(|draft| str_of(&Value::Object(draft.clone()), "key") == Some(key))
    else {
        return;
    };
    if controller.block_busy(node, SAVE_STEP) {
        return;
    }
    let create = current.get("isNew") == Some(&Value::Bool(true));
    let fields = draft_fields(env, schema, related, columns, create);
    let Some(shown) = fields.iter().find(|each| name_of(each) == field) else {
        return;
    };
    let value = if renderer_of(shown, types) == "rich_text" {
        crate::rich_text::control(&value)
    } else {
        value
    };
    let mut values = current
        .get("values")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let value = if renderer_of(shown, types) == "money" {
        // A failed read of the currencies is asked again.
        controller.need_currencies(io, [shown], types);
        let previous = values.get(field).cloned().unwrap_or(Value::Null);
        crate::fields::money_typed(env, shown, &previous, value)
    } else {
        value
    };
    values.insert(field.to_owned(), value.clone());
    let mut dirty = current.get("dirty").map(strings).unwrap_or_default();
    if !dirty.iter().any(|each| each == field) {
        dirty.push(field.to_owned());
    }
    let record = (!create)
        .then(|| row_record(controller, node, related, key))
        .flatten();
    let judged = judge(env, schema, types, record.as_ref(), &fields, &values);
    // The form's notice as soon as a field with a stored value stops applying (p8/13 R19).
    let notices: Vec<Value> = if judged.clears.is_empty() {
        Vec::new()
    } else {
        vec![Value::from(message(env, "blocks.form.notApplicable", &[]))]
    };
    // After a failed save, a change checks its cell again.
    let mut errors = current
        .get("errors")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if errors.contains_key(field) {
        match check(env, shown, types, &value, !create) {
            Some(text) => {
                errors.insert(field.to_owned(), Value::from(text));
            }
            None => {
                errors.remove(field);
            }
        }
    }
    current.insert("values".to_owned(), Value::Object(values));
    current.insert("dirty".to_owned(), Value::from(dirty));
    current.insert("notices".to_owned(), Value::Array(notices));
    current.insert("errors".to_owned(), Value::Object(errors));
    current.insert("field".to_owned(), Value::from(field));
    controller.set_local(io, node, "draft", Value::Object(current));
}

/// The open draft's write (R11, R12, R16): its checks first; `false` when it did not go (a check
/// failed or a write runs). A draft of a stored row that changed nothing closes with no write.
#[allow(clippy::too_many_arguments)]
fn save_row(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    related: &Related,
    schema: &Value,
    types: &FieldTypes,
    columns: &[Value],
    record_id: &str,
    key: &str,
) -> bool {
    let Some(mut current) = draft(controller, node) else {
        return false;
    };
    if current.get("key").and_then(Value::as_str) != Some(key)
        || controller.block_busy(node, SAVE_STEP)
    {
        return false;
    }
    let create = current.get("isNew") == Some(&Value::Bool(true));
    let fields = draft_fields(env, schema, related, columns, create);
    let values = current
        .get("values")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let dirty = current.get("dirty").map(strings).unwrap_or_default();
    let record = (!create)
        .then(|| row_record(controller, node, related, key))
        .flatten();
    if !create && dirty.is_empty() {
        close_draft(controller, io, node);
        return true;
    }
    let judged = judge(env, schema, types, record.as_ref(), &fields, &values);
    let mut errors = Map::new();
    for field in &judged.fields {
        let value = values.get(name_of(field)).unwrap_or(&Value::Null);
        if let Some(text) = check(env, field, types, value, !create) {
            errors.insert(name_of(field).to_owned(), Value::from(text));
        }
    }
    let mut row_errors = Vec::new();
    if errors.is_empty() {
        let mut merged = rule_values(env, schema, types, record.as_ref(), &judged.fields, &values);
        for name in &judged.off {
            merged.insert(name.clone(), Value::Null);
        }
        if create {
            merged.insert(related.field.clone(), Value::from(record_id));
        }
        let failures = failed_rules(env, schema, types, &merged, create);
        for failure in failures.iter().filter(|failure| failure.error) {
            match &failure.field {
                Some(field) if judged.fields.iter().any(|each| name_of(each) == field) => {
                    errors.insert(field.clone(), Value::from(failure.message.clone()));
                }
                _ => row_errors.push(Value::from(failure.message.clone())),
            }
        }
        if errors.is_empty() && row_errors.is_empty() {
            for failure in failures.iter().filter(|failure| !failure.error) {
                io.push(object([
                    ("kind", Value::from("toast")),
                    ("severity", Value::from("warning")),
                    ("text", Value::from(failure.message.clone())),
                ]));
            }
        }
    }
    if !errors.is_empty() || !row_errors.is_empty() {
        current.insert("errors".to_owned(), Value::Object(errors));
        current.insert("rowErrors".to_owned(), Value::Array(row_errors));
        controller.set_local(io, node, "draft", Value::Object(current));
        controller.set_local(io, node, "pendingOpen", Value::Null);
        return false;
    }
    let mut attributes = write_of(env, types, &judged.fields, &values, &dirty, !create);
    for name in &judged.clears {
        attributes.insert(name.clone(), Value::Null);
    }
    if create {
        attributes.insert(related.field.clone(), Value::from(record_id));
        let under = current
            .get("under")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if let (Some(parent), Some(under)) = (&related.grid.parent, &under) {
            attributes.insert(parent.clone(), Value::from(under.as_str()));
        }
        if let Some(order) = &related.grid.order {
            let roots = controller
                .local(node, "rows")
                .and_then(|document| document["data"].as_array())
                .cloned()
                .unwrap_or_default();
            let siblings: Vec<Value> = drawn(controller, node, related, &roots)
                .into_iter()
                .filter(|row| row.parent == under)
                .map(|row| row.record)
                .collect();
            let storage = field_named(schema, order)
                .and_then(|field| storage_of(field, types))
                .unwrap_or("integer");
            let positions: Vec<Position> = siblings
                .iter()
                .filter_map(|record| Position::read(field_value(record, order)?))
                .collect();
            let last = positions
                .iter()
                .cloned()
                .reduce(|a, b| if b.gt(&a) { b } else { a });
            let scale = scale_of(storage, &positions);
            attributes.insert(
                order.clone(),
                Position::after(last.as_ref(), storage, scale).wire(storage),
            );
        }
    } else if attributes.is_empty() {
        close_draft(controller, io, node);
        return true;
    }
    let collection = related.collection.as_str();
    let path = if create {
        format!("/api/{}", encode_component(collection))
    } else {
        format!(
            "/api/{}/{}",
            encode_component(collection),
            encode_component(key)
        )
    };
    let mut request = Request::post(
        path,
        record_write::body(
            collection,
            (!create).then_some(key),
            fields_of(schema),
            &attributes,
        ),
        REQUEST_TIMEOUT_MS,
    );
    if !create {
        request.method = "PATCH";
        if let Some(etag) = current.get("etag").and_then(Value::as_str) {
            request.headers.insert("If-Match".into(), Value::from(etag));
        }
    }
    current.insert("errors".to_owned(), object([]));
    current.insert("rowErrors".to_owned(), Value::Array(Vec::new()));
    controller.set_local(io, node, "draft", Value::Object(current.clone()));
    if !controller.block_http(io, node, SAVE_STEP, request) {
        current.insert(
            "rowErrors".to_owned(),
            Value::Array(vec![Value::from(message(env, "blocks.error.title", &[]))]),
        );
        controller.set_local(io, node, "draft", Value::Object(current));
        controller.set_local(io, node, "pendingOpen", Value::Null);
        return false;
    }
    true
}

/// Replaces a row of the page or a level with `record` (a write's answer, R12, R14).
fn replace_row(controller: &mut Controller, io: &mut Io, node: &str, record: &Value) {
    let Some(id) = str_of(record, "id") else {
        return;
    };
    if let Some(mut document) = controller.local(node, "rows").cloned() {
        let mut found = false;
        for row in document["data"].as_array_mut().into_iter().flatten() {
            if str_of(row, "id") == Some(id) {
                *row = record.clone();
                found = true;
            }
        }
        if found {
            controller.set_local(io, node, "rows", document);
            return;
        }
    }
    for local in ["levels", "shownLevels"] {
        let Some(mut levels) = controller
            .local(node, local)
            .filter(|levels| levels.is_array())
            .cloned()
        else {
            continue;
        };
        for entry in levels.as_array_mut().into_iter().flatten() {
            for doc in entry["docs"].as_array_mut().into_iter().flatten() {
                for row in doc["data"].as_array_mut().into_iter().flatten() {
                    if str_of(row, "id") == Some(id) {
                        *row = record.clone();
                    }
                }
            }
        }
        controller.set_local(io, node, local, levels);
    }
}

// ---- positions (R19, R20) ----

/// A position as the order field stores it: an exact scaled integer (integer and decimal) or a
/// float.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Position {
    /// A whole or decimal value as digits and its fraction digits.
    Exact(BigInt, u32),
    Float(f64),
}

fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::Number(number) => Some(number.to_string()),
        Value::String(text) => Some(text.trim().to_owned()),
        _ => None,
    }
}

impl Position {
    pub(crate) fn read(value: &Value) -> Option<Self> {
        let text = text_of(value)?;
        if text.contains(['e', 'E']) {
            return text
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .map(Self::Float);
        }
        let (negative, rest) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text.as_str()),
        };
        let (whole, fraction) = rest.split_once('.').unwrap_or((rest, ""));
        if whole.is_empty()
            || !whole.bytes().all(|b| b.is_ascii_digit())
            || !fraction.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let digits: BigInt = format!("{whole}{fraction}").parse().ok()?;
        let scale = u32::try_from(fraction.len()).ok()?;
        Some(Self::Exact(if negative { -digits } else { digits }, scale))
    }

    fn as_f64(&self) -> f64 {
        match self {
            Self::Float(n) => *n,
            Self::Exact(digits, scale) => {
                format!("{}e-{scale}", digits).parse::<f64>().unwrap_or(0.0)
            }
        }
    }

    /// The value scaled to `scale` fraction digits, rounded down.
    fn scaled(&self, scale: u32) -> BigInt {
        match self {
            Self::Exact(digits, own) => {
                if *own <= scale {
                    digits * BigInt::from(10u32).pow(scale - own)
                } else {
                    let divisor = BigInt::from(10u32).pow(own - scale);
                    floor_div(digits, &divisor)
                }
            }
            Self::Float(n) => {
                let text = format!("{:.*}", scale as usize, n.floor());
                Self::read(&Value::from(text)).map_or_else(|| BigInt::from(0), |p| p.scaled(scale))
            }
        }
    }

    pub(crate) fn gt(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Exact(_, a), Self::Exact(_, b)) => {
                let scale = (*a).max(*b);
                self.scaled(scale) > other.scaled(scale)
            }
            _ => self.as_f64() > other.as_f64(),
        }
    }

    /// The position after the last sibling, or the first one (R19).
    pub(crate) fn after(last: Option<&Self>, storage: &str, scale: u32) -> Self {
        match (last, storage) {
            (None, "float") => Self::Float(f64::from(GAP)),
            (None, _) => Self::Exact(BigInt::from(GAP) * BigInt::from(10u32).pow(scale), scale),
            (Some(last), "float") => Self::Float(last.as_f64() + f64::from(GAP)),
            (Some(last), _) => Self::Exact(
                last.scaled(scale) + BigInt::from(GAP) * BigInt::from(10u32).pow(scale),
                scale,
            ),
        }
    }

    /// The position before the first sibling (R19).
    pub(crate) fn before(first: &Self, storage: &str, scale: u32) -> Self {
        match storage {
            "float" => Self::Float(first.as_f64() - f64::from(GAP)),
            _ => Self::Exact(
                first.scaled(scale) - BigInt::from(GAP) * BigInt::from(10u32).pow(scale),
                scale,
            ),
        }
    }

    /// A value strictly between `low` and `high` (their midpoint rounded down to the storage),
    /// or `None` when none fits (R19, R20).
    pub(crate) fn between(low: &Self, high: &Self, storage: &str, scale: u32) -> Option<Self> {
        if storage == "float" {
            let (a, b) = (low.as_f64(), high.as_f64());
            let mid = a + (b - a) / 2.0;
            return (mid > a && mid < b).then_some(Self::Float(mid));
        }
        let (a, b) = (low.scaled(scale), high.scaled(scale));
        let mid = floor_div(&(&a + &b), &BigInt::from(2));
        // The scaled neighbours may round down onto each other: compare with the true values.
        let candidate = Self::Exact(mid, scale);
        (candidate.gt(low) && high.gt(&candidate)).then_some(candidate)
    }

    /// The value as the field's storage writes it.
    pub(crate) fn wire(&self, storage: &str) -> Value {
        match self {
            Self::Float(n) => crate::fields::json_number(*n),
            Self::Exact(digits, own) => {
                if storage == "decimal" {
                    let text = exact_text(digits, *own);
                    crate::fields::decimal_wire_value(&text, text.parse().unwrap_or(0.0))
                } else {
                    serde_json::from_str(&exact_text(&self.scaled(0), 0)).unwrap_or(Value::Null)
                }
            }
        }
    }
}

fn floor_div(a: &BigInt, b: &BigInt) -> BigInt {
    let q = a / b;
    if (a % b != BigInt::from(0)) && ((a < &BigInt::from(0)) != (b < &BigInt::from(0))) {
        q - 1
    } else {
        q
    }
}

fn exact_text(digits: &BigInt, scale: u32) -> String {
    let negative = digits < &BigInt::from(0);
    let mut text = if negative {
        (-digits).to_string()
    } else {
        digits.to_string()
    };
    let scale = scale as usize;
    if scale > 0 {
        while text.len() <= scale {
            text.insert(0, '0');
        }
        text.insert(text.len() - scale, '.');
    }
    if negative {
        text.insert(0, '-');
    }
    text
}

/// The fraction digits a position of `storage` keeps: none for an integer; for a decimal, the
/// most its siblings' values carry (the served definition names no scale, and a value the column
/// rounds would break the order); a float's is unused.
pub(crate) fn scale_of(storage: &str, positions: &[Position]) -> u32 {
    match storage {
        "decimal" => positions
            .iter()
            .map(|position| match position {
                Position::Exact(_, scale) => *scale,
                Position::Float(_) => 0,
            })
            .max()
            .unwrap_or(0),
        _ => 0,
    }
}

/// The writes of a renumbering (R20): from the last sibling in the new order up to the first,
/// each one's position `M + 1024 × i`, `M` the largest current position.
pub(crate) fn renumbering(
    order: &[(String, Option<Position>)],
    storage: &str,
    scale: u32,
) -> Vec<(String, Position)> {
    let top = order
        .iter()
        .filter_map(|(_, position)| position.clone())
        .reduce(|a, b| if b.gt(&a) { b } else { a });
    let mut writes = Vec::new();
    for (index, (key, _)) in order.iter().enumerate().rev() {
        let step = u32::try_from(index + 1).unwrap_or(u32::MAX);
        let position = match (&top, storage) {
            (Some(top), "float") => {
                Position::Float(top.as_f64() + f64::from(GAP) * f64::from(step))
            }
            (None, "float") => Position::Float(f64::from(GAP) * f64::from(step)),
            (top, _) => Position::Exact(
                top.as_ref()
                    .map_or_else(|| BigInt::from(0), |top| top.scaled(scale))
                    + BigInt::from(GAP) * BigInt::from(step) * BigInt::from(10u32).pow(scale),
                scale,
            ),
        };
        writes.push((key.clone(), position));
    }
    writes
}

// ---- the grid's context ----

/// What every grid event, answer and model reads: the list, its collection's definition, the
/// field types, the shown columns and the page's record.
pub(crate) struct Ctx<'a> {
    pub(crate) related: &'a Related,
    pub(crate) schema: Value,
    pub(crate) types: FieldTypes,
    pub(crate) columns: Vec<Value>,
    pub(crate) record: String,
    pub(crate) include: Option<String>,
    pub(crate) list_route: Option<String>,
}

fn roots(controller: &Controller, node: &str) -> Vec<Value> {
    controller
        .local(node, "rows")
        .and_then(|document| document["data"].as_array())
        .cloned()
        .unwrap_or_default()
}

fn writing(controller: &Controller, node: &str) -> bool {
    controller.block_busy(node, SAVE_STEP)
        || controller.block_busy(node, MOVE_STEP)
        || controller.block_busy(node, DELETE_STEP)
        || controller
            .local(node, "renumber")
            .is_some_and(Value::is_object)
}

/// Whether rows move, and why not (R21): `None` when moves are not offered at all.
fn reorder(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    ctx: &Ctx<'_>,
) -> Option<Result<(), String>> {
    let order = ctx.related.grid.order.as_deref()?;
    let field = field_named(&ctx.schema, order)?;
    if !object_permission(env, &ctx.related.collection).edit
        || !is_editable(field, &ctx.schema, env, true)
    {
        return None;
    }
    let one_page = controller
        .local(node, "rows")
        .and_then(|document| document["meta"]["page"]["totalPages"].as_u64())
        .unwrap_or(1)
        <= 1;
    let truncated = drawn(controller, node, ctx.related, &roots(controller, node))
        .iter()
        .any(|row| row.truncated);
    Some(if one_page && !truncated {
        Ok(())
    } else {
        Err(message(env, "blocks.related.reorderUnavailable", &[]))
    })
}

fn etag_of_record(record: &Value) -> Option<String> {
    record["attributes"]["updatedAt"].as_str().map(etag_of)
}

fn patch(
    collection: &str,
    id: &str,
    attributes: Map<String, Value>,
    etag: Option<&str>,
) -> Request {
    let body = object([(
        "data",
        object([
            ("type", Value::from(collection)),
            ("id", Value::from(id)),
            ("attributes", Value::Object(attributes)),
        ]),
    )]);
    let mut request = Request::post(
        format!(
            "/api/{}/{}",
            encode_component(collection),
            encode_component(id)
        ),
        body,
        REQUEST_TIMEOUT_MS,
    );
    request.method = "PATCH";
    if let Some(etag) = etag {
        request.headers.insert("If-Match".into(), Value::from(etag));
    }
    request
}

/// A move among siblings (R19–R21): one `PATCH` of the order field, or a renumbering.
fn move_row(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    ctx: &Ctx<'_>,
    key: &str,
    before: Option<&str>,
) {
    if !matches!(reorder(controller, env, node, ctx), Some(Ok(()))) || writing(controller, node) {
        return;
    }
    let Some(order) = ctx.related.grid.order.as_deref() else {
        return;
    };
    let rows = drawn(controller, node, ctx.related, &roots(controller, node));
    let Some(moved) = rows
        .iter()
        .find(|row| str_of(&row.record, "id") == Some(key))
    else {
        return;
    };
    let siblings: Vec<&Drawn> = rows
        .iter()
        .filter(|row| row.parent == moved.parent)
        .collect();
    let mut next: Vec<&Drawn> = siblings
        .iter()
        .copied()
        .filter(|row| str_of(&row.record, "id") != Some(key))
        .collect();
    let at = match before {
        Some(before) => match next
            .iter()
            .position(|row| str_of(&row.record, "id") == Some(before))
        {
            Some(at) => at,
            None => return,
        },
        None => next.len(),
    };
    next.insert(at, moved);
    let same = next
        .iter()
        .zip(siblings.iter())
        .all(|(a, b)| str_of(&a.record, "id") == str_of(&b.record, "id"));
    if same {
        return;
    }
    let storage = field_named(&ctx.schema, order)
        .and_then(|field| storage_of(field, &ctx.types))
        .unwrap_or("integer");
    let positions: Vec<Option<Position>> = next
        .iter()
        .map(|row| field_value(&row.record, order).and_then(Position::read))
        .collect();
    let known: Vec<Position> = positions.iter().flatten().cloned().collect();
    let scale = scale_of(storage, &known);
    let prev = at.checked_sub(1).map(|i| positions[i].clone());
    let after = positions.get(at + 1).cloned();
    let position = match (prev, after) {
        (None, None) => return,
        (None, Some(Some(high))) => Some(Position::before(&high, storage, scale)),
        (Some(Some(low)), None) => Some(Position::after(Some(&low), storage, scale)),
        (Some(Some(low)), Some(Some(high))) => Position::between(&low, &high, storage, scale),
        _ => None,
    };
    controller.set_local(io, node, "moveError", Value::Null);
    match position {
        Some(position) => {
            let mut attributes = Map::new();
            attributes.insert(order.to_owned(), position.wire(storage));
            let request = patch(
                &ctx.related.collection,
                key,
                attributes,
                etag_of_record(&moved.record).as_deref(),
            );
            controller.set_local(io, node, "moving", Value::from(key));
            if !controller.block_http(io, node, MOVE_STEP, request) {
                move_failed(controller, io, env, node, ctx, key, None);
            }
        }
        None => {
            let order_keys: Vec<(String, Option<Position>)> = next
                .iter()
                .zip(positions)
                .map(|(row, position)| {
                    (
                        str_of(&row.record, "id").unwrap_or_default().to_owned(),
                        position,
                    )
                })
                .collect();
            let queue: Vec<Value> = renumbering(&order_keys, storage, scale)
                .into_iter()
                .map(|(id, position)| {
                    let etag = next
                        .iter()
                        .find(|row| str_of(&row.record, "id") == Some(id.as_str()))
                        .and_then(|row| etag_of_record(&row.record));
                    object([
                        ("id", Value::from(id)),
                        ("position", position.wire(storage)),
                        ("etag", etag.map_or(Value::Null, Value::from)),
                    ])
                })
                .collect();
            controller.set_local(
                io,
                node,
                "renumber",
                object([("key", Value::from(key)), ("queue", Value::Array(queue))]),
            );
            send_renumber(controller, io, env, node, ctx);
        }
    }
}

/// The next write of a renumbering, each after the previous one answered (R20).
fn send_renumber(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    ctx: &Ctx<'_>,
) {
    let Some(mut renumber) = controller
        .local(node, "renumber")
        .filter(|value| value.is_object())
        .cloned()
    else {
        return;
    };
    let key = str_of(&renumber, "key").unwrap_or_default().to_owned();
    let Some(first) = renumber["queue"]
        .as_array()
        .and_then(|queue| queue.first())
        .cloned()
    else {
        controller.set_local(io, node, "renumber", Value::Null);
        reread(controller, io, env, node);
        return;
    };
    let Some(order) = ctx.related.grid.order.as_deref() else {
        return;
    };
    let mut attributes = Map::new();
    attributes.insert(order.to_owned(), first["position"].clone());
    let request = patch(
        &ctx.related.collection,
        str_of(&first, "id").unwrap_or_default(),
        attributes,
        str_of(&first, "etag"),
    );
    if let Some(queue) = renumber["queue"].as_array_mut() {
        queue.remove(0);
    }
    controller.set_local(io, node, "renumber", renumber);
    if !controller.block_http(io, node, MOVE_STEP, request) {
        move_failed(controller, io, env, node, ctx, &key, None);
    }
}

/// A move failed: the renumbering stops, the list reads again and the row shows the error.
fn move_failed(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    _ctx: &Ctx<'_>,
    key: &str,
    reply: Option<&Reply>,
) {
    let text = reply
        .and_then(|reply| str_of(&error_of(reply), "detail").map(str::to_owned))
        .unwrap_or_else(|| message(env, "blocks.error.title", &[]));
    controller.set_local(io, node, "renumber", Value::Null);
    controller.set_local(io, node, "moving", Value::Null);
    controller.set_local(
        io,
        node,
        "moveError",
        object([("key", Value::from(key)), ("text", Value::from(text))]),
    );
    reread(controller, io, env, node);
}

/// The list reads again: its page, its levels and its totals (R7).
fn reread(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    let props = controller.block_props(node).cloned().unwrap_or_default();
    crate::models::record_page::related_start(controller, io, env, node, &props);
}

/// The sibling keys of `key`: the previous one, and the one after the next (`moveDown`'s
/// `before`), in drawing order.
fn neighbours(
    controller: &Controller,
    node: &str,
    related: &Related,
    key: &str,
) -> Option<(Vec<String>, usize)> {
    let rows = drawn(controller, node, related, &roots(controller, node));
    let row = rows
        .iter()
        .find(|row| str_of(&row.record, "id") == Some(key))?;
    let siblings: Vec<String> = rows
        .iter()
        .filter(|each| each.parent == row.parent)
        .filter_map(|each| str_of(&each.record, "id").map(str::to_owned))
        .collect();
    let at = siblings.iter().position(|each| each == key)?;
    Some((siblings, at))
}

// ---- events ----

/// The grid's events on its `kn.related-list` (R10, R14, R16, R18, R21); `false` for one it does
/// not take.
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    ctx: &Ctx<'_>,
    name: &str,
    payload: &Value,
) -> bool {
    let key = payload
        .get("key")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let field = payload
        .get("field")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let related = ctx.related;
    match name {
        "editCell" => {
            let (Some(key), Some(field)) = (key, field) else {
                return true;
            };
            if controller.block_busy(node, SAVE_STEP) {
                return true;
            }
            match draft_key(controller, node) {
                Some(open) if open == key => {
                    if let Some(mut current) = draft(controller, node) {
                        current.insert("field".to_owned(), Value::from(field));
                        controller.set_local(io, node, "draft", Value::Object(current));
                    }
                }
                Some(open) => {
                    // R10: the open row saves first; the cell opens once it saved.
                    controller.set_local(
                        io,
                        node,
                        "pendingOpen",
                        object([
                            ("key", Value::from(key.as_str())),
                            ("field", Value::from(field.as_str())),
                        ]),
                    );
                    let sent = save_row(
                        controller,
                        io,
                        env,
                        node,
                        related,
                        &ctx.schema,
                        &ctx.types,
                        &ctx.columns,
                        &ctx.record,
                        &open,
                    );
                    if sent && draft(controller, node).is_none() {
                        // Nothing changed: no write, the cell opens now.
                        controller.set_local(io, node, "pendingOpen", Value::Null);
                        open_draft(
                            controller,
                            io,
                            env,
                            node,
                            related,
                            &ctx.schema,
                            &ctx.types,
                            &ctx.columns,
                            &key,
                            Some(&field),
                        );
                    }
                }
                None => {
                    open_draft(
                        controller,
                        io,
                        env,
                        node,
                        related,
                        &ctx.schema,
                        &ctx.types,
                        &ctx.columns,
                        &key,
                        Some(&field),
                    );
                }
            }
        }
        "cellChange" => {
            let (Some(key), Some(field)) = (key, field) else {
                return true;
            };
            let value = payload.get("value").cloned().unwrap_or(Value::Null);
            cell_change(
                controller,
                io,
                env,
                node,
                related,
                &ctx.schema,
                &ctx.types,
                &ctx.columns,
                &key,
                &field,
                value,
            );
        }
        "cellSearch" => {
            let (Some(key), Some(field)) = (key, field) else {
                return true;
            };
            if draft_key(controller, node).as_deref() != Some(key.as_str()) {
                return true;
            }
            let Some(target) = field_named(&ctx.schema, &field)
                .and_then(|field| str_of(&field["reference"], "target"))
                .map(str::to_owned)
            else {
                return true;
            };
            let text = payload
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default();
            record_form::reference_search(
                controller,
                io,
                node,
                (&target, None),
                &field,
                text,
                &Value::Null,
            );
        }
        "saveRow" => {
            if let Some(key) = key {
                save_row(
                    controller,
                    io,
                    env,
                    node,
                    related,
                    &ctx.schema,
                    &ctx.types,
                    &ctx.columns,
                    &ctx.record,
                    &key,
                );
            }
        }
        "cancelRow" => {
            if key.is_some()
                && key == draft_key(controller, node)
                && !controller.block_busy(node, SAVE_STEP)
            {
                controller.set_local(io, node, "pendingOpen", Value::Null);
                close_draft(controller, io, node);
            }
        }
        "keepEditing" => controller.set_local(io, node, "conflict", Value::Null),
        "reloadRow" => {
            let Some(key) = key.filter(|key| {
                controller.local(node, "conflict").and_then(Value::as_str) == Some(key.as_str())
            }) else {
                return true;
            };
            let path = format!(
                "/api/{}/{}",
                encode_component(&related.collection),
                encode_component(&key)
            );
            controller.block_http(
                io,
                node,
                RELOAD_STEP,
                Request::get(path, Vec::new(), REQUEST_TIMEOUT_MS),
            );
        }
        "addRow" => {
            if !can_add(env, &ctx.schema, related) || controller.block_busy(node, SAVE_STEP) {
                return true;
            }
            let under = payload
                .get("under")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if under.is_some() && related.grid.parent.is_none() {
                return true;
            }
            if let Some(open) = draft_key(controller, node) {
                controller.set_local(
                    io,
                    node,
                    "pendingOpen",
                    object([
                        ("add", Value::Bool(true)),
                        ("under", under.clone().map_or(Value::Null, Value::from)),
                    ]),
                );
                let sent = save_row(
                    controller,
                    io,
                    env,
                    node,
                    related,
                    &ctx.schema,
                    &ctx.types,
                    &ctx.columns,
                    &ctx.record,
                    &open,
                );
                if !(sent && draft(controller, node).is_none()) {
                    return true;
                }
                controller.set_local(io, node, "pendingOpen", Value::Null);
            }
            open_new(
                controller,
                io,
                env,
                node,
                related,
                &ctx.schema,
                &ctx.types,
                &ctx.columns,
                under.as_deref(),
            );
        }
        "delete" => {
            let Some(key) = key else {
                return true;
            };
            if !related.grid.delete || !object_permission(env, &related.collection).delete {
                return true;
            }
            let Some(record) = row_record(controller, node, related, &key) else {
                return true;
            };
            controller.set_local(
                io,
                node,
                "deleting",
                object([
                    ("id", Value::from(key)),
                    ("stage", Value::from("confirm")),
                    (
                        "etag",
                        etag_of_record(&record).map_or(Value::Null, Value::from),
                    ),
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
            let id = str_of(&deleting, "id").unwrap_or_default();
            let mut request = Request::get(
                format!(
                    "/api/{}/{}",
                    encode_component(&related.collection),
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
            if let Some(etag) = str_of(&deleting, "etag") {
                request.headers.insert("If-Match".into(), Value::from(etag));
            }
            let mut kept = deleting.clone();
            kept["error"] = Value::Null;
            controller.set_local(io, node, "deleting", kept);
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
        "move" => {
            if let Some(key) = key {
                let before = payload
                    .get("before")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                move_row(controller, io, env, node, ctx, &key, before.as_deref());
            }
        }
        "moveUp" | "moveDown" => {
            let Some(key) = key else {
                return true;
            };
            let Some((siblings, at)) = neighbours(controller, node, related, &key) else {
                return true;
            };
            let before = if name == "moveUp" {
                match at.checked_sub(1) {
                    Some(previous) => Some(siblings[previous].clone()),
                    None => return true,
                }
            } else {
                if at + 1 >= siblings.len() {
                    return true;
                }
                siblings.get(at + 2).cloned()
            };
            move_row(controller, io, env, node, ctx, &key, before.as_deref());
        }
        _ => return false,
    }
    true
}

// ---- answers ----

/// A grid step's answer; `false` for a step it does not own. `Some(false)` from a level means
/// its `include` was refused: the caller reads everything again without it.
pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    ctx: &Ctx<'_>,
    step: &str,
    reply: &Reply,
) -> Option<bool> {
    if let Some(rest) = step.strip_prefix(LEVEL_STEP) {
        let (level, batch) = rest.split_once(':')?;
        let (level, batch) = (level.parse::<usize>().ok()?, batch.parse::<usize>().ok()?);
        return Some(level_answered(
            controller,
            io,
            env,
            node,
            ctx.related,
            &ctx.record,
            ctx.include.as_deref(),
            level.max(1),
            batch,
            reply,
        ));
    }
    if record_form::is_search_step(step) {
        record_form::search_answered(controller, io, node, step, reply);
        return Some(true);
    }
    match step {
        TOTALS_STEP => totals_answered(controller, io, node, reply),
        SAVE_STEP => save_answered(controller, io, env, node, ctx, reply),
        RELOAD_STEP => {
            if let Some(record) = reply
                .ok_body()
                .map(|body| body["data"].clone())
                .filter(Value::is_object)
            {
                replace_row(controller, io, node, &record);
            }
            controller.set_local(io, node, "pendingOpen", Value::Null);
            close_draft(controller, io, node);
        }
        DELETE_STEP => delete_answered(controller, io, env, node, reply),
        MOVE_STEP => {
            let key = controller
                .local(node, "renumber")
                .and_then(|renumber| str_of(renumber, "key"))
                .or_else(|| controller.local(node, "moving").and_then(Value::as_str))
                .unwrap_or_default()
                .to_owned();
            if reply.ok_body().is_none() {
                move_failed(controller, io, env, node, ctx, &key, Some(reply));
            } else if controller
                .local(node, "renumber")
                .is_some_and(Value::is_object)
            {
                send_renumber(controller, io, env, node, ctx);
            } else {
                controller.set_local(io, node, "moving", Value::Null);
                reread(controller, io, env, node);
            }
        }
        _ => return None,
    }
    Some(true)
}

fn save_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    ctx: &Ctx<'_>,
    reply: &Reply,
) {
    let Some(mut current) = draft(controller, node) else {
        return;
    };
    let key = current
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if let Some(body) = reply.ok_body() {
        if let Some(record) = Some(&body["data"]).filter(|data| data.is_object()) {
            replace_row(controller, io, node, record);
        }
        close_draft(controller, io, node);
        controller.record_written(io);
        let pending = controller.local(node, "pendingOpen").cloned();
        controller.set_local(io, node, "pendingOpen", Value::Null);
        match pending {
            Some(pending) if pending["add"] == Value::Bool(true) => {
                let under = str_of(&pending, "under").map(str::to_owned);
                open_new(
                    controller,
                    io,
                    env,
                    node,
                    ctx.related,
                    &ctx.schema,
                    &ctx.types,
                    &ctx.columns,
                    under.as_deref(),
                );
            }
            Some(pending) if pending.is_object() => {
                if let (Some(key), Some(field)) =
                    (str_of(&pending, "key"), str_of(&pending, "field"))
                {
                    let (key, field) = (key.to_owned(), field.to_owned());
                    open_draft(
                        controller,
                        io,
                        env,
                        node,
                        ctx.related,
                        &ctx.schema,
                        &ctx.types,
                        &ctx.columns,
                        &key,
                        Some(&field),
                    );
                }
            }
            _ => {}
        }
        reread(controller, io, env, node);
        return;
    }
    controller.set_local(io, node, "pendingOpen", Value::Null);
    let create = current.get("isNew") == Some(&Value::Bool(true));
    let cells: Vec<String> = draft_fields(env, &ctx.schema, ctx.related, &ctx.columns, create)
        .iter()
        .map(|field| name_of(field).to_owned())
        .collect();
    let mut errors = Map::new();
    let mut row_errors: Vec<Value> = Vec::new();
    match record_write::save_error(reply) {
        SaveError::Stale => {
            controller.set_local(io, node, "conflict", Value::from(key));
        }
        SaveError::Fields { fields, summary } => {
            row_errors.extend(summary.into_iter().map(Value::from));
            for (name, messages) in fields {
                let text: Vec<&str> = messages
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                if cells.contains(&name) {
                    errors.insert(name, Value::from(text.join(" ")));
                } else {
                    row_errors.extend(text.into_iter().map(Value::from));
                }
            }
        }
        SaveError::ReadOnly | SaveError::Other(_) => {
            let error = error_of(reply);
            row_errors.push(Value::from(
                str_of(&error, "detail")
                    .map(str::to_owned)
                    .unwrap_or_else(|| message(env, "blocks.error.title", &[])),
            ));
        }
    }
    current.insert("errors".to_owned(), Value::Object(errors));
    current.insert("rowErrors".to_owned(), Value::Array(row_errors));
    controller.set_local(io, node, "draft", Value::Object(current));
}

fn delete_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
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
        if draft_key(controller, node).as_deref() == str_of(&deleting, "id") {
            close_draft(controller, io, node);
        }
        reread(controller, io, env, node);
        return;
    }
    let error = error_of(reply);
    if error["status"] == 409
        && str_of(&error, "code") == Some("CONFIRMATION_REQUIRED")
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
    let mut failed = deleting;
    failed["error"] = error;
    controller.set_local(io, node, "deleting", failed);
}

// ---- the model (R22, R23) ----

/// The grid's rows and parts, on a ready related list's model.
#[allow(clippy::too_many_arguments)]
pub(crate) fn model(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    ctx: &Ctx<'_>,
    model: &mut Value,
    references: &References,
    cells_of: &dyn Fn(&Value) -> (Value, Vec<Value>),
) {
    let related = ctx.related;
    let schema = &ctx.schema;
    let types = &ctx.types;
    let edits: Vec<bool> = ctx
        .columns
        .iter()
        .map(|column| related.grid.edit && cell_editable(env, schema, related, column, false))
        .collect();
    if let Some(columns) = model["columns"].as_array_mut() {
        for (column, editable) in columns.iter_mut().zip(&edits) {
            if *editable {
                column["editable"] = Value::Bool(true);
            }
        }
    }
    let add = can_add(env, schema, related);
    let reorder = reorder(controller, env, node, ctx);
    let reorder_ok = matches!(reorder, Some(Ok(())));
    let deletes = related.grid.delete && object_permission(env, &related.collection).delete;
    let current = draft(controller, node);
    let open_key = current
        .as_ref()
        .and_then(|draft| draft.get("key"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let conflict = controller.local(node, "conflict").and_then(Value::as_str);
    let move_error = controller
        .local(node, "moveError")
        .filter(|value| value.is_object());
    let busy = controller.block_busy(node, SAVE_STEP);
    let label = |key: &str| object([("label", Value::from(message(env, key, &[])))]);
    let rows = drawn(controller, node, related, &roots(controller, node));
    let row_keys: Vec<String> = rows
        .iter()
        .map(|row| str_of(&row.record, "id").unwrap_or_default().to_owned())
        .collect();
    let mut out: Vec<Value> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let key = row_keys[index].as_str();
        let (link, cells) = cells_of(&row.record);
        let mut value = object([
            ("key", Value::from(key)),
            ("link", link),
            ("cells", Value::Array(cells)),
        ]);
        if related.grid.parent.is_some() {
            value["depth"] = Value::from(row.depth);
            if let Some(parent) = &row.parent {
                value["parent"] = Value::from(parent.as_str());
            }
        }
        let off = row_not_applying(env, schema, types, &row.record);
        let off: Vec<String> = off
            .into_iter()
            .filter(|name| ctx.columns.iter().any(|column| name_of(column) == name))
            .collect();
        if !off.is_empty() {
            value["notApplicable"] = Value::from(off);
        }
        if open_key.as_deref() == Some(key)
            && let Some(current) = &current
        {
            value["editing"] = editing(
                controller,
                env,
                node,
                ctx,
                current,
                Some(&row.record),
                references,
                busy,
            );
        }
        if conflict == Some(key) {
            value["conflict"] = conflict_model(env);
        }
        if let Some(error) = move_error.filter(|error| str_of(error, "key") == Some(key)) {
            value["error"] = error["text"].clone();
        }
        let mut actions = Map::new();
        if deletes {
            actions.insert("delete".to_owned(), label("blocks.related.delete"));
        }
        if add && related.grid.parent.is_some() && row.depth < related.grid.max_depth {
            actions.insert("addUnder".to_owned(), label("blocks.related.addUnder"));
        }
        if reorder_ok {
            let siblings: Vec<&str> = rows
                .iter()
                .zip(&row_keys)
                .filter(|(each, _)| each.parent == row.parent)
                .map(|(_, key)| key.as_str())
                .collect();
            let at = siblings.iter().position(|each| *each == key).unwrap_or(0);
            if at > 0 {
                actions.insert("moveUp".to_owned(), label("blocks.related.moveUp"));
            }
            if at + 1 < siblings.len() {
                actions.insert("moveDown".to_owned(), label("blocks.related.moveDown"));
            }
        }
        if !actions.is_empty() {
            value["actions"] = Value::Object(actions);
        }
        if row.truncated {
            value["childrenTruncated"] = object([
                (
                    "text",
                    Value::from(message(env, "blocks.related.childrenTruncated", &[])),
                ),
                (
                    "link",
                    record_list::link_with_query(
                        env,
                        ctx.list_route.as_deref(),
                        Map::from_iter([(
                            "collection".to_owned(),
                            Value::from(related.collection.as_str()),
                        )]),
                        crate::query::reference_query(&related.field, &ctx.record),
                    ),
                ),
            ]);
        }
        out.push(value);
    }
    // The new row's draft: at the end of the roots, or after the last descendant of its parent.
    if let Some(current) = current
        .as_ref()
        .filter(|draft| draft.get("isNew") == Some(&Value::Bool(true)))
    {
        let under = current.get("under").and_then(Value::as_str);
        let (at, depth) = match under {
            None => (out.len(), 0),
            Some(under) => match rows
                .iter()
                .position(|row| str_of(&row.record, "id") == Some(under))
            {
                Some(start) => {
                    let depth = rows[start].depth;
                    let end = rows[start + 1..]
                        .iter()
                        .position(|row| row.depth <= depth)
                        .map_or(rows.len(), |offset| start + 1 + offset);
                    (end, depth + 1)
                }
                None => (out.len(), 0),
            },
        };
        let key = current
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let blank: Vec<Value> = ctx
            .columns
            .iter()
            .map(|_| object([("text", Value::from(""))]))
            .collect();
        let mut value = object([
            ("key", Value::from(key)),
            ("link", Value::Null),
            ("cells", Value::Array(blank)),
            ("draft", Value::Bool(true)),
            (
                "editing",
                editing(controller, env, node, ctx, current, None, references, busy),
            ),
        ]);
        if related.grid.parent.is_some() {
            value["depth"] = Value::from(depth);
            if let Some(under) = under {
                value["parent"] = Value::from(under);
            }
        }
        if conflict == Some(key) {
            value["conflict"] = conflict_model(env);
        }
        out.insert(at, value);
        model.as_object_mut().map(|model| model.remove("emptyText"));
    }
    model["rows"] = Value::Array(out);
    if add {
        model["add"] = object([
            (
                "label",
                Value::from(message(env, "blocks.related.add", &[])),
            ),
            ("under", Value::Bool(related.grid.parent.is_some())),
        ]);
    }
    match reorder {
        Some(Ok(())) => model["reorder"] = object([("available", Value::Bool(true))]),
        Some(Err(reason)) => {
            model["reorder"] = object([
                ("available", Value::Bool(false)),
                ("reason", Value::from(reason)),
            ]);
        }
        None => {}
    }
    if !related.grid.totals.is_empty() {
        model["totals"] = totals_model(controller, env, node, ctx);
    }
    if let Some(deleting) = deleting_model(controller, env, node) {
        model["deleting"] = deleting;
    }
    if add || edits.iter().any(|each| *each) {
        model["labels"] = object([
            (
                "save",
                Value::from(message(env, "blocks.related.save", &[])),
            ),
            (
                "cancel",
                Value::from(message(env, "blocks.related.cancel", &[])),
            ),
        ]);
    }
}

fn conflict_model(env: &Env<'_>) -> Value {
    let text = |key: &str| Value::from(message(env, key, &[]));
    object([
        ("title", text("blocks.conflict.title")),
        ("description", text("blocks.conflict.description")),
        ("keepEditing", text("blocks.conflict.keep")),
        ("reload", text("blocks.conflict.reload")),
    ])
}

/// An open draft as the model shows it: the form's control of each cell (R9).
#[allow(clippy::too_many_arguments)]
fn editing(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    ctx: &Ctx<'_>,
    current: &Map<String, Value>,
    record: Option<&Value>,
    references: &References,
    busy: bool,
) -> Value {
    let create = current.get("isNew") == Some(&Value::Bool(true));
    let fields = draft_fields(env, &ctx.schema, ctx.related, &ctx.columns, create);
    let values = current
        .get("values")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let errors = current
        .get("errors")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let judged = judge(env, &ctx.schema, &ctx.types, record, &fields, &values);
    let mut cells = Map::new();
    for field in &judged.fields {
        let name = name_of(field);
        let stored = record.and_then(|record| {
            let id = values.get(name).and_then(Value::as_str)?;
            (field_value(record, name).and_then(Value::as_str) == Some(id))
                .then(|| {
                    crate::display::reference_of(references, field, record)
                        .map(|reference| reference.label)
                })
                .flatten()
        });
        cells.insert(
            name.to_owned(),
            control_of(
                controller,
                env,
                node,
                field,
                &ctx.types,
                &Control {
                    values: &values,
                    error: errors.get(name).and_then(Value::as_str),
                    busy,
                    stored_record: !create,
                    stored_label: stored,
                },
            ),
        );
    }
    let mut out = object([
        ("cells", Value::Object(cells)),
        (
            "errors",
            current
                .get("rowErrors")
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new())),
        ),
        (
            "notices",
            current
                .get("notices")
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new())),
        ),
        ("busy", Value::Bool(busy)),
    ]);
    if let Some(field) = current.get("field").and_then(Value::as_str) {
        out["field"] = Value::from(field);
    }
    out
}

/// The totals row (R6, R22): a measure under its field's column, `count` in the first cell.
fn totals_model(controller: &Controller, env: &Env<'_>, node: &str, ctx: &Ctx<'_>) -> Value {
    let status = controller
        .local(node, "totalsStatus")
        .and_then(Value::as_str)
        .unwrap_or("loading");
    let mut cells: Vec<Value> = vec![Value::Null; ctx.columns.len()];
    let mut out = object([("status", Value::from(status))]);
    if status == "error" {
        out["error"] = Value::from(message(env, "blocks.related.totalsFailed", &[]));
    }
    let document = controller
        .local(node, "totals")
        .filter(|_| status == "ready");
    let attributes = document.map(|document| &document["data"]["attributes"]);
    let group = attributes
        .and_then(|attributes| attributes["groups"].as_array())
        .and_then(|groups| groups.first());
    let count = group
        .and_then(|group| group["count"].as_u64())
        .or_else(|| attributes.and_then(|attributes| attributes["total"].as_u64()));
    if let Some(attributes) = attributes {
        for (measure, field) in &ctx.related.grid.totals {
            let Some(field) = field else {
                continue;
            };
            let Some(column) = ctx
                .columns
                .iter()
                .position(|column| name_of(column) == field)
            else {
                continue;
            };
            if field_visibility(env, &ctx.related.collection, field) == "HIDDEN" {
                continue;
            }
            let value = group.map_or(Value::Null, |group| group[measure][field].clone());
            let definition = &ctx.columns[column];
            let synthetic = object([
                ("id", Value::from("")),
                (
                    "attributes",
                    Value::Object(Map::from_iter([(field.clone(), value)])),
                ),
            ]);
            cells[column] = field_display(
                env,
                "app",
                definition,
                &synthetic,
                &ctx.types,
                &References::new(),
                false,
                false,
                Some(&ctx.schema),
            );
        }
        let _ = attributes;
        if ctx
            .related
            .grid
            .totals
            .iter()
            .any(|(measure, _)| measure == "count")
        {
            out["count"] = object([(
                "text",
                Value::from(message(
                    env,
                    "blocks.related.count",
                    &[("count", Value::from(count.unwrap_or(0)))],
                )),
            )]);
        }
    }
    out["cells"] = Value::Array(cells);
    out
}

/// The columns the list shows: with `create` and no `columns`, the default columns gain every
/// field a caller must supply (R2), but `field`, `parentField` and `orderField`, which the grid
/// fills.
pub(crate) fn must_supply_columns(
    schema: &Value,
    env: &Env<'_>,
    related: &Related,
    mut shown: Vec<Value>,
) -> Vec<Value> {
    if !related.grid.create || related.columns.is_some() {
        return shown;
    }
    let filled = [
        Some(related.field.as_str()),
        related.grid.parent.as_deref(),
        related.grid.order.as_deref(),
    ];
    for field in crate::fields::readable_fields(schema, env) {
        let name = name_of(field);
        let must = field["required"] == Value::Bool(true)
            && field.get("default").is_none_or(Value::is_null)
            && field["systemMaintained"] != Value::Bool(true)
            && field["computed"] != Value::Bool(true);
        if must
            && !filled.contains(&Some(name))
            && !shown.iter().any(|column| name_of(column) == name)
        {
            shown.push(field.clone());
        }
    }
    shown
}
