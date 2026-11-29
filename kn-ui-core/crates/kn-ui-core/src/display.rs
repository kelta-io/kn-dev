//! How a record's field shows (kn-dev spec p2/46 R25, R33; the port of `FieldValue.tsx`): the
//! display text of a value by its type's `formatter ?? renderer` key, through the host's
//! `format(spec)`, with what a renderer needs beside it (a link, a reference's route, a rich-text
//! document on a record's detail). And a record's route (`recordRouteFor`), from the manifest's
//! routes.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::controller::Env;
use crate::fields::{
    FieldTypes, as_text, companion_attribute, companions_of, field_label, field_value,
    formatter_of, is_record_id, name_of,
};
use crate::format::format_value;
use crate::json::{object, str_of};

/// A reference's target with its display value (`ReferenceTarget`): read from the target, or the
/// relationship's projected label (`label_only`: never linked).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Reference {
    pub(crate) label: String,
    pub(crate) collection: String,
    pub(crate) id: String,
    pub(crate) label_only: bool,
}

/// Target collection → id → its reference.
pub(crate) type References = BTreeMap<String, BTreeMap<String, Reference>>;

pub(crate) fn message(env: &Env<'_>, key: &str, values: &[(&str, Value)]) -> String {
    let values: Map<String, Value> = values
        .iter()
        .map(|(name, value)| ((*name).to_owned(), value.clone()))
        .collect();
    env.message(key, &values).unwrap_or_else(|| match key {
        "blocks.value.empty" => "—".to_owned(),
        _ => key.to_owned(),
    })
}

/// A reference field's linkage on a record: its relationship's `{type, id}`, else the attribute's
/// id with the field's target.
pub(crate) fn linkage_of(field: &Value, record: &Value) -> Option<(String, String)> {
    let target = field.get("reference")?;
    if let Some(Value::Object(data)) = record
        .get("relationships")
        .and_then(|relationships| relationships.get(name_of(field)))
        .and_then(|relationship| relationship.get("data"))
    {
        return Some((
            str_of(&Value::Object(data.clone()), "type")?.to_owned(),
            data.get("id")?.as_str()?.to_owned(),
        ));
    }
    let id = field_value(record, name_of(field))?.as_str()?;
    Some((str_of(target, "target")?.to_owned(), id.to_owned()))
}

/// The label the server projected on a relationship (`meta.label`).
pub(crate) fn projected_label(field: &Value, record: &Value) -> Option<String> {
    record
        .get("relationships")?
        .get(name_of(field))?
        .get("meta")?
        .get("label")?
        .as_str()
        .filter(|label| !label.is_empty())
        .map(str::to_owned)
}

/// A record's reference of `field` (`referenceOf`): the read target's, else the projected label.
pub(crate) fn reference_of(
    references: &References,
    field: &Value,
    record: &Value,
) -> Option<Reference> {
    let (collection, id) = linkage_of(field, record)?;
    if let Some(found) = references.get(&collection).and_then(|ids| ids.get(&id)) {
        return Some(found.clone());
    }
    projected_label(field, record).map(|label| Reference {
        label,
        collection,
        id,
        label_only: true,
    })
}

/// The route of one record (`recordRouteFor`): a `view` route the caller may open whose literal
/// `collection` parameter is that collection and whose path takes `:id`, else a
/// `kn.record-detail` route whose `collection` is that collection by name, else one that binds
/// `collection` from its path; among each, the session's area first. Its params carry the id.
pub(crate) fn record_route(env: &Env<'_>, area: &str, collection: &str, id: &str) -> Option<Value> {
    let held = env
        .manifest
        .get("principal")
        .and_then(|principal| principal.get("permissions"))
        .and_then(|permissions| permissions.get("systemPermissions"));
    let may_open = |row: &Value| {
        let names = row["permissions"].as_array().map_or(&[][..], Vec::as_slice);
        names.is_empty()
            || names.iter().any(|name| {
                name.as_str()
                    .and_then(|name| held?.get(name))
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            })
    };
    let takes_id = |path: &str| path.split('/').any(|segment| segment == ":id");
    let (mut views, mut named, mut bound) = (Vec::new(), Vec::new(), Vec::new());
    for row in env.manifest["routes"].as_array().into_iter().flatten() {
        if !may_open(row) {
            continue;
        }
        let target = &row["target"];
        let params = &target["params"];
        match str_of(target, "kind") {
            Some("view") => {
                if params["collection"] == collection
                    && takes_id(str_of(row, "path").unwrap_or_default())
                {
                    views.push(row);
                }
            }
            Some("component") if str_of(target, "ref") == Some("kn.record-detail") => {
                if params["collection"] == collection {
                    named.push(row);
                } else if params["collection"]
                    .as_object()
                    .is_some_and(|value| value.get("$route") == Some(&Value::from("collection")))
                {
                    bound.push(row);
                }
            }
            _ => {}
        }
    }
    let first = |rows: &[&Value]| -> Option<String> {
        rows.iter()
            .find(|row| str_of(row, "area") == Some(area))
            .or_else(|| rows.first())
            .and_then(|row| str_of(row, "name"))
            .map(str::to_owned)
    };
    let (route, mut params) = if let Some(route) = first(&views) {
        (route, Map::new())
    } else {
        let route = first(&named).or_else(|| first(&bound))?;
        (
            route,
            Map::from_iter([("collection".to_owned(), Value::from(collection))]),
        )
    };
    params.insert("id".to_owned(), Value::from(id));
    Some(object([
        ("route", Value::from(route)),
        ("params", Value::Object(params)),
    ]))
}

/// A `url` value's link: only `http`, `https` and `ftp`.
fn link_target(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let scheme_ok = ["http://", "https://", "ftp://"]
        .iter()
        .any(|scheme| lower.starts_with(scheme) && text.len() > scheme.len());
    (scheme_ok && !text.chars().any(|c| c.is_whitespace() || c.is_control()))
        .then(|| text.to_owned())
}

/// What a field's value shows as: `{text}`, plus `href` (phone, email, url), `link` (a
/// reference's `{route, params}`), `unavailable` (a reference that could not be read),
/// `richText` (on a record's detail, the document), `error` (a computed field's formula error),
/// and `multiline` / `code` (textarea, json) for the renderer's layout.
#[allow(clippy::too_many_arguments)]
pub(crate) fn field_display(
    env: &Env<'_>,
    area: &str,
    field: &Value,
    record: &Value,
    types: &FieldTypes,
    references: &References,
    detail: bool,
    linked: bool,
) -> Value {
    let value = field_value(record, name_of(field))
        .cloned()
        .unwrap_or(Value::Null);
    let text = |text: String| object([("text", Value::from(text))]);
    if field.get("computed").and_then(Value::as_bool) == Some(true) {
        let diagnostic = record
            .get("meta")
            .and_then(|meta| meta.get("formulaErrors"))
            .and_then(|errors| errors.get(name_of(field)));
        if let (Value::Null, Some(diagnostic)) = (&value, diagnostic) {
            let error = message(
                env,
                "blocks.value.computedError",
                &[
                    ("field", Value::from(field_label(field))),
                    (
                        "code",
                        diagnostic.get("code").cloned().unwrap_or(Value::Null),
                    ),
                    (
                        "message",
                        diagnostic.get("message").cloned().unwrap_or(Value::Null),
                    ),
                ],
            );
            return object([
                (
                    "text",
                    Value::from(message(env, "blocks.formula.null", &[])),
                ),
                ("error", Value::from(error)),
            ]);
        }
        return text(match &value {
            Value::Null => message(env, "blocks.value.empty", &[]),
            Value::Bool(true) if str_of(field, "returnType") == Some("BOOLEAN") => {
                message(env, "blocks.value.yes", &[])
            }
            Value::Bool(false) if str_of(field, "returnType") == Some("BOOLEAN") => {
                message(env, "blocks.value.no", &[])
            }
            other => as_text(Some(other)),
        });
    }
    if value.is_null() || value == "" {
        return object([
            ("text", Value::from(message(env, "blocks.value.empty", &[]))),
            ("empty", Value::Bool(true)),
        ]);
    }
    let number = |spec: Value| format_value(&value, Some(&spec), env.time_zone, env.locale);
    // `TWO_DECIMALS`: exactly two fractional digits.
    let two = serde_json::json!({"kind": "number", "digits": 2, "style": "fixed"});
    match formatter_of(field, types) {
        "picklist" | "multi_picklist" => {
            let options = field["picklist"]["values"].as_array();
            let values = match &value {
                Value::Array(values) => values.clone(),
                other => vec![other.clone()],
            };
            let labels: Vec<String> = values
                .iter()
                .map(|each| {
                    options
                        .and_then(|options| options.iter().find(|option| option["value"] == *each))
                        .and_then(|option| str_of(option, "label"))
                        .map_or_else(|| as_text(Some(each)), str::to_owned)
                })
                .collect();
            text(labels.join(", "))
        }
        "checkbox" => text(message(
            env,
            if value == Value::Bool(true) {
                "blocks.value.yes"
            } else {
                "blocks.value.no"
            },
            &[],
        )),
        "integer" | "number" => {
            if crate::exact::Decimal::from_json(&value).is_some() {
                text(number(serde_json::json!({"kind": "number"})))
            } else {
                text(as_text(Some(&value)))
            }
        }
        "date" => {
            let shown = as_text(Some(&value));
            if shown.len() == 10 && shown.parse::<jiff::civil::Date>().is_ok() {
                text(env.locale.format(&object([
                    ("kind", Value::from("date")),
                    ("value", Value::from(shown)),
                ])))
            } else {
                text(shown)
            }
        }
        "datetime" => {
            if crate::format::instant_of(&value).is_some() {
                text(number(serde_json::json!({"kind": "datetime"})))
            } else {
                text(as_text(Some(&value)))
            }
        }
        "json" => object([
            (
                "text",
                Value::from(serde_json::to_string_pretty(&value).unwrap_or_default()),
            ),
            ("code", Value::Bool(true)),
        ]),
        "currency" => {
            if crate::exact::Decimal::from_json(&value).is_none() {
                return text(as_text(Some(&value)));
            }
            let code = companions_of(field, types)
                .first()
                .and_then(|suffix| {
                    record["attributes"]
                        .get(companion_attribute(field, suffix))
                        .and_then(Value::as_str)
                })
                .filter(|code| !code.is_empty());
            // A three-letter code is the locale's currency format; another code is the amount and
            // the code as written; none is the amount alone.
            match code {
                Some(code) if code.len() == 3 && code.bytes().all(|b| b.is_ascii_alphabetic()) => {
                    text(number(
                        serde_json::json!({"kind": "currency", "currency": code, "digits": 2}),
                    ))
                }
                Some(code) => text(format!("{} {code}", number(two))),
                None => text(number(two)),
            }
        }
        "percent" => {
            if crate::exact::Decimal::from_json(&value).is_none() {
                return text(as_text(Some(&value)));
            }
            text(format!("{}%", number(two)))
        }
        kind @ ("phone" | "email" | "url") => {
            let shown = as_text(Some(&value));
            let href = match kind {
                "phone" => Some(format!("tel:{shown}")),
                "email" => Some(format!("mailto:{shown}")),
                _ => link_target(&shown),
            };
            match href.filter(|_| linked) {
                Some(href) => object([("text", Value::from(shown)), ("href", Value::from(href))]),
                None => text(shown),
            }
        }
        "rich_text" => match crate::fields::document_of(&value) {
            Some(document) => {
                let line = kn_rich_text::value_text(&document)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                let mut shown = object([("text", Value::from(line))]);
                if detail {
                    shown["richText"] = document;
                }
                shown
            }
            None => object([
                ("text", Value::from(message(env, "blocks.value.empty", &[]))),
                ("empty", Value::Bool(true)),
            ]),
        },
        "geolocation" => {
            let point = value
                .get("latitude")
                .and_then(Value::as_f64)
                .zip(value.get("longitude").and_then(Value::as_f64));
            match point {
                Some(_) => text(message(
                    env,
                    "blocks.value.geolocation",
                    &[
                        ("lat", value["latitude"].clone()),
                        ("lng", value["longitude"].clone()),
                    ],
                )),
                None => text(value.to_string()),
            }
        }
        "textarea" => object([
            ("text", Value::from(as_text(Some(&value)))),
            ("multiline", Value::Bool(true)),
        ]),
        "reference" => {
            let reference = reference_of(references, field, record);
            let Some(reference) = reference else {
                if is_record_id(&value) {
                    return object([
                        ("text", Value::from(message(env, "blocks.value.empty", &[]))),
                        (
                            "unavailable",
                            Value::from(message(env, "blocks.reference.unavailable", &[])),
                        ),
                    ]);
                }
                return text(as_text(Some(&value)));
            };
            let label = if is_record_id(&Value::from(reference.label.clone())) {
                message(env, "blocks.reference.open", &[])
            } else {
                reference.label.clone()
            };
            let route = (linked && !reference.label_only)
                .then(|| record_route(env, area, &reference.collection, &reference.id))
                .flatten();
            match route {
                Some(route) => object([("text", Value::from(label)), ("link", route)]),
                None => text(label),
            }
        }
        _ => text(match &value {
            Value::Object(_) | Value::Array(_) => value.to_string(),
            other => as_text(Some(other)),
        }),
    }
}
