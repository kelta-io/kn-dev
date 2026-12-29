//! `kn.related-record` and the peek of a record detail's reference values (kn-dev spec p8/29): the
//! referenced record as a card (the chosen fields of the target, read as the caller) or a chip that
//! opens that card on hover or focus. The core builds one `peek` object (`render-models/
//! kn.related-record.v1` `$defs/peek`); a renderer draws it and sends `peek {field}` and
//! `peekClose {field}` (R16).
//!
//! The target's record is the one the detail already holds: its included resource, else the row of
//! its own `refs` read (R8). With neither, one `GET /api/<target>/<id>`, kept on the detail node
//! (`peeks`, shared by every card and peek of that record): a card asks for it when it mounts, a
//! peek when it opens (R14) and a close cancels a read nobody else waits for. A card or a peek
//! only reads (R9): `record_links::visited` runs for the page's own record read, never here. The
//! detail's re-read drops what was read and asks again for what is still wanted.
//!
//! Kept on the detail node: `peeks`, `"<target>/<id>"` → `{state, row, cards, fields}` where
//! `state` is `loading`, `ready`, `unavailable` or `stale` (wanted, to be read again), `row` the
//! resource, `cards` the card nodes and `fields` the shown peeks that wait for it.

use serde_json::{Map, Value};

use crate::controller::{Catalog, Controller, Env, encode_component};
use crate::display::{References, field_display, linkage_of, message, record_route, reference_of};
use crate::egress::Request;
use crate::fields::{
    FieldTypes, display_value, field_label, field_named, field_visibility, formatter_of,
    is_record_id, object_permission, readable_field,
};
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};
use crate::models::record_detail::{KEY as DETAIL_KEY, record_ref, references_of, schema_ref};
use crate::models::record_form;
use crate::models::record_values::{self, Shown, Values};
use crate::record_view::{highlight_fields_of, usable_fields};

pub(crate) const KEY: &str = "kn.related-record";
const PEEKS: &str = "peeks";
const STEP: &str = "peek:";

/// Who asks for a target's record.
enum Who<'a> {
    Card(&'a str),
    Field(&'a str),
}

/// What the page holds of a referenced record.
enum Held<'a> {
    Row(&'a Value),
    /// Known unreadable, gone or failed: one state for every cause (R7).
    Gone,
    Unknown,
}

fn key_of(target: &str, id: &str) -> String {
    format!("{target}/{id}")
}

fn entry<'a>(
    controller: &'a Controller,
    detail: &str,
    target: &str,
    id: &str,
) -> Option<&'a Value> {
    controller
        .local(detail, PEEKS)
        .and_then(|peeks| peeks.get(key_of(target, id)))
}

/// R8: the included resource, else the `refs` row, else the read of the peek.
fn held<'a>(controller: &'a Controller, detail: &str, target: &str, id: &str) -> Held<'a> {
    let matches =
        |row: &&Value| str_of(row, "type") == Some(target) && str_of(row, "id") == Some(id);
    if let Some(row) = controller
        .local(detail, "record")
        .and_then(|document| document["included"].as_array())
        .and_then(|rows| rows.iter().find(matches))
    {
        return Held::Row(row);
    }
    if let Some(row) = controller
        .local(detail, "refs")
        .and_then(|refs| refs.get(target))
        .and_then(|rows| rows.get(id))
    {
        return if row["meta"]["refused"] == Value::Bool(true) {
            Held::Gone
        } else {
            Held::Row(row)
        };
    }
    match entry(controller, detail, target, id) {
        Some(read) if read["state"] == "ready" && read["row"].is_object() => {
            Held::Row(&read["row"])
        }
        Some(read) if read["state"] == "unavailable" => Held::Gone,
        _ => Held::Unknown,
    }
}

/// Whether the detail's own reference read (`refs:<target>:<n>`) is still out: it may hold the row.
fn refs_pending(controller: &Controller, detail: &str, target: &str) -> bool {
    controller.block_busy_prefix(detail, &format!("refs:{target}:"))
}

fn wants(read: &Value) -> bool {
    ["cards", "fields"]
        .iter()
        .any(|name| read[*name].as_array().is_some_and(|list| !list.is_empty()))
}

fn add_to(read: &mut Value, member: &str, name: &str) {
    let list = read[member].as_array_mut();
    match list {
        Some(list) => {
            if !list.iter().any(|each| each == name) {
                list.push(Value::from(name));
            }
        }
        None => read[member] = Value::Array(vec![Value::from(name)]),
    }
}

/// The one `GET /api/<target>/<id>`, shared (R8, R14). Nothing when the page holds the record,
/// the caller has no read on the collection, or the read is out already.
fn request(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    detail: &str,
    (target, id): (&str, &str),
    who: Who<'_>,
) {
    if !object_permission(env, target).read {
        return;
    }
    let key = key_of(target, id);
    let mut peeks = controller
        .local(detail, PEEKS)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut read = peeks
        .get(&key)
        .cloned()
        .unwrap_or_else(|| object([("state", Value::from("stale"))]));
    match who {
        Who::Card(node) => add_to(&mut read, "cards", node),
        Who::Field(field) => add_to(&mut read, "fields", field),
    }
    if read["state"] == "stale" {
        if !matches!(held(controller, detail, target, id), Held::Unknown)
            || refs_pending(controller, detail, target)
        {
            // The detail's own reads decide; keep who waits.
            peeks.insert(key, read);
            controller.set_local(io, detail, PEEKS, Value::Object(peeks));
            return;
        }
        let path = format!("/api/{}/{}", encode_component(target), encode_component(id));
        read["state"] = Value::from("loading");
        if !controller.block_http(
            io,
            detail,
            &format!("{STEP}{key}"),
            Request::get(path, Vec::new(), REQUEST_TIMEOUT_MS),
        ) {
            read["state"] = Value::from("unavailable");
        }
    }
    peeks.insert(key, read);
    controller.set_local(io, detail, PEEKS, Value::Object(peeks));
}

/// A peek's read answered (a card's too): the row, or one unavailable state for any failure.
pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    detail: &str,
    step: &str,
    reply: &Reply,
) {
    let Some(key) = step.strip_prefix(STEP) else {
        return;
    };
    let mut peeks = controller
        .local(detail, PEEKS)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let Some(read) = peeks.get_mut(key) else {
        return;
    };
    let row = reply
        .ok_body()
        .map(|document| document["data"].clone())
        .filter(Value::is_object);
    match row {
        Some(row) => {
            read["state"] = Value::from("ready");
            read["row"] = row;
        }
        None => {
            read["state"] = Value::from("unavailable");
            read["row"] = Value::Null;
        }
    }
    controller.set_local(io, detail, PEEKS, Value::Object(peeks));
    // A shown row may be a reference the target's definition labels.
    if let Some((target, _)) = key.split_once('/') {
        let _ = controller.collection_schema(io, detail, target);
    }
}

/// The detail read its record again (an edit, a save, an action, a realtime change): what was read
/// of a target may be old (R8). What is wanted is asked for again, the rest forgotten.
pub(crate) fn invalidate(controller: &mut Controller, io: &mut Io, detail: &str) {
    let Some(peeks) = controller
        .local(detail, PEEKS)
        .and_then(Value::as_object)
        .cloned()
    else {
        return;
    };
    let mut kept = Map::new();
    for (key, read) in &peeks {
        controller.block_cancel(io, detail, &format!("{STEP}{key}"));
        if read["fields"]
            .as_array()
            .is_some_and(|list| !list.is_empty())
        {
            kept.insert(
                key.clone(),
                object([
                    ("state", Value::from("stale")),
                    ("cards", Value::Array(Vec::new())),
                    ("fields", read["fields"].clone()),
                ]),
            );
        }
    }
    controller.set_local(io, detail, PEEKS, Value::Object(kept));
}

/// After the detail's record or a reference read answered: the definitions of the referenced
/// collections (R11: batched, once), then every card and open peek that waits for its record.
pub(crate) fn settle(controller: &mut Controller, io: &mut Io, env: &Env<'_>, detail: &str) {
    if record_ref(controller, detail).is_none() {
        return;
    }
    // The peeks that were open when the record was read again.
    let stale: Vec<(String, Vec<String>)> = controller
        .local(detail, PEEKS)
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(_, read)| read["state"] == "stale")
        .map(|(key, read)| {
            (
                key.clone(),
                read["fields"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
            )
        })
        .collect();
    for (key, fields) in stale {
        let Some((target, id)) = key.split_once('/') else {
            continue;
        };
        for field in fields {
            request(
                controller,
                io,
                env,
                detail,
                (target, id),
                Who::Field(&field),
            );
        }
    }
    for node in controller.block_nodes() {
        if controller.ancestor(&node, &[DETAIL_KEY]).as_deref() == Some(detail)
            && controller
                .node(&node)
                .and_then(|definition| str_of(definition, "type"))
                == Some(KEY)
        {
            let props = controller.block_props(&node).cloned().unwrap_or_default();
            start(controller, io, env, &node, &props);
        }
    }
}

/// R11: the definitions of the record's referenced collections, read once for the detail.
pub(crate) fn read_targets(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    detail: &str,
    fields: &[Value],
    record: &Value,
) {
    let targets: Vec<String> = fields
        .iter()
        .filter_map(|field| linkage_of(field, record))
        .map(|(target, _)| target)
        .filter(|target| object_permission(env, target).read)
        .collect();
    controller.collection_schemas(io, targets.iter().map(String::as_str));
    for target in targets {
        let _ = controller.collection_schema(io, detail, &target);
    }
}

// ---- the block ----

fn detail_of(controller: &Controller, node: &str) -> Option<String> {
    controller.ancestor(node, &[DETAIL_KEY])
}

fn is_chip(props: &Map<String, Value>) -> bool {
    props.get("variant").and_then(Value::as_str) == Some("chip")
}

/// The to-one reference field `name` of the detail's collection, readable by the caller, with its
/// record's linkage.
struct Reference {
    field: Value,
    target: String,
    linkage: Option<(String, String)>,
}

fn reference_field(
    controller: &Controller,
    env: &Env<'_>,
    detail: &str,
    name: &str,
) -> Result<Reference, &'static str> {
    let empty = Map::new();
    let props = controller.block_props(detail).unwrap_or(&empty);
    let (Some((schema, _)), Some(record)) = (
        schema_ref(controller, props),
        record_ref(controller, detail),
    ) else {
        return Err("loading");
    };
    let collection = str_of(schema, "name").unwrap_or_default();
    if field_visibility(env, collection, name) == "HIDDEN" {
        return Err("hidden");
    }
    let Some(field) = readable_field(schema, env, name) else {
        return Err(if field_named(schema, name).is_some() {
            "hidden"
        } else {
            "unknown"
        });
    };
    let Some(target) = str_of(&field["reference"], "target") else {
        return Err("unknown");
    };
    Ok(Reference {
        linkage: linkage_of(field, record),
        target: target.to_owned(),
        field: field.clone(),
    })
}

/// A newly shown card or chip (or one the detail's reads wake): its target's definition, and the
/// record when the page holds none: a card reads at once, a chip only when it has no label.
pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    let Some(detail) = detail_of(controller, node) else {
        return;
    };
    let Some(name) = props.get("field").and_then(Value::as_str) else {
        return;
    };
    let Ok(reference) = reference_field(controller, env, &detail, name) else {
        return;
    };
    let _ = controller.collection_schema(io, node, &reference.target);
    let Some((target, id)) = reference.linkage else {
        return;
    };
    if !matches!(held(controller, &detail, &target, &id), Held::Unknown) {
        return;
    }
    let labelled = record_ref(controller, &detail).is_some_and(|record| {
        reference_of(
            &references_of(controller, &detail),
            &reference.field,
            record,
        )
        .is_some()
    });
    if !is_chip(props) || !labelled {
        request(
            controller,
            io,
            env,
            &detail,
            (&target, &id),
            Who::Card(node),
        );
    }
}

/// The target's definition arrived.
pub(crate) fn resume(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    let props = controller.block_props(node).cloned().unwrap_or_default();
    start(controller, io, env, node, &props);
}

/// `peek {field}` and `peekClose {field}`: a renderer shows or hides the peek of a reference field
/// of the record (R16). A close cancels a read nobody else waits for (R14).
pub(crate) fn toggle(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    detail: &str,
    name: &str,
    open: bool,
) {
    let Ok(reference) = reference_field(controller, env, detail, name) else {
        return;
    };
    let Some((target, id)) = reference.linkage else {
        return;
    };
    let key = key_of(&target, &id);
    if open {
        if matches!(held(controller, detail, &target, &id), Held::Unknown) {
            request(
                controller,
                io,
                env,
                detail,
                (&target, &id),
                Who::Field(name),
            );
        }
        return;
    }
    let Some(mut peeks) = controller
        .local(detail, PEEKS)
        .and_then(Value::as_object)
        .cloned()
    else {
        return;
    };
    let Some(read) = peeks.get_mut(&key) else {
        return;
    };
    if let Some(list) = read["fields"].as_array_mut() {
        list.retain(|each| each != name);
    }
    if !wants(read) && read["state"] == "loading" {
        controller.block_cancel(io, detail, &format!("{STEP}{key}"));
        peeks.remove(&key);
    }
    controller.set_local(io, detail, PEEKS, Value::Object(peeks));
}

/// An event of the block itself.
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
) -> bool {
    let open = match name {
        "peek" => true,
        "peekClose" => false,
        _ => return false,
    };
    if let (Some(detail), Some(field)) = (
        detail_of(controller, node),
        props.get("field").and_then(Value::as_str),
    ) {
        toggle(controller, io, env, &detail, field, open);
    }
    true
}

// ---- the model ----

fn label_of(row: &Value, schema: Option<&Value>, env: &Env<'_>) -> String {
    let label = match row["meta"]["displayLabel"].as_str() {
        Some(label) => label.to_owned(),
        None => display_value(row, schema),
    };
    if is_record_id(&Value::from(label.clone())) {
        message(env, "blocks.reference.open", &[])
    } else {
        label
    }
}

/// At most this many rows on a card.
const MAX_ROWS: usize = 6;

struct Card<'a> {
    controller: &'a Controller,
    env: &'a Env<'a>,
    detail: &'a str,
    types: &'a FieldTypes,
    references: &'a References,
}

impl Card<'_> {
    /// The peek of the reference `field` of `record`, `title` over it, showing the target's key
    /// fields, or the `fields` of the block's props (R5–R7).
    fn peek(&self, title: &str, field: &Value, record: &Value, fields: Option<&Value>) -> Value {
        let (controller, env) = (self.controller, self.env);
        let mut peek = object([("title", Value::from(title))]);
        let Some((target, id)) = linkage_of(field, record) else {
            // R7: a null reference.
            peek["status"] = Value::from("empty");
            peek["value"] = object([
                (
                    "text",
                    Value::from(message(env, "blocks.relatedRecord.none", &[])),
                ),
                ("empty", Value::Bool(true)),
            ]);
            return peek;
        };
        let unavailable = |mut peek: Value| {
            peek["status"] = Value::from("unavailable");
            peek["value"] = object([
                ("text", Value::from(message(env, "blocks.value.empty", &[]))),
                (
                    "unavailable",
                    Value::from(message(env, "blocks.reference.unavailable", &[])),
                ),
            ]);
            peek
        };
        if !object_permission(env, &target).read {
            return unavailable(peek);
        }
        let schema = controller.schema_of(&target);
        let route = record_route(env, controller.area, &target, &id);
        let row = match held(controller, self.detail, &target, &id) {
            Held::Gone => return unavailable(peek),
            Held::Row(row) => Some(row),
            Held::Unknown => None,
        };
        // The text and icon of the reference: the target's own display value, else the label the
        // detail already holds for it.
        let known = match row {
            Some(row) => Some(label_of(row, schema, env)),
            None => reference_of(self.references, field, record).map(|reference| reference.label),
        };
        if let Some(text) = known {
            let mut value = object([("text", Value::from(text))]);
            if let Some(link) = route.clone() {
                value["link"] = link;
            }
            if let Some(icon) = crate::display::collection_icon(schema) {
                value["icon"] = Value::from(icon);
            }
            peek["value"] = value;
        }
        let (Some(row), Some(schema)) = (row, schema) else {
            // A failed definition read leaves the display value and the link (R4).
            if row.is_some()
                && matches!(
                    controller.catalog_status(&format!("collection:{target}")),
                    Some(Catalog::Error(_))
                )
            {
                peek["status"] = Value::from("ready");
                peek["rows"] = Value::Array(Vec::new());
                self.ready(&mut peek, route);
                return peek;
            }
            peek["status"] = Value::from("loading");
            peek["loadingLabel"] = Value::from(message(env, "blocks.relatedRecord.loading", &[]));
            return peek;
        };
        let rows = match fields {
            Some(props) => self.entries(schema, row, props),
            None => highlight_fields_of(schema)
                .iter()
                .filter_map(|name| self.own(schema, row, name))
                .collect(),
        };
        peek["status"] = Value::from("ready");
        peek["rows"] = Value::Array(rows);
        self.ready(&mut peek, route);
        peek
    }

    /// The own field `name` of the target: one with no value shows its dash (R6).
    fn own(&self, schema: &Value, row: &Value, name: &str) -> Option<Value> {
        let shown = readable_field(schema, self.env, name)?;
        Some(object([
            ("field", Value::from(name)),
            ("label", Value::from(field_label(shown))),
            (
                "value",
                field_display(
                    self.env,
                    self.controller.area,
                    shown,
                    row,
                    self.types,
                    self.references,
                    true,
                    true,
                    Some(schema),
                ),
            ),
        ]))
    }

    /// Kn-dev spec p8/40 R24: the block's `fields`. A plain name is as `own`; a label, a format, a
    /// path or a formula makes a row only when there is a value.
    fn entries(&self, schema: &Value, row: &Value, props: &Value) -> Vec<Value> {
        let values = Values {
            controller: self.controller,
            env: self.env,
            detail: self.detail,
            types: self.types,
            references: self.references,
        };
        record_values::entries(props, "fields")
            .into_iter()
            .enumerate()
            .filter_map(|(index, entry)| match entry.plain() {
                Some(name) => {
                    usable_fields(schema, &[name]).first()?;
                    self.own(schema, row, name)
                }
                None => values
                    .shown(schema, row, entry, index, true)
                    .map(Shown::row),
            })
            .take(MAX_ROWS)
            .collect()
    }

    fn ready(&self, peek: &mut Value, route: Option<Value>) {
        if let Some(route) = route {
            peek["open"] = route;
            peek["openLabel"] = Value::from(message(self.env, "blocks.relatedRecord.open", &[]));
        }
    }
}

/// R11: the peek of a reference value on a record detail's field list or `kn.record-field`, when
/// the value links, its target's definition is read and names key fields to show. `value` is the
/// field's display, already built.
pub(crate) fn field_peek(
    controller: &Controller,
    env: &Env<'_>,
    detail: &str,
    shown: &Value,
    record: &Value,
    value: &Value,
    context: (&FieldTypes, &References),
) -> Option<Value> {
    if value.get("link").is_none() || formatter_of(shown, context.0) != "reference" {
        return None;
    }
    let (target, _) = linkage_of(shown, record)?;
    let schema = controller.schema_of(&target)?;
    if highlight_fields_of(schema).is_empty() {
        return None;
    }
    let card = Card {
        controller,
        env,
        detail,
        types: context.0,
        references: context.1,
    };
    Some(card.peek(&field_label(shown), shown, record, None))
}

/// The model of `kn.related-record`.
pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let status = |name: &str| object([("status", Value::from(name))]);
    let Some(detail) = detail_of(controller, node) else {
        return status("noRecord");
    };
    let Some(name) = props.get("field").and_then(Value::as_str) else {
        return status("unknown");
    };
    let reference = match reference_field(controller, env, &detail, name) {
        Ok(reference) => reference,
        Err("unknown") => {
            return object([
                ("status", Value::from("unknown")),
                (
                    "errorText",
                    Value::from(message(env, "blocks.record.unknownField", &[])),
                ),
            ]);
        }
        Err(other) => return status(other),
    };
    let detail_props = controller.block_props(&detail).cloned().unwrap_or_default();
    let (Some((schema, types)), Some(record)) = (
        schema_ref(controller, &detail_props),
        record_ref(controller, &detail),
    ) else {
        return status("loading");
    };
    if record_form::blank_not_applying(env, schema, &types, record)
        .iter()
        .any(|each| each == name)
    {
        return status("hidden");
    }
    let title = props
        .get("title")
        .and_then(Value::as_str)
        .filter(|title| !title.is_empty())
        .map_or_else(|| field_label(&reference.field), str::to_owned);
    let fields = props
        .get("fields")
        .is_some_and(Value::is_array)
        .then(|| Value::Object(props.clone()));
    let references = references_of(controller, &detail);
    let card = Card {
        controller,
        env,
        detail: &detail,
        types: &types,
        references: &references,
    };
    let peek = card.peek(&title, &reference.field, record, fields.as_ref());
    object([
        ("status", Value::from("ready")),
        (
            "variant",
            Value::from(if is_chip(props) { "chip" } else { "card" }),
        ),
        ("title", Value::from(title)),
        ("peek", peek),
    ])
}

#[cfg(test)]
pub(crate) mod tests;
