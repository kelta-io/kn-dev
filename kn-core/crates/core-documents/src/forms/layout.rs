//! A form designed as a layout (kn-dev spec p6/18, part B): what a save checks before it draws
//! (R13 to R15), the request the renderer gets (R16), what its answer must be, and the drawing a
//! save keeps (R17). Pure but for [`draw`], which asks the sandboxed renderer through
//! [`hook::Sources`].

use std::collections::{BTreeMap, BTreeSet};

use core_metadata::{FieldError, WriteError};
use core_wasm::render::{Asset, ErrorKind, Font, Output, OutputKind, RenderFailure, WarningCode};
use kn_db::TenantId;
use kn_settings::View;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::hook::{self, SourceProblem, Sources};
use super::{FieldKind, Form, Limits, PLACE_INVALID, Place, content};
use crate::templates::{self, error};

/// `400`: neither a `source` nor a `layout`, or both (R12).
pub const SOURCE_REQUIRED: &str = "formSourceRequired";
/// `400`: an answer box that is missing, double or in the wrong place; `meta.reason` (R15, R16).
pub const LAYOUT_INVALID: &str = "formLayoutInvalid";
/// `400`: a node drawn outside its cell, margin or page; `meta.reason` (R16).
pub const LAYOUT_OVERFLOW: &str = "formLayoutOverflow";
/// `400`: characters the font cannot draw; `meta.count` (R16).
pub const LAYOUT_GLYPHS: &str = "formLayoutGlyphs";
/// `400`: the renderer cannot draw the layout; `meta.reason` (R16).
pub const LAYOUT_NOT_DRAWABLE: &str = "formLayoutNotDrawable";

/// The attributes that change what a layout's save draws (R17).
pub const DRAWN: [&str; 4] = ["layout", "fields", "signature", "locale"];

/// The locale of a layout whose template has no `fixed` one (R16).
pub const LOCALE: &str = "en_US";

/// How far two boxes may run into each other, in points: a shared edge is a rounded number.
const TOUCH: f64 = 0.1;

/// `item`'s layout.
pub fn of(item: &Map<String, Value>) -> Option<&Map<String, Value>> {
    item.get("layout").and_then(Value::as_object)
}

/// `layout` as an item of the document templates' walks.
pub fn asset_keys(item: &Map<String, Value>) -> BTreeSet<String> {
    of(item).map(templates::asset_keys).unwrap_or_default()
}

// ---- The answer boxes ------------------------------------------------------------------------

/// What an answer box is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Role<'a> {
    Answer(&'a str),
    Mark(&'a str, Option<&'a str>),
    Signature,
    SignedOn,
    /// The statement: text with a place of its own, not a box.
    Statement,
}

/// A node of a layout R15 counts.
#[derive(Clone, Debug)]
struct Node<'a> {
    /// In the layout, as the renderer names it: `/body/0`.
    pointer: String,
    role: Role<'a>,
    node: &'a Value,
}

fn nodes<'a>(value: &'a Value, at: &str, out: &mut Vec<Node<'a>>) {
    match value {
        Value::Object(map) => {
            let text = |name: &str| map.get(name).and_then(Value::as_str);
            let role = match text("type") {
                Some("answer") => Some(Role::Answer(text("field").unwrap_or_default())),
                Some("answerMark") => Some(Role::Mark(text("field").unwrap_or_default(), text("option"))),
                Some("signature") => Some(Role::Signature),
                Some("signedOn") => Some(Role::SignedOn),
                Some("statement") => Some(Role::Statement),
                _ => None,
            };
            if let Some(role) = role {
                out.push(Node {
                    pointer: at.to_owned(),
                    role,
                    node: value,
                });
                return;
            }
            for (name, member) in map {
                nodes(member, &format!("{at}/{name}"), out);
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                nodes(item, &format!("{at}/{index}"), out);
            }
        }
        _ => {}
    }
}

fn region<'a>(layout: &'a Map<String, Value>, name: &str) -> Vec<Node<'a>> {
    let mut out = Vec::new();
    if let Some(blocks) = layout.get(name) {
        nodes(blocks, &format!("/{name}"), &mut out);
    }
    out
}

fn invalid(at: &str, reason: &str, message: impl Into<String>) -> FieldError {
    with_reason(error(at, LAYOUT_INVALID, message), reason)
}

fn with_reason(error: FieldError, reason: &str) -> FieldError {
    let mut meta = Map::new();
    meta.insert("reason".into(), json!(reason));
    error.with_meta(meta)
}

/// R12: exactly one of `source` and `layout`.
pub fn one_source(item: &Map<String, Value>) -> Option<FieldError> {
    let given = |name: &str| item.get(name).is_some_and(|value| !value.is_null());
    match (given("source"), given("layout")) {
        (true, false) | (false, true) => None,
        (false, false) => Some(error(
            "source",
            SOURCE_REQUIRED,
            "Upload a PDF or design the form: it has neither",
        )),
        (true, true) => Some(error(
            "layout",
            SOURCE_REQUIRED,
            "A form is an uploaded PDF or a design, not both",
        )),
    }
}

/// Every problem of a layout that needs no drawing: the limits and grids it shares with a document
/// (R12, R13), and R15. `item` is valid against its schema.
pub fn problems(
    form: &Form,
    item: &Map<String, Value>,
    limits: &templates::Limits,
    asset_sizes: &BTreeMap<String, Option<u64>>,
) -> Vec<FieldError> {
    let Some(layout) = of(item) else { return Vec::new() };
    let mut errors: Vec<FieldError> = templates::static_problems(layout, limits, asset_sizes)
        .into_iter()
        .map(under_layout)
        .collect();
    carried(item, &mut errors);
    for name in ["header", "footer"] {
        errors.extend(region(layout, name).iter().map(|node| {
            invalid(
                &format!("layout{}", node.pointer),
                "repeated",
                "A header and a footer repeat on every page: this stands once, in the body",
            )
        }));
    }
    let mut seen = BTreeSet::new();
    for node in region(layout, "body") {
        let at = format!("layout{}", node.pointer);
        if let Some(problem) = misplaced(form, &node, &at) {
            errors.push(problem);
        } else if !seen.insert(node.role) {
            errors.push(invalid(&at, "placedTwice", "This already stands elsewhere in the form"));
        } else if !has_cells(form, &node) {
            errors.push(invalid(
                &at,
                "combNeedsLength",
                "A comb needs a text field with a maxLength: one cell per character",
            ));
        }
    }
    let mut missing = |at: String, what: &str| {
        errors.push(invalid(
            &at,
            "notPlaced",
            format!("{what} has no place in the form's design"),
        ));
    };
    for (index, field) in form.fields.iter().enumerate() {
        let name = field.name.as_str();
        match field.kind {
            FieldKind::Choice => {
                for (n, option) in field.options.iter().enumerate() {
                    if !seen.contains(&Role::Mark(name, Some(option.value.as_str()))) {
                        missing(
                            format!("fields/{index}/options/{n}"),
                            &format!("The option '{}'", option.label),
                        );
                    }
                }
            }
            kind => {
                let role = if kind == FieldKind::Checkbox {
                    Role::Mark(name, None)
                } else {
                    Role::Answer(name)
                };
                if !seen.contains(&role) {
                    missing(format!("fields/{index}"), &format!("The field '{}'", field.label));
                }
            }
        }
    }
    if !seen.contains(&Role::Signature) {
        missing("signature".to_owned(), "The signature");
    }
    if !seen.contains(&Role::Statement) {
        missing("signature/statement".to_owned(), "The statement");
    }
    errors
}

/// Whether a comb knows how many cells it has; any other node needs none.
fn has_cells(form: &Form, node: &Node<'_>) -> bool {
    let Role::Answer(name) = node.role else { return true };
    node.node.get("border").and_then(Value::as_str) != Some("comb")
        || form
            .field(name)
            .is_some_and(|field| field.kind == FieldKind::Text && field.max_length.is_some())
}

/// A node whose field or option is not the form's, or not one it can show.
fn misplaced(form: &Form, node: &Node<'_>, at: &str) -> Option<FieldError> {
    let (Role::Answer(name) | Role::Mark(name, _)) = node.role else {
        return None;
    };
    let Some(field) = form.field(name) else {
        return Some(invalid(
            &format!("{at}/field"),
            "unknownField",
            format!("The form has no field '{name}'"),
        ));
    };
    let marked = matches!(field.kind, FieldKind::Checkbox | FieldKind::Choice);
    match node.role {
        Role::Answer(_) if marked => Some(invalid(
            &format!("{at}/field"),
            "wrongKind",
            "A checkbox and a choice are marked: they take an answerMark",
        )),
        Role::Mark(..) if !marked => Some(invalid(
            &format!("{at}/field"),
            "wrongKind",
            "Only a checkbox and a choice are marked: this field takes an answer",
        )),
        Role::Mark(_, option) => {
            let known = match (field.kind, option) {
                (FieldKind::Checkbox, None) => true,
                (FieldKind::Choice, Some(option)) => field.options.iter().any(|o| o.value == option),
                _ => false,
            };
            (!known).then(|| {
                let problem = match (field.kind, option) {
                    (FieldKind::Checkbox, _) => "A checkbox has no options".to_owned(),
                    (_, None) => format!("Name the option of '{name}' this marks"),
                    (_, Some(option)) => format!("'{name}' has no option '{option}'"),
                };
                invalid(&format!("{at}/option"), "unknownOption", problem)
            })
        }
        _ => None,
    }
}

/// R15: with a layout, nothing carries a place of its own.
fn carried(item: &Map<String, Value>, errors: &mut Vec<FieldError>) {
    let mut refuse = |value: &Value, at: &str, names: &[&str]| {
        for name in names {
            if value.get(name).is_some_and(|given| !given.is_null()) {
                errors.push(invalid(
                    &format!("{at}/{name}"),
                    "placeNotAllowed",
                    "The form's design says where this goes",
                ));
            }
        }
    };
    let fields = item.get("fields").and_then(Value::as_array);
    for (index, field) in fields.into_iter().flatten().enumerate() {
        refuse(field, &format!("fields/{index}"), &["place", "pdfField"]);
        let options = field.get("options").and_then(Value::as_array);
        for (n, option) in options.into_iter().flatten().enumerate() {
            refuse(option, &format!("fields/{index}/options/{n}"), &["place"]);
        }
    }
    if let Some(signature) = item.get("signature") {
        refuse(signature, "signature", &["place", "datePlace"]);
    }
}

fn under_layout(mut error: FieldError) -> FieldError {
    let field = error.field.take().unwrap_or_default();
    error.field = Some(format!("layout/{}", field.trim_start_matches('/')));
    error
}

/// R15: with a source, every box has a place. The schema cannot ask for it, and an answer without
/// one would silently never be drawn.
pub(super) fn missing_places(form: &Form, errors: &mut Vec<FieldError>) {
    let mut missing = |at: String| {
        errors.push(with_reason(
            error(&at, PLACE_INVALID, "Say where on the PDF this goes"),
            "missing",
        ));
    };
    for (index, field) in form.fields.iter().enumerate() {
        if field.kind != FieldKind::Choice && field.place.is_none() {
            missing(format!("fields/{index}/place"));
        }
        for (n, option) in field.options.iter().enumerate() {
            if option.place.is_none() {
                missing(format!("fields/{index}/options/{n}/place"));
            }
        }
    }
    if form.signature.place.is_none() {
        missing("signature/place".to_owned());
    }
}

// ---- The drawing -----------------------------------------------------------------------------

/// A layout as the renderer is asked for it: the same for every reader (R16).
#[derive(Clone, Debug)]
pub struct Request {
    /// The renderer's template, with the theme's colours and the statement in it.
    pub template: Value,
    /// The images it shows.
    pub assets: Vec<Asset>,
    /// The template's `fixed` locale, else [`LOCALE`].
    pub locale: String,
}

impl Request {
    /// The time of every layout's drawing: nothing in a layout shows it, and a drawing of the same
    /// request is the same file.
    pub const NOW: &'static str = "2000-01-01T00:00:00+00:00";

    /// The renderer's `values` of every layout: a record with no fields, since a layout shows none (R13).
    pub const VALUES: &'static str = r#"{"root":{"type":"record","fields":{}}}"#;

    /// The request of `item`, whose layout shows `assets` in the theme's `light` colours.
    pub fn of(item: &Map<String, Value>, light: &Map<String, Value>, assets: Vec<Asset>) -> Self {
        let empty = Map::new();
        let statement = item
            .get("signature")
            .and_then(|s| s.get("statement"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let locale = match crate::prepare::source(item, "locale") {
            crate::prepare::Source::Fixed(locale) => locale,
            _ => LOCALE.to_owned(),
        };
        Self {
            template: crate::prepare::layout_template(of(item).unwrap_or(&empty), statement, light),
            assets,
            locale,
        }
    }

    /// What the renderer is called with.
    pub fn render(&self, fonts: Vec<Font>, output: OutputKind) -> core_wasm::render::Request {
        core_wasm::render::Request {
            template: self.template.to_string(),
            values: Self::VALUES.to_owned(),
            fonts,
            assets: self.assets.clone(),
            locale: self.locale.clone(),
            time_zone: "UTC".to_owned(),
            now: Self::NOW.to_owned(),
            output,
        }
    }

    /// The SHA-256 of what is drawn, the images included: what `drawingCurrent` compares (R20).
    pub fn digest(&self) -> String {
        let assets: Vec<Value> = self
            .assets
            .iter()
            .map(|a| json!([a.key, a.media_type, crate::sha256_hex(&a.data)]))
            .collect();
        let request = json!({"template": self.template, "assets": assets, "locale": self.locale});
        crate::sha256_hex(kn_service::operation_plan::jcs(&request).as_bytes())
    }
}

/// Where an answer box stands, by its node's JSON pointer in the layout.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placed {
    /// `/body/0/rows/1/cells/0/blocks/1`.
    pub pointer: String,
    /// Its place, with the node's border.
    #[serde(flatten)]
    pub place: Place,
}

/// What a save keeps of a layout (R17).
#[derive(Clone, PartialEq)]
pub struct Drawing {
    /// The laid-out PDF: a form's source.
    pub source: Vec<u8>,
    /// Every answer box.
    pub places: Vec<Placed>,
    /// Each page's width and height in points.
    pub pages: Vec<(f64, f64)>,
    /// [`Request::digest`].
    pub request_sha256: String,
}

impl std::fmt::Debug for Drawing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Drawing")
            .field("bytes", &self.source.len())
            .field("places", &self.places.len())
            .field("pages", &self.pages)
            .finish_non_exhaustive()
    }
}

/// Lays `item`'s checked layout out and draws its blank form over it (R16).
///
/// # Errors
/// The inner one: every problem, at its pointer. The outer one: a renderer that is busy.
pub async fn draw(
    sources: &dyn Sources,
    tenant: TenantId,
    view: &View,
    item: &Map<String, Value>,
    request: &Request,
) -> Result<Result<Drawing, Vec<FieldError>>, WriteError> {
    let limits = Limits::of(view);
    let output = match sources.lay_out(tenant, view, request).await {
        Ok(output) => output,
        Err(RenderFailure::Busy) => return Err(hook::busy()),
        Err(failure) => return Ok(Err(vec![not_drawable(&failure)])),
    };
    let (source, places) = match accept(item, output, &limits) {
        Ok(accepted) => accepted,
        Err(errors) => return Ok(Err(errors)),
    };
    let unreadable = || not_drawable(&RenderFailure::Trap);
    let pages = match sources.pages(tenant, view, &source).await {
        Ok(pages) => pages,
        Err(SourceProblem::Busy) => return Err(hook::busy()),
        Err(SourceProblem::Unreadable) => return Ok(Err(vec![unreadable()])),
    };
    let drawing = Drawing {
        source,
        places,
        pages,
        request_sha256: request.digest(),
    };
    let form = with_places(item, &drawing)
        .and_then(|item| Form::of(&item).map_err(|e| e.to_string()))
        .map_err(WriteError::Internal)?;
    match sources
        .draw(tenant, view, &drawing.source, content::blank_items(&form))
        .await
    {
        Ok(_) => Ok(Ok(drawing)),
        Err(SourceProblem::Busy) => Err(hook::busy()),
        Err(SourceProblem::Unreadable) => Ok(Err(vec![unreadable()])),
    }
}

/// The PDF and the boxes of the renderer's answer, when a signer would see all of it (R16).
fn accept(
    item: &Map<String, Value>,
    output: Output,
    limits: &Limits,
) -> Result<(Vec<u8>, Vec<Placed>), Vec<FieldError>> {
    let mut errors = Vec::new();
    if u64::from(output.page_count) > limits.max_pages {
        errors.push(hook::too_large_at("layout", "pages", limits.max_pages));
    }
    let source = output.pdf.unwrap_or_default();
    if source.len() as u64 > limits.max_source_bytes {
        errors.push(hook::too_large_at("layout", "bytes", limits.max_source_bytes));
    }
    for overflow in &output.overflows {
        let reason = overflow.reason.as_str();
        let place = if reason == "margin" { "part of the page" } else { reason };
        errors.push(with_reason(
            error(
                &format!("layout{}", overflow.pointer),
                LAYOUT_OVERFLOW,
                format!("This runs out of its {place}"),
            ),
            reason,
        ));
    }
    for (index, b) in output.boxes.iter().enumerate() {
        let meets = |a: &core_wasm::render::AnswerBox| {
            a.page == b.page
                && a.x + a.width > b.x + TOUCH
                && b.x + b.width > a.x + TOUCH
                && a.y + a.height > b.y + TOUCH
                && b.y + b.height > a.y + TOUCH
        };
        if output.boxes[..index].iter().any(meets) {
            errors.push(invalid(
                &format!("layout{}", b.pointer),
                "overlaps",
                "This runs into another answer box",
            ));
        }
    }
    let missing: u32 = output
        .warnings
        .iter()
        .filter(|w| w.code == WarningCode::MissingGlyphs)
        .map(|w| w.count)
        .sum();
    if missing > 0 {
        let mut meta = Map::new();
        meta.insert("count".into(), json!(missing));
        errors.push(
            error(
                "layout",
                LAYOUT_GLYPHS,
                format!("The font cannot draw {missing} of the form's characters"),
            )
            .with_meta(meta),
        );
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let layout = Value::Object(of(item).cloned().unwrap_or_default());
    let places = output
        .boxes
        .into_iter()
        .map(|b| Placed {
            place: Place {
                page: b.page,
                x: b.x,
                y: b.y,
                width: b.width,
                height: b.height,
                border: layout
                    .pointer(&b.pointer)
                    .and_then(|node| node.get("border"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            },
            pointer: b.pointer,
        })
        .collect();
    Ok((source, places))
}

/// The save's answer to a layout the renderer gave up on.
fn not_drawable(failure: &RenderFailure) -> FieldError {
    let (reason, pointer) = match failure {
        RenderFailure::Guest(error) => (
            match error.kind {
                ErrorKind::Image => "image",
                _ => "layout",
            },
            error.pointer.as_deref(),
        ),
        RenderFailure::InputTooLarge
        | RenderFailure::OutputTooLarge
        | RenderFailure::Fuel
        | RenderFailure::Memory
        | RenderFailure::Deadline
        | RenderFailure::Stack => ("limit", None),
        RenderFailure::Busy | RenderFailure::Trap => ("layout", None),
    };
    let message = match reason {
        "image" => "An image of the form cannot be drawn",
        "limit" => "The form takes too much to draw",
        _ => "The form cannot be drawn",
    };
    // `/fileName` and the like are not the layout's nodes.
    let of_layout = pointer.filter(|p| {
        ["/body", "/header", "/footer"]
            .iter()
            .any(|region| p.starts_with(region))
    });
    with_reason(
        error(
            &format!("layout{}", of_layout.unwrap_or_default()),
            LAYOUT_NOT_DRAWABLE,
            message,
        ),
        reason,
    )
}

/// `item` with the place of every field, option and the signature in it, as an uploaded form has
/// (R17, R27).
///
/// # Errors
/// A box the drawing has no place for: it would never be drawn.
pub fn with_places(item: &Map<String, Value>, drawing: &Drawing) -> Result<Map<String, Value>, String> {
    let mut placed = item.clone();
    let nodes = of(item).map(|layout| region(layout, "body")).unwrap_or_default();
    let places: BTreeMap<Role<'_>, Value> = nodes
        .iter()
        .filter(|node| node.role != Role::Statement)
        .map(|node| {
            let found = drawing
                .places
                .iter()
                .find(|placed| placed.pointer == node.pointer)
                .ok_or_else(|| format!("the drawing has no place for {}", node.pointer))?;
            Ok((node.role, json!(found.place)))
        })
        .collect::<Result<_, String>>()?;
    let of = |role: Role<'_>| {
        places
            .get(&role)
            .cloned()
            .ok_or_else(|| "the drawing lacks an answer box".to_owned())
    };
    let text = |value: &Map<String, Value>, name: &str| value.get(name).and_then(Value::as_str).map(str::to_owned);
    let fields = placed.get_mut("fields").and_then(Value::as_array_mut);
    for field in fields.into_iter().flatten().filter_map(Value::as_object_mut) {
        let name = text(field, "name").unwrap_or_default();
        match text(field, "type").as_deref() {
            Some("choice") => {
                let options = field.get_mut("options").and_then(Value::as_array_mut);
                for option in options.into_iter().flatten().filter_map(Value::as_object_mut) {
                    let value = text(option, "value").unwrap_or_default();
                    option.insert("place".into(), of(Role::Mark(&name, Some(&value)))?);
                }
            }
            Some("checkbox") => {
                field.insert("place".into(), of(Role::Mark(&name, None))?);
            }
            _ => {
                field.insert("place".into(), of(Role::Answer(&name))?);
            }
        }
    }
    if let Some(signature) = placed.get_mut("signature").and_then(Value::as_object_mut) {
        signature.insert("place".into(), of(Role::Signature)?);
        if let Some(date) = places.get(&Role::SignedOn) {
            signature.insert("datePlace".into(), date.clone());
        }
    }
    Ok(placed)
}

#[cfg(test)]
mod tests;
