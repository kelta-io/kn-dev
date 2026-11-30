//! `kn.signature-input` (kn-dev spec p2/45 R12–R19, C2, C3): a signature captured as a PNG
//! attachment in kn-files (p6/04) on the record in context. The stroke model (R18) lives here, not
//! in a TS file (p2/46 R48): points normalized to 0–1 of the pad, `add_point` drops one closer
//! than 0.002 to the last, `ink_length` sums the segments in pad widths, `simplify` keeps the shape
//! within 0.001 (Ramer–Douglas–Peucker). Vectors: kn-protocol `ui/conformance/signature/`.
//!
//! The renderer sends `stroke {points, width, height}` (one finished stroke, at most 1,000 points,
//! with the pad's size in points), `clear`, `typed {on}`, `name {text}`, `sign {width, height}`,
//! `view` and `reload`; it draws the strokes the model holds. Sign renders through the `Ink` port
//! (`ink.render`, offered only with the context's `ink` capability; answered like a pick: one
//! PNG handle with its size and SHA-256, so no byte enters the core), creates the attachment
//! (`POST /modules/kn-files/attachments`), sends the bytes to its presigned link (`upload`), and
//! completes it. With `field` it then `PATCH`es `{attachment, sha256, method}` to the record with
//! its `If-Match`; a `409` opens the record's conflict and keeps the attachment, so Sign links it
//! again. A failure at any step keeps the strokes.
//!
//! The record in context is the nearest `kn.record-detail` or `kn.record-form`, or the node's own
//! read of its `record` prop (`{collection, id}`). A create form shows `save-first`. Signing needs
//! update access to the record (R13): the object permission, the detail's own checks, an editable
//! `field`, and both kn-files routes; otherwise the current signature shows read-only.
//!
//! Kept per node: `strokes`, `pad` (`{width, height}`), `typed`, `name`, `step`, `failure`,
//! `file`, `created`, `method`, `pendingLink`, `current`, `currentFor`, `signer`, and, for its
//! own read, `record`, `etag`, `recordStatus`, `conflict`.

use serde_json::{Map, Value, json};

use crate::controller::{Controller, Env, JSON_API, encode_component};
use crate::egress::Request;
use crate::fields::{field_named, field_visibility, object_permission};
use crate::format::format_value;
use crate::io::{Io, REQUEST_TIMEOUT_MS, Reply};
use crate::json::{object, str_of};
use crate::models::upload_button::{first_error, upload_link};
use crate::models::{record_detail, record_form, record_write};

pub(crate) const KEY: &str = "kn.signature-input";
const MODULE: &str = "kn-files";

/// Points closer than this to the last are dropped (R18).
pub(crate) const MIN_DISTANCE: f64 = 0.002;
/// `simplify` keeps every point farther than this from the kept line (R18).
pub(crate) const TOLERANCE: f64 = 0.001;
/// Sign's default: total stroke length of 0.15 of the pad's width (R14).
pub(crate) const DEFAULT_MIN_INK: f64 = 0.15;
const MAX_EVENT_POINTS: usize = 1_000;
const MAX_STROKES: usize = 100;
const MAX_POINTS: usize = 10_000;
const MAX_NAME: usize = 100;
/// The rendered PNG: 2× the pad, at most 1200 × 400 pixels (R14).
const MAX_PIXELS: (f64, f64) = (1200.0, 400.0);
const DEFAULT_PAD: (f64, f64) = (600.0, 200.0);

const RECORD_STEP: &str = "record";
const INK_STEP: &str = "ink";
const CREATE_STEP: &str = "create";
const PUT_STEP: &str = "put";
const COMPLETE_STEP: &str = "complete";
const LINK_STEP: &str = "link";
const CURRENT_STEP: &str = "current";
const SIGNER_STEP: &str = "signer";
const VIEW_STEP: &str = "view";

const RENDER_FAILED: &str = "kn.signature-input.render-failed";
const CREATE_FAILED: &str = "kn.signature-input.create-failed";
const UPLOAD_FAILED: &str = "kn.signature-input.upload-failed";
const COMPLETE_FAILED: &str = "kn.signature-input.complete-failed";
const LINK_FAILED: &str = "kn.signature-input.link-failed";
const LINK_CONFLICT: &str = "kn.signature-input.link-conflict";
const VIEW_FAILED: &str = "kn.signature-input.view-failed";
const SAVE_FIRST: &str = "kn.signature-input.save-first";
const FIELD_INVALID: &str = "kn.signature-input.field-invalid";
const SIGNED_BY: &str = "kn.signature-input.signed-by";
const SIGNED_ON: &str = "kn.signature-input.signed-on";

pub(crate) type Point = [f64; 2];

// ---- the stroke model (R18) ----

/// Appends `point` unless it is closer than [`MIN_DISTANCE`] to the stroke's last point; `true`
/// when it was kept.
pub(crate) fn add_point(stroke: &mut Vec<Point>, point: Point) -> bool {
    if let Some(last) = stroke.last()
        && (point[0] - last[0]).hypot(point[1] - last[1]) < MIN_DISTANCE
    {
        return false;
    }
    stroke.push(point);
    true
}

/// The strokes' total length in pad widths: `aspect` is the pad's height over its width, so a
/// vertical segment counts at its drawn size.
pub(crate) fn ink_length(strokes: &[Vec<Point>], aspect: f64) -> f64 {
    strokes
        .iter()
        .flat_map(|stroke| stroke.windows(2))
        .map(|pair| (pair[1][0] - pair[0][0]).hypot((pair[1][1] - pair[0][1]) * aspect))
        .sum()
}

/// The distance from `point` to the segment `a`–`b`.
fn segment_distance(point: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = dx * dx + dy * dy;
    let t = if length == 0.0 {
        0.0
    } else {
        (((point[0] - a[0]) * dx + (point[1] - a[1]) * dy) / length).clamp(0.0, 1.0)
    };
    (point[0] - (a[0] + t * dx)).hypot(point[1] - (a[1] + t * dy))
}

/// Ramer–Douglas–Peucker: the first and last points, and every point farther than `tolerance`
/// from the line kept between its neighbours, in order.
pub(crate) fn simplify(points: &[Point], tolerance: f64) -> Vec<Point> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut spans = vec![(0, points.len() - 1)];
    while let Some((first, last)) = spans.pop() {
        let mut farthest = (0.0, 0);
        for index in first + 1..last {
            let distance = segment_distance(points[index], points[first], points[last]);
            if distance > farthest.0 {
                farthest = (distance, index);
            }
        }
        if farthest.0 > tolerance {
            keep[farthest.1] = true;
            spans.push((first, farthest.1));
            spans.push((farthest.1, last));
        }
    }
    points
        .iter()
        .zip(keep)
        .filter_map(|(point, kept)| kept.then_some(*point))
        .collect()
}

/// The render's pixels per point: 2, less when that would pass 1200 × 400 pixels.
pub(crate) fn render_scale(width: f64, height: f64) -> f64 {
    (MAX_PIXELS.0 / width).min(MAX_PIXELS.1 / height).min(2.0)
}

/// A typed signature's name: trimmed, 1–100 characters.
pub(crate) fn typed_name(text: &str) -> Option<&str> {
    let name = text.trim();
    (1..=MAX_NAME)
        .contains(&name.chars().count())
        .then_some(name)
}

/// One finished stroke of a `stroke` event: each point clamped to the pad, rounded to 1e-4,
/// thinned by `add_point`, then simplified. `None` for a payload that is not a list of pairs.
pub(crate) fn stroke_of(points: &Value) -> Option<Vec<Point>> {
    let raw = points.as_array()?;
    if raw.is_empty() || raw.len() > MAX_EVENT_POINTS {
        return None;
    }
    let mut stroke = Vec::with_capacity(raw.len());
    for pair in raw {
        let pair = pair.as_array().filter(|pair| pair.len() == 2)?;
        let coordinate = |value: &Value| {
            value
                .as_f64()
                .filter(|v| v.is_finite())
                .map(|v| (v.clamp(0.0, 1.0) * 10_000.0).round() / 10_000.0)
        };
        add_point(&mut stroke, [coordinate(&pair[0])?, coordinate(&pair[1])?]);
    }
    Some(simplify(&stroke, TOLERANCE))
}

fn strokes_value(strokes: &[Vec<Point>]) -> Value {
    Value::Array(
        strokes
            .iter()
            .map(|stroke| Value::Array(stroke.iter().map(|p| json!([p[0], p[1]])).collect()))
            .collect(),
    )
}

fn strokes_from(value: Option<&Value>) -> Vec<Vec<Point>> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|stroke| {
            stroke
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| Some([p.get(0)?.as_f64()?, p.get(1)?.as_f64()?]))
                .collect()
        })
        .collect()
}

/// A pad size of an event: points, each 1–4000; `None` when absent or not numbers.
fn pad_of(payload: &Value) -> Option<(f64, f64)> {
    let side = |name: &str| {
        payload
            .get(name)
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v >= 1.0)
            .map(|v| v.min(4_000.0))
    };
    Some((side("width")?, side("height")?))
}

// ---- the record in context ----

/// The record the node signs: its node (an ancestor, or itself for its own read), whether that is
/// a create form, the collection and the record document.
struct Context {
    node: String,
    kind: ContextKind,
    collection: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContextKind {
    Own,
    Detail,
    Form,
}

fn own_record(props: &Map<String, Value>) -> Option<(&str, &str)> {
    let record = props.get("record")?;
    let collection = str_of(record, "collection").filter(|c| !c.is_empty())?;
    let id = str_of(record, "id").filter(|id| !id.is_empty())?;
    Some((collection, id))
}

fn context_of(controller: &Controller, node: &str, props: &Map<String, Value>) -> Option<Context> {
    if let Some((collection, _)) = own_record(props) {
        return Some(Context {
            node: node.to_owned(),
            kind: ContextKind::Own,
            collection: collection.to_owned(),
        });
    }
    let ancestor = controller.ancestor(node, &[record_detail::KEY, record_form::KEY])?;
    let kind = match controller
        .node(&ancestor)
        .and_then(|definition| str_of(definition, "type"))
    {
        Some(record_detail::KEY) => ContextKind::Detail,
        _ => ContextKind::Form,
    };
    let collection = controller
        .block_props(&ancestor)
        .and_then(record_detail::collection_of)?
        .to_owned();
    Some(Context {
        node: ancestor,
        kind,
        collection,
    })
}

fn is_create_form(controller: &Controller, context: &Context) -> bool {
    context.kind == ContextKind::Form
        && controller
            .block_props(&context.node)
            .and_then(|props| props.get("id"))
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
}

fn record_id(record: &Value) -> Option<&str> {
    str_of(record, "id").filter(|id| !id.is_empty())
}

fn route<'a>(env: &'a Env<'_>, key: &str, method: &str) -> Option<&'a Value> {
    env.module_route(MODULE, key, method)
}

fn field_prop(props: &Map<String, Value>) -> Option<&str> {
    props
        .get("field")
        .and_then(Value::as_str)
        .filter(|f| !f.is_empty())
}

/// `None` while the context's schema is unread; `Some(false)` for a `field` that is not a `JSON`
/// field of the collection.
fn field_valid(controller: &Controller, context: &Context, field: &str) -> Option<bool> {
    if context.kind == ContextKind::Own {
        return Some(true);
    }
    let schema = controller.schema_of(&context.collection)?;
    Some(field_named(schema, field).and_then(|f| str_of(f, "type")) == Some("JSON"))
}

/// Whether the caller may sign (R13).
fn can_sign(
    controller: &Controller,
    env: &Env<'_>,
    context: &Context,
    record: &Value,
    props: &Map<String, Value>,
) -> bool {
    let edit = match controller.schema_of(&context.collection) {
        Some(schema) if context.kind != ContextKind::Own => {
            record_detail::can_edit(env, schema, &context.collection, record)
        }
        _ => object_permission(env, &context.collection).edit,
    };
    let field_editable = field_prop(props)
        .is_none_or(|field| field_visibility(env, &context.collection, field) == "VISIBLE");
    edit && field_editable
        && env.offers("ink")
        && route(env, "attachments", "POST").is_some()
        && route(env, "completions", "POST").is_some()
}

fn min_ink(props: &Map<String, Value>) -> f64 {
    props
        .get("minInk")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(DEFAULT_MIN_INK)
}

fn aspect(controller: &Controller, node: &str) -> f64 {
    let (width, height) = controller
        .local(node, "pad")
        .and_then(pad_of)
        .unwrap_or(DEFAULT_PAD);
    height / width
}

fn ready_to_sign(controller: &Controller, node: &str, props: &Map<String, Value>) -> bool {
    if controller
        .local(node, "pendingLink")
        .is_some_and(Value::is_object)
    {
        return true;
    }
    if typed(controller, node, props) {
        let name = controller
            .local(node, "name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        typed_name(name).is_some()
    } else {
        let strokes = strokes_from(controller.local(node, "strokes"));
        ink_length(&strokes, aspect(controller, node)) >= min_ink(props)
    }
}

fn typed(controller: &Controller, node: &str, props: &Map<String, Value>) -> bool {
    props.get("typed") != Some(&Value::Bool(false))
        && controller.local(node, "typed") == Some(&Value::Bool(true))
}

fn busy(controller: &Controller, node: &str) -> bool {
    controller.local(node, "step").is_some_and(Value::is_string)
}

fn failure(env: &Env<'_>, key: Option<&str>, text: Option<String>) -> Value {
    let text = text.or_else(|| key.and_then(|key| env.message(key, &Map::new())));
    object([
        ("key", key.map_or(Value::Null, Value::from)),
        ("text", text.map_or(Value::Null, Value::from)),
    ])
}

fn fail(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str, key: &str) {
    controller.set_local(io, node, "failure", failure(env, Some(key), None));
    controller.set_local(io, node, "step", Value::Null);
}

/// A kn-files refusal: its catalog message for the code (`module.kn-files.error.<CODE>`), else
/// its detail, else the step's own copy.
fn refused(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    reply: &Reply,
    key: &str,
) {
    let body = match reply {
        Reply::Answer { body, .. } => body.as_ref(),
        Reply::Failed(_) => None,
    };
    let (code, detail) = first_error(body);
    let value = code
        .map(|code| format!("module.{MODULE}.error.{}", code.replace('_', "-")))
        .and_then(|module_key| {
            env.message(&module_key, &Map::new())
                .map(|text| failure(env, Some(&module_key), Some(text)))
        })
        .or_else(|| detail.map(|detail| failure(env, None, Some(detail))))
        .unwrap_or_else(|| failure(env, Some(key), None));
    controller.set_local(io, node, "failure", value);
    controller.set_local(io, node, "step", Value::Null);
}

fn json_api(request: &mut Request, io: &mut Io, idempotent: bool) {
    request
        .headers
        .insert("Accept".into(), Value::from(JSON_API));
    if request.body.is_some() {
        request
            .headers
            .insert("Content-Type".into(), Value::from(JSON_API));
    }
    if idempotent {
        request
            .headers
            .insert("Idempotency-Key".into(), Value::from(io.uuid()));
    }
}

// ---- the block ----

/// A newly shown node: its own record read when it names one, then its current signature.
pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    if own_record(props).is_some() {
        read_own(controller, io, node, props);
    }
    refresh(controller, io, env, node);
}

fn read_own(controller: &mut Controller, io: &mut Io, node: &str, props: &Map<String, Value>) {
    let Some((collection, id)) = own_record(props) else {
        return;
    };
    let path = format!(
        "/api/{}/{}",
        encode_component(collection),
        encode_component(id)
    );
    if controller.local(node, "record").is_none_or(Value::is_null) {
        controller.set_local(io, node, "recordStatus", Value::from("loading"));
    }
    if !controller.block_http(
        io,
        node,
        RECORD_STEP,
        Request::get(path, Vec::new(), REQUEST_TIMEOUT_MS),
    ) {
        controller.set_local(io, node, "recordStatus", Value::from("error"));
    }
}

/// The record of `context` was read: each signature node on it looks at its current signature.
pub(crate) fn context_ready(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    context: &str,
) {
    for node in controller.mounted_of(KEY) {
        let props = controller.block_props(&node).cloned().unwrap_or_default();
        if context_of(controller, &node, &props).is_some_and(|found| found.node == context) {
            refresh(controller, io, env, &node);
        }
    }
}

/// Reads the current signature when what it is changed: with `field`, the attachment its value
/// names; without, the newest `signature-<node id>-*` attachment of the record (R16).
fn refresh(controller: &mut Controller, io: &mut Io, env: &Env<'_>, node: &str) {
    let props = controller.block_props(node).cloned().unwrap_or_default();
    let Some(context) = context_of(controller, node, &props) else {
        return;
    };
    let Some(record) = record_detail::record_of(controller, &context.node) else {
        return;
    };
    let Some(id) = record_id(&record).map(str::to_owned) else {
        return;
    };
    let want = match field_prop(&props) {
        Some(field) => match record["attributes"][field]
            .get("attachment")
            .and_then(Value::as_str)
        {
            Some(attachment) if !attachment.is_empty() => format!("one:{attachment}"),
            _ => "none".to_owned(),
        },
        None => format!("list:{id}"),
    };
    if controller.local(node, "currentFor").and_then(Value::as_str) == Some(want.as_str()) {
        return;
    }
    controller.set_local(io, node, "currentFor", Value::from(want.as_str()));
    controller.set_local(io, node, "current", Value::Null);
    controller.set_local(io, node, "signer", Value::Null);
    let request = if let Some(attachment) = want.strip_prefix("one:") {
        route(env, "attachment", "GET").map(|one| {
            Request::get(
                env.module_path(one, &[attachment.to_owned()]),
                Vec::new(),
                REQUEST_TIMEOUT_MS,
            )
        })
    } else if want.starts_with("list:") {
        route(env, "attachments", "GET").map(|list| {
            Request::get(
                env.module_path(list, &[]),
                vec![
                    ("filter[collection]".to_owned(), context.collection.clone()),
                    ("filter[record]".to_owned(), id.clone()),
                    ("page[size]".to_owned(), "100".to_owned()),
                ],
                REQUEST_TIMEOUT_MS,
            )
        })
    } else {
        None
    };
    if let Some(mut request) = request {
        json_api(&mut request, io, false);
        controller.block_http(io, node, CURRENT_STEP, request);
    }
}

/// The signature attachment to show: `{id, name, createdBy, storedAt, sha256}` of a `STORED` one.
fn attachment_of(resource: &Value) -> Option<Value> {
    let attributes = &resource["attributes"];
    if str_of(attributes, "status") != Some("STORED") {
        return None;
    }
    Some(object([
        ("id", resource.get("id")?.clone()),
        ("name", attributes["name"].clone()),
        ("createdBy", attributes["createdBy"].clone()),
        ("storedAt", attributes["storedAt"].clone()),
        ("sha256", attributes["sha256"].clone()),
    ]))
}

/// The current signature is `attachment`: its signer's name is the caller's own, or one read.
fn show_current(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    attachment: Value,
) {
    let creator = &attachment["createdBy"];
    let user = (str_of(creator, "type") == Some("user"))
        .then(|| str_of(creator, "id"))
        .flatten()
        .map(str::to_owned);
    let principal = env.manifest.get("principal");
    controller.set_local(io, node, "current", attachment);
    controller.set_local(io, node, "signer", Value::Null);
    let Some(user) = user else {
        return;
    };
    if principal.and_then(|p| str_of(p, "id")) == Some(user.as_str())
        && let Some(name) = principal
            .and_then(|p| str_of(p, "displayName"))
            .filter(|name| !name.trim().is_empty())
    {
        controller.set_local(io, node, "signer", Value::from(name));
        return;
    }
    let mut request = Request::get(
        format!("/api/users/{}", encode_component(&user)),
        Vec::new(),
        REQUEST_TIMEOUT_MS,
    );
    json_api(&mut request, io, false);
    controller.block_http(io, node, SIGNER_STEP, request);
}

/// A user record's name: first and last, else the email.
fn user_name(document: &Value) -> Option<String> {
    let attributes = &document["data"]["attributes"];
    let part = |name: &str| str_of(attributes, name).unwrap_or_default().trim();
    let full = format!("{} {}", part("firstName"), part("lastName"))
        .trim()
        .to_owned();
    if full.is_empty() {
        str_of(attributes, "email")
            .filter(|email| !email.is_empty())
            .map(str::to_owned)
    } else {
        Some(full)
    }
}

/// The signature's file name: `signature-<node id>-<UTC timestamp>.png` (R14).
fn file_name(node: &str, now: &str) -> String {
    let stamp = now
        .parse::<jiff::Timestamp>()
        .map(|instant| instant.strftime("%Y%m%dT%H%M%SZ").to_string())
        .unwrap_or_else(|_| "00000000T000000Z".to_owned());
    format!("signature-{node}-{stamp}.png")
}

#[allow(clippy::too_many_lines)]
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    let Some(context) = context_of(controller, node, props) else {
        return true;
    };
    let record = record_detail::record_of(controller, &context.node);
    let signable = record
        .as_ref()
        .is_some_and(|record| can_sign(controller, env, &context, record, props))
        && !is_create_form(controller, &context);
    match name {
        "stroke" => {
            if !signable || busy(controller, node) || typed(controller, node, props) {
                return true;
            }
            let Some(stroke) = payload.get("points").and_then(stroke_of) else {
                return true;
            };
            let mut strokes = strokes_from(controller.local(node, "strokes"));
            let total: usize = strokes.iter().map(Vec::len).sum();
            if strokes.len() >= MAX_STROKES || total + stroke.len() > MAX_POINTS {
                return true;
            }
            strokes.push(stroke);
            if let Some((width, height)) = pad_of(payload) {
                controller.set_local(io, node, "pad", json!({"width": width, "height": height}));
            }
            controller.set_local(io, node, "strokes", strokes_value(&strokes));
            controller.set_local(io, node, "failure", Value::Null);
        }
        "clear" => {
            if !busy(controller, node) {
                controller.set_local(io, node, "strokes", Value::Array(Vec::new()));
                controller.set_local(io, node, "failure", Value::Null);
            }
        }
        "typed" => {
            if props.get("typed") != Some(&Value::Bool(false)) && !busy(controller, node) {
                let on = payload.get("on").and_then(Value::as_bool).unwrap_or(false);
                controller.set_local(io, node, "typed", Value::Bool(on));
                controller.set_local(io, node, "failure", Value::Null);
            }
        }
        "name" => {
            if !busy(controller, node) {
                let text: String = payload
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .chars()
                    .take(MAX_NAME * 2)
                    .collect();
                controller.set_local(io, node, "name", Value::from(text));
            }
        }
        "sign" => {
            if !signable || busy(controller, node) || !ready_to_sign(controller, node, props) {
                return true;
            }
            if controller
                .local(node, "pendingLink")
                .is_some_and(Value::is_object)
            {
                link(controller, io, env, node, props);
                return true;
            }
            let (width, height) = if typed(controller, node, props) {
                pad_of(payload)
            } else {
                controller.local(node, "pad").and_then(pad_of)
            }
            .unwrap_or(DEFAULT_PAD);
            let mut request = Map::new();
            if typed(controller, node, props) {
                let text = controller
                    .local(node, "name")
                    .and_then(Value::as_str)
                    .and_then(typed_name)
                    .unwrap_or_default()
                    .to_owned();
                request.insert("text".into(), Value::from(text));
                controller.set_local(io, node, "method", Value::from("typed"));
            } else {
                request.insert(
                    "strokes".into(),
                    controller
                        .local(node, "strokes")
                        .cloned()
                        .unwrap_or(Value::Array(Vec::new())),
                );
                controller.set_local(io, node, "method", Value::from("drawn"));
            }
            request.insert("width".into(), json!(width));
            request.insert("height".into(), json!(height));
            request.insert("scale".into(), json!(render_scale(width, height)));
            request.insert("background".into(), Value::from("#ffffff"));
            controller.set_local(io, node, "failure", Value::Null);
            controller.set_local(io, node, "step", Value::from("rendering"));
            if !controller.block_ink(io, node, INK_STEP, request) {
                fail(controller, io, env, node, RENDER_FAILED);
            }
        }
        "view" => {
            let attachment = controller
                .local(node, "current")
                .and_then(|current| str_of(current, "id"))
                .map(str::to_owned);
            let (Some(attachment), Some(links)) =
                (attachment, route(env, "download-links", "POST"))
            else {
                return true;
            };
            let mut request = Request::post(
                env.module_path(links, &[attachment]),
                Value::Null,
                REQUEST_TIMEOUT_MS,
            );
            request.body = None;
            json_api(&mut request, io, false);
            controller.block_http(io, node, VIEW_STEP, request);
        }
        "reload" => {
            if context.kind == ContextKind::Own {
                controller.set_local(io, node, "conflict", Value::Null);
                read_own(controller, io, node, props);
            }
        }
        _ => return false,
    }
    true
}

/// The `ink.render` answer: the PNG's handle, size and SHA-256 go to the create.
pub(crate) fn rendered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    files: &[Value],
) {
    let Some(props) = controller.block_props(node).cloned() else {
        return;
    };
    let file = files.first();
    let sha256 = file
        .and_then(|file| str_of(file, "sha256"))
        .filter(|digest| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        });
    let (Some(handle), Some(size), Some(sha256)) = (
        file.and_then(|file| str_of(file, "file")),
        file.and_then(|file| file.get("size"))
            .and_then(Value::as_u64)
            .filter(|size| *size > 0),
        sha256,
    ) else {
        return fail(controller, io, env, node, RENDER_FAILED);
    };
    let (Some(context), Some(create)) = (
        context_of(controller, node, &props),
        route(env, "attachments", "POST"),
    ) else {
        return fail(controller, io, env, node, CREATE_FAILED);
    };
    let Some(record) = record_detail::record_of(controller, &context.node)
        .and_then(|record| record_id(&record).map(str::to_owned))
    else {
        return fail(controller, io, env, node, CREATE_FAILED);
    };
    controller.set_local(
        io,
        node,
        "file",
        object([
            ("file", Value::from(handle)),
            ("size", Value::from(size)),
            ("sha256", Value::from(sha256)),
        ]),
    );
    let body = json!({"data": {"type": "attachments", "attributes": {
        "collection": context.collection,
        "record": record,
        "name": file_name(node, env.now),
        "size": size,
        "declaredType": "image/png",
        "sha256": sha256,
    }}});
    let mut request = Request::post(env.module_path(create, &[]), body, REQUEST_TIMEOUT_MS);
    json_api(&mut request, io, true);
    controller.set_local(io, node, "step", Value::from("creating"));
    if !controller.block_http(io, node, CREATE_STEP, request) {
        fail(controller, io, env, node, CREATE_FAILED);
    }
}

/// With `field`: one `PATCH` of `{attachment, sha256, method}` with the record's `If-Match`.
fn link(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    let (Some(field), Some(context), Some(pending)) = (
        field_prop(props),
        context_of(controller, node, props),
        controller.local(node, "pendingLink").cloned(),
    ) else {
        return;
    };
    let Some(id) = record_detail::record_of(controller, &context.node)
        .and_then(|record| record_id(&record).map(str::to_owned))
    else {
        return fail(controller, io, env, node, LINK_FAILED);
    };
    let values = Map::from_iter([(field.to_owned(), pending)]);
    let mut request = Request::post(
        format!(
            "/api/{}/{}",
            encode_component(&context.collection),
            encode_component(&id)
        ),
        record_write::body(&context.collection, Some(&id), &[], &values),
        REQUEST_TIMEOUT_MS,
    );
    request.method = "PATCH";
    if let Some(etag) = controller
        .local(&context.node, "etag")
        .and_then(Value::as_str)
    {
        request.headers.insert("If-Match".into(), Value::from(etag));
    }
    controller.set_local(io, node, "failure", Value::Null);
    controller.set_local(io, node, "step", Value::from("linking"));
    if !controller.block_http(io, node, LINK_STEP, request) {
        fail(controller, io, env, node, LINK_FAILED);
    }
}

/// The signature is stored (and linked): the pad empties and the record's page reads again.
fn signed(controller: &mut Controller, io: &mut Io, node: &str) {
    controller.set_local(io, node, "strokes", Value::Array(Vec::new()));
    controller.set_local(io, node, "name", Value::from(""));
    controller.set_local(io, node, "pendingLink", Value::Null);
    controller.set_local(io, node, "step", Value::Null);
    controller.set_local(io, node, "failure", Value::Null);
}

fn reread_context(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
) {
    let Some(context) = context_of(controller, node, props) else {
        return;
    };
    match context.kind {
        ContextKind::Own => read_own(controller, io, node, props),
        ContextKind::Detail => {
            let detail = controller
                .block_props(&context.node)
                .cloned()
                .unwrap_or_default();
            record_detail::read(controller, io, env, &context.node, &detail);
        }
        ContextKind::Form => controller.restart_block(io, env, &context.node, record_form::KEY),
    }
}

#[allow(clippy::too_many_lines)]
pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    reply: &Reply,
) {
    let Some(props) = controller.block_props(node).cloned() else {
        return;
    };
    match step {
        RECORD_STEP => {
            let Some(document) = reply
                .ok_body()
                .filter(|body| body["data"].is_object())
                .cloned()
            else {
                controller.set_local(io, node, "recordStatus", Value::from("error"));
                return;
            };
            controller.set_local(
                io,
                node,
                "etag",
                record_write::etag_of(reply).map_or(Value::Null, Value::from),
            );
            controller.set_local(io, node, "record", document);
            controller.set_local(io, node, "recordStatus", Value::from("ready"));
            refresh(controller, io, env, node);
        }
        CREATE_STEP => {
            let Some(document) = reply.ok_body() else {
                return refused(controller, io, env, node, reply, CREATE_FAILED);
            };
            let id = document
                .get("data")
                .and_then(|data| str_of(data, "id"))
                .filter(|id| !id.is_empty())
                .map(str::to_owned);
            let (Some(id), Some((url, headers, max))) = (id, upload_link(document)) else {
                return fail(controller, io, env, node, CREATE_FAILED);
            };
            let file = controller
                .local(node, "file")
                .cloned()
                .unwrap_or(Value::Null);
            let size = file.get("size").and_then(Value::as_u64).unwrap_or(0);
            if max.is_some_and(|max| size > max) {
                return fail(controller, io, env, node, UPLOAD_FAILED);
            }
            controller.set_local(io, node, "created", Value::from(id));
            controller.set_local(io, node, "step", Value::from("uploading"));
            let handle = str_of(&file, "file").unwrap_or_default().to_owned();
            if !controller.block_upload(io, env, node, PUT_STEP, (&url, headers, &handle)) {
                fail(controller, io, env, node, UPLOAD_FAILED);
            }
        }
        PUT_STEP => {
            let (Some(_), Some(finish)) = (reply.ok_body(), route(env, "completions", "POST"))
            else {
                return fail(controller, io, env, node, UPLOAD_FAILED);
            };
            let id = controller
                .local(node, "created")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let mut request = Request::post(
                env.module_path(finish, &[id]),
                Value::Null,
                REQUEST_TIMEOUT_MS,
            );
            request.body = None;
            json_api(&mut request, io, true);
            controller.set_local(io, node, "step", Value::from("completing"));
            if !controller.block_http(io, node, COMPLETE_STEP, request) {
                fail(controller, io, env, node, COMPLETE_FAILED);
            }
        }
        COMPLETE_STEP => {
            let Some(document) = reply.ok_body() else {
                return refused(controller, io, env, node, reply, COMPLETE_FAILED);
            };
            let Some(attachment) = attachment_of(&document["data"]) else {
                return fail(controller, io, env, node, COMPLETE_FAILED);
            };
            let id = attachment["id"].clone();
            controller.set_local(
                io,
                node,
                "currentFor",
                Value::from(format!("one:{}", text_of(&id))),
            );
            show_current(controller, io, env, node, attachment.clone());
            if field_prop(&props).is_some() {
                let method = controller
                    .local(node, "method")
                    .cloned()
                    .unwrap_or(Value::from("drawn"));
                controller.set_local(
                    io,
                    node,
                    "pendingLink",
                    object([
                        ("attachment", id),
                        ("sha256", attachment["sha256"].clone()),
                        ("method", method),
                    ]),
                );
                controller.set_local(io, node, "step", Value::Null);
                link(controller, io, env, node, &props);
            } else {
                signed(controller, io, node);
                // The record's list now holds it: the next look at the list need not read it.
                if let Some(record) = context_of(controller, node, &props)
                    .and_then(|context| record_detail::record_of(controller, &context.node))
                    .and_then(|record| record_id(&record).map(str::to_owned))
                {
                    controller.set_local(
                        io,
                        node,
                        "currentFor",
                        Value::from(format!("list:{record}")),
                    );
                }
            }
        }
        LINK_STEP => {
            if reply.ok_body().is_some() {
                signed(controller, io, node);
                reread_context(controller, io, env, node, &props);
                return;
            }
            if reply.error_status() == Some(409) {
                if let Some(context) = context_of(controller, node, &props) {
                    controller.set_local(io, &context.node, "conflict", Value::Bool(true));
                }
                return fail(controller, io, env, node, LINK_CONFLICT);
            }
            refused(controller, io, env, node, reply, LINK_FAILED);
        }
        CURRENT_STEP => {
            let Some(document) = reply.ok_body() else {
                controller.set_local(io, node, "current", Value::Null);
                return;
            };
            let found = match &document["data"] {
                Value::Array(rows) => {
                    let prefix = format!("signature-{node}-");
                    rows.iter()
                        .filter_map(attachment_of)
                        .filter(|one| {
                            str_of(one, "name").is_some_and(|name| name.starts_with(&prefix))
                        })
                        .max_by(|a, b| text_of(&a["storedAt"]).cmp(&text_of(&b["storedAt"])))
                }
                one => attachment_of(one),
            };
            match found {
                Some(attachment) => show_current(controller, io, env, node, attachment),
                None => controller.set_local(io, node, "current", Value::Null),
            }
        }
        SIGNER_STEP => {
            let name = reply.ok_body().and_then(user_name);
            controller.set_local(io, node, "signer", name.map_or(Value::Null, Value::from));
        }
        VIEW_STEP => {
            let url = reply
                .ok_body()
                .and_then(|document| str_of(&document["data"]["attributes"], "url"))
                .map(str::to_owned);
            if !url.is_some_and(|url| io.open_external(&url, true)) {
                controller.set_local(io, node, "failure", failure(env, Some(VIEW_FAILED), None));
            }
        }
        _ => {}
    }
}

fn text_of(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// "Signed by <name> on <date>" (or "Signed on <date>" without a name) of the current signature.
fn current_model(controller: &Controller, env: &Env<'_>, node: &str) -> Value {
    let Some(current) = controller
        .local(node, "current")
        .filter(|current| current.is_object())
    else {
        return Value::Null;
    };
    let date = format_value(
        &current["storedAt"],
        Some(&json!({"kind": "datetime"})),
        env.time_zone,
        env.locale,
    );
    let signer = controller.local(node, "signer").and_then(Value::as_str);
    let mut values = Map::from_iter([("date".to_owned(), Value::from(date))]);
    let key = match signer {
        Some(name) => {
            values.insert("name".into(), Value::from(name));
            SIGNED_BY
        }
        None => SIGNED_ON,
    };
    object([
        ("attachment", current["id"].clone()),
        ("signer", signer.map_or(Value::Null, Value::from)),
        ("date", values["date"].clone()),
        ("key", Value::from(key)),
        (
            "text",
            env.message(key, &values).map_or(Value::Null, Value::from),
        ),
        (
            "canView",
            Value::Bool(route(env, "download-links", "POST").is_some()),
        ),
    ])
}

fn status(key: &str, text_key: Option<&str>, env: &Env<'_>) -> Value {
    object([
        ("status", Value::from(key)),
        ("key", text_key.map_or(Value::Null, Value::from)),
        (
            "text",
            text_key
                .and_then(|key| env.message(key, &Map::new()))
                .map_or(Value::Null, Value::from),
        ),
    ])
}

/// The model (`render-models/kn.signature-input.v1`).
pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let Some(context) = context_of(controller, node, props) else {
        return status("noRecord", None, env);
    };
    if is_create_form(controller, &context) {
        return status("saveFirst", Some(SAVE_FIRST), env);
    }
    if let Some(field) = field_prop(props)
        && field_valid(controller, &context, field) == Some(false)
    {
        return status("error", Some(FIELD_INVALID), env);
    }
    let Some(record) = record_detail::record_of(controller, &context.node) else {
        let failed = context.kind == ContextKind::Own
            && controller.local(node, "recordStatus") == Some(&Value::from("error"));
        return if failed {
            status("error", Some("blocks.error.title"), env)
        } else {
            status("loading", None, env)
        };
    };
    let local = |name: &str| controller.local(node, name).cloned().unwrap_or(Value::Null);
    let can = can_sign(controller, env, &context, &record, props);
    let strokes = strokes_from(controller.local(node, "strokes"));
    let conflict = if context.kind == ContextKind::Own
        && controller.local(node, "conflict") == Some(&Value::Bool(true))
    {
        let text = |key: &str| {
            env.message(key, &Map::new())
                .map_or(Value::Null, Value::from)
        };
        object([
            ("title", text("blocks.conflict.title")),
            ("description", text("blocks.conflict.description")),
            ("reload", text("blocks.conflict.reload")),
        ])
    } else {
        Value::Null
    };
    let mut model = status("ready", None, env);
    let typed_allowed = props.get("typed") != Some(&Value::Bool(false));
    let fields = [
        ("canSign", Value::Bool(can)),
        ("typedAllowed", Value::Bool(typed_allowed)),
        ("typed", Value::Bool(typed(controller, node, props))),
        (
            "name",
            controller
                .local(node, "name")
                .cloned()
                .unwrap_or(Value::from("")),
        ),
        ("strokes", strokes_value(&strokes)),
        (
            "canSubmit",
            Value::Bool(can && !busy(controller, node) && ready_to_sign(controller, node, props)),
        ),
        (
            "canClear",
            Value::Bool(can && !busy(controller, node) && !strokes.is_empty()),
        ),
        ("busy", Value::Bool(busy(controller, node))),
        ("step", local("step")),
        ("failure", local("failure")),
        (
            "relink",
            Value::Bool(
                controller
                    .local(node, "pendingLink")
                    .is_some_and(Value::is_object),
            ),
        ),
        ("current", current_model(controller, env, node)),
        ("conflict", conflict),
    ];
    if let Some(map) = model.as_object_mut() {
        for (name, value) in fields {
            map.insert(name.to_owned(), value);
        }
    }
    model
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn vectors() -> Value {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/signature/strokes.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
        serde_json::from_str(&text).unwrap_or_else(|error| panic!("{path}: {error}"))
    }

    fn points(value: &Value) -> Vec<Point> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|p| [p[0].as_f64().unwrap(), p[1].as_f64().unwrap()])
            .collect()
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn the_stroke_vectors() {
        let file = vectors();
        let cases = file["cases"].as_array().unwrap();
        assert!(cases.len() >= 10);
        for case in cases {
            let name = case["name"].as_str().unwrap();
            match case["op"].as_str().unwrap() {
                "addPoint" => {
                    let mut stroke = points(&case["stroke"]);
                    let point = points(&json!([case["point"]]))[0];
                    let kept = add_point(&mut stroke, point);
                    assert_eq!(kept, case["expected"]["kept"], "{name}");
                    assert_eq!(stroke, points(&case["expected"]["stroke"]), "{name}");
                }
                "inkLength" => {
                    let strokes: Vec<Vec<Point>> = case["strokes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(points)
                        .collect();
                    let length = ink_length(&strokes, case["aspect"].as_f64().unwrap());
                    let expected = case["expected"].as_f64().unwrap();
                    assert!(close(length, expected), "{name}: {length} ≠ {expected}");
                }
                "simplify" => {
                    let tolerance = case["tolerance"].as_f64().unwrap_or(TOLERANCE);
                    let kept = simplify(&points(&case["points"]), tolerance);
                    assert_eq!(kept, points(&case["expected"]), "{name}");
                }
                "stroke" => {
                    let kept = stroke_of(&case["points"]);
                    match case["expected"].as_array() {
                        Some(_) => assert_eq!(kept, Some(points(&case["expected"])), "{name}"),
                        None => assert_eq!(kept, None, "{name}"),
                    }
                }
                "canSign" => {
                    let strokes: Vec<Vec<Point>> = case["strokes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(points)
                        .collect();
                    let aspect = case["aspect"].as_f64().unwrap();
                    let min = case["minInk"].as_f64().unwrap_or(DEFAULT_MIN_INK);
                    assert_eq!(
                        ink_length(&strokes, aspect) >= min,
                        case["expected"].as_bool().unwrap(),
                        "{name}"
                    );
                }
                "typedName" => {
                    let got = typed_name(case["text"].as_str().unwrap());
                    assert_eq!(got, case["expected"].as_str(), "{name}");
                }
                "renderScale" => {
                    let scale = render_scale(
                        case["width"].as_f64().unwrap(),
                        case["height"].as_f64().unwrap(),
                    );
                    assert!(close(scale, case["expected"].as_f64().unwrap()), "{name}");
                }
                other => panic!("{name}: unknown op {other}"),
            }
        }
    }

    #[test]
    fn simplify_keeps_the_ends_and_order() {
        let line: Vec<Point> = (0..=10).map(|i| [f64::from(i) / 10.0, 0.5]).collect();
        assert_eq!(simplify(&line, TOLERANCE), vec![[0.0, 0.5], [1.0, 0.5]]);
        assert_eq!(simplify(&line[..2], TOLERANCE), line[..2].to_vec());
    }

    #[test]
    fn file_names_carry_the_node_and_a_utc_stamp() {
        assert_eq!(
            file_name("sig", "2026-03-31T12:00:05.123Z"),
            "signature-sig-20260331T120005Z.png"
        );
        assert_eq!(
            file_name("sig", "2026-03-31T14:00:05+02:00"),
            "signature-sig-20260331T120005Z.png"
        );
    }

    #[test]
    fn a_user_name_is_first_and_last_else_the_email() {
        let doc = |attributes: Value| json!({"data": {"attributes": attributes}});
        assert_eq!(
            user_name(&doc(json!({"firstName": "Alex", "lastName": "Example"}))).as_deref(),
            Some("Alex Example")
        );
        assert_eq!(
            user_name(&doc(json!({"firstName": " ", "email": "a@example.test"}))).as_deref(),
            Some("a@example.test")
        );
        assert_eq!(user_name(&doc(json!({}))), None);
    }

    #[test]
    fn only_stored_attachments_show() {
        let stored = json!({"id": "a1", "attributes": {"status": "STORED", "name": "n", "storedAt": "t", "sha256": "s", "createdBy": {"type": "user", "id": "u"}}});
        assert_eq!(attachment_of(&stored).unwrap()["id"], "a1");
        let pending = json!({"id": "a1", "attributes": {"status": "PENDING"}});
        assert!(attachment_of(&pending).is_none());
    }
}
