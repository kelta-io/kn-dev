//! The field rules the record blocks share (kn-dev spec p2/46 R46; the port of `fields.ts` and
//! the renderer choice of `hooks.ts`): which fields show, which are editable, a record's display
//! value, and the conversion between a field's JSON value and its control's value with the
//! client checks. kn-core enforces field security and every check again: these are hints.
//!
//! A collection definition is the `attributes` of `/api/collection-definitions/{name}`; the field
//! types are the `field-types` catalog by key (`FieldTypes`).

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::controller::Env;
use crate::json::{js_number, object, str_of};

/// The four audit attributes every user collection serves (spec p1/08 R7).
pub(crate) const AUDIT_FIELDS: [&str; 4] = ["createdAt", "createdBy", "updatedAt", "updatedBy"];

/// The renderer keys (spec p1/11 → Field controls and values; spec p2/05 → UI contract).
pub(crate) const RENDERERS: [&str; 18] = [
    "picklist",
    "multi_picklist",
    "text",
    "textarea",
    "integer",
    "number",
    "checkbox",
    "date",
    "datetime",
    "json",
    "reference",
    "currency",
    "percent",
    "phone",
    "email",
    "url",
    "rich_text",
    "geolocation",
];

/// The part of a `currency` control holding the amount; a companion suffix never starts with `$`.
pub(crate) const AMOUNT: &str = "$amount";

pub(crate) fn fields_of(schema: &Value) -> &[Value] {
    schema["fields"].as_array().map_or(&[], Vec::as_slice)
}

pub(crate) fn name_of(field: &Value) -> &str {
    str_of(field, "name").unwrap_or_default()
}

pub(crate) fn field_named<'a>(schema: &'a Value, name: &str) -> Option<&'a Value> {
    fields_of(schema)
        .iter()
        .find(|field| name_of(field) == name)
}

fn flag(value: &Value, name: &str) -> bool {
    value.get(name).and_then(Value::as_bool).unwrap_or(false)
}

pub(crate) fn is_audit_field(field: &Value) -> bool {
    AUDIT_FIELDS.contains(&name_of(field))
}

pub(crate) fn field_label(field: &Value) -> String {
    str_of(field, "displayName")
        .unwrap_or_else(|| name_of(field))
        .to_owned()
}

pub(crate) fn collection_label(schema: &Value) -> String {
    str_of(schema, "displayName")
        .or_else(|| str_of(schema, "name"))
        .unwrap_or_default()
        .to_owned()
}

/// A UUID, any case.
pub(crate) fn is_record_id(value: &Value) -> bool {
    let Some(text) = value.as_str() else {
        return false;
    };
    let groups: Vec<&str> = text.split('-').collect();
    groups.len() == 5
        && groups.iter().zip([8, 4, 4, 4, 12]).all(|(group, length)| {
            group.len() == length && group.bytes().all(|b| b.is_ascii_hexdigit())
        })
}

/// A record's served value of `field`: an attribute, or a to-one relationship's id.
pub(crate) fn field_value<'a>(record: &'a Value, field: &str) -> Option<&'a Value> {
    if let Some(value) = record.get("attributes").and_then(|a| a.get(field)) {
        return Some(value);
    }
    match record.get("relationships").and_then(|r| r.get(field)) {
        Some(relationship) => match relationship.get("data") {
            Some(Value::Object(link)) => link.get("id"),
            Some(other) => Some(other),
            None => None,
        },
        None => None,
    }
}

/// A value as `String(value)` writes it.
pub(crate) fn as_text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => js_number(number),
        Some(Value::Bool(flag)) => flag.to_string(),
        Some(other) => other.to_string(),
    }
}

/// The display field's value, else the collection's label when no human-readable value exists.
pub(crate) fn display_value(record: &Value, schema: Option<&Value>) -> String {
    let value = schema
        .and_then(|schema| str_of(schema, "displayField"))
        .and_then(|field| field_value(record, field));
    match value {
        Some(value) if !value.is_null() && value != "" && !is_record_id(value) => {
            as_text(Some(value))
        }
        _ => schema.map_or_else(|| "Record".to_owned(), collection_label),
    }
}

/// A chip's or card's title (spec p2/28 R21): the id when the collection has no display field.
pub(crate) fn chip_title(record: &Value, schema: Option<&Value>) -> String {
    match schema {
        Some(schema) if schema.get("displayField").is_none_or(Value::is_null) => {
            str_of(record, "id").unwrap_or_default().to_owned()
        }
        _ => display_value(record, schema),
    }
}

/// What the caller may do with a collection's records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ObjectPermission {
    pub(crate) create: bool,
    pub(crate) read: bool,
    pub(crate) edit: bool,
    pub(crate) delete: bool,
}

fn permissions<'a>(env: &'a Env<'_>) -> Option<&'a Value> {
    env.manifest
        .get("principal")
        .and_then(|principal| principal.get("permissions"))
}

/// A collection missing from `objectPermissions` is all-allowed (spec p1/06 R27).
pub(crate) fn object_permission(env: &Env<'_>, collection: &str) -> ObjectPermission {
    let entry = permissions(env)
        .and_then(|permissions| permissions.get("objectPermissions"))
        .and_then(|objects| objects.get(collection));
    let allowed = |name: &str| {
        entry
            .and_then(|entry| entry.get(name))
            .and_then(Value::as_bool)
            .unwrap_or(true)
    };
    crate::read_only::object_permission(
        env,
        ObjectPermission {
            create: allowed("canCreate"),
            read: allowed("canRead"),
            edit: allowed("canEdit"),
            delete: allowed("canDelete"),
        },
    )
}

/// A field missing from `fieldPermissions` is `VISIBLE` (spec p1/06 R27).
pub(crate) fn field_visibility<'a>(env: &'a Env<'_>, collection: &str, field: &str) -> &'a str {
    permissions(env)
        .and_then(|permissions| permissions.get("fieldPermissions"))
        .and_then(|fields| fields.get(collection))
        .and_then(|fields| fields.get(field))
        .and_then(Value::as_str)
        .unwrap_or("VISIBLE")
}

/// Every field the caller may see, in definition order, audit fields last.
pub(crate) fn visible_fields<'a>(schema: &'a Value, env: &Env<'_>) -> Vec<&'a Value> {
    let collection = str_of(schema, "name").unwrap_or_default();
    let shown: Vec<&Value> = fields_of(schema)
        .iter()
        .filter(|field| field_visibility(env, collection, name_of(field)) != "HIDDEN")
        .collect();
    let (audit, rest): (Vec<&Value>, Vec<&Value>) =
        shown.into_iter().partition(|field| is_audit_field(field));
    rest.into_iter().chain(audit).collect()
}

/// The visible fields that have a value to show: a write-only field is never served.
pub(crate) fn readable_fields<'a>(schema: &'a Value, env: &Env<'_>) -> Vec<&'a Value> {
    visible_fields(schema, env)
        .into_iter()
        .filter(|field| !flag(field, "writeOnly"))
        .collect()
}

/// The readable field `name`, as `readable_fields` would list it, without listing them all (a
/// record page asks once per field it draws).
pub(crate) fn readable_field<'a>(
    schema: &'a Value,
    env: &Env<'_>,
    name: &str,
) -> Option<&'a Value> {
    let collection = str_of(schema, "name").unwrap_or_default();
    field_named(schema, name).filter(|field| {
        field_visibility(env, collection, name) != "HIDDEN" && !flag(field, "writeOnly")
    })
}

/// Whether the caller may change the field: not system-maintained or computed, not read-only
/// (the field, the collection or for the caller), and on an existing record not immutable.
pub(crate) fn is_editable(field: &Value, schema: &Value, env: &Env<'_>, update: bool) -> bool {
    let collection = str_of(schema, "name").unwrap_or_default();
    !env.read_only
        && !flag(field, "systemMaintained")
        && !flag(field, "computed")
        && !flag(field, "readOnly")
        && !flag(schema, "readOnly")
        && !(update && flag(field, "immutable"))
        && field_visibility(env, collection, name_of(field)) == "VISIBLE"
}

/// Query support comes from the field's descriptor: no `operators` means any.
pub(crate) fn is_queryable(field: Option<&Value>, operator: Option<&str>) -> bool {
    let Some(field) = field else {
        return true;
    };
    if flag(field, "computed") {
        return false;
    }
    match field.get("operators").and_then(Value::as_array) {
        None => true,
        Some(operators) => match operator {
            None => !operators.is_empty(),
            Some(name) => operators
                .iter()
                .any(|each| str_of(each, "name") == Some(name)),
        },
    }
}

pub(crate) fn is_sortable(field: Option<&Value>) -> bool {
    field.is_some_and(|field| {
        is_queryable(Some(field), None)
            && !field
                .get("operators")
                .and_then(Value::as_array)
                .is_some_and(|operators| {
                    operators
                        .iter()
                        .any(|each| str_of(each, "operand") == Some("string-array"))
                })
    })
}

/// The operand kind of `operator` on `field` (`string-array`, …), when the descriptor says.
pub(crate) fn operand_of<'a>(field: Option<&'a Value>, operator: &str) -> Option<&'a str> {
    field?
        .get("operators")?
        .as_array()?
        .iter()
        .find(|each| str_of(each, "name") == Some(operator))
        .and_then(|each| str_of(each, "operand"))
}

/// A list's columns: `columns`, else the display field and up to seven others, no audit fields.
pub(crate) fn list_columns<'a>(
    schema: &'a Value,
    env: &Env<'_>,
    columns: Option<&[String]>,
) -> Vec<&'a Value> {
    let visible = readable_fields(schema, env);
    if let Some(columns) = columns {
        return columns
            .iter()
            .flat_map(|name| {
                visible
                    .iter()
                    .filter(move |field| name_of(field) == name)
                    .copied()
            })
            .collect();
    }
    let display = str_of(schema, "displayField")
        .and_then(|name| visible.iter().find(|field| name_of(field) == name).copied());
    display
        .into_iter()
        .chain(
            visible
                .iter()
                .copied()
                .filter(|field| Some(*field) != display && !is_audit_field(field)),
        )
        .take(8)
        .collect()
}

/// One `field-types` entry: the control's and display's keys, its companions, its storage.
#[derive(Debug, Clone, Default)]
pub(crate) struct FieldType {
    pub(crate) renderer: Option<String>,
    pub(crate) formatter: Option<String>,
    pub(crate) companions: Vec<String>,
    pub(crate) storage: Option<String>,
}

/// The `field-types` catalog by key; empty when it could not be read (every field is text).
pub(crate) type FieldTypes = BTreeMap<String, FieldType>;

/// The catalog from its rows (`/api/field-types`, every page).
pub(crate) fn field_types_of(rows: &[Value]) -> FieldTypes {
    rows.iter()
        .filter_map(|row| {
            let attributes = row.get("attributes")?;
            let key = str_of(attributes, "key")?;
            let companions = attributes["companions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|each| str_of(each, "suffix").map(str::to_owned))
                .collect();
            Some((
                key.to_owned(),
                FieldType {
                    renderer: str_of(attributes, "renderer").map(str::to_owned),
                    formatter: str_of(attributes, "formatter").map(str::to_owned),
                    companions,
                    storage: str_of(attributes, "storageType").map(str::to_owned),
                },
            ))
        })
        .collect()
}

fn computed_renderer(field: &Value) -> &'static str {
    match str_of(field, "returnType") {
        Some("BOOLEAN") => "checkbox",
        Some("NUMBER") => "number",
        _ => "text",
    }
}

fn known(key: Option<&str>) -> &'static str {
    key.and_then(|key| RENDERERS.iter().find(|each| **each == key))
        .copied()
        .unwrap_or("text")
}

/// The control's key: the entry's `renderer`; an unknown key or type is `text`.
pub(crate) fn renderer_of(field: &Value, types: &FieldTypes) -> &'static str {
    if flag(field, "computed") {
        return computed_renderer(field);
    }
    let entry = str_of(field, "type").and_then(|key| types.get(key));
    known(entry.and_then(|entry| entry.renderer.as_deref()))
}

/// The display's key: the entry's `formatter`, else its `renderer` (spec p2/05 D12).
pub(crate) fn formatter_of(field: &Value, types: &FieldTypes) -> &'static str {
    if flag(field, "computed") {
        return computed_renderer(field);
    }
    let entry = str_of(field, "type").and_then(|key| types.get(key));
    known(entry.and_then(|entry| entry.formatter.as_deref().or(entry.renderer.as_deref())))
}

pub(crate) fn companions_of<'a>(field: &Value, types: &'a FieldTypes) -> &'a [String] {
    str_of(field, "type")
        .and_then(|key| types.get(key))
        .map_or(&[], |entry| entry.companions.as_slice())
}

pub(crate) fn storage_of<'a>(field: &Value, types: &'a FieldTypes) -> Option<&'a str> {
    str_of(field, "type")
        .and_then(|key| types.get(key))
        .and_then(|entry| entry.storage.as_deref())
}

/// The attribute a companion is served as (spec p2/05 → Companion contract).
pub(crate) fn companion_attribute(field: &Value, suffix: &str) -> String {
    format!("{}_{suffix}", name_of(field))
}

/// A record's companion values for a field: suffix → its served `<field>_<suffix>`.
pub(crate) fn companion_values(
    field: &Value,
    suffixes: &[String],
    record: &Value,
) -> Map<String, Value> {
    suffixes
        .iter()
        .map(|suffix| {
            let value = record
                .get("attributes")
                .and_then(|attributes| attributes.get(companion_attribute(field, suffix)))
                .cloned()
                .unwrap_or(Value::Null);
            (suffix.clone(), value)
        })
        .collect()
}

fn geo_point(value: &Value) -> Option<(f64, f64)> {
    Some((
        value.get("latitude")?.as_f64()?,
        value.get("longitude")?.as_f64()?,
    ))
}

fn number_text(value: f64) -> String {
    if value.is_finite() {
        crate::json::js_float(value)
    } else {
        String::new()
    }
}

/// A field's JSON value as its control's value: text for most renderers, a boolean for
/// `checkbox`, an id or null for `reference`, a list for `multi_picklist`, parts (an object of
/// texts) for `currency` (`$amount` and each companion) and `geolocation`. A `datetime` is the
/// local `YYYY-MM-DDTHH:mm` in `zone`.
pub(crate) fn to_control_value(
    renderer: &str,
    value: &Value,
    companions: &Map<String, Value>,
    zone: &str,
) -> Value {
    match renderer {
        "multi_picklist" => Value::Array(
            value
                .as_array()
                .into_iter()
                .flatten()
                .filter(|each| each.is_string())
                .cloned()
                .collect(),
        ),
        "currency" => {
            let mut parts = Map::new();
            parts.insert(AMOUNT.to_owned(), Value::from(as_text(Some(value))));
            for (suffix, companion) in companions {
                parts.insert(suffix.clone(), Value::from(as_text(Some(companion))));
            }
            Value::Object(parts)
        }
        "geolocation" => {
            let point = geo_point(value);
            object([
                (
                    "latitude",
                    Value::from(point.map_or_else(String::new, |p| number_text(p.0))),
                ),
                (
                    "longitude",
                    Value::from(point.map_or_else(String::new, |p| number_text(p.1))),
                ),
            ])
        }
        "checkbox" => Value::Bool(value == &Value::Bool(true)),
        "reference" => match value.as_str() {
            Some(id) if !id.is_empty() => Value::from(id),
            _ => Value::Null,
        },
        "datetime" => Value::from(crate::daterange::input_text(value.as_str(), false, zone)),
        "json" => match value {
            Value::Null => Value::from(""),
            other => Value::from(pretty_json(other)),
        },
        "rich_text" => {
            // The control holds the document's JSON text (ops/ui-portability R32); empty is ''.
            match document_of(value) {
                Some(document) => Value::from(document.to_string()),
                None => Value::from(""),
            }
        }
        _ => Value::from(as_text(Some(value))),
    }
}

/// `JSON.stringify(value, null, 2)`.
fn pretty_json(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

/// A value as a rich-text document in canonical form (`documentOf`): a document, a document's
/// JSON text, or HTML (imported); `None` for one with no text (`isEmptyDocument`) or anything else.
pub(crate) fn document_of(value: &Value) -> Option<Value> {
    let document = kn_rich_text::served(value);
    (document.is_object() && !kn_rich_text::value_text(&document).trim().is_empty())
        .then_some(document)
}

/// A control's value converted: the field's JSON value and companion attributes, or the message
/// of the first client check it fails.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Converted {
    Ok {
        value: Value,
        companions: Map<String, Value>,
    },
    Failed(String),
}

fn ok(value: Value) -> Converted {
    Converted::Ok {
        value,
        companions: Map::new(),
    }
}

/// A DECIMAL's wire value: a number when it has at most 15 significant digits and survives the
/// round trip through a double exactly, else the text (`decimalWireValue`).
pub(crate) fn decimal_wire_value(text: &str, number: f64) -> Value {
    fn identity(text: &str) -> Option<(String, i64, bool)> {
        let (negative, rest) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text.strip_prefix('+').unwrap_or(text)),
        };
        let (mantissa, exponent) = match rest.find(['e', 'E']) {
            Some(at) => (&rest[..at], rest[at + 1..].parse::<i64>().ok()?),
            None => (rest, 0),
        };
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if !fraction.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let mut digits = format!("{whole}{fraction}")
            .trim_start_matches('0')
            .to_owned();
        let mut exponent = exponent.checked_sub(i64::try_from(fraction.len()).ok()?)?;
        if digits.is_empty() {
            return Some(("0".to_owned(), 0, false));
        }
        while digits.ends_with('0') {
            digits.pop();
            exponent += 1;
        }
        Some((digits, exponent, negative))
    }
    let exact = identity(text);
    let round_trip = identity(&number_text(number));
    match exact {
        Some(exact) if exact.0.len() <= 15 && Some(&exact) == round_trip.as_ref() => {
            json_number(number)
        }
        _ => Value::from(text),
    }
}

/// `Number(text)` for a trimmed decimal or integer text; `None` where JS gives `NaN` or ±∞.
fn js_number_of(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() {
        return Some(0.0);
    }
    let number: f64 = text.parse().ok()?;
    number.is_finite().then_some(number)
}

/// The server's pattern syntax is fancy-regex; a pattern `regex` cannot compile (a lookaround, a
/// backreference) is left to the server.
pub(crate) fn matches_pattern(pattern: &str, text: &str) -> bool {
    match regex::Regex::new(&format!("^(?:{pattern})$")) {
        Ok(compiled) => compiled.is_match(text),
        Err(_) => true,
    }
}

fn number_of(field: &Value, name: &str) -> Option<f64> {
    field.get(name).and_then(Value::as_f64)
}

/// A control's value as the field's JSON value, with the client checks of the field definition
/// (required, length, pattern, range). The server stays the judge.
pub(crate) fn from_control_value(
    env: &Env<'_>,
    field: &Value,
    renderer: &str,
    control: &Value,
    storage: Option<&str>,
) -> Converted {
    let label = field_label(field);
    let fail = |key: &str, vars: &[(&str, Value)]| {
        let mut values = Map::new();
        values.insert("field".to_owned(), Value::from(label.clone()));
        for (name, value) in vars {
            values.insert((*name).to_owned(), value.clone());
        }
        Converted::Failed(env.message(key, &values).unwrap_or_else(|| key.to_owned()))
    };
    let required = flag(field, "required");
    if renderer == "multi_picklist" {
        let values = control.as_array().cloned().unwrap_or_default();
        return if required && values.is_empty() {
            fail("blocks.check.required", &[])
        } else {
            ok(Value::Array(values))
        };
    }
    if renderer == "checkbox" {
        return ok(Value::Bool(control == &Value::Bool(true)));
    }
    let bound = |name: &str| number_of(field, name);
    let range = |number: f64| -> Option<Converted> {
        if let Some(minimum) = bound("minimum").filter(|minimum| number < *minimum) {
            return Some(fail(
                "blocks.check.minimum",
                &[("value", json_number(minimum))],
            ));
        }
        if let Some(maximum) = bound("maximum").filter(|maximum| number > *maximum) {
            return Some(fail(
                "blocks.check.maximum",
                &[("value", json_number(maximum))],
            ));
        }
        None
    };
    let decimal = |text: &str, number: f64| {
        if storage == Some("decimal") {
            decimal_wire_value(text, number)
        } else {
            json_number(number)
        }
    };
    if let Value::Object(parts) = control {
        let part = |name: &str| {
            parts
                .get(name)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
        };
        if renderer == "currency" {
            let mut companions = Map::new();
            for (name, raw) in parts {
                if name == AMOUNT {
                    continue;
                }
                let code = raw.as_str().unwrap_or_default().trim();
                if !code.is_empty()
                    && !(code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase()))
                {
                    return fail("blocks.check.currencyCode", &[]);
                }
                companions.insert(
                    companion_attribute(field, name),
                    if code.is_empty() {
                        Value::Null
                    } else {
                        Value::from(code)
                    },
                );
            }
            let amount = part(AMOUNT);
            if amount.is_empty() {
                return if required {
                    fail("blocks.check.required", &[])
                } else {
                    Converted::Ok {
                        value: Value::Null,
                        companions,
                    }
                };
            }
            let Some(number) = js_number_of(amount) else {
                return fail("blocks.check.number", &[]);
            };
            return range(number).unwrap_or(Converted::Ok {
                value: decimal(amount, number),
                companions,
            });
        }
        let (latitude, longitude) = (part("latitude"), part("longitude"));
        if latitude.is_empty() && longitude.is_empty() {
            return if required {
                fail("blocks.check.required", &[])
            } else {
                ok(Value::Null)
            };
        }
        let (Some(lat), Some(lng)) = (
            Some(latitude)
                .filter(|t| !t.is_empty())
                .and_then(js_number_of),
            Some(longitude)
                .filter(|t| !t.is_empty())
                .and_then(js_number_of),
        ) else {
            return fail("blocks.check.geolocation", &[]);
        };
        if !(-90.0..=90.0).contains(&lat) {
            return fail("blocks.check.latitude", &[]);
        }
        if !(-180.0..=180.0).contains(&lng) {
            return fail("blocks.check.longitude", &[]);
        }
        return ok(object([
            ("latitude", json_number(lat)),
            ("longitude", json_number(lng)),
        ]));
    }
    if renderer == "rich_text" {
        // A rich-text-v1 document, never HTML (ops/ui-portability R32); an empty one is no value.
        let text = match control {
            Value::Object(_) => control.clone(),
            other => other.as_str().map_or(Value::Null, Value::from),
        };
        let parsed = match &text {
            Value::String(json) => serde_json::from_str::<Value>(json)
                .ok()
                .filter(Value::is_object),
            Value::Object(_) => Some(text.clone()),
            _ => None,
        };
        if parsed.is_some_and(|document| kn_rich_text::check(&document).is_err()) {
            // A document the check refuses (R44: an `href` that is not allowed) is not saved.
            return fail("blocks.check.pattern", &[]);
        }
        return match document_of(&text) {
            Some(document) => ok(document),
            None if required => fail("blocks.check.required", &[]),
            None => ok(Value::Null),
        };
    }
    let blank = match control {
        Value::Null | Value::Bool(false) => true,
        Value::String(text) => text.trim().is_empty(),
        _ => false,
    };
    if blank {
        return if required {
            fail("blocks.check.required", &[])
        } else {
            ok(Value::Null)
        };
    }
    let text = as_text(Some(control));
    match renderer {
        "integer" | "number" | "percent" | "currency" => {
            let Some(number) = js_number_of(&text) else {
                return fail("blocks.check.number", &[]);
            };
            if renderer == "integer" && number.fract() != 0.0 {
                return fail("blocks.check.integer", &[]);
            }
            range(number).unwrap_or_else(|| ok(decimal(text.trim(), number)))
        }
        "datetime" => match crate::daterange::bound_of(text.trim(), false, env.time_zone) {
            Some(instant) => ok(Value::from(instant)),
            None => fail("blocks.check.datetime", &[]),
        },
        "json" => match serde_json::from_str::<Value>(&text) {
            Ok(value) => ok(value),
            Err(_) => fail("blocks.check.json", &[]),
        },
        "reference" | "date" => ok(Value::from(text)),
        _ => {
            let length = text.chars().count() as f64;
            if let Some(minimum) = bound("minLength").filter(|minimum| length < *minimum) {
                return fail("blocks.check.minLength", &[("count", json_number(minimum))]);
            }
            if let Some(maximum) = bound("maxLength").filter(|maximum| length > *maximum) {
                return fail("blocks.check.maxLength", &[("count", json_number(maximum))]);
            }
            if let Some(pattern) = str_of(field, "pattern")
                && !matches_pattern(pattern, &text)
            {
                return fail("blocks.check.pattern", &[]);
            }
            ok(Value::from(text))
        }
    }
}

/// A finite number as JSON as JS writes it.
pub(crate) fn json_number(value: f64) -> Value {
    crate::json::js_value(value)
}

/// The field to focus after a failed save (ops/ui-portability R19): the first in form order with
/// an error.
pub(crate) fn first_invalid_field(
    order: &[String],
    invalid: impl Fn(&str) -> bool,
) -> Option<&str> {
    order.iter().map(String::as_str).find(|name| invalid(name))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn decimals_stay_text_past_a_double() {
        assert_eq!(decimal_wire_value("12.50", 12.5), json!(12.5));
        assert_eq!(
            decimal_wire_value("1234567890123456.12", 1_234_567_890_123_456.1),
            json!("1234567890123456.12")
        );
        assert_eq!(decimal_wire_value("0.1", 0.1), json!(0.1));
        assert_eq!(decimal_wire_value("1e2", 100.0), json!(100));
    }

    #[test]
    fn a_record_id_is_a_uuid() {
        assert!(is_record_id(&json!("0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b")));
        assert!(!is_record_id(&json!("Acme")));
        assert!(!is_record_id(&json!(7)));
    }

    #[test]
    fn a_pattern_the_core_cannot_compile_is_the_servers() {
        assert!(matches_pattern("[A-Z]{2}\\d+", "AB12"));
        assert!(!matches_pattern("[A-Z]{2}\\d+", "ab12"));
        assert!(matches_pattern("(?=x)y", "anything"));
        assert!(matches_pattern("\\p{L}+", "héllo"));
    }
}
