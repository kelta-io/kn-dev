//! A form's values (kn-dev spec p6/17 R11–R13, R15): what the record gives, what the signer
//! answers, what a read shows of a protected one, and what a review refuses.
//!
//! A value has two forms. Its **value** is served, signed and written: text, a plain decimal, an
//! ISO date, a boolean, an option's `value`, or `{amount, currency}`. Its **drawing** is
//! the renderer's typed value (`render-values.v1`), which the guest formats in the document's
//! locale.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use core_catalogs::money;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use rust_decimal::Decimal;
use serde_json::{Map, Value, json};

use super::pattern::Pattern;
use super::{FieldKind, Form, FormField, Mode};
use crate::shape::{self, clean_text, typed};
use crate::templates::{End, Model, resolve};

/// The most characters of a text answer to a field without a `maxLength`.
pub const MAX_TEXT_CHARS: usize = 10_000;

/// Why a value cannot be signed (`meta.reason` of a review's `FORM_INCOMPLETE`).
pub mod reasons {
    /// Nothing fills a required field.
    pub const REQUIRED: &str = "required";
    /// Not of the field's type.
    pub const TYPE: &str = "type";
    /// Past `maxLength` or `lines`.
    pub const LENGTH: &str = "length";
    /// Not matching `pattern`.
    pub const PATTERN: &str = "pattern";
    /// Outside `min` and `max`, or with too many decimals.
    pub const RANGE: &str = "range";
    /// Not an option.
    pub const OPTION: &str = "option";
    /// The signer may not read the prefill's path.
    pub const UNREADABLE: &str = "unreadable";
    /// The text does not fit its box.
    pub const OVERFLOW: &str = "overflow";
    /// A rule refuses the form.
    pub const RULE: &str = "rule";
}

/// Where a field's value comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// Its prefill.
    Record,
    /// The signer.
    Answer,
    /// Nothing.
    None,
}

impl Source {
    /// The wire word.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Record => "record",
            Self::Answer => "answer",
            Self::None => "none",
        }
    }
}

/// One field's value.
#[derive(Clone, PartialEq)]
pub struct Filled {
    /// Where it comes from.
    pub source: Source,
    /// Served, signed and written; null for none.
    pub value: Value,
    /// The renderer's typed value; null for none, and for a box that is marked.
    pub draw: Value,
}

/// Never the value: it may be protected.
impl std::fmt::Debug for Filled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Filled")
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

impl Filled {
    /// No value.
    pub fn none() -> Self {
        Self {
            source: Source::None,
            value: Value::Null,
            draw: Value::Null,
        }
    }
}

/// Whether nothing shows: null, or a box the signer left blank on purpose.
pub fn is_blank(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.is_empty(),
        _ => false,
    }
}

// ---- The record's values ---------------------------------------------------------------------

/// What a path finds in a snapshot read.
#[derive(Clone, Debug)]
pub enum Found<'a> {
    /// A record on the way is not readable.
    Hidden,
    /// The value could not be opened (`meta.unavailableFields`).
    Unavailable,
    /// Nothing there.
    Empty,
    /// A field's served value.
    Value(&'a core_model::Field, &'a Value),
    /// A reference: its resource identifier.
    Reference(&'a Value),
}

/// The record as read once, with the form's include paths.
pub struct Snapshot<'a> {
    model: &'a Model,
    root: &'a str,
    data: &'a Value,
    index: shape::Index<'a>,
}

impl std::fmt::Debug for Snapshot<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Snapshot")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl<'a> Snapshot<'a> {
    /// A snapshot of `document`, a record of `root`.
    pub fn new(model: &'a Model, root: &'a str, document: &'a Value) -> Self {
        Self {
            model,
            root,
            data: document.get("data").unwrap_or(&Value::Null),
            index: shape::Index::of(document),
        }
    }

    /// What `path` finds.
    pub fn find(&self, path: &str) -> Found<'a> {
        let Some(root) = self.model.get(self.root) else {
            return Found::Empty;
        };
        let Ok(resolved) = resolve(self.model, root, path) else {
            return Found::Empty;
        };
        let mut resource = self.data;
        for hop in &resolved.hops {
            match resource.pointer(&format!("/relationships/{hop}/data")) {
                Some(link @ Value::Object(_)) => match self.index.get(link) {
                    Some(next) => resource = next,
                    None => return Found::Hidden,
                },
                _ => return Found::Empty,
            }
        }
        match resolved.end {
            End::ToMany(_) => Found::Empty,
            End::ToOne(_, field) => match resource.pointer(&format!("/relationships/{}/data", field.name())) {
                Some(link @ Value::Object(_)) => Found::Reference(link),
                _ => Found::Empty,
            },
            End::Field(_, field) => {
                let unavailable = resource
                    .pointer("/meta/unavailableFields")
                    .and_then(Value::as_array)
                    .is_some_and(|names| names.iter().any(|n| n.as_str() == Some(field.name())));
                if unavailable {
                    return Found::Unavailable;
                }
                match resource.pointer(&format!("/attributes/{}", field.name())) {
                    None | Some(Value::Null) => Found::Empty,
                    Some(value) => Found::Value(field, value),
                }
            }
        }
    }

    /// The root record's resource identifier.
    pub fn identifier(&self) -> Value {
        json!({"type": self.data.get("type"), "id": self.data.get("id")})
    }
}

/// A typed value as plain text: a decimal, an ISO date, labels joined by commas. `labels` are a
/// boolean's `(true, false)` words.
pub fn plain(typed: &Value, labels: Option<(&str, &str)>) -> String {
    let text = |name: &str| typed.get(name).and_then(Value::as_str).unwrap_or_default();
    match typed.get("type").and_then(Value::as_str) {
        Some("boolean") => {
            let (yes, no) = labels.unwrap_or(("true", "false"));
            if typed.get("value") == Some(&json!(true)) {
                yes
            } else {
                no
            }
            .to_owned()
        }
        Some("picklist") => typed
            .get("value")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", "),
        Some("currency") => format!("{} {}", text("value"), text("currency")).trim().to_owned(),
        _ => text("value").to_owned(),
    }
}

/// The `boolean` words of a `format`.
pub fn words(format: Option<&Value>) -> Option<(&str, &str)> {
    let format = format.filter(|f| f.get("style").and_then(Value::as_str) == Some("boolean"))?;
    Some((format.get("true")?.as_str()?, format.get("false")?.as_str()?))
}

/// What the record gives `field`: `raw`, the served value of `source` (R4, R11). A `choice`
/// takes only a value that is one of its options.
pub fn prefilled(
    collection: &core_model::Collection,
    field: &FormField,
    source: &core_model::Field,
    raw: &Value,
    zone: &TimeZone,
) -> Filled {
    let draw = typed(collection, source, raw, &Map::new(), zone, 0);
    let (value, draw) = match field.kind {
        FieldKind::Choice => {
            let code = match raw {
                Value::Array(codes) if codes.len() == 1 => codes[0].as_str(),
                other => other.as_str(),
            };
            match code.filter(|code| field.options.iter().any(|o| o.value == *code)) {
                Some(code) => (json!(code), Value::Null),
                None => return Filled::none(),
            }
        }
        FieldKind::Checkbox => (draw.get("value").cloned().unwrap_or(Value::Null), Value::Null),
        FieldKind::Money => (
            json!({"amount": draw.get("value"), "currency": draw.get("currency")}),
            draw,
        ),
        FieldKind::Number | FieldKind::Date => (draw.get("value").cloned().unwrap_or(Value::Null), draw),
        FieldKind::Text => {
            let text = plain(&draw, words(field.format.as_ref()));
            let formatted = matches!(
                draw.get("type").and_then(Value::as_str),
                Some("integer" | "decimal" | "currency" | "date" | "datetime")
            );
            let draw = if formatted { draw } else { text_draw(&text) };
            (json!(text), draw)
        }
    };
    if is_blank(&value) {
        return Filled::none();
    }
    Filled {
        source: Source::Record,
        value,
        draw,
    }
}

fn text_draw(text: &str) -> Value {
    if text.is_empty() {
        Value::Null
    } else {
        json!({"type": "text", "value": text})
    }
}

// ---- The signer's answers --------------------------------------------------------------------

/// A plain decimal, normalized (`05.10` is `5.1`), with its fraction digits.
fn decimal(text: &str) -> Option<Decimal> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, "0"));
    let numeric = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !numeric(whole) || !numeric(fraction) {
        return None;
    }
    text.parse::<Decimal>().ok().map(|d| d.normalize())
}

fn date(text: &str) -> Option<Date> {
    (text.len() == 10).then(|| text.parse::<Date>().ok())?
}

/// Whether `bound` is a `min` or `max` of a field of `kind`.
pub(super) fn is_bound(kind: FieldKind, bound: &str) -> bool {
    match kind {
        FieldKind::Date => date(bound).is_some(),
        _ => decimal(bound).is_some(),
    }
}

/// The order of two values of `kind` written as text.
pub(super) fn order(kind: FieldKind, a: &str, b: &str) -> Option<Ordering> {
    match kind {
        FieldKind::Date => Some(date(a)?.cmp(&date(b)?)),
        FieldKind::Number | FieldKind::Money => Some(decimal(a)?.cmp(&decimal(b)?)),
        _ => Some(a.as_bytes().cmp(b.as_bytes())),
    }
}

/// `answer` as `field` stores it, or the reason it is refused (R12). An empty string leaves the
/// box blank, whatever the type but a `checkbox`'s. Whether the form needs the field is not
/// asked here: a half-filled form saves.
///
/// # Errors
/// One of [`reasons`].
pub fn answer(field: &FormField, answer: &Value) -> Result<Value, &'static str> {
    if let Value::String(text) = answer
        && text.is_empty()
        && field.kind != FieldKind::Checkbox
    {
        return Ok(answer.clone());
    }
    let text = || answer.as_str().ok_or(reasons::TYPE);
    let value = match field.kind {
        FieldKind::Text => json!(clean_text(text()?)),
        FieldKind::Number => json!(decimal(text()?).ok_or(reasons::TYPE)?.to_string()),
        FieldKind::Date => json!(date(text()?).ok_or(reasons::TYPE)?.to_string()),
        FieldKind::Checkbox => json!(answer.as_bool().ok_or(reasons::TYPE)?),
        FieldKind::Choice => json!(text()?),
        FieldKind::Money => {
            let (amount, currency) = money::wire_members(answer).ok_or(reasons::TYPE)?;
            let code = currency.or(field.currency.as_deref()).ok_or(reasons::TYPE)?;
            if field.currency.as_deref().is_some_and(|fixed| fixed != code) {
                return Err(reasons::TYPE);
            }
            let exponent = money::CurrencyTable::current().exponent(code).ok_or(reasons::TYPE)?;
            let minor = money::parse_amount(amount, exponent).map_err(|_| reasons::RANGE)?;
            json!({"amount": money::format_amount(minor, exponent), "currency": code})
        }
    };
    match problems(field, &value).first() {
        Some(problem) => Err(problem),
        None => Ok(value),
    }
}

/// Every limit of `field` that `value`, not blank, breaks.
fn problems(field: &FormField, value: &Value) -> Vec<&'static str> {
    let mut found = Vec::new();
    let number = |text: &str, found: &mut Vec<&'static str>| {
        let Some(value) = decimal(text) else {
            found.push(reasons::TYPE);
            return;
        };
        let below = field.min.as_deref().and_then(decimal).is_some_and(|min| value < min);
        let above = field.max.as_deref().and_then(decimal).is_some_and(|max| value > max);
        if below || above || field.decimals.is_some_and(|most| value.scale() > most) {
            found.push(reasons::RANGE);
        }
    };
    match (field.kind, value) {
        (FieldKind::Text, Value::String(text)) => {
            let most = field.max_length.map_or(MAX_TEXT_CHARS, |n| n as usize);
            let lines = field.lines.unwrap_or(1) as usize;
            if text.chars().count() > most || text.split('\n').count() > lines {
                found.push(reasons::LENGTH);
            }
            if let Some(pattern) = &field.pattern
                && !Pattern::parse(pattern).is_ok_and(|p| p.matches(text))
            {
                found.push(reasons::PATTERN);
            }
        }
        (FieldKind::Number, Value::String(text)) => number(text, &mut found),
        (FieldKind::Money, Value::Object(_)) => match value.get("amount").and_then(Value::as_str) {
            Some(amount) => number(amount, &mut found),
            None => found.push(reasons::TYPE),
        },
        (FieldKind::Date, Value::String(text)) => match date(text) {
            None => found.push(reasons::TYPE),
            Some(value) => {
                let below = field.min.as_deref().and_then(date).is_some_and(|min| value < min);
                let above = field.max.as_deref().and_then(date).is_some_and(|max| value > max);
                if below || above {
                    found.push(reasons::RANGE);
                }
            }
        },
        (FieldKind::Checkbox, Value::Bool(_)) => {}
        (FieldKind::Choice, Value::String(text)) => {
            if !field.options.iter().any(|o| o.value == *text) {
                found.push(reasons::OPTION);
            }
        }
        _ => found.push(reasons::TYPE),
    }
    found
}

/// What a review refuses of `field`'s final `value` (R15). A required `checkbox` is ticked.
pub fn judge(field: &FormField, value: &Value) -> Vec<&'static str> {
    if is_blank(value) || field.kind == FieldKind::Checkbox && field.required && value == &json!(false) {
        return if field.required {
            vec![reasons::REQUIRED]
        } else {
            Vec::new()
        };
    }
    problems(field, value)
}

/// The renderer's typed value of an answer.
fn draw_of(field: &FormField, value: &Value) -> Value {
    if is_blank(value) {
        return Value::Null;
    }
    match field.kind {
        FieldKind::Text => text_draw(value.as_str().unwrap_or_default()),
        FieldKind::Number => json!({"type": "decimal", "value": value}),
        FieldKind::Date => json!({"type": "date", "value": value}),
        FieldKind::Money => {
            json!({"type": "currency", "value": value.get("amount"), "currency": value.get("currency")})
        }
        FieldKind::Checkbox | FieldKind::Choice => Value::Null,
    }
}

/// Every field's value: the signer's `answers` laid over what the record gives (R11, R12). An
/// answer to a field that is locked now is not one.
pub fn filled(
    form: &Form,
    mut record: BTreeMap<String, Filled>,
    answers: &Map<String, Value>,
) -> BTreeMap<String, Filled> {
    form.fields
        .iter()
        .map(|field| {
            let given = answers
                .get(&field.name)
                .filter(|value| field.mode == Mode::Editable && !value.is_null());
            let value = match given {
                Some(value) => Filled {
                    source: Source::Answer,
                    value: value.clone(),
                    draw: draw_of(field, value),
                },
                None => record.remove(&field.name).unwrap_or_else(Filled::none),
            };
            (field.name.clone(), value)
        })
        .collect()
}

// ---- What a read shows -----------------------------------------------------------------------

/// A value as text, for its hint.
fn hint_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Object(_) => value
            .get("amount")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        _ => String::new(),
    }
}

/// The last `length` characters of `value`, only when it has at least four more (R13).
pub fn hint(value: &Value, length: u32) -> Option<String> {
    let text = hint_text(value);
    let count = text.chars().count();
    let length = length as usize;
    (length > 0 && count >= length + 4).then(|| text.chars().skip(count - length).collect())
}

/// One entry of `values` (R13): a protected value is present or not, with its hint; no caller
/// ever reads it back.
pub fn served(field: &FormField, filled: &Filled) -> Value {
    if filled.source == Source::None {
        return json!({"source": "none"});
    }
    let source = filled.source.as_str();
    if !field.protected {
        return json!({"source": source, "value": filled.value});
    }
    if is_blank(&filled.value) {
        return json!({"source": source, "present": false});
    }
    match hint(&filled.value, field.hint_length) {
        Some(hint) => json!({"source": source, "present": true, "hint": hint}),
        None => json!({"source": source, "present": true}),
    }
}

// ---- Rules -----------------------------------------------------------------------------------

fn orders(kind: FieldKind) -> bool {
    !matches!(kind, FieldKind::Checkbox | FieldKind::Choice)
}

/// What is wrong with one comparison of a rule (R6), if anything.
pub(super) fn condition_problem(field: &FormField, op: &str, operand: Option<&Value>) -> Option<String> {
    let kind = field.kind;
    let applies = match op {
        "eq" | "ne" | "isNull" | "isNotNull" => true,
        "in" => kind != FieldKind::Checkbox,
        "gt" | "gte" | "lt" | "lte" => orders(kind),
        "contains" => kind == FieldKind::Text,
        _ => return Some(format!("'{op}' is no operator")),
    };
    if !applies {
        return Some(format!("'{op}' does not apply to '{}'", field.name));
    }
    let fits = |value: &Value| match kind {
        FieldKind::Checkbox => value.is_boolean(),
        FieldKind::Number | FieldKind::Money => number_of(value).is_some(),
        FieldKind::Date => value.as_str().and_then(date).is_some(),
        FieldKind::Choice => value
            .as_str()
            .is_some_and(|v| field.options.iter().any(|o| o.value == v)),
        FieldKind::Text => value.is_string(),
    };
    match (op, operand) {
        ("isNull" | "isNotNull", Some(_)) => Some(format!("'{op}' takes no value")),
        ("isNull" | "isNotNull", None) => None,
        ("in", Some(Value::Array(values))) if !values.is_empty() && values.iter().all(fits) => None,
        ("in", _) => Some("'in' takes a list of values of the field's type".to_owned()),
        (_, Some(value)) if fits(value) => None,
        (_, Some(_)) => Some(format!("'{}' is not compared with this value", field.name)),
        (_, None) => Some(format!("'{op}' needs a value")),
    }
}

/// A literal operand of a number or an amount.
fn number_of(value: &Value) -> Option<Decimal> {
    match value {
        Value::Number(n) => n.to_string().parse().ok(),
        Value::String(text) => decimal(text),
        _ => None,
    }
}

/// Whether `when` is true of `values`. A blank value fails every comparison but `isNull`, as in
/// a template's condition; an unticked box is `false`, answered or not.
pub fn holds(form: &Form, when: &Value, values: &BTreeMap<String, Filled>) -> bool {
    if let Some(all) = when.get("all").and_then(Value::as_array) {
        return all.iter().all(|c| holds(form, c, values));
    }
    if let Some(any) = when.get("any").and_then(Value::as_array) {
        return any.iter().any(|c| holds(form, c, values));
    }
    if let Some(not) = when.get("not") {
        return !holds(form, not, values);
    }
    let (Some(field), Some(op)) = (
        when.get("path")
            .and_then(Value::as_str)
            .and_then(|name| form.field(name)),
        when.get("op").and_then(Value::as_str),
    ) else {
        return false;
    };
    let value = values.get(&field.name).map_or(&Value::Null, |f| &f.value);
    let operand = when.get("value").unwrap_or(&Value::Null);
    if field.kind == FieldKind::Checkbox {
        let ticked = value == &json!(true);
        return match op {
            "isNull" => value.is_null(),
            "isNotNull" => !value.is_null(),
            "eq" => operand == &json!(ticked),
            "ne" => operand != &json!(ticked),
            _ => false,
        };
    }
    if is_blank(value) {
        return op == "isNull";
    }
    let compare = |operand: &Value| -> Option<Ordering> {
        match field.kind {
            FieldKind::Number => Some(decimal(value.as_str()?)?.cmp(&number_of(operand)?)),
            FieldKind::Money => Some(decimal(value.get("amount")?.as_str()?)?.cmp(&number_of(operand)?)),
            kind => order(kind, value.as_str()?, operand.as_str()?),
        }
    };
    match op {
        "isNull" => false,
        "isNotNull" => true,
        "eq" => compare(operand) == Some(Ordering::Equal),
        "ne" => compare(operand) != Some(Ordering::Equal),
        "in" => operand
            .as_array()
            .is_some_and(|items| items.iter().any(|item| compare(item) == Some(Ordering::Equal))),
        "gt" => compare(operand) == Some(Ordering::Greater),
        "gte" => matches!(compare(operand), Some(Ordering::Greater | Ordering::Equal)),
        "lt" => compare(operand) == Some(Ordering::Less),
        "lte" => matches!(compare(operand), Some(Ordering::Less | Ordering::Equal)),
        "contains" => matches!((value.as_str(), operand.as_str()), (Some(v), Some(o)) if v.contains(o)),
        _ => false,
    }
}

// ---- The file's name -------------------------------------------------------------------------

/// The signed PDF's name (p6/12 C15): the template's `fileName` with each value plain, else its
/// label and the record's display value.
pub fn file_name(item: &Map<String, Value>, model: &Model, snapshot: &Snapshot<'_>, zone: &TimeZone) -> String {
    let label = item.get("label").and_then(Value::as_str).unwrap_or("Form");
    let shown = |path: &str, format: Option<&Value>| -> String {
        let (Found::Value(field, raw), Some(root)) = (snapshot.find(path), model.get(snapshot.root)) else {
            return String::new();
        };
        plain(&typed(root, field, raw, &Map::new(), zone, 0), words(format))
    };
    let texts: Vec<String> = match item.get("fileName").and_then(Value::as_array) {
        Some(inlines) => inlines
            .iter()
            .filter_map(|inline| match inline.get("type").and_then(Value::as_str) {
                Some("text") => inline.get("text").and_then(Value::as_str).map(str::to_owned),
                Some("field") => {
                    let text = shown(inline.get("path")?.as_str()?, inline.get("format"));
                    let empty = inline.get("empty").and_then(Value::as_str).unwrap_or_default();
                    Some(if text.is_empty() { empty.to_owned() } else { text })
                }
                _ => None,
            })
            .collect(),
        None => {
            let display = model
                .get(snapshot.root)
                .and_then(|root| root.spec.display_field.clone())
                .map(|field| shown(&field, None))
                .unwrap_or_default();
            vec![label.to_owned(), " ".to_owned(), display]
        }
    };
    crate::prepare::document_name(&texts, label)
}
