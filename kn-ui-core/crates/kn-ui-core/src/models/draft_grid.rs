//! The draft grid (kn-dev spec p8/32): a `kn.related-list` whose nearest record ancestor is a
//! `kn.record-form`. Its rows are drafts: nothing is read but definitions (and a reference
//! search), nothing is written until the form saves them with their parent as one atomic request
//! (`record_form::submit`).
//!
//! The drafts are the form's state, so a grid a wizard step stops showing keeps them: `lines`
//! (`{<list>: [{key, under, errors, rowErrors, notChecked, labels, defaults}]}`), each row's
//! `line:<key>:{values, derived, deriveWaiting, lookups}`, `lineSeq` (the last row key),
//! `lineOpen` (`{<list>: {key, field, before}}`, the row being edited), `lineProblems`
//! (`{<list>: text}`) and `dirtyLines` (the keys of the rows typed in, for the unsaved guard).
//! The list node keeps only its reference searches, `ready` and `failed`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::controller::{Catalog, Controller, Env, Resolved};
use crate::display::{Reference, References, field_display, message};
use crate::fields::{
    Converted, FieldTypes, collection_label, companion_attribute, companions_of, field_label,
    field_named, from_control_value, name_of, object_permission, renderer_of, storage_of,
    to_control_value,
};
use crate::io::{Io, Reply};
use crate::json::{object, str_of};
use crate::models::line_grid::{Position, can_add, cell_editable, judge, scale_of};
use crate::models::record_detail::{KEY as DETAIL_KEY, collection_of};
use crate::models::record_form::{self, Control, control_of, local_object, local_strings};
use crate::models::record_page::{RELATED_KEY, Related, related_of, shown_columns};
use kn_value_format::{Decimal, Rounding};

/// `atomic.max-operations`' default (kn-dev spec p8/32 R18).
const MAX_OPERATIONS: u64 = 100;
const MAX_OPERATIONS_SETTING: &str = "atomic.max-operations";
/// The start of a row's locals and steps on the form.
pub(crate) const ROW_PREFIX: &str = "line:";
const AVERAGE_DIGITS: u32 = 6;

fn row_prefix(key: &str) -> String {
    format!("{ROW_PREFIX}{key}:")
}

/// The form a related list is a draft grid of: its nearest record ancestor, when that is a
/// `kn.record-form`.
pub(crate) fn form_of(controller: &Controller, node: &str) -> Option<String> {
    let ancestor = controller.ancestor(node, &[DETAIL_KEY, record_form::KEY])?;
    let key = controller
        .node(&ancestor)
        .and_then(|definition| str_of(definition, "type"));
    (key == Some(record_form::KEY)).then_some(ancestor)
}

/// Whether the form edits a record (R3): it names one.
fn edits(controller: &Controller, form: &str) -> bool {
    controller
        .block_props(form)
        .and_then(|props| props.get("id"))
        .and_then(Value::as_str)
        .is_some_and(|id| !id.is_empty())
}

/// The list's props: as projected, else (a grid not shown now) its definition's, bindings
/// resolved.
fn props_of(controller: &Controller, env: &Env<'_>, list: &str) -> Map<String, Value> {
    if let Some(props) = controller.block_props(list) {
        return props.clone();
    }
    controller
        .node(list)
        .and_then(|definition| definition["props"].as_object())
        .into_iter()
        .flatten()
        .filter_map(|(name, value)| match controller.resolve(value, env) {
            Resolved::Value(value) => Some((name.clone(), value)),
            _ => None,
        })
        .collect()
}

/// One grid with what reading its rows needs.
struct Grid {
    form: String,
    list: String,
    related: Related,
    schema: Value,
    types: FieldTypes,
    columns: Vec<Value>,
}

impl Grid {
    fn zone<'a>(&'a self, env: &Env<'a>) -> &'a str {
        str_of(&self.schema, "formulaTimeZone").unwrap_or(env.time_zone)
    }

    /// The fields a row holds a control for, in column order.
    fn editable(&self, env: &Env<'_>) -> Vec<Value> {
        self.columns
            .iter()
            .filter(|column| cell_editable(env, &self.schema, &self.related, column, true))
            .cloned()
            .collect()
    }

    /// The fields a row holds a value of: the editable ones and the derived ones it previews.
    fn held(&self, env: &Env<'_>) -> Vec<Value> {
        self.columns
            .iter()
            .filter(|column| {
                record_form::is_fixed(column)
                    || cell_editable(env, &self.schema, &self.related, column, true)
            })
            .cloned()
            .collect()
    }

    fn offered(&self, env: &Env<'_>) -> bool {
        can_add(env, &self.schema, &self.related)
    }

    fn title(&self) -> String {
        self.related
            .title
            .clone()
            .unwrap_or_else(|| collection_label(&self.schema))
    }
}

/// The grid of `list`, once its collection's definition and the field types are read.
fn grid_of(controller: &Controller, env: &Env<'_>, form: &str, list: &str) -> Option<Grid> {
    let related = related_of(&props_of(controller, env, list))?;
    let schema = controller.schema_of(&related.collection)?.clone();
    let types = controller.known_field_types();
    // The reference to the parent, the self lookup and the position are the grid's to fill.
    let filled = [
        Some(related.field.as_str()),
        related.grid.parent.as_deref(),
        related.grid.order.as_deref(),
    ];
    let columns = shown_columns(&schema, env, &related)
        .into_iter()
        .filter(|column| !filled.contains(&Some(name_of(column))))
        .collect();
    Some(Grid {
        form: form.to_owned(),
        list: list.to_owned(),
        related,
        schema,
        types,
        columns,
    })
}

// ---- where the grids are ----

/// A draft grid placed under a form, in the order the grids are drawn.
struct Placed {
    list: String,
    /// Not hidden by a `visible` or `visibleWhen` of its own or of an ancestor.
    shown: bool,
}

fn placed(controller: &Controller, env: &Env<'_>, form: &str) -> Vec<Placed> {
    fn walk(
        controller: &Controller,
        env: &Env<'_>,
        node: &Value,
        shown: bool,
        depth: usize,
        out: &mut Vec<Placed>,
    ) {
        if depth >= crate::check::MAX_WALK_DEPTH {
            return;
        }
        let Some(slots) = node["slots"].as_object() else {
            return;
        };
        // The order a form draws them in, whatever order the definition's members are kept in.
        let drawn = ["children", "header", "sections", "lines"];
        let others = slots.keys().filter(|name| !drawn.contains(&name.as_str()));
        for name in drawn
            .iter()
            .map(|name| (*name).to_owned())
            .chain(others.cloned())
        {
            for child in slots
                .get(&name)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let shown = shown
                    && matches!(
                        controller.visibility(child, env),
                        Resolved::Value(Value::Bool(true))
                    );
                match str_of(child, "type") {
                    Some(DETAIL_KEY | record_form::KEY) => {}
                    Some(RELATED_KEY) => out.push(Placed {
                        list: str_of(child, "id").unwrap_or_default().to_owned(),
                        shown,
                    }),
                    _ => walk(controller, env, child, shown, depth + 1, out),
                }
            }
        }
    }
    let mut out = Vec::new();
    if let Some(definition) = controller.node(form) {
        walk(controller, env, definition, true, 0, &mut out);
    }
    out
}

// ---- the kept rows ----

/// The form's draft lines for a rebuild of its view (kn-dev spec p2/46 R40a), without the fields
/// `secret` names of a list: every name [`give_lines`] writes back. What the lookups read is left
/// off: the next derivation that needs one reads it again.
pub(crate) fn kept_lines(
    locals: &Map<String, Value>,
    secret: impl Fn(&str, &str) -> bool,
) -> Value {
    let mut kept: Map<String, Value> = ["lines", "lineSeq", "dirtyLines"]
        .into_iter()
        .filter_map(|name| Some((name.to_owned(), locals.get(name)?.clone())))
        .collect();
    for (list, rows) in locals
        .get("lines")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        for row in rows.as_array().into_iter().flatten() {
            let prefix = row_prefix(key_of(row));
            for (name, value) in locals.iter().filter(|(name, _)| name.starts_with(&prefix)) {
                let part = &name[prefix.len()..];
                if matches!(part, "lookups" | "deriveWaiting") {
                    continue;
                }
                let mut value = value.clone();
                if part == "values"
                    && let Some(values) = value.as_object_mut()
                {
                    values.retain(|field, _| !secret(list, field));
                }
                kept.insert(name.clone(), value);
            }
        }
    }
    Value::Object(kept)
}

/// The lines [`kept_lines`] kept, back on the form, each of a grid the view still has.
pub(crate) fn give_lines(controller: &mut Controller, io: &mut Io, form: &str, kept: &Value) {
    for (name, value) in kept.as_object().into_iter().flatten() {
        let mut value = value.clone();
        if name == "lines"
            && let Some(lists) = value.as_object_mut()
        {
            lists.retain(|list, _| form_of(controller, list).as_deref() == Some(form));
        }
        controller.set_local(io, form, name, value);
    }
}

fn rows_of(controller: &Controller, form: &str, list: &str) -> Vec<Value> {
    controller
        .local(form, "lines")
        .and_then(|lines| lines[list].as_array())
        .cloned()
        .unwrap_or_default()
}

fn keep_rows(controller: &mut Controller, io: &mut Io, form: &str, list: &str, rows: Vec<Value>) {
    let mut lines = local_object(controller, form, "lines");
    lines.insert(list.to_owned(), Value::Array(rows));
    controller.set_local(io, form, "lines", Value::Object(lines));
}

fn key_of(row: &Value) -> &str {
    str_of(row, "key").unwrap_or_default()
}

fn under_of(row: &Value) -> Option<&str> {
    str_of(row, "under")
}

fn values_of(controller: &Controller, form: &str, key: &str) -> Map<String, Value> {
    local_object(controller, form, &format!("{}values", row_prefix(key)))
}

fn row_count(controller: &Controller, form: &str) -> u64 {
    local_object(controller, form, "lines")
        .values()
        .map(|rows| rows.as_array().map_or(0, Vec::len) as u64)
        .sum()
}

/// The most operations one save takes, the parent's among them (R18).
fn max_operations(env: &Env<'_>) -> u64 {
    env.setting(MAX_OPERATIONS_SETTING)
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
        .unwrap_or(MAX_OPERATIONS)
}

fn full(controller: &Controller, env: &Env<'_>, form: &str) -> bool {
    1 + row_count(controller, form) >= max_operations(env)
}

/// The rows in drawing order with their depth: each root, then its descendants depth first.
fn ordered(rows: &[Value]) -> Vec<(usize, u64)> {
    fn walk(rows: &[Value], under: Option<&str>, depth: u64, out: &mut Vec<(usize, u64)>) {
        for (index, row) in rows.iter().enumerate() {
            if under_of(row) == under {
                out.push((index, depth));
                if depth < 16 {
                    walk(rows, Some(key_of(row)), depth + 1, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(rows, None, 0, &mut out);
    out
}

/// Whether the user has typed in the row itself: some value is not the field's default (R7).
fn typed(controller: &Controller, form: &str, grid: &Grid, env: &Env<'_>, row: &Value) -> bool {
    let values = values_of(controller, form, key_of(row));
    grid.editable(env).iter().any(|field| {
        let name = name_of(field);
        values.get(name).is_some_and(|value| {
            row["defaults"]
                .get(name)
                .is_none_or(|default| default != value)
        })
    })
}

/// The keys of the rows that are not blank: typed in, or with a descendant typed in (R7).
fn filled(controller: &Controller, env: &Env<'_>, grid: &Grid, rows: &[Value]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for row in rows {
        if !typed(controller, &grid.form, grid, env, row) {
            continue;
        }
        let mut at = Some(key_of(row).to_owned());
        while let Some(key) = at.take() {
            if !out.insert(key.clone()) {
                break;
            }
            at = rows
                .iter()
                .find(|each| key_of(each) == key)
                .and_then(under_of)
                .map(str::to_owned);
        }
    }
    out
}

/// What the unsaved guard reads, and the `minRows` refusal once it is met.
fn changed(controller: &mut Controller, io: &mut Io, env: &Env<'_>, grid: &Grid) {
    let mut dirty = Vec::new();
    for placed in placed(controller, env, &grid.form) {
        let Some(each) = grid_of(controller, env, &grid.form, &placed.list) else {
            continue;
        };
        let rows = rows_of(controller, &grid.form, &placed.list);
        dirty.extend(filled(controller, env, &each, &rows));
    }
    controller.set_local(io, &grid.form, "dirtyLines", Value::from(dirty));
    let rows = rows_of(controller, &grid.form, &grid.list);
    if filled(controller, env, grid, &rows).len() as u64 >= grid.related.grid.min_rows {
        let mut problems = local_object(controller, &grid.form, "lineProblems");
        if problems.remove(&grid.list).is_some() {
            controller.set_local(io, &grid.form, "lineProblems", Value::Object(problems));
        }
    }
}

// ---- reads (R6: definitions only) ----

/// Reads the line collection's definition and its derivations' lookup targets.
pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    let Some(form) = form_of(controller, node) else {
        return;
    };
    if edits(controller, &form) {
        return;
    }
    let Some(related) = related_of(props) else {
        return;
    };
    if !object_permission(env, &related.collection).create || !related.grid.create {
        return;
    }
    controller.set_local(io, node, "failed", Value::Null);
    let types = controller.field_types(io, node);
    let schema = match controller.collection_schema(io, node, &related.collection) {
        Catalog::Ready(schema) => schema,
        Catalog::Pending => return,
        Catalog::Error(status) => {
            controller.set_local(
                io,
                node,
                "failed",
                status.map_or(Value::from(0), Value::from),
            );
            return;
        }
    };
    let targets = record_form::lookup_targets(&schema);
    controller.collection_schemas(io, targets.iter().map(String::as_str));
    let mut waiting = types.is_none();
    for target in &targets {
        waiting |= matches!(
            controller.collection_schema(io, node, target),
            Catalog::Pending
        );
    }
    if !waiting {
        if let Some(types) = &types {
            controller.need_currencies(io, crate::fields::fields_of(&schema), types);
        }
        controller.set_local(io, node, "ready", Value::Bool(true));
    }
}

/// A definition answered: the grid's, or a reference search's target.
pub(crate) fn resume(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    let props = controller.block_props(node).cloned().unwrap_or_default();
    if controller.local(node, "ready") != Some(&Value::Bool(true)) {
        start(controller, io, env, node, &props);
        return;
    }
    let Some(grid) =
        form_of(controller, node).and_then(|form| grid_of(controller, env, &form, node))
    else {
        return;
    };
    for (field, text, target) in record_form::waiting_searches(controller, node, &grid.columns) {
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

pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    if record_form::is_search_step(step) {
        record_form::search_answered(controller, io, node, step, reply);
    }
}

// ---- derived values (p8/16, per row) ----

#[allow(clippy::too_many_arguments)]
fn derive(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    grid: &Grid,
    key: &str,
    changed: &[String],
    include: &[String],
) {
    if !record_form::has_derivations(&grid.schema) {
        return;
    }
    record_form::derive_in(
        controller,
        io,
        env,
        &grid.form,
        &row_prefix(key),
        &grid.schema,
        &grid.types,
        None,
        &grid.held(env),
        changed,
        include,
        &[],
    );
}

/// A row's lookup answered (the form's step `line:<key>:lookup:<reference>`).
pub(crate) fn lookup_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    form: &str,
    step: &str,
    reply: &Reply,
) {
    let Some((key, reference)) = step
        .strip_prefix(ROW_PREFIX)
        .and_then(|rest| rest.split_once(":lookup:"))
    else {
        return;
    };
    let lines = local_object(controller, form, "lines");
    let Some(list) = lines.iter().find_map(|(list, rows)| {
        rows.as_array()?
            .iter()
            .any(|row| key_of(row) == key)
            .then(|| list.clone())
    }) else {
        return;
    };
    let Some(grid) = grid_of(controller, env, form, &list) else {
        return;
    };
    let prefix = row_prefix(key);
    if !record_form::keep_lookup(
        controller,
        io,
        form,
        &prefix,
        &grid.schema,
        reference,
        reply,
    ) {
        return;
    }
    let waiting = local_strings(controller, form, &format!("{prefix}deriveWaiting"));
    derive(controller, io, env, &grid, key, &[], &waiting);
}

// ---- events ----

fn open_of(controller: &Controller, form: &str, list: &str) -> Option<Value> {
    controller
        .local(form, "lineOpen")
        .map(|open| open[list].clone())
        .filter(Value::is_object)
}

fn set_open(controller: &mut Controller, io: &mut Io, grid: &Grid, open: Option<Value>) {
    let mut all = local_object(controller, &grid.form, "lineOpen");
    match open {
        Some(open) => all.insert(grid.list.clone(), open),
        None => all.remove(&grid.list),
    };
    controller.set_local(io, &grid.form, "lineOpen", Value::Object(all));
    // The searches are the open row's.
    for column in &grid.columns {
        let step = format!("search:{}", name_of(column));
        if controller.local(&grid.list, &step).is_some() {
            controller.block_cancel(io, &grid.list, &step);
            controller.set_local(io, &grid.list, &step, Value::Null);
        }
    }
}

/// What `cancelRow` puts back.
fn snapshot(controller: &Controller, form: &str, row: &Value) -> Value {
    let prefix = row_prefix(key_of(row));
    object([
        (
            "values",
            Value::Object(values_of(controller, form, key_of(row))),
        ),
        (
            "derived",
            Value::from(local_strings(controller, form, &format!("{prefix}derived"))),
        ),
        ("labels", row["labels"].clone()),
    ])
}

/// Opens `key` for editing at `field`; the row open before keeps its values.
fn open_row(
    controller: &mut Controller,
    io: &mut Io,
    grid: &Grid,
    key: &str,
    field: Option<&str>,
    is_new: bool,
) {
    if let Some(mut open) = open_of(controller, &grid.form, &grid.list)
        && str_of(&open, "key") == Some(key)
    {
        if let Some(field) = field {
            open["field"] = Value::from(field);
            let mut all = local_object(controller, &grid.form, "lineOpen");
            all.insert(grid.list.clone(), open);
            controller.set_local(io, &grid.form, "lineOpen", Value::Object(all));
        }
        return;
    }
    let rows = rows_of(controller, &grid.form, &grid.list);
    let Some(row) = rows.iter().find(|row| key_of(row) == key) else {
        return;
    };
    let before = if is_new {
        Value::Null
    } else {
        snapshot(controller, &grid.form, row)
    };
    let open = object([
        ("key", Value::from(key)),
        ("field", field.map_or(Value::Null, Value::from)),
        ("before", before),
    ]);
    set_open(controller, io, grid, Some(open));
}

fn add_row(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    grid: &Grid,
    under: Option<&str>,
) {
    if !grid.offered(env) || full(controller, env, &grid.form) {
        return;
    }
    let mut rows = rows_of(controller, &grid.form, &grid.list);
    if let Some(under) = under {
        let depth = ordered(&rows)
            .into_iter()
            .find(|(index, _)| key_of(&rows[*index]) == under)
            .map(|(_, depth)| depth);
        if grid.related.grid.parent.is_none()
            || depth.is_none_or(|depth| depth >= grid.related.grid.max_depth)
        {
            return;
        }
    }
    let sequence = controller
        .local(&grid.form, "lineSeq")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        + 1;
    controller.set_local(io, &grid.form, "lineSeq", Value::from(sequence));
    let key = format!("n{sequence}");
    let zone = grid.zone(env);
    let mut values = Map::new();
    for field in grid.held(env) {
        let default = (!record_form::is_fixed(&field))
            .then(|| field.get("default").cloned())
            .flatten()
            .unwrap_or(Value::Null);
        values.insert(
            name_of(&field).to_owned(),
            to_control_value(
                renderer_of(&field, &grid.types),
                &default,
                &Map::new(),
                zone,
            ),
        );
    }
    let prefix = row_prefix(&key);
    for (name, value) in [
        ("values", Value::Object(values.clone())),
        ("derived", Value::Array(Vec::new())),
        ("deriveWaiting", Value::Null),
        ("lookups", Value::Null),
    ] {
        controller.set_local(io, &grid.form, &format!("{prefix}{name}"), value);
    }
    rows.push(object([
        ("key", Value::from(key.as_str())),
        ("under", under.map_or(Value::Null, Value::from)),
        ("errors", object([])),
        ("rowErrors", Value::Array(Vec::new())),
        ("notChecked", Value::Bool(false)),
        ("labels", object([])),
        ("defaults", Value::Object(values)),
    ]));
    keep_rows(controller, io, &grid.form, &grid.list, rows);
    let derived: Vec<String> = grid
        .held(env)
        .iter()
        .filter(|field| field.get("derive").is_some())
        .map(|field| name_of(field).to_owned())
        .collect();
    derive(controller, io, env, grid, &key, &[], &derived);
    let first = grid
        .editable(env)
        .first()
        .map(|field| name_of(field).to_owned());
    open_row(controller, io, grid, &key, first.as_deref(), true);
    changed(controller, io, env, grid);
}

/// Removes `key` and its descendants.
fn remove_row(controller: &mut Controller, io: &mut Io, env: &Env<'_>, grid: &Grid, key: &str) {
    let rows = rows_of(controller, &grid.form, &grid.list);
    let mut gone = BTreeSet::from([key.to_owned()]);
    for (index, _) in ordered(&rows) {
        if under_of(&rows[index]).is_some_and(|under| gone.contains(under)) {
            gone.insert(key_of(&rows[index]).to_owned());
        }
    }
    if open_of(controller, &grid.form, &grid.list)
        .is_some_and(|open| str_of(&open, "key").is_some_and(|key| gone.contains(key)))
    {
        set_open(controller, io, grid, None);
    }
    let kept = rows
        .into_iter()
        .filter(|row| !gone.contains(key_of(row)))
        .collect();
    keep_rows(controller, io, &grid.form, &grid.list, kept);
    changed(controller, io, env, grid);
}

fn cancel_row(controller: &mut Controller, io: &mut Io, env: &Env<'_>, grid: &Grid, key: &str) {
    let Some(open) =
        open_of(controller, &grid.form, &grid.list).filter(|open| str_of(open, "key") == Some(key))
    else {
        return;
    };
    let before = &open["before"];
    if before.is_null() {
        remove_row(controller, io, env, grid, key);
        return;
    }
    let prefix = row_prefix(key);
    for name in ["values", "derived"] {
        controller.set_local(
            io,
            &grid.form,
            &format!("{prefix}{name}"),
            before[name].clone(),
        );
    }
    let mut rows = rows_of(controller, &grid.form, &grid.list);
    if let Some(row) = rows.iter_mut().find(|row| key_of(row) == key) {
        row["labels"] = before["labels"].clone();
    }
    keep_rows(controller, io, &grid.form, &grid.list, rows);
    set_open(controller, io, grid, None);
    changed(controller, io, env, grid);
}

#[allow(clippy::too_many_arguments)]
fn cell_change(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    grid: &Grid,
    key: &str,
    field: &str,
    value: Value,
) {
    let fields = grid.editable(env);
    let Some(shown) = fields.iter().find(|each| name_of(each) == field) else {
        return;
    };
    let mut rows = rows_of(controller, &grid.form, &grid.list);
    let Some(row) = rows.iter_mut().find(|row| key_of(row) == key) else {
        return;
    };
    let renderer = renderer_of(shown, &grid.types);
    let value = if renderer == "rich_text" {
        crate::rich_text::control(&value)
    } else {
        value
    };
    let prefix = row_prefix(key);
    let mut values = values_of(controller, &grid.form, key);
    let value = if renderer == "money" {
        // A failed read of the currencies is asked again.
        controller.need_currencies(io, [shown], &grid.types);
        let previous = values.get(field).cloned().unwrap_or(Value::Null);
        crate::fields::money_typed(env, shown, &previous, value)
    } else {
        value
    };
    // A picked reference keeps its label once the row closes.
    let label = controller
        .local(&grid.list, &format!("search:{field}"))
        .and_then(|search| search["options"].as_array())
        .into_iter()
        .flatten()
        .find(|option| option["value"] == value)
        .and_then(|option| str_of(option, "label"))
        .map(str::to_owned);
    if let Some(label) = label {
        row["labels"][field] = object([("value", value.clone()), ("label", Value::from(label))]);
    }
    values.insert(field.to_owned(), value.clone());
    // After a refused save, a change checks its cell again.
    if row["errors"].get(field).is_some() {
        match record_form::check(env, shown, &grid.types, &value, false) {
            Some(text) => row["errors"][field] = Value::from(text),
            None => {
                if let Some(errors) = row["errors"].as_object_mut() {
                    errors.remove(field);
                }
            }
        }
    }
    row["rowErrors"] = Value::Array(Vec::new());
    row["notChecked"] = Value::Bool(false);
    keep_rows(controller, io, &grid.form, &grid.list, rows);
    controller.set_local(
        io,
        &grid.form,
        &format!("{prefix}values"),
        Value::Object(values),
    );
    let mut derived = local_strings(controller, &grid.form, &format!("{prefix}derived"));
    derived.retain(|each| each != field);
    controller.set_local(
        io,
        &grid.form,
        &format!("{prefix}derived"),
        Value::from(derived),
    );
    derive(controller, io, env, grid, key, &[field.to_owned()], &[]);
    open_row(controller, io, grid, key, Some(field), false);
    changed(controller, io, env, grid);
}

/// Moves `key` before the sibling `before`, or to the end of its siblings.
fn move_row(
    controller: &mut Controller,
    io: &mut Io,
    grid: &Grid,
    key: &str,
    before: Option<&str>,
) {
    let mut rows = rows_of(controller, &grid.form, &grid.list);
    let Some(at) = rows.iter().position(|row| key_of(row) == key) else {
        return;
    };
    let under = under_of(&rows[at]).map(str::to_owned);
    if before == Some(key)
        || before.is_some_and(|before| {
            !rows
                .iter()
                .any(|row| key_of(row) == before && under_of(row) == under.as_deref())
        })
    {
        return;
    }
    let row = rows.remove(at);
    let to = before
        .and_then(|before| rows.iter().position(|row| key_of(row) == before))
        .unwrap_or(rows.len());
    rows.insert(to, row);
    keep_rows(controller, io, &grid.form, &grid.list, rows);
}

/// The keys of `key`'s siblings in order, and its place among them.
fn siblings(rows: &[Value], key: &str) -> Option<(Vec<String>, usize)> {
    let under = under_of(rows.iter().find(|row| key_of(row) == key)?);
    let keys: Vec<String> = rows
        .iter()
        .filter(|row| under_of(row) == under)
        .map(|row| key_of(row).to_owned())
        .collect();
    let at = keys.iter().position(|each| each == key)?;
    Some((keys, at))
}

/// A grid's event; `true` when it took it.
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    let Some(form) = form_of(controller, node) else {
        return false;
    };
    if name == "retry" {
        start(controller, io, env, node, props);
        return true;
    }
    let Some(grid) = grid_of(controller, env, &form, node) else {
        return false;
    };
    // While the save runs the drafts are what was sent.
    if edits(controller, &form) || record_form::saving(controller, &form) {
        return true;
    }
    let key = str_of(payload, "key");
    let field = str_of(payload, "field");
    match name {
        "addRow" => add_row(controller, io, env, &grid, str_of(payload, "under")),
        "editCell" => {
            if let Some(key) = key {
                open_row(controller, io, &grid, key, field, false);
            }
        }
        "cellChange" => {
            if let (Some(key), Some(field)) = (key, field) {
                let value = payload.get("value").cloned().unwrap_or(Value::Null);
                cell_change(controller, io, env, &grid, key, field, value);
            }
        }
        "cellSearch" => {
            let target = field
                .and_then(|field| field_named(&grid.schema, field))
                .and_then(|field| str_of(&field["reference"], "target"));
            if let (Some(field), Some(target)) = (field, target) {
                record_form::reference_search(
                    controller,
                    io,
                    node,
                    (target, None),
                    field,
                    str_of(payload, "text").unwrap_or_default(),
                    &Value::Null,
                );
            }
        }
        // R9: leaving a row writes nothing.
        "saveRow" => {
            if open_of(controller, &form, node).is_some_and(|open| str_of(&open, "key") == key) {
                set_open(controller, io, &grid, None);
            }
        }
        "cancelRow" => {
            if let Some(key) = key {
                cancel_row(controller, io, env, &grid, key);
            }
        }
        "delete" => {
            if let Some(key) = key {
                remove_row(controller, io, env, &grid, key);
            }
        }
        "move" | "moveUp" | "moveDown" => {
            let (Some(key), Some(_)) = (key, &grid.related.grid.order) else {
                return true;
            };
            let rows = rows_of(controller, &form, node);
            let before = if name == "move" {
                str_of(payload, "before").map(str::to_owned)
            } else {
                let Some((keys, at)) = siblings(&rows, key) else {
                    return true;
                };
                if name == "moveUp" {
                    match at.checked_sub(1) {
                        Some(previous) => Some(keys[previous].clone()),
                        None => return true,
                    }
                } else if at + 1 >= keys.len() {
                    return true;
                } else {
                    keys.get(at + 2).cloned()
                }
            };
            move_row(controller, io, &grid, key, before.as_deref());
        }
        _ => return false,
    }
    true
}

// ---- checks (R10) ----

/// Where a refused check or save points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Invalid {
    pub(crate) list: String,
    pub(crate) key: Option<String>,
    pub(crate) field: Option<String>,
}

/// One line to send, in the order the request lists it.
pub(crate) struct Line {
    pub(crate) list: String,
    pub(crate) key: String,
    pub(crate) collection: String,
    /// The line's definition fields, which tell relationships from attributes.
    pub(crate) fields: Vec<Value>,
    pub(crate) attributes: Map<String, Value>,
    /// The reference to the parent record.
    pub(crate) field: String,
    /// The self lookup and the key of the parent line.
    pub(crate) under: Option<(String, String)>,
}

#[derive(Default)]
pub(crate) struct Checked {
    pub(crate) lines: Vec<Line>,
    /// The first invalid input of the lines, in drawing order.
    pub(crate) invalid: Option<Invalid>,
    /// The warning rules the lines fail, as `(rule, message)`.
    pub(crate) warnings: Vec<(String, String)>,
    /// A grid's collection or field types are still being read.
    pub(crate) waiting: bool,
}

/// Checks every shown grid's non-blank lines and its `minRows`, keeping the errors on the rows,
/// and builds what each line sends.
pub(crate) fn check(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    form: &str,
) -> Checked {
    let mut out = Checked::default();
    for placed in placed(controller, env, form) {
        if placed.shown {
            check_grid(controller, io, env, form, &placed.list, &mut out);
        }
    }
    out
}

/// One grid's checks (a wizard step's, R20).
pub(crate) fn check_one(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    form: &str,
    list: &str,
) -> Checked {
    let mut out = Checked::default();
    if !edits(controller, form) {
        check_grid(controller, io, env, form, list, &mut out);
    }
    out
}

fn check_grid(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    form: &str,
    list: &str,
    out: &mut Checked,
) {
    let Some(related) = related_of(&props_of(controller, env, list)) else {
        return;
    };
    if !related.grid.create || !object_permission(env, &related.collection).create {
        return;
    }
    let Some(grid) = grid_of(controller, env, form, list) else {
        let rows = rows_of(controller, form, list);
        out.waiting |= !rows.is_empty() || related.grid.min_rows > 0;
        return;
    };
    if !grid.offered(env) {
        return;
    }
    let mut rows = rows_of(controller, form, list);
    let filled = filled(controller, env, &grid, &rows);
    let order: Vec<usize> = ordered(&rows).into_iter().map(|(index, _)| index).collect();
    // R6: positions among siblings, over the rows that are sent.
    let mut positions: BTreeMap<String, Value> = BTreeMap::new();
    if let Some(name) = &related.grid.order {
        let storage = field_named(&grid.schema, name)
            .and_then(|field| storage_of(field, &grid.types))
            .unwrap_or("integer");
        let scale = scale_of(storage, &[]);
        let mut last: BTreeMap<Option<String>, Position> = BTreeMap::new();
        for index in &order {
            let row = &rows[*index];
            if !filled.contains(key_of(row)) {
                continue;
            }
            let under = under_of(row).map(str::to_owned);
            let next = Position::after(last.get(&under), storage, scale);
            positions.insert(key_of(row).to_owned(), next.wire(storage));
            last.insert(under, next);
        }
    }
    for index in order {
        let key = key_of(&rows[index]).to_owned();
        let under = under_of(&rows[index]).map(str::to_owned);
        rows[index]["errors"] = object([]);
        rows[index]["rowErrors"] = Value::Array(Vec::new());
        rows[index]["notChecked"] = Value::Bool(false);
        if !filled.contains(&key) {
            continue;
        }
        let fields = grid.editable(env);
        let values = values_of(controller, form, &key);
        let judged = judge(env, &grid.schema, &grid.types, None, &fields, &values);
        let mut errors = Map::new();
        for field in &judged.fields {
            let value = values.get(name_of(field)).unwrap_or(&Value::Null);
            if let Some(text) = record_form::check(env, field, &grid.types, value, false) {
                errors.insert(name_of(field).to_owned(), Value::from(text));
            }
        }
        let mut row_errors = Vec::new();
        if errors.is_empty() {
            let held = grid.held(env);
            let mut merged =
                record_form::rule_values(env, &grid.schema, &grid.types, None, &held, &values);
            for name in &judged.off {
                merged.insert(name.clone(), Value::Null);
            }
            // The parent has no id yet: the reference holds a placeholder.
            merged.insert(related.field.clone(), Value::from("p"));
            if let (Some(parent), Some(under)) = (&related.grid.parent, &under) {
                merged.insert(parent.clone(), Value::from(under.as_str()));
            }
            for failure in record_form::failed_rules(env, &grid.schema, &grid.types, &merged, true)
            {
                if !failure.error {
                    out.warnings.push((failure.rule, failure.message));
                    continue;
                }
                match &failure.field {
                    Some(field) if judged.fields.iter().any(|each| name_of(each) == field) => {
                        errors.insert(field.clone(), Value::from(failure.message));
                    }
                    _ => row_errors.push(Value::from(failure.message)),
                }
            }
        }
        if out.invalid.is_none() && (!errors.is_empty() || !row_errors.is_empty()) {
            out.invalid = Some(Invalid {
                list: list.to_owned(),
                key: Some(key.clone()),
                field: judged
                    .fields
                    .iter()
                    .map(name_of)
                    .find(|name| errors.contains_key(*name))
                    .map(str::to_owned),
            });
        }
        rows[index]["errors"] = Value::Object(errors);
        rows[index]["rowErrors"] = Value::Array(row_errors);
        let mut attributes =
            record_form::write_of(env, &grid.types, &judged.fields, &values, &[], false);
        // A derivation's own value is the server's to derive (p8/16 R20).
        let derived = local_strings(controller, form, &format!("{}derived", row_prefix(&key)));
        for field in &judged.fields {
            if derived.iter().any(|each| each == name_of(field)) {
                record_form::without_field(&mut attributes, field, &grid.types);
            }
        }
        if let (Some(name), Some(position)) = (&related.grid.order, positions.get(&key)) {
            attributes.insert(name.clone(), position.clone());
        }
        out.lines.push(Line {
            list: list.to_owned(),
            key,
            collection: related.collection.clone(),
            fields: crate::fields::fields_of(&grid.schema).to_vec(),
            attributes,
            field: related.field.clone(),
            under: related.grid.parent.clone().zip(under),
        });
    }
    keep_rows(controller, io, form, list, rows);
    let mut problems = local_object(controller, form, "lineProblems");
    if (filled.len() as u64) < related.grid.min_rows {
        problems.insert(
            list.to_owned(),
            Value::from(message(
                env,
                "blocks.form.lines.minRows",
                &[
                    ("title", Value::from(grid.title())),
                    ("count", Value::from(related.grid.min_rows)),
                ],
            )),
        );
        out.invalid.get_or_insert(Invalid {
            list: list.to_owned(),
            key: None,
            field: None,
        });
    } else {
        problems.remove(list);
    }
    controller.set_local(io, form, "lineProblems", Value::Object(problems));
}

/// Opens the invalid row at its cell and focuses it (R10, R14).
pub(crate) fn focus(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    form: &str,
    invalid: &Invalid,
) {
    if let Some(key) = &invalid.key
        && let Some(grid) = grid_of(controller, env, form, &invalid.list)
    {
        open_row(controller, io, &grid, key, invalid.field.as_deref(), false);
    }
    let mut effect = object([
        ("kind", Value::from("focus")),
        ("node", Value::from(invalid.list.as_str())),
    ]);
    if let Some(field) = &invalid.field {
        effect["field"] = Value::from(field.as_str());
    }
    io.push(effect);
}

/// The first error a grid holds, if any (a wizard's way back to its step, R20).
pub(crate) fn error_of_grid(controller: &Controller, form: &str, list: &str) -> Option<Invalid> {
    let rows = rows_of(controller, form, list);
    let row = ordered(&rows)
        .into_iter()
        .map(|(index, _)| &rows[index])
        .find(|row| {
            row["errors"]
                .as_object()
                .is_some_and(|errors| !errors.is_empty())
                || row["rowErrors"]
                    .as_array()
                    .is_some_and(|errors| !errors.is_empty())
        });
    if let Some(row) = row {
        return Some(Invalid {
            list: list.to_owned(),
            key: Some(key_of(row).to_owned()),
            field: row["errors"]
                .as_object()
                .and_then(|errors| errors.keys().min())
                .cloned(),
        });
    }
    controller
        .local(form, "lineProblems")
        .and_then(|problems| problems.get(list))
        .map(|_| Invalid {
            list: list.to_owned(),
            key: None,
            field: None,
        })
}

// ---- the server's refusal (R14) ----

/// A line's errors from the server: by cell, and the rest on the row.
#[derive(Default)]
pub(crate) struct Refused {
    pub(crate) cells: Vec<(String, String)>,
    pub(crate) row: Vec<String>,
}

/// Keeps the server's errors on the sent rows. `sent` are the request's lines in operation
/// order (operation 0 is the parent), `refused` their errors by position in `sent`. A line below
/// a failed operation with no error of its own shows that it was not checked. The first invalid
/// input of the lines is returned.
pub(crate) fn refused(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    form: &str,
    sent: &[(String, String)],
    refused: &BTreeMap<usize, Refused>,
    parent_failed: bool,
) -> Option<Invalid> {
    let mut first = None;
    let mut failed: BTreeSet<&str> = BTreeSet::new();
    for (position, (list, key)) in sent.iter().enumerate() {
        let grid = grid_of(controller, env, form, list);
        let mut rows = rows_of(controller, form, list);
        let Some(at) = rows.iter().position(|row| key_of(row) == key) else {
            continue;
        };
        let below = parent_failed || under_of(&rows[at]).is_some_and(|u| failed.contains(u));
        let mut errors = Map::new();
        let mut row_errors: Vec<Value> = Vec::new();
        if let Some(found) = refused.get(&position) {
            let cells: Vec<String> = grid.as_ref().map_or_else(Vec::new, |grid| {
                grid.editable(env)
                    .iter()
                    .map(|field| name_of(field).to_owned())
                    .collect()
            });
            for (name, text) in &found.cells {
                if cells.contains(name) {
                    errors.insert(name.clone(), Value::from(text.as_str()));
                } else {
                    row_errors.push(Value::from(text.as_str()));
                }
            }
            row_errors.extend(found.row.iter().map(|text| Value::from(text.as_str())));
            failed.insert(key);
            if first.is_none() {
                first = Some(Invalid {
                    list: list.clone(),
                    key: Some(key.clone()),
                    field: cells.into_iter().find(|name| errors.contains_key(name)),
                });
            }
        } else if below {
            failed.insert(key);
        }
        rows[at]["notChecked"] = Value::Bool(below && !refused.contains_key(&position));
        rows[at]["errors"] = Value::Object(errors);
        rows[at]["rowErrors"] = Value::Array(row_errors);
        keep_rows(controller, io, form, list, rows);
    }
    first
}

/// Drops every draft: the form saved them.
pub(crate) fn clear(controller: &mut Controller, io: &mut Io, form: &str) {
    for name in ["lines", "lineOpen", "lineProblems", "dirtyLines"] {
        controller.set_local(io, form, name, Value::Null);
    }
}

// ---- what the form says (R5) ----

/// Why the form cannot save: a shown grid requires lines the caller may not create.
pub(crate) fn blocked(controller: &Controller, env: &Env<'_>, form: &str) -> Option<String> {
    if edits(controller, form) {
        return None;
    }
    placed(controller, env, form)
        .into_iter()
        .filter(|placed| placed.shown)
        .find_map(|placed| {
            let related = related_of(&props_of(controller, env, &placed.list))?;
            if related.grid.min_rows == 0 {
                return None;
            }
            let schema = controller.schema_of(&related.collection);
            let failed = controller
                .local(&placed.list, "failed")
                .is_some_and(|failed| !failed.is_null());
            let may = related.grid.create
                && object_permission(env, &related.collection).create
                && !failed
                && schema.is_none_or(|schema| can_add(env, schema, &related));
            (!may).then(|| {
                let title = related.title.clone().unwrap_or_else(|| {
                    schema.map_or_else(|| related.collection.clone(), collection_label)
                });
                message(
                    env,
                    "blocks.form.lines.notAllowed",
                    &[("title", Value::from(title))],
                )
            })
        })
}

/// Whether a form's grid at `node` is offered to the caller (a section shows it only then).
pub(crate) fn shows(
    controller: &Controller,
    env: &Env<'_>,
    form: &str,
    related: (&str, &str),
) -> bool {
    let (collection, field) = related;
    !edits(controller, form)
        && object_permission(env, collection).create
        && crate::fields::field_visibility(env, collection, field) != "HIDDEN"
}

// ---- totals (R8) ----

fn amount(value: &Value) -> Option<Decimal> {
    match value {
        Value::Object(money) => money.get("amount").and_then(Decimal::from_json),
        other => Decimal::from_json(other),
    }
}

/// `values` reduced by `measure`, as the field's wire value; null when there is none to reduce.
fn reduce(measure: &str, values: &[Value], storage: Option<&str>) -> Value {
    let currencies: BTreeSet<&str> = values
        .iter()
        .filter_map(|value| str_of(value, "currency"))
        .collect();
    let numbers: Vec<Decimal> = values.iter().filter_map(amount).collect();
    if numbers.is_empty() || currencies.len() > 1 {
        return Value::Null;
    }
    let sum = || {
        numbers
            .iter()
            .fold(Decimal::zero(), |sum, each| sum.add(each))
    };
    let result = match measure {
        "sum" => Some(sum()),
        "avg" => i64::try_from(numbers.len()).ok().and_then(|count| {
            sum().divide(
                &Decimal::from_int(count),
                AVERAGE_DIGITS,
                Rounding::HalfEven,
            )
        }),
        "min" => numbers.iter().min().cloned(),
        "max" => numbers.iter().max().cloned(),
        _ => None,
    };
    let Some(text) = result.map(|result| result.text()) else {
        return Value::Null;
    };
    match currencies.into_iter().next() {
        Some(currency) => object([
            ("amount", Value::from(text)),
            ("currency", Value::from(currency)),
        ]),
        None if storage == Some("decimal") => Value::from(text),
        None => serde_json::from_str(&text).unwrap_or(Value::Null),
    }
}

fn totals_model(controller: &Controller, env: &Env<'_>, grid: &Grid, rows: &[Value]) -> Value {
    let filled = filled(controller, env, grid, rows);
    let scope: Vec<&Value> = rows
        .iter()
        .filter(|row| filled.contains(key_of(row)))
        .filter(|row| !grid.related.grid.totals_roots || under_of(row).is_none())
        .collect();
    let held = grid.held(env);
    let mut cells: Vec<Value> = vec![Value::Null; grid.columns.len()];
    let mut out = object([("status", Value::from("ready"))]);
    for (measure, field) in &grid.related.grid.totals {
        let Some(field) = field else {
            out["count"] = object([(
                "text",
                Value::from(message(
                    env,
                    "blocks.related.count",
                    &[("count", Value::from(scope.len()))],
                )),
            )]);
            continue;
        };
        let Some(column) = grid
            .columns
            .iter()
            .position(|column| name_of(column) == field)
        else {
            continue;
        };
        let definition = &grid.columns[column];
        let renderer = renderer_of(definition, &grid.types);
        let storage = storage_of(definition, &grid.types);
        let values: Vec<Value> = scope
            .iter()
            .filter_map(|row| {
                let values = values_of(controller, &grid.form, key_of(row));
                let judged = judge(env, &grid.schema, &grid.types, None, &held, &values);
                if judged.off.iter().any(|off| off == field) {
                    return None;
                }
                match from_control_value(
                    env,
                    definition,
                    renderer,
                    values.get(field.as_str())?,
                    storage,
                ) {
                    Converted::Ok { value, .. } if !value.is_null() => Some(value),
                    _ => None,
                }
            })
            .collect();
        let synthetic = object([
            ("id", Value::from("")),
            (
                "attributes",
                Value::Object(Map::from_iter([(
                    field.clone(),
                    reduce(measure, &values, storage),
                )])),
            ),
        ]);
        cells[column] = field_display(
            env,
            "app",
            definition,
            &synthetic,
            &grid.types,
            &References::new(),
            false,
            false,
            Some(&grid.schema),
        );
    }
    out["cells"] = Value::Array(cells);
    out
}

/// Each shown grid's totals as the form's summary repeats them (kn-dev spec p8/36 R43): its title,
/// then the count and each total under its column's label.
pub(crate) fn summaries(controller: &Controller, env: &Env<'_>, form: &str) -> Vec<Value> {
    if edits(controller, form) {
        return Vec::new();
    }
    placed(controller, env, form)
        .into_iter()
        .filter(|placed| placed.shown)
        .filter_map(|placed| {
            let grid = grid_of(controller, env, form, &placed.list)?;
            if grid.related.grid.totals.is_empty() || !grid.offered(env) {
                return None;
            }
            let totals = totals_model(
                controller,
                env,
                &grid,
                &rows_of(controller, form, &placed.list),
            );
            let items: Vec<Value> = grid
                .columns
                .iter()
                .zip(totals["cells"].as_array().into_iter().flatten())
                .filter(|(_, cell)| !cell.is_null())
                .map(|(column, cell)| {
                    object([
                        ("label", Value::from(field_label(column))),
                        ("value", cell.clone()),
                    ])
                })
                .collect();
            let mut out = object([
                ("title", Value::from(grid.title())),
                ("items", Value::Array(items)),
            ]);
            if totals["count"].is_object() {
                out["count"] = totals["count"]["text"].clone();
            }
            Some(out)
        })
        .collect()
}

// ---- the model ----

/// A draft row's display cells.
fn cells(controller: &Controller, env: &Env<'_>, grid: &Grid, row: &Value) -> Vec<Value> {
    let values = values_of(controller, &grid.form, key_of(row));
    let held = grid.held(env);
    let off = judge(env, &grid.schema, &grid.types, None, &held, &values).off;
    let mut attributes = Map::new();
    let mut raw: BTreeMap<String, String> = BTreeMap::new();
    let mut references = References::new();
    for field in &held {
        let name = name_of(field);
        let control = values.get(name).cloned().unwrap_or(Value::Null);
        if off.iter().any(|each| each == name) {
            continue;
        }
        match from_control_value(
            env,
            field,
            renderer_of(field, &grid.types),
            &control,
            storage_of(field, &grid.types),
        ) {
            Converted::Ok { value, companions } => {
                attributes.insert(name.to_owned(), value);
                for suffix in companions_of(field, &grid.types) {
                    let companion = companion_attribute(field, suffix);
                    if let Some(value) = companions.get(&companion) {
                        attributes.insert(companion.clone(), value.clone());
                    }
                }
            }
            // What cannot be read shows as typed; a blank required cell shows as empty.
            Converted::Failed(_) => {
                if let Some(text) = control.as_str().filter(|text| !text.is_empty()) {
                    raw.insert(name.to_owned(), text.to_owned());
                }
            }
        }
        let label = &row["labels"][name];
        if let (Some(target), Some(id), Some(text)) = (
            str_of(&field["reference"], "target"),
            control.as_str(),
            str_of(label, "label"),
        ) && label["value"] == control
        {
            references.entry(target.to_owned()).or_default().insert(
                id.to_owned(),
                Reference {
                    label: text.to_owned(),
                    collection: target.to_owned(),
                    id: id.to_owned(),
                    label_only: false,
                    icon: None,
                    refused: false,
                },
            );
        }
    }
    let record = object([
        ("id", Value::from(key_of(row))),
        ("attributes", Value::Object(attributes)),
    ]);
    grid.columns
        .iter()
        .map(|column| match raw.get(name_of(column)) {
            Some(text) => object([("text", Value::from(text.as_str()))]),
            None => field_display(
                env,
                controller.area,
                column,
                &record,
                &grid.types,
                &references,
                false,
                false,
                Some(&grid.schema),
            ),
        })
        .collect()
}

/// The open row's controls.
fn editing(
    controller: &Controller,
    env: &Env<'_>,
    grid: &Grid,
    row: &Value,
    open: &Value,
    busy: bool,
) -> Value {
    let fields = grid.editable(env);
    let values = values_of(controller, &grid.form, key_of(row));
    let judged = judge(env, &grid.schema, &grid.types, None, &fields, &values);
    let mut cells = Map::new();
    for field in &judged.fields {
        let name = name_of(field);
        let label = &row["labels"][name];
        let stored = values
            .get(name)
            .filter(|value| label["value"] == **value)
            .and_then(|_| str_of(label, "label"))
            .map(str::to_owned);
        cells.insert(
            name.to_owned(),
            control_of(
                controller,
                env,
                &grid.list,
                field,
                &grid.types,
                &Control {
                    values: &values,
                    error: str_of(&row["errors"], name),
                    busy,
                    stored_record: false,
                    stored_label: stored,
                },
            ),
        );
    }
    let mut out = object([
        ("cells", Value::Object(cells)),
        ("errors", row["rowErrors"].clone()),
        ("notices", Value::Array(Vec::new())),
        ("busy", Value::Bool(busy)),
    ]);
    if let Some(field) = str_of(open, "field") {
        out["field"] = Value::from(field);
    }
    out
}

pub(crate) fn model(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    form: &str,
) -> Value {
    let hidden = || object([("status", Value::from("hidden"))]);
    let Some(related) = related_of(props) else {
        return hidden();
    };
    if edits(controller, form)
        || !related.grid.create
        || !object_permission(env, &related.collection).create
    {
        return hidden();
    }
    if let Some(status) = controller.local(node, "failed").and_then(Value::as_u64) {
        return if matches!(status, 403 | 404) {
            hidden()
        } else {
            object([
                ("status", Value::from("error")),
                (
                    "error",
                    object([(
                        "status",
                        if status == 0 {
                            Value::Null
                        } else {
                            Value::from(status)
                        },
                    )]),
                ),
            ])
        };
    }
    let grid = grid_of(controller, env, form, node)
        .filter(|_| controller.local(node, "ready") == Some(&Value::Bool(true)));
    let Some(grid) = grid else {
        return object([("status", Value::from("loading"))]);
    };
    if !grid.offered(env) {
        return hidden();
    }
    let text = |key: &str| Value::from(message(env, key, &[]));
    let rows = rows_of(controller, form, node);
    let open = open_of(controller, form, node);
    let busy = record_form::saving(controller, form);
    let room = !full(controller, env, form);
    let editable: Vec<String> = grid
        .editable(env)
        .iter()
        .map(|field| name_of(field).to_owned())
        .collect();
    let columns: Vec<Value> = grid
        .columns
        .iter()
        .map(|column| {
            let mut out = object([
                ("field", Value::from(name_of(column))),
                ("label", Value::from(field_label(column))),
            ]);
            if editable.iter().any(|name| name == name_of(column)) {
                out["editable"] = Value::Bool(true);
            }
            out
        })
        .collect();
    let mut model = object([
        ("status", Value::from("ready")),
        ("title", Value::from(grid.title())),
        ("columns", Value::Array(columns)),
        ("draft", Value::Bool(true)),
        (
            "labels",
            object([
                ("save", text("blocks.related.save")),
                ("cancel", text("blocks.related.cancel")),
            ]),
        ),
    ]);
    if let Some(icon) = crate::display::collection_icon(Some(&grid.schema)) {
        model["icon"] = Value::from(icon);
    }
    let nested = grid.related.grid.parent.is_some();
    let drawn: Vec<Value> = ordered(&rows)
        .into_iter()
        .map(|(index, depth)| {
            let row = &rows[index];
            let key = key_of(row);
            let mut out = object([
                ("key", Value::from(key)),
                ("link", Value::Null),
                ("cells", Value::Array(cells(controller, env, &grid, row))),
            ]);
            if nested {
                out["depth"] = Value::from(depth);
                if let Some(under) = under_of(row) {
                    out["parent"] = Value::from(under);
                }
            }
            let values = values_of(controller, form, key);
            let off = judge(
                env,
                &grid.schema,
                &grid.types,
                None,
                &grid.held(env),
                &values,
            )
            .off;
            if !off.is_empty() {
                out["notApplicable"] = Value::from(off);
            }
            if let Some(open) = open
                .as_ref()
                .filter(|open| str_of(open, "key") == Some(key))
            {
                out["editing"] = editing(controller, env, &grid, row, open, busy);
            }
            let has = |value: &Value| {
                value.as_object().is_some_and(|map| !map.is_empty())
                    || value.as_array().is_some_and(|list| !list.is_empty())
            };
            if has(&row["errors"]) || has(&row["rowErrors"]) {
                out["problems"] = object([
                    ("cells", row["errors"].clone()),
                    ("row", row["rowErrors"].clone()),
                ]);
            }
            if row["notChecked"] == Value::Bool(true) {
                out["notChecked"] = text("blocks.form.lines.notChecked");
            }
            let mut actions = Map::new();
            let label = |key: &str| object([("label", text(key))]);
            actions.insert("delete".to_owned(), label("blocks.form.lines.remove"));
            if nested && room && depth < grid.related.grid.max_depth {
                actions.insert("addUnder".to_owned(), label("blocks.related.addUnder"));
            }
            if grid.related.grid.order.is_some()
                && let Some((keys, at)) = siblings(&rows, key)
            {
                if at > 0 {
                    actions.insert("moveUp".to_owned(), label("blocks.related.moveUp"));
                }
                if at + 1 < keys.len() {
                    actions.insert("moveDown".to_owned(), label("blocks.related.moveDown"));
                }
            }
            out["actions"] = Value::Object(actions);
            out
        })
        .collect();
    if drawn.is_empty() {
        model["emptyText"] = text("blocks.related.empty");
    }
    model["rows"] = Value::Array(drawn);
    if room {
        model["add"] = object([
            ("label", text("blocks.related.add")),
            ("under", Value::Bool(nested)),
        ]);
    } else {
        model["addUnavailable"] = Value::from(message(
            env,
            "blocks.form.lines.limit",
            &[("count", Value::from(max_operations(env).saturating_sub(1)))],
        ));
    }
    if grid.related.grid.order.is_some() {
        model["reorder"] = object([("available", Value::Bool(true))]);
    }
    if !grid.related.grid.totals.is_empty() {
        model["totals"] = totals_model(controller, env, &grid, &rows);
    }
    if let Some(problem) = controller
        .local(form, "lineProblems")
        .and_then(|problems| problems.get(node))
    {
        model["problem"] = problem.clone();
    }
    model
}

/// The collection a form's lines hang from, for the request's parent identifier.
pub(crate) fn parent_type(props: &Map<String, Value>) -> String {
    collection_of(props).unwrap_or_default().to_owned()
}
