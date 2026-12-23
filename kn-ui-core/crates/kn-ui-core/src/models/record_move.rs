//! One move of one record (kn-dev spec p8/31 R1–R9): the board, the calendar and the timeline
//! all write here. A surface computes the new wire values of the fields it moves; this module
//! keeps the new place until a read shows it, writes one `PATCH` with `If-Match`, offers Undo,
//! shows a refusal, and holds the "Move…" dialog.
//!
//! Kept per node: `moves` (key → the values drawn over a row that predates the write), `moveRun`
//! (the write in flight: one per block), `undo`, `moveError`, `moveDialog`.
//!
//! An entry of `moves` is drawn while its write runs, and after it while the row read carries an
//! `updatedAt` the write was made from (a stale row); a row with another `updatedAt` shows the
//! server's values.

use serde_json::{Map, Value};

use crate::controller::{Controller, Env, encode_component};
use crate::display::message;
use crate::egress::Request;
use crate::fields::{
    Converted, FieldTypes, field_value, from_control_value, is_editable, name_of,
    object_permission, renderer_of, storage_of, to_control_value,
};
use crate::io::{Failure, Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};
use crate::models::record_form::{self, Control};
use crate::models::record_list_views::etag_of;
use crate::models::record_write;

/// The step of a move's `PATCH`, followed by the record's id.
pub(crate) const STEP: &str = "move:";

/// Whether a lifecycle governs the field (R3a): the server refuses every `PATCH` of it.
pub(crate) fn bound(field: &Value) -> bool {
    field.get("lifecycle").is_some_and(Value::is_string)
}

/// Whether the caller may move records by writing `fields` of `collection` (R3): the collection
/// is writable, the caller may edit it, and each field is editable and not lifecycle-bound.
pub(crate) fn writable(env: &Env<'_>, schema: &Value, collection: &str, fields: &[&Value]) -> bool {
    !env.read_only
        && schema.get("readOnly") != Some(&Value::Bool(true))
        && object_permission(env, collection).edit
        && !fields.is_empty()
        && fields
            .iter()
            .all(|field| is_editable(field, schema, env, true) && !bound(field))
}

pub(crate) fn updated_at(record: &Value) -> Option<&str> {
    record["attributes"]["updatedAt"]
        .as_str()
        .filter(|text| !text.is_empty())
}

fn local_map(controller: &Controller, node: &str, name: &str) -> Map<String, Value> {
    controller
        .local(node, name)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// The record id the block is writing, if one is (R4).
pub(crate) fn in_flight<'a>(controller: &'a Controller, node: &str) -> Option<&'a str> {
    controller
        .local(node, "moveRun")
        .and_then(|run| str_of(run, "key"))
}

fn entry_applies(controller: &Controller, node: &str, entry: &Value, record: &Value) -> bool {
    in_flight(controller, node) == str_of(record, "id")
        || updated_at(record).is_some_and(|at| {
            entry["stale"]
                .as_array()
                .is_some_and(|stale| stale.iter().any(|each| each == at))
        })
}

/// The record as drawn: with the values of a move the read does not show yet (R4, R5).
pub(crate) fn overlaid(
    controller: &Controller,
    node: &str,
    fields: &[Value],
    record: &Value,
) -> Value {
    let Some(entry) = controller
        .local(node, "moves")
        .and_then(|moves| moves.get(str_of(record, "id").unwrap_or_default()))
        .filter(|entry| entry_applies(controller, node, entry, record))
    else {
        return record.clone();
    };
    let mut record = record.clone();
    for (name, value) in entry["values"].as_object().into_iter().flatten() {
        let target = fields
            .iter()
            .find(|field| name_of(field) == name)
            .and_then(|field| str_of(&field["reference"], "target"));
        let Some(target) = target else {
            record["attributes"][name.as_str()] = value.clone();
            continue;
        };
        let mut relationship = object([(
            "data",
            value.as_str().map_or(Value::Null, |id| {
                object([("type", Value::from(target)), ("id", Value::from(id))])
            }),
        )]);
        if let Some(label) = entry["labels"].get(name) {
            relationship["meta"] = object([("label", label.clone())]);
        }
        record["relationships"][name.as_str()] = relationship;
        if let Some(attributes) = record["attributes"].as_object_mut() {
            attributes.remove(name);
        }
    }
    record
}

/// Whether two wire values of a field are the same: an instant however it is written.
fn same(field: Option<&Value>, a: &Value, b: &Value) -> bool {
    if a == b {
        return true;
    }
    let dated = field.is_some_and(|field| str_of(field, "type") == Some("DATETIME"));
    dated
        && crate::format::instant_of(a)
            .zip(crate::format::instant_of(b))
            .is_some_and(|(a, b)| a == b)
}

/// One move to write.
pub(crate) struct Move<'a> {
    pub(crate) collection: &'a str,
    /// The collection's fields, to tell a relationship from an attribute.
    pub(crate) fields: &'a [Value],
    /// The record as read (not overlaid).
    pub(crate) record: &'a Value,
    /// The name the messages call it by.
    pub(crate) title: String,
    /// The wire values to write; a value the record already shows is left out.
    pub(crate) values: Map<String, Value>,
    /// The display labels of new references.
    pub(crate) labels: Map<String, Value>,
}

/// Starts a move (R2, R4): nothing while one is in flight, or when nothing changes. A preview
/// reports it `inert` (R20).
pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    wanted: Move<'_>,
) -> bool {
    if in_flight(controller, node).is_some() {
        return false;
    }
    let Some(key) = str_of(wanted.record, "id").map(str::to_owned) else {
        return false;
    };
    let shown = overlaid(controller, node, wanted.fields, wanted.record);
    let mut values = wanted.values;
    let mut previous = Map::new();
    values.retain(|name, value| {
        let current = field_value(&shown, name).cloned().unwrap_or(Value::Null);
        let field = wanted.fields.iter().find(|field| name_of(field) == name);
        let changed = !same(field, &current, value);
        if changed {
            previous.insert(name.clone(), current);
        }
        changed
    });
    if values.is_empty() {
        return false;
    }
    let Some(at) = updated_at(wanted.record) else {
        return false;
    };
    // The row may be older than the last write's answer.
    let entry = local_map(controller, node, "moves").remove(&key);
    let etag = entry
        .as_ref()
        .filter(|entry| entry_applies(controller, node, entry, wanted.record))
        .and_then(|entry| str_of(entry, "now"))
        .unwrap_or(at)
        .to_owned();
    if controller.preview() {
        controller.inert(io, "invoke");
        return false;
    }
    let labels = previous
        .keys()
        .filter_map(|name| {
            let label = shown["relationships"][name.as_str()]["meta"].get("label")?;
            Some((name.clone(), label.clone()))
        })
        .collect::<Map<_, _>>();
    send(
        controller,
        io,
        node,
        Write {
            collection: wanted.collection,
            fields: wanted.fields,
            key,
            title: wanted.title,
            values,
            labels: wanted.labels,
            previous,
            previous_labels: labels,
            row_at: at.to_owned(),
            etag,
            undo: false,
        },
    )
}

/// Sends the last move's previous values back (R7, R8).
pub(crate) fn undo(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    collection: &str,
    fields: &[Value],
    records: &[Value],
) -> bool {
    if in_flight(controller, node).is_some() {
        return false;
    }
    let Some(undo) = controller.local(node, "undo").cloned() else {
        return false;
    };
    let (Some(key), Some(etag), Some(previous)) = (
        str_of(&undo, "key").map(str::to_owned),
        str_of(&undo, "etag").map(str::to_owned),
        undo["values"].as_object().cloned(),
    ) else {
        return false;
    };
    if controller.preview() {
        controller.inert(io, "invoke");
        return false;
    }
    let row_at = records
        .iter()
        .find(|record| str_of(record, "id") == Some(key.as_str()))
        .and_then(updated_at)
        .unwrap_or(&etag)
        .to_owned();
    send(
        controller,
        io,
        node,
        Write {
            collection,
            fields,
            key,
            title: str_of(&undo, "title").unwrap_or_default().to_owned(),
            labels: undo["labels"].as_object().cloned().unwrap_or_default(),
            values: previous,
            previous: Map::new(),
            previous_labels: Map::new(),
            row_at,
            etag,
            undo: true,
        },
    )
}

struct Write<'a> {
    collection: &'a str,
    fields: &'a [Value],
    key: String,
    title: String,
    values: Map<String, Value>,
    labels: Map<String, Value>,
    previous: Map<String, Value>,
    previous_labels: Map<String, Value>,
    row_at: String,
    etag: String,
    undo: bool,
}

fn send(controller: &mut Controller, io: &mut Io, node: &str, write: Write<'_>) -> bool {
    let mut moves = local_map(controller, node, "moves");
    let prior = moves.get(&write.key).cloned();
    let mut values = Map::new();
    let mut labels = Map::new();
    let mut stale = Vec::new();
    if let Some(prior) = &prior {
        values = prior["values"].as_object().cloned().unwrap_or_default();
        labels = prior["labels"].as_object().cloned().unwrap_or_default();
        stale = prior["stale"].as_array().cloned().unwrap_or_default();
    }
    values.extend(write.values.clone());
    for name in write.values.keys() {
        labels.remove(name);
    }
    labels.extend(write.labels.clone());
    for at in [&write.row_at, &write.etag] {
        if !stale.iter().any(|each| each == at.as_str()) {
            stale.push(Value::from(at.as_str()));
        }
    }
    moves.insert(
        write.key.clone(),
        object([
            ("values", Value::Object(values)),
            ("labels", Value::Object(labels)),
            ("stale", Value::Array(stale)),
        ]),
    );
    let body = record_write::body(
        write.collection,
        Some(&write.key),
        write.fields,
        &write.values,
    );
    let mut request = Request::post(
        format!(
            "/api/{}/{}",
            encode_component(write.collection),
            encode_component(&write.key)
        ),
        body,
        REQUEST_TIMEOUT_MS,
    );
    request.method = "PATCH";
    request
        .headers
        .insert("If-Match".into(), Value::from(etag_of(&write.etag)));
    controller.set_local(io, node, "moveError", Value::Null);
    controller.set_local(io, node, "moveDialog", Value::Null);
    controller.set_local(io, node, "undo", Value::Null);
    controller.set_local(io, node, "moves", Value::Object(moves));
    controller.set_local(
        io,
        node,
        "moveRun",
        object([
            ("key", Value::from(write.key.as_str())),
            ("title", Value::from(write.title)),
            ("previous", Value::Object(write.previous)),
            ("labels", Value::Object(write.previous_labels)),
            ("undo", Value::Bool(write.undo)),
            ("prior", prior.unwrap_or(Value::Null)),
        ]),
    );
    let step = format!("{STEP}{}", write.key);
    controller.block_http(io, node, &step, request)
}

/// The move's answer (R5–R7). The caller reads its source again after either.
pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    reply: &Reply,
) -> bool {
    let Some(run) = controller.local(node, "moveRun").cloned() else {
        return false;
    };
    let key = str_of(&run, "key").unwrap_or_default().to_owned();
    let title = str_of(&run, "title").unwrap_or_default().to_owned();
    controller.set_local(io, node, "moveRun", Value::Null);
    let mut moves = local_map(controller, node, "moves");
    let ok = reply
        .ok_body()
        .cloned()
        .or_else(|| matches!(reply, Reply::Answer { status: 204, .. }).then(Value::default));
    let Some(body) = ok else {
        match run.get("prior").filter(|prior| !prior.is_null()) {
            Some(prior) => moves.insert(key, prior.clone()),
            None => moves.remove(&key),
        };
        controller.set_local(io, node, "moves", Value::Object(moves));
        let text = refusal(env, reply, &title);
        controller.set_local(io, node, "moveError", Value::from(text));
        return false;
    };
    for warning in body["meta"]["validationWarnings"]
        .as_array()
        .into_iter()
        .flatten()
    {
        io.push(object([
            ("kind", Value::from("toast")),
            ("severity", Value::from("warning")),
            (
                "text",
                Value::from(str_of(warning, "message").unwrap_or_default()),
            ),
        ]));
    }
    let now = body["data"]["attributes"]["updatedAt"]
        .as_str()
        .map(str::to_owned);
    if let Some(entry) = moves.get_mut(&key) {
        entry["now"] = now.clone().map_or(Value::Null, Value::from);
    }
    controller.set_local(io, node, "moves", Value::Object(moves));
    if let (false, Some(now)) = (run["undo"] == true, now) {
        controller.set_local(
            io,
            node,
            "undo",
            object([
                ("key", Value::from(key)),
                ("title", Value::from(title)),
                ("values", run["previous"].clone()),
                ("labels", run["labels"].clone()),
                ("etag", Value::from(now)),
            ]),
        );
    }
    controller.record_written(io);
    true
}

/// R6: the server's reason, a stale record, or an outcome nobody knows.
fn refusal(env: &Env<'_>, reply: &Reply, name: &str) -> String {
    let name = ("name", Value::from(name));
    if let Reply::Failed(Failure::Network | Failure::Timeout) = reply {
        return message(env, "blocks.move.unknown", &[name]);
    }
    let error = match reply {
        Reply::Answer {
            body: Some(body), ..
        } => body["errors"][0].clone(),
        _ => Value::Null,
    };
    if reply.error_status() == Some(409) && str_of(&error, "code") == Some("STALE_WRITE") {
        return message(env, "blocks.move.stale", &[name]);
    }
    match str_of(&error, "detail")
        .or_else(|| str_of(&error, "title"))
        .filter(|text| !text.is_empty())
    {
        Some(detail) => message(
            env,
            "blocks.move.refused",
            &[name, ("detail", Value::from(detail))],
        ),
        None => message(env, "blocks.move.failed", &[name]),
    }
}

/// Opens the "Move…" dialog of `key` over the control values its fields hold now.
#[allow(clippy::too_many_arguments)]
pub(crate) fn open(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    title: String,
    fields: &[Value],
    types: &FieldTypes,
    record: &Value,
) {
    if in_flight(controller, node).is_some() {
        return;
    }
    let mut values = Map::new();
    let mut labels = Map::new();
    for field in fields {
        let name = name_of(field);
        let mut stored = field_value(record, name).cloned().unwrap_or(Value::Null);
        // A calendar's day control holds the day of a longer value.
        if str_of(field, "type") == Some("DATE")
            && let Some(day) = stored.as_str().and_then(|text| text.get(..10))
        {
            stored = Value::from(day);
        }
        let control = to_control_value(
            renderer_of(field, types),
            &stored,
            &Map::new(),
            env.time_zone,
        );
        values.insert(name.to_owned(), control);
        if let Some(label) = record["relationships"][name]["meta"].get("label") {
            labels.insert(name.to_owned(), label.clone());
        }
    }
    controller.set_local(
        io,
        node,
        "moveDialog",
        object([
            ("key", Value::from(key)),
            ("title", Value::from(title)),
            ("values", Value::Object(values.clone())),
            ("initial", Value::Object(values)),
            ("labels", Value::Object(labels)),
            ("errors", object([])),
        ]),
    );
}

/// The open dialog.
pub(crate) fn dialog(controller: &Controller, node: &str) -> Option<Value> {
    controller
        .local(node, "moveDialog")
        .filter(|dialog| dialog.is_object())
        .cloned()
}

pub(crate) fn set_dialog(controller: &mut Controller, io: &mut Io, node: &str, dialog: Value) {
    controller.set_local(io, node, "moveDialog", dialog);
}

/// The converted wire value of a dialog control, or the message of its failed check.
pub(crate) fn converted(
    env: &Env<'_>,
    field: &Value,
    types: &FieldTypes,
    control: &Value,
) -> Result<Value, String> {
    match from_control_value(
        env,
        field,
        renderer_of(field, types),
        control,
        storage_of(field, types),
    ) {
        Converted::Ok { value, .. } => Ok(value),
        Converted::Failed(text) => Err(text),
    }
}

/// The events every surface takes alike; `true` when `name` was one.
pub(crate) fn common_event(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    name: &str,
    payload: &Value,
    fields: &[Value],
) -> bool {
    match name {
        "dismissUndo" => controller.set_local(io, node, "undo", Value::Null),
        "dismissMoveError" => controller.set_local(io, node, "moveError", Value::Null),
        "moveCancel" => {
            controller.set_local(io, node, "moveDialog", Value::Null);
        }
        "moveChange" => {
            if let Some(mut dialog) = dialog(controller, node)
                && let Some(field) = str_of(payload, "field")
                && dialog["values"].get(field).is_some()
            {
                dialog["values"][field] = payload.get("value").cloned().unwrap_or(Value::Null);
                if let Some(errors) = dialog["errors"].as_object_mut() {
                    errors.remove(field);
                }
                set_dialog(controller, io, node, dialog);
            }
        }
        "moveSearch" => {
            let target = str_of(payload, "field")
                .and_then(|name| fields.iter().find(|field| name_of(field) == name))
                .and_then(|field| Some((name_of(field), str_of(&field["reference"], "target")?)));
            if let Some((field, target)) = target.filter(|_| dialog(controller, node).is_some()) {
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
        _ => return false,
    }
    true
}

/// A dialog's reference search that waited for its target's definition goes now.
pub(crate) fn resume_searches(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    fields: &[Value],
) {
    for (field, text, target) in record_form::waiting_searches(controller, node, fields) {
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

/// Whether `step` is a dialog's reference search, and settles it.
pub(crate) fn search_answered(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    step: &str,
    reply: &Reply,
) -> bool {
    if !record_form::is_search_step(step) || dialog(controller, node).is_none() {
        return false;
    }
    record_form::search_answered(controller, io, node, step, reply);
    true
}

/// The members every movable block shares: `undo`, the refusal under `error_member`, `moving`,
/// `moveLabel` when something is movable, and the lifecycle `note`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn members(
    controller: &Controller,
    env: &Env<'_>,
    node: &str,
    fields: &[Value],
    types: &FieldTypes,
    error_member: &str,
    movable: bool,
    lifecycle: bool,
    model: &mut Value,
) {
    let text = |key: &str| Value::from(message(env, key, &[]));
    if movable {
        model["moveLabel"] = text("blocks.move.menu");
    }
    if lifecycle {
        model["note"] = text("blocks.move.transitionOnly");
    }
    if let Some(error) = controller.local(node, "moveError").filter(|e| !e.is_null()) {
        model[error_member] = error.clone();
    }
    if let Some(undo) = controller
        .local(node, "undo")
        .filter(|undo| !undo.is_null())
    {
        model["undo"] = object([
            (
                "text",
                Value::from(message(
                    env,
                    "blocks.move.done",
                    &[("name", undo["title"].clone())],
                )),
            ),
            ("label", text("blocks.move.undo")),
            ("dismissLabel", text("blocks.move.dismiss")),
        ]);
    }
    let Some(dialog) = dialog(controller, node) else {
        return;
    };
    let values = dialog["values"].as_object().cloned().unwrap_or_default();
    let controls: Vec<Value> = fields
        .iter()
        .filter(|field| values.contains_key(name_of(field)))
        .map(|field| {
            let name = name_of(field);
            record_form::control_of(
                controller,
                env,
                node,
                field,
                types,
                &Control {
                    values: &values,
                    error: dialog["errors"][name].as_str(),
                    busy: in_flight(controller, node).is_some(),
                    stored_record: true,
                    stored_label: (dialog["initial"][name] == values[name])
                        .then(|| str_of(&dialog["labels"], name).map(str::to_owned))
                        .flatten(),
                },
            )
        })
        .collect();
    model["moving"] = object([
        ("key", dialog["key"].clone()),
        (
            "title",
            Value::from(message(
                env,
                "blocks.move.title",
                &[("name", dialog["title"].clone())],
            )),
        ),
        ("controls", Value::Array(controls)),
        ("confirmLabel", text("blocks.move.confirm")),
        ("cancelLabel", text("blocks.move.cancel")),
    ]);
}

/// The move fixtures (`ui/conformance/render/models/kn.*.move.json`) replayed for the unit tests
/// of the three surfaces.
#[cfg(test)]
pub(crate) mod harness {
    use serde_json::{Value, json};

    pub(crate) const LIST: &str = "kn.record-list.move.json";
    pub(crate) const TREE: &str = "kn.interval-tree.move.json";

    pub(crate) struct Drawn {
        core: crate::UiCore,
        now: String,
    }

    pub(crate) fn fixture(name: &str) -> Value {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/render/models/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json")
    }

    /// Replays `fixture` up to its first move event, or up to the step noted `until`.
    pub(crate) fn replay(fixture: &Value, until: Option<&str>) -> Drawn {
        let now = fixture["context"]["now"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let mut core = crate::UiCore::new(
            &fixture["catalog"],
            fixture["manifest"].clone(),
            fixture["context"].clone(),
        );
        for step in fixture["steps"].as_array().into_iter().flatten() {
            let name = step["input"]["name"].as_str().unwrap_or_default();
            let stop = match until {
                Some(note) => step["note"].as_str().is_some_and(|n| n.starts_with(note)),
                None => name == "move" || name == "moveOpen",
            };
            if stop {
                return Drawn { core, now };
            }
            core.handle(&step["input"], Some(&now));
        }
        assert!(until.is_none(), "no step noted {until:?}");
        Drawn { core, now }
    }

    impl Drawn {
        /// The effects of one event at the node `node`.
        pub(crate) fn send(&mut self, node: &str, name: &str, payload: Value) -> Vec<Value> {
            let input = json!({"kind": "event", "session": "s1", "generation": "2",
                "node": node, "name": name, "payload": payload});
            let output = self.core.handle(&input, Some(&self.now)).to_json();
            output["effects"].as_array().cloned().unwrap_or_default()
        }

        /// The `PATCH`es of one `move`.
        pub(crate) fn patches(&mut self, node: &str, payload: Value) -> Vec<Value> {
            let mut effects = self.send(node, "move", payload);
            effects.retain(|effect| effect["method"] == "PATCH");
            effects
        }

        pub(crate) fn model(&self, id: &str) -> Value {
            fn find<'a>(node: &'a Value, id: &str) -> Option<&'a Value> {
                if node["id"] == id && node.get("model").is_some() {
                    return Some(node);
                }
                match node {
                    Value::Object(members) => members.values().find_map(|each| find(each, id)),
                    Value::Array(items) => items.iter().find_map(|each| find(each, id)),
                    _ => None,
                }
            }
            let tree = self.core.tree("s1").expect("the session");
            find(tree, id).expect("the node")["model"].clone()
        }

        /// The board's cards, or the calendar's chips.
        pub(crate) fn cards(&self) -> Vec<Value> {
            let body = self.model("list")["body"].clone();
            let lists: Vec<&Value> = if body["kind"] == "calendar" {
                body["weeks"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|week| week.as_array().into_iter().flatten())
                    .map(|day| &day["entries"])
                    .collect()
            } else {
                body["lanes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|lane| &lane["cards"])
                    .collect()
            };
            lists
                .into_iter()
                .flat_map(|list| list.as_array().into_iter().flatten().cloned())
                .collect()
        }
    }
}
