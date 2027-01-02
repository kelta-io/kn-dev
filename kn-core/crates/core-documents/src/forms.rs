//! Form documents (kn-dev spec p6/17): an official PDF mapped to a collection, filled, reviewed
//! and signed by one person.
//!
//! - [`check`]: the save check of `form-templates` (R2–R6, R9, R23), pure but for the source's
//!   page sizes, which only the sandboxed renderer reads (R27);
//! - [`hook`]: that check as a core-metadata validator, and the `fields` delete guard;
//! - [`pattern`]: a field's RFC 9485 expression;
//! - [`values`]: an answer, a prefilled value, a protected value's hint, and the judgement of a
//!   review (R11–R13, R15);
//! - [`content`]: the signed content, its digest and what is drawn (R17, R20).
//!
//! Every error points at the offending member (`/data/attributes/fields/3/prefill`).

use std::collections::{BTreeMap, BTreeSet};

use core_catalogs::StorageType;
use core_metadata::FieldError;
use core_model::{Collection, Field, FlowAccess};
use kn_settings::View;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::templates::plan::{ReadPlan, plan_of};
use crate::templates::{
    self, End, Model, PathUse, Shown, Start, Use, ValueKind, encrypted, error, kind_of, not_mergeable, protected,
    reaches, resolve, secret, shown_problems, too_complex,
};

pub mod content;
pub mod hook;
pub mod layout;
pub mod pattern;
pub mod values;

/// The config type.
pub const FORM_TEMPLATES: &str = "form-templates";
/// kn-protocol's form template schema.
pub const SCHEMA: &str = "https://schemas.kelta.io/kn-protocol/schemas/documents/form-template.v1.schema.json";

/// `400`: the source cannot be read or drawn (R2).
pub const SOURCE_UNREADABLE: &str = "formSourceUnreadable";
/// `400`: the source is past a limit; `meta.reason` `bytes` or `pages`, `meta.limit` (R2).
pub const SOURCE_TOO_LARGE: &str = "formSourceTooLarge";
/// `400`: two fields of one name, or two options of one value (R3).
pub const FIELD_DUPLICATE: &str = "formFieldDuplicate";
/// `400`: a box that is not wholly on a page of the source (R3).
pub const PLACE_INVALID: &str = "formPlaceInvalid";
/// `400`: a locked field without a prefill (R3).
pub const LOCKED_WITHOUT_PREFILL: &str = "formLockedWithoutPrefill";
/// `400`: a prefill path whose type does not fit the field (R4).
pub const PREFILL_TYPE: &str = "formPrefillType";
/// `400`: a sensitive field nothing guards (R5).
pub const SENSITIVE_UNGUARDED: &str = "formSensitiveUnguarded";
/// `400`: a rule that names no form field (R6).
pub const RULE_FIELD_UNKNOWN: &str = "formRuleFieldUnknown";
/// `400`: a signer path that does not end at a user (R9).
pub const SIGNER_PATH: &str = "formSignerPath";
/// `400`: an answer to an unknown or locked field (R12).
pub const ANSWER_NOT_ALLOWED: &str = "formAnswerNotAllowed";
/// `400`: an answer of the wrong type or over its limits (R12).
pub const ANSWER_INVALID: &str = "formAnswerInvalid";
/// `400`: a protected value written in the clear (R23).
pub const WRITE_UNPROTECTED: &str = "formWriteUnprotected";
/// `400`: `writes` without `runAs` (R23).
pub const RUN_AS_REQUIRED: &str = "formRunAsRequired";
/// `400`: a write whose target does not take it (R23).
pub const WRITE_TARGET: &str = "formWriteTarget";

/// `documents.forms.max-source-bytes`.
pub const MAX_SOURCE_BYTES: &str = "documents.forms.max-source-bytes";
/// `documents.forms.max-pages`.
pub const MAX_PAGES: &str = "documents.forms.max-pages";
/// `documents.forms.max-fields`.
pub const MAX_FIELDS: &str = "documents.forms.max-fields";
/// `documents.forms.review-ttl-seconds`.
pub const REVIEW_TTL_SECONDS: &str = "documents.forms.review-ttl-seconds";
/// `documents.forms.max-signature-bytes`.
pub const MAX_SIGNATURE_BYTES: &str = "documents.forms.max-signature-bytes";
/// `documents.forms.draft-max-age-days`.
pub const DRAFT_MAX_AGE_DAYS: &str = "documents.forms.draft-max-age-days";

/// The limits one save reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// `documents.forms.max-source-bytes`, decoded.
    pub max_source_bytes: u64,
    /// `documents.forms.max-pages`.
    pub max_pages: u64,
    /// `documents.forms.max-fields`.
    pub max_fields: u64,
    /// `query.include.max-depth`.
    pub include_depth: u64,
    /// `query.include.max-paths`.
    pub include_paths: u64,
}

impl Default for Limits {
    fn default() -> Self {
        let shared = templates::Limits::default();
        Self {
            max_source_bytes: 1_048_576,
            max_pages: 50,
            max_fields: 300,
            include_depth: shared.include_depth,
            include_paths: shared.include_paths,
        }
    }
}

impl Limits {
    /// The limits of `view`, each falling back to its seeded default.
    pub fn of(view: &View) -> Self {
        let d = Self::default();
        let shared = templates::Limits::of(view);
        Self {
            max_source_bytes: view.u64_or(MAX_SOURCE_BYTES, d.max_source_bytes),
            max_pages: view.u64_or(MAX_PAGES, d.max_pages),
            max_fields: view.u64_or(MAX_FIELDS, d.max_fields),
            include_depth: shared.include_depth,
            include_paths: shared.include_paths,
        }
    }
}

// ---- The definition --------------------------------------------------------------------------

/// A field's type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FieldKind {
    /// Free text.
    Text,
    /// A decimal.
    Number,
    /// An amount in a currency.
    Money,
    /// A calendar date.
    Date,
    /// Ticked or not.
    Checkbox,
    /// One of a list, each option with its own box.
    Choice,
}

/// Whether the signer may change a prefilled value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    /// The signer answers it.
    #[default]
    Editable,
    /// Only the record gives it.
    Locked,
}

/// A box on a page, in PDF points from the page's top left as it is displayed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    /// 1-based.
    pub page: u32,
    /// From the left edge.
    pub x: f64,
    /// From the top edge.
    pub y: f64,
    /// Its width.
    pub width: f64,
    /// Its height.
    pub height: f64,
    /// `none`, `box` or `comb`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border: Option<String>,
}

/// One option of a `choice`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormOption {
    /// Stored and signed.
    pub value: String,
    /// What the signer reads.
    pub label: String,
    /// Marked when it is chosen; none in a template with a layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
}

/// One field of the form.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormField {
    /// The key of `answers` and `values`.
    pub name: String,
    /// What the signer reads.
    pub label: String,
    /// Longer help, when given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    /// Its type.
    #[serde(rename = "type")]
    pub kind: FieldKind,
    /// Where it goes; a `choice` has one place per option.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
    /// A `choice`'s options.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<FormOption>,
    /// The record path that fills it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefill: Option<String>,
    /// Whether the signer may answer it.
    #[serde(default)]
    pub mode: Mode,
    /// Whether a review needs it.
    #[serde(default)]
    pub required: bool,
    /// Whether its value is protected though its path is not (R5).
    #[serde(default)]
    pub sensitive: bool,
    /// The characters of a protected value its hint shows.
    #[serde(default)]
    pub hint_length: u32,
    /// `text`: the most characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<u32>,
    /// `text`: an RFC 9485 expression.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    /// The least value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<String>,
    /// The greatest value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<String>,
    /// The most fraction digits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decimals: Option<u32>,
    /// How the PDF shows a value that is not text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<Value>,
    /// The two words of a boolean that fills a text field: `{"true": …, "false": …}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<Value>,
    /// `start`, `center` or `end`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
    /// The lines the box holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<u32>,
    /// Set when a form is started ([`pin`]): the value is never read back (R13).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub protected: bool,
    /// Set when a form is started: the currency an answer is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
}

impl FormField {
    /// How its value is shown.
    fn shown(&self) -> Shown {
        Shown {
            format: self.format.clone(),
            labels: self.labels.clone(),
        }
    }
}

/// One refusal (R6).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    /// Its name.
    pub name: String,
    /// When it refuses.
    pub when: Value,
    /// Where the problem is shown.
    pub field: String,
    /// What the signer reads.
    pub message: String,
}

/// The signature's box and text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Signature {
    /// Shown directly before the signature, recorded word for word.
    pub statement: String,
    /// Where the signature goes; none in a template with a layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
    /// Where the date of signing goes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_place: Option<Place>,
}

/// One record created with the signature (R22).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Write {
    /// The target collection.
    pub collection: String,
    /// Each target field and where its value comes from.
    pub set: BTreeMap<String, Value>,
}

/// The parts of a form template a form is filled, judged and drawn by.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Form {
    /// The template's key.
    pub key: String,
    /// Its label.
    pub label: String,
    /// Its description.
    #[serde(default)]
    pub description: Option<String>,
    /// The root collection.
    pub collection: String,
    /// The path to the signer.
    pub signer: String,
    /// The fields.
    pub fields: Vec<FormField>,
    /// The refusals.
    #[serde(default, deserialize_with = "null_default")]
    pub rules: Vec<Rule>,
    /// The signature.
    pub signature: Signature,
    /// The writes.
    #[serde(default, deserialize_with = "null_default")]
    pub writes: Vec<Write>,
}

fn null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

impl Form {
    /// The form of `item`, a `form-templates` item or a stored revision's definition.
    ///
    /// # Errors
    /// The first member that does not have the contract's shape.
    pub fn of(item: &Map<String, Value>) -> Result<Self, serde_json::Error> {
        const MEMBERS: [&str; 9] = [
            "key",
            "label",
            "description",
            "collection",
            "signer",
            "fields",
            "rules",
            "signature",
            "writes",
        ];
        let members = item
            .iter()
            .filter(|(name, _)| MEMBERS.contains(&name.as_str()))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        serde_json::from_value(Value::Object(members))
    }

    /// The field `name`.
    pub fn field(&self, name: &str) -> Option<&FormField> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// Whether some `writes` entry puts the record `path` in a field.
    fn write_paths(&self) -> impl Iterator<Item = (usize, &str, &str)> {
        self.writes.iter().enumerate().flat_map(|(index, write)| {
            write.set.iter().filter_map(move |(target, source)| {
                source
                    .get("path")
                    .and_then(Value::as_str)
                    .map(|path| (index, target.as_str(), path))
            })
        })
    }
}

// ---- The paths -------------------------------------------------------------------------------

/// The path of a write that is the root record itself.
pub const ROOT_ID: &str = "id";

/// Every path of `item` that is read from the root record as the signer: the prefills, the file
/// name, the locale and time zone, and the writes' paths. `signer` is not one: core resolves it
/// with a system read (R9).
fn paths(item: &Map<String, Value>) -> Vec<PathUse> {
    let mut found = Vec::new();
    let mut add = |pointer: String, path: &str, used: Use| {
        found.push(PathUse {
            pointer,
            path: path.to_owned(),
            start: Start::Root,
            used,
        });
    };
    let list = |name: &str| {
        item.get(name)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
    };
    for (index, field) in list("fields") {
        if let Some(path) = field.get("prefill").and_then(Value::as_str) {
            add(format!("fields/{index}/prefill"), path, Use::Field(Shown::of(field)));
        }
    }
    for (index, inline) in list("fileName") {
        if let Some(path) = inline.get("path").and_then(Value::as_str) {
            add(format!("fileName/{index}/path"), path, Use::Field(Shown::of(inline)));
        }
    }
    for setting in ["locale", "timeZone"] {
        if let Some(source) = item.get(setting)
            && source.get("source").and_then(Value::as_str) == Some("field")
            && let Some(path) = source.get("field").and_then(Value::as_str)
        {
            add(format!("{setting}/field"), path, Use::Setting);
        }
    }
    for (index, write) in list("writes") {
        for (target, source) in write.get("set").and_then(Value::as_object).into_iter().flatten() {
            if let Some(path) = source.get("path").and_then(Value::as_str)
                && path != ROOT_ID
            {
                add(format!("writes/{index}/set/{target}"), path, Use::Setting);
            }
        }
    }
    found
}

/// What a form of `item` reads from its record as the signer (R11), and the fields used that
/// decide who may read the signed PDF (R28 (b)): each `uses` node is `/fields/<n>` for a prefill.
/// `None` when the root collection is not in `model`.
pub fn read_plan(model: &Model, item: &Map<String, Value>) -> Option<ReadPlan> {
    let root = item.get("collection").and_then(Value::as_str)?;
    let display = item.get("fileName").is_none_or(Value::is_null);
    plan_of(model, root, &paths(item), display)
}

/// The `(collection, field)` pairs `item` names by any path, `signer` included: what the
/// `fields` delete guard keeps.
pub fn fields_used(model: &Model, item: &Map<String, Value>) -> BTreeSet<(String, String)> {
    let mut used = BTreeSet::new();
    if let Some(root) = item
        .get("collection")
        .and_then(Value::as_str)
        .and_then(|name| model.get(name))
    {
        let signer = item.get("signer").and_then(Value::as_str);
        for path in paths(item).iter().map(|p| p.path.as_str()).chain(signer) {
            if let Ok(resolved) = resolve(model, root, path) {
                used.extend(resolved.fields);
            }
        }
    }
    for write in item.get("writes").and_then(Value::as_array).into_iter().flatten() {
        if let Some(collection) = write.get("collection").and_then(Value::as_str) {
            used.extend(
                write
                    .get("set")
                    .and_then(Value::as_object)
                    .into_iter()
                    .flatten()
                    .map(|(target, _)| (collection.to_owned(), target.clone())),
            );
        }
    }
    used
}

/// The segments of a `signer` path that reaches a user: each hop's reference field, the last of
/// which references `users`; `None` for any other path (R9).
pub fn signer_path(model: &Model, collection: &str, path: &str) -> Option<Vec<(String, String)>> {
    let root = model.get(collection)?;
    let resolved = resolve(model, root, path).ok()?;
    match resolved.end {
        End::ToOne(_, field) if field.target() == Some("users") => Some(resolved.fields),
        _ => None,
    }
}

/// Whether a value at `path` is made from an encrypted field (R5); a path that does not resolve
/// is.
fn path_is_encrypted(model: &Model, root: &Collection, path: &str) -> bool {
    match resolve(model, root, path).map(|r| r.end) {
        Ok(End::Field(collection, field)) => reaches(model, collection, field, encrypted),
        Ok(End::ToOne(_, field)) => encrypted(field),
        _ => true,
    }
}

/// A definition without the record paths its reader may not follow (R11).
#[derive(Clone, Debug, Default)]
pub struct Reduced {
    /// The definition, each such path left out.
    pub item: Map<String, Value>,
    /// The form fields whose `prefill` was left out.
    pub fields: Vec<String>,
    /// The writes that lost a path.
    pub writes: BTreeSet<usize>,
}

/// `item` without every path that no longer resolves or crosses one of `hidden`.
pub fn reduce(model: &Model, item: &Map<String, Value>, hidden: &BTreeSet<(String, String)>) -> Reduced {
    let mut reduced = Reduced {
        item: item.clone(),
        ..Reduced::default()
    };
    let Some(root) = item
        .get("collection")
        .and_then(Value::as_str)
        .and_then(|c| model.get(c))
    else {
        return reduced;
    };
    let lost = |path: &str| match resolve(model, root, path) {
        Ok(resolved) => resolved.fields.iter().any(|used| hidden.contains(used)),
        Err(_) => true,
    };
    let list = |item: &mut Map<String, Value>, name: &str| -> Vec<Value> {
        match item.get_mut(name) {
            Some(Value::Array(values)) => std::mem::take(values),
            _ => Vec::new(),
        }
    };
    let text = |value: &Value, name: &str| value.get(name).and_then(Value::as_str).map(str::to_owned);
    let mut fields = list(&mut reduced.item, "fields");
    for field in &mut fields {
        if text(field, "prefill").is_some_and(|path| lost(&path)) {
            reduced.fields.extend(text(field, "name"));
            if let Some(field) = field.as_object_mut() {
                field.remove("prefill");
            }
        }
    }
    reduced.item.insert("fields".into(), Value::Array(fields));
    if item.get("fileName").is_some_and(Value::is_array) {
        let mut inlines = list(&mut reduced.item, "fileName");
        inlines.retain(|inline| text(inline, "path").is_none_or(|path| !lost(&path)));
        reduced.item.insert("fileName".into(), Value::Array(inlines));
    } else if root.spec.display_field.as_deref().is_some_and(lost) {
        let label = item.get("label").cloned().unwrap_or_else(|| json!("Form"));
        reduced
            .item
            .insert("fileName".into(), json!([{"type": "text", "text": label}]));
    }
    for setting in ["locale", "timeZone"] {
        if item
            .get(setting)
            .and_then(|source| text(source, "field"))
            .is_some_and(|path| lost(&path))
        {
            reduced.item.remove(setting);
        }
    }
    if item.get("writes").is_some_and(Value::is_array) {
        let mut writes = list(&mut reduced.item, "writes");
        for (index, write) in writes.iter_mut().enumerate() {
            let Some(set) = write.get_mut("set").and_then(Value::as_object_mut) else {
                continue;
            };
            let before = set.len();
            set.retain(|_, source| text(source, "path").is_none_or(|path| path == ROOT_ID || !lost(&path)));
            if set.len() < before {
                reduced.writes.insert(index);
            }
        }
        reduced.item.insert("writes".into(), Value::Array(writes));
    }
    reduced
}

/// The definition a form is started with (R7): `item` without `source`, and on each field what
/// only the metadata of now can tell, `protected` (R13) and `currency`.
///
/// # Errors
/// An item that is no form: without its marks a protected value would be served and drawn in full
/// (spec p6/18 R27).
pub fn pin(model: &Model, item: &Map<String, Value>) -> Result<Map<String, Value>, serde_json::Error> {
    let mut definition: Map<String, Value> = item
        .iter()
        .filter(|(name, _)| PINNED.contains(&name.as_str()))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    let form = Form::of(item)?;
    let root = model.get(&form.collection);
    if let Some(fields) = definition.get_mut("fields").and_then(Value::as_array_mut) {
        for (value, field) in fields.iter_mut().zip(&form.fields) {
            let Some(member) = value.as_object_mut() else { continue };
            if is_protected(model, root, field) {
                member.insert("protected".into(), json!(true));
            }
            if let Some(currency) = currency_of(model, root, &form, field) {
                member.insert("currency".into(), json!(currency));
            }
        }
    }
    Ok(definition)
}

/// The members a revision keeps: kn-protocol's, without the source (its own column). `layout` is for
/// history only: nothing reads it there (spec p6/18 R17).
const PINNED: [&str; 21] = [
    "key",
    "label",
    "description",
    "collection",
    "active",
    "signer",
    "permission",
    "readPermission",
    "availableFrom",
    "availableUntil",
    "keepDays",
    "fileName",
    "locale",
    "timeZone",
    "layout",
    "fields",
    "rules",
    "signature",
    "runAs",
    "writes",
    "id",
];

fn is_protected(model: &Model, root: Option<&Collection>, field: &FormField) -> bool {
    field.sensitive
        || field
            .prefill
            .as_deref()
            .is_some_and(|path| root.is_none_or(|root| path_is_encrypted(model, root, path)))
}

/// The one currency an answer to `field` is in, when something fixes it: its `format`, the
/// prefilled field, or the field a write puts it in.
fn currency_of(model: &Model, root: Option<&Collection>, form: &Form, field: &FormField) -> Option<String> {
    if field.kind != FieldKind::Money {
        return None;
    }
    let fixed = |field: &Field| match field.spec.money.as_ref().map(|m| &m.currency) {
        Some(core_model::MoneyCurrency::Fixed { code }) => Some(code.clone()),
        _ => None,
    };
    if let Some(code) = field
        .format
        .as_ref()
        .and_then(|f| f.get("currency"))
        .and_then(Value::as_str)
    {
        return Some(code.to_owned());
    }
    let prefilled = field
        .prefill
        .as_deref()
        .and_then(|path| match resolve(model, root?, path) {
            Ok(resolved) => match resolved.end {
                End::Field(_, field) => fixed(field),
                _ => None,
            },
            Err(_) => None,
        });
    prefilled.or_else(|| {
        form.writes.iter().find_map(|write| {
            let target = model.get(&write.collection)?;
            write.set.iter().find_map(|(name, source)| {
                (source.get("answer").and_then(Value::as_str) == Some(field.name.as_str()))
                    .then(|| target.own_field(name).and_then(fixed))?
            })
        })
    })
}

// ---- The save check --------------------------------------------------------------------------

/// The `JSON` and path attributes and where kn-protocol's schema defines each.
const SHAPES: [(&str, &str); 9] = [
    ("signer", "#/$defs/path"),
    ("fields", "#/$defs/fields"),
    ("rules", "#/$defs/rules"),
    ("signature", "#/$defs/signature"),
    ("writes", "#/$defs/writes"),
    ("layout", "#/$defs/layout"),
    ("fileName", "document-template"),
    ("locale", "document-template"),
    ("timeZone", "document-template"),
];

fn shapes(item: &Map<String, Value>) -> Vec<FieldError> {
    SHAPES
        .iter()
        .filter_map(|(field, at)| item.get(*field).filter(|v| !v.is_null()).map(|v| (*field, *at, v)))
        .flat_map(|(field, at, value)| {
            let id = if at.starts_with('#') {
                format!("{SCHEMA}{at}")
            } else {
                format!("{}#/$defs/{field}", templates::SCHEMA)
            };
            core_metadata::theme::shape(field, &id, value)
        })
        .collect()
}

/// Every problem of `item` against `model`, the tenant's collections. `pages` is the source's
/// page sizes in points, from the sandboxed renderer; `None` skips the boxes (the caller answers
/// the source's own problem).
pub fn check(
    model: &Model,
    item: &Map<String, Value>,
    limits: &Limits,
    pages: Option<&[(f64, f64)]>,
) -> Vec<FieldError> {
    let mut errors = shapes(item);
    errors.extend(layout::one_source(item));
    if !errors.is_empty() {
        return errors;
    }
    let form = match Form::of(item) {
        Ok(form) => form,
        Err(problem) => return vec![error("fields", "schema", problem.to_string())],
    };
    let mut errors = Vec::new();
    let Some(root) = model.get(&form.collection).filter(|_| model.is_own(&form.collection)) else {
        if model.get(&form.collection).is_some() {
            errors.push(error(
                "collection",
                templates::COLLECTION_NOT_ALLOWED,
                format!(
                    "'{}' is no collection of kind data: a form is for a tenant collection",
                    form.collection
                ),
            ));
        }
        // An unknown name is the reference guard's `reference`.
        return errors;
    };
    fields(&form, limits, &mut errors);
    if layout::of(item).is_none() {
        layout::missing_places(&form, &mut errors);
    }
    if let Some(pages) = pages {
        places(&form, pages, &mut errors);
    }
    prefills(model, root, item, &form, limits, &mut errors);
    if signer_path(model, &form.collection, &form.signer).is_none() {
        errors.push(error(
            "signer",
            SIGNER_PATH,
            "The signer is a path of to-one relationships that ends in a reference to users",
        ));
    }
    rules(&form, &mut errors);
    writes(model, root, item, &form, &mut errors);
    let date = |name: &str| item.get(name).and_then(Value::as_str);
    for name in ["availableFrom", "availableUntil"] {
        if date(name).is_some_and(|d| d.parse::<jiff::civil::Date>().is_err()) {
            errors.push(error(name, "format", "Not a date"));
        }
    }
    if let (Some(from), Some(until)) = (date("availableFrom"), date("availableUntil"))
        && until < from
    {
        errors.push(error("availableUntil", "minimum", "The form ends before it begins"));
    }
    errors
}

/// R3: names, options, limits, and what a field's own type takes.
fn fields(form: &Form, limits: &Limits, errors: &mut Vec<FieldError>) {
    if form.fields.len() as u64 > limits.max_fields {
        errors.push(too_complex("fields", "fields", limits.max_fields));
    }
    let mut names = BTreeSet::new();
    for (index, field) in form.fields.iter().enumerate() {
        let at = format!("fields/{index}");
        if !names.insert(field.name.as_str()) {
            errors.push(error(
                &format!("{at}/name"),
                FIELD_DUPLICATE,
                format!("Another field is named '{}'", field.name),
            ));
        }
        let mut options = BTreeSet::new();
        for (n, option) in field.options.iter().enumerate() {
            if !options.insert(option.value.as_str()) {
                errors.push(error(
                    &format!("{at}/options/{n}/value"),
                    FIELD_DUPLICATE,
                    format!("Another option has the value '{}'", option.value),
                ));
            }
        }
        if field.mode == Mode::Locked && field.prefill.is_none() {
            errors.push(error(
                &format!("{at}/mode"),
                LOCKED_WITHOUT_PREFILL,
                "A locked field needs a prefill: nobody else can fill it",
            ));
        }
        if let Some(pattern) = &field.pattern
            && let Err(problem) = pattern::Pattern::parse(pattern)
        {
            errors.push(error(&format!("{at}/pattern"), "pattern", problem));
        }
        for (name, bound) in [("min", &field.min), ("max", &field.max)] {
            if let Some(bound) = bound
                && !values::is_bound(field.kind, bound)
            {
                errors.push(error(
                    &format!("{at}/{name}"),
                    "format",
                    if field.kind == FieldKind::Date {
                        "Not a date"
                    } else {
                        "Not a decimal"
                    },
                ));
            }
        }
        if let (Some(min), Some(max)) = (&field.min, &field.max)
            && values::is_bound(field.kind, min)
            && values::is_bound(field.kind, max)
            && values::order(field.kind, max, min) == Some(std::cmp::Ordering::Less)
        {
            errors.push(error(
                &format!("{at}/max"),
                "minimum",
                "The maximum is below the minimum",
            ));
        }
        // What a prefilled field shows is checked against the record's field ([`prefills`]).
        if field.prefill.is_none() {
            let kind = match field.kind {
                FieldKind::Number => Some(ValueKind::Number),
                FieldKind::Money => Some(ValueKind::Currency),
                FieldKind::Date => Some(ValueKind::Date),
                _ => None,
            };
            let problems = match kind {
                Some(kind) => shown_problems(kind, &field.shown()),
                None => marked_problems(field, "Only a number, an amount, a date or a prefilled text takes one"),
            };
            errors.extend(
                problems
                    .iter()
                    .map(|(member, problem)| error(&format!("{at}/{member}"), templates::FORMAT_INVALID, *problem)),
            );
        }
    }
}

/// Every one of `format` and `labels` on a field that takes neither.
fn marked_problems(field: &FormField, problem: &'static str) -> Vec<(String, &'static str)> {
    [("format", &field.format), ("labels", &field.labels)]
        .into_iter()
        .filter(|(_, given)| given.is_some())
        .map(|(member, _)| (member.to_owned(), problem))
        .collect()
}

/// How far outside its page a box may reach, in points: a page size is a rounded number.
const EDGE: f64 = 0.01;

/// R3: every box lies on a page of the source.
fn places(form: &Form, pages: &[(f64, f64)], errors: &mut Vec<FieldError>) {
    let mut check = |at: String, place: &Place, cells: Option<u32>| {
        let size = (place.page as usize).checked_sub(1).and_then(|n| pages.get(n));
        let problem = match size {
            None => Some(format!("The PDF has {} pages", pages.len())),
            Some((width, height)) if place.x + place.width > width + EDGE || place.y + place.height > height + EDGE => {
                Some(format!(
                    "The box reaches outside its page of {width} by {height} points"
                ))
            }
            Some(_) if place.border.as_deref() == Some("comb") && cells.is_none() => {
                Some("A comb needs a text field with a maxLength: one cell per character".to_owned())
            }
            Some(_) => None,
        };
        if let Some(problem) = problem {
            errors.push(error(&at, PLACE_INVALID, problem));
        }
    };
    for (index, field) in form.fields.iter().enumerate() {
        if let Some(place) = &field.place {
            check(format!("fields/{index}/place"), place, field.max_length);
        }
        for (n, option) in field.options.iter().enumerate() {
            if let Some(place) = &option.place {
                check(format!("fields/{index}/options/{n}/place"), place, None);
            }
        }
    }
    if let Some(place) = &form.signature.place {
        check("signature/place".to_owned(), place, None);
    }
    if let Some(place) = &form.signature.date_place {
        check("signature/datePlace".to_owned(), place, None);
    }
}

/// Whether a value of `field` can fill a form field of `kind` (R4).
fn prefill_fits(kind: FieldKind, field: &Field) -> bool {
    let value = kind_of(field);
    match kind {
        FieldKind::Text => field.spec.type_key != "RICH_TEXT",
        FieldKind::Number => value == ValueKind::Number,
        FieldKind::Money => value == ValueKind::Currency,
        FieldKind::Date => value == ValueKind::Date,
        FieldKind::Checkbox => value == ValueKind::Boolean,
        FieldKind::Choice => value == ValueKind::Text && field.spec.type_key != "RICH_TEXT",
    }
}

/// A field no path of a form may reach at all (R4).
fn never_served(pointer: &str, field: &Field) -> FieldError {
    let mut meta = Map::new();
    meta.insert("reason".into(), json!("secret"));
    error(
        pointer,
        templates::FIELD_NOT_MERGEABLE,
        format!("'{}' is secret: no form shows it", field.name()),
    )
    .with_meta(meta)
}

/// The server-only field `path` ends in, which [`resolve`] takes for no field at all: a tenant's
/// `secret` field is one, and its admin is told why the form refuses it (R4).
fn server_only_end<'m>(model: &'m Model, root: &'m Collection, path: &str) -> Option<&'m Field> {
    let (collection, name) = match path.rsplit_once('.') {
        None => (root, path),
        Some((hops, name)) => match resolve(model, root, hops).ok()?.end {
            End::ToOne(_, field) => (model.get(field.spec.reference.as_ref()?.collection.as_deref()?)?, name),
            _ => return None,
        },
    };
    collection.own_field(name).filter(|field| field.spec.server_only)
}

/// R4, R5 and p6/12 C5's limits: every path read from the record.
fn prefills(
    model: &Model,
    root: &Collection,
    item: &Map<String, Value>,
    form: &Form,
    limits: &Limits,
    errors: &mut Vec<FieldError>,
) {
    let mut includes: BTreeSet<Vec<String>> = BTreeSet::new();
    for used in paths(item) {
        let resolved = match resolve(model, root, &used.path) {
            Ok(resolved) => resolved,
            Err((code, message)) => {
                errors.push(match server_only_end(model, root, &used.path) {
                    Some(field) => never_served(&used.pointer, field),
                    None => error(&used.pointer, code, message),
                });
                continue;
            }
        };
        if resolved.hops.len() as u64 > limits.include_depth {
            errors.push(error(
                &used.pointer,
                templates::PATH_NOT_ALLOWED,
                format!(
                    "The path is {} hops deep, more than {}",
                    resolved.hops.len(),
                    limits.include_depth
                ),
            ));
            continue;
        }
        for end in 1..=resolved.hops.len() {
            includes.insert(resolved.hops[..end].to_vec());
        }
        let is_write = used.pointer.starts_with("writes/");
        let (collection, field) = match resolved.end {
            End::ToMany(_) => {
                errors.push(error(
                    &used.pointer,
                    templates::PATH_NOT_ALLOWED,
                    "A form reads to-one paths only",
                ));
                continue;
            }
            // A write may copy a reference; its target is judged with the writes.
            End::ToOne(..) if is_write => continue,
            End::ToOne(_, field) => {
                errors.push(error(
                    &used.pointer,
                    templates::PATH_NOT_ALLOWED,
                    format!(
                        "'{}' is a relationship: name a field of the related record",
                        field.name()
                    ),
                ));
                continue;
            }
            End::Field(collection, field) => (collection, field),
        };
        if reaches(model, collection, field, secret) {
            errors.push(never_served(&used.pointer, field));
            continue;
        }
        if is_write {
            continue;
        }
        let index = used
            .pointer
            .strip_prefix("fields/")
            .and_then(|rest| rest.split('/').next())
            .and_then(|n| n.parse::<usize>().ok());
        let Some(form_field) = index.and_then(|n| form.fields.get(n)) else {
            // The file name and the settings: never a protected value.
            if protected(model, collection, field) {
                errors.push(not_mergeable(&used.pointer, field, true));
            } else if templates::NOT_MERGEABLE.contains(&field.spec.type_key.as_str()) {
                errors.push(not_mergeable(&used.pointer, field, false));
            } else if let Use::Field(shown) = &used.used {
                let node = used.pointer.trim_end_matches("path");
                if shown.format.is_some() {
                    errors.push(error(
                        &format!("{node}format"),
                        templates::FORMAT_INVALID,
                        "A form's file name shows a value plainly",
                    ));
                }
                if shown.labels.is_some() && kind_of(field) != ValueKind::Boolean {
                    errors.push(error(
                        &format!("{node}labels"),
                        templates::FORMAT_INVALID,
                        "Only a BOOLEAN field takes labels",
                    ));
                }
            }
            continue;
        };
        if templates::NOT_MERGEABLE.contains(&field.spec.type_key.as_str()) {
            errors.push(not_mergeable(&used.pointer, field, false));
            continue;
        }
        if !prefill_fits(form_field.kind, field) {
            errors.push(error(
                &used.pointer,
                PREFILL_TYPE,
                format!("A {} field does not fill this form field", field.spec.type_key),
            ));
            continue;
        }
        let problems = if matches!(form_field.kind, FieldKind::Checkbox | FieldKind::Choice) {
            marked_problems(form_field, "A box that is marked takes neither")
        } else {
            shown_problems(kind_of(field), &form_field.shown())
        };
        for (member, problem) in problems {
            let at = if member.is_empty() {
                used.pointer.clone()
            } else {
                used.pointer.trim_end_matches("prefill").to_owned() + &member
            };
            errors.push(error(&at, templates::FORMAT_INVALID, problem));
        }
    }
    if includes.len() as u64 > limits.include_paths {
        errors.push(error(
            "fields",
            templates::PATH_NOT_ALLOWED,
            format!(
                "The form reads {} include paths, more than {}",
                includes.len(),
                limits.include_paths
            ),
        ));
    }
    let guarded = item.get("readPermission").is_some_and(|p| !p.is_null());
    for (index, field) in form.fields.iter().enumerate() {
        let behind_encryption = field
            .prefill
            .as_deref()
            .is_some_and(|path| path_is_encrypted(model, root, path));
        if field.sensitive && !guarded && !behind_encryption {
            errors.push(error(
                &format!("fields/{index}/sensitive"),
                SENSITIVE_UNGUARDED,
                "Set a read permission, or prefill the field from an encrypted one: any reader of the record \
                 could download this value",
            ));
        }
    }
}

/// The deepest condition of a rule, as p6/12 C6's block tree.
const MAX_CONDITION_DEPTH: usize = templates::MAX_DEPTH;

/// R6: every name is a form field's and every operator fits it.
fn rules(form: &Form, errors: &mut Vec<FieldError>) {
    let mut names = BTreeSet::new();
    for (index, rule) in form.rules.iter().enumerate() {
        let at = format!("rules/{index}");
        if !names.insert(rule.name.as_str()) {
            errors.push(error(
                &format!("{at}/name"),
                FIELD_DUPLICATE,
                format!("Another rule is named '{}'", rule.name),
            ));
        }
        if form.field(&rule.field).is_none() {
            errors.push(unknown_field(&format!("{at}/field"), &rule.field));
        }
        condition(form, &rule.when, &format!("{at}/when"), 1, errors);
    }
}

fn unknown_field(pointer: &str, name: &str) -> FieldError {
    error(pointer, RULE_FIELD_UNKNOWN, format!("The form has no field '{name}'"))
}

fn condition(form: &Form, when: &Value, at: &str, depth: usize, errors: &mut Vec<FieldError>) {
    if depth > MAX_CONDITION_DEPTH {
        errors.push(too_complex(at, "depth", MAX_CONDITION_DEPTH as u64));
        return;
    }
    for group in ["all", "any"] {
        if let Some(list) = when.get(group).and_then(Value::as_array) {
            for (index, child) in list.iter().enumerate() {
                condition(form, child, &format!("{at}/{group}/{index}"), depth + 1, errors);
            }
            return;
        }
    }
    if let Some(child) = when.get("not") {
        condition(form, child, &format!("{at}/not"), depth + 1, errors);
        return;
    }
    let (Some(path), Some(op)) = (
        when.get("path").and_then(Value::as_str),
        when.get("op").and_then(Value::as_str),
    ) else {
        return;
    };
    match form.field(path) {
        None => errors.push(unknown_field(&format!("{at}/path"), path)),
        Some(field) => {
            if let Some(problem) = values::condition_problem(field, op, when.get("value")) {
                errors.push(error(&format!("{at}/path"), templates::CONDITION_INVALID, problem));
            }
        }
    }
}

// ---- The writes ------------------------------------------------------------------------------

/// Whether a caller's create may name `field` (R23): not computed, numbered, kept by the system
/// or derived for good.
fn writable(field: &Field) -> bool {
    !(field.audit
        || field.entry.computed
        || field.spec.server_only
        || field.spec.system_maintained
        || field.spec.formula.is_some()
        || field.spec.rollup.is_some()
        || field.spec.auto_number.is_some()
        || field.derive.as_ref().is_some_and(|derive| !derive.editable))
}

/// Whether a create without `field` is refused.
fn must_supply(field: &Field) -> bool {
    field.required
        && writable(field)
        && field.companion_of.is_none()
        && field.spec.default.is_none()
        && field.applicable_when.is_none()
        && field.derive.is_none()
}

fn is_text(field: &Field) -> bool {
    field.relationship().is_none()
        && field.spec.type_key != "RICH_TEXT"
        && field.spec.type_key != "MULTI_PICKLIST"
        && matches!(field.storage(), StorageType::String | StorageType::Text)
}

/// Whether `target` takes a form field's value.
fn answer_fits(kind: FieldKind, target: &Field) -> bool {
    if target.relationship().is_some() {
        return false;
    }
    let value = kind_of(target);
    match kind {
        FieldKind::Text | FieldKind::Choice => is_text(target),
        FieldKind::Number => value == ValueKind::Number || is_text(target),
        FieldKind::Money => value == ValueKind::Currency,
        FieldKind::Date => value == ValueKind::Date || is_text(target),
        FieldKind::Checkbox => value == ValueKind::Boolean,
    }
}

fn constant_fits(value: &Value, target: &Field) -> bool {
    if target.relationship().is_some() {
        return false;
    }
    match value {
        Value::Bool(_) => kind_of(target) == ValueKind::Boolean,
        Value::Number(_) => kind_of(target) == ValueKind::Number,
        Value::String(text) => match kind_of(target) {
            ValueKind::Text => is_text(target),
            ValueKind::Number => text.parse::<rust_decimal::Decimal>().is_ok(),
            ValueKind::Date => text.parse::<jiff::civil::Date>().is_ok(),
            ValueKind::Datetime => text.parse::<jiff::Timestamp>().is_ok(),
            _ => false,
        },
        _ => false,
    }
}

/// R23.
fn writes(model: &Model, root: &Collection, item: &Map<String, Value>, form: &Form, errors: &mut Vec<FieldError>) {
    if !form.writes.is_empty() && item.get("runAs").and_then(Value::as_str).is_none_or(str::is_empty) {
        errors.push(error(
            "runAs",
            RUN_AS_REQUIRED,
            "Name the user the records are created as",
        ));
    }
    for (index, write) in form.writes.iter().enumerate() {
        let at = format!("writes/{index}");
        let Some(collection) = model.get(&write.collection).filter(|_| model.is_own(&write.collection)) else {
            errors.push(error(
                &format!("{at}/collection"),
                WRITE_TARGET,
                format!("'{}' is no collection of kind data", write.collection),
            ));
            continue;
        };
        if collection.spec.flow_access != FlowAccess::Write {
            errors.push(error(
                &format!("{at}/collection"),
                WRITE_TARGET,
                format!("'{}' does not let automation write it (flowAccess)", write.collection),
            ));
            continue;
        }
        for (target, source) in &write.set {
            let pointer = format!("{at}/set/{target}");
            let refuse = |message: String| error(&pointer, WRITE_TARGET, message);
            let Some(field) = collection.own_field(target) else {
                errors.push(refuse(format!("'{}' has no field '{target}'", write.collection)));
                continue;
            };
            if !writable(field) {
                errors.push(refuse(format!("'{target}' is not a field a create sets")));
                continue;
            }
            let unfit = || refuse(format!("A {} field does not take this value", field.spec.type_key));
            let fits = if let Some(name) = source.get("answer").and_then(Value::as_str) {
                let Some(answer) = form.field(name) else {
                    errors.push(refuse(format!("The form has no field '{name}'")));
                    continue;
                };
                if is_protected(model, Some(root), answer) && !encrypted(field) {
                    errors.push(error(
                        &pointer,
                        WRITE_UNPROTECTED,
                        "A protected answer is written only to an encrypted field",
                    ));
                    continue;
                }
                answer_fits(answer.kind, field)
            } else if let Some(path) = source.get("path").and_then(Value::as_str) {
                match path_fits(model, root, path, field) {
                    // The path's own problem is reported with the prefills.
                    None => continue,
                    Some(PathFit::Encrypted) => {
                        errors.push(error(
                            &pointer,
                            WRITE_UNPROTECTED,
                            "A record path may not read an encrypted field",
                        ));
                        continue;
                    }
                    Some(PathFit::Fits(fits)) => fits,
                }
            } else if let Some(value) = source.get("value") {
                constant_fits(value, field)
            } else if source.get("signedAt").is_some() {
                field.relationship().is_none() && kind_of(field) == ValueKind::Datetime
            } else {
                is_text(field)
            };
            if !fits {
                errors.push(unfit());
            }
        }
        for field in collection.fields.iter().filter(|f| must_supply(f)) {
            if !write.set.contains_key(field.name()) {
                errors.push(error(
                    &format!("{at}/set"),
                    WRITE_TARGET,
                    format!("'{}' needs '{}'", write.collection, field.name()),
                ));
            }
        }
    }
}

enum PathFit {
    Encrypted,
    Fits(bool),
}

fn path_fits(model: &Model, root: &Collection, path: &str, target: &Field) -> Option<PathFit> {
    if path == ROOT_ID {
        return Some(PathFit::Fits(target.target() == Some(root.name())));
    }
    Some(match resolve(model, root, path).ok()?.end {
        End::ToMany(_) => return None,
        End::ToOne(_, field) => PathFit::Fits(target.target().is_some() && target.target() == field.target()),
        End::Field(collection, field) => {
            if reaches(model, collection, field, encrypted) {
                PathFit::Encrypted
            } else {
                PathFit::Fits(
                    target.relationship().is_none()
                        && (field.spec.type_key == target.spec.type_key
                            || kind_of(field) == kind_of(target) && is_text(field) == is_text(target)),
                )
            }
        }
    })
}

/// The segments of `form`'s writes that copy a reference or a field of the record, once each.
pub fn write_paths(form: &Form) -> BTreeSet<String> {
    form.write_paths().map(|(_, _, path)| path.to_owned()).collect()
}

#[cfg(test)]
mod tests;
