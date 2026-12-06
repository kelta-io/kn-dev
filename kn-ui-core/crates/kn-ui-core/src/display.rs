//! How a record's field shows (kn-dev spec p2/46 R25, R33; the port of `FieldValue.tsx`): the
//! display text of a value by its type's `formatter ?? renderer` key, through the host's
//! `format(spec)`, with what a renderer needs beside it (a link, a reference's route, a rich-text
//! document on a record's detail). And a record's route (`recordRouteFor`), from the manifest's
//! routes. What each type shows is decided here, not in a renderer (kn-dev spec ops/ui-ledger
//! R18, R19): a picklist's tone badges, a boolean's check, a date's age, a JSON object's rows, an
//! email's or URL's copy button. A renderer only styles them.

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
    /// The target collection's icon, when its definition is loaded (kn-dev spec p8/14 R10).
    pub(crate) icon: Option<String>,
    /// The target's read was refused in a read-only session (kn-dev spec p8/17 R17): the id
    /// shows, unlinked.
    pub(crate) refused: bool,
}

/// A collection definition's `icon` (kn-dev spec p8/14 R10), when it names one.
pub(crate) fn collection_icon(schema: Option<&Value>) -> Option<String> {
    schema
        .and_then(|schema| str_of(schema, "icon"))
        .filter(|icon| !icon.is_empty())
        .map(str::to_owned)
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
        icon: None,
        refused: false,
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

/// The tones a picklist value may carry (kn-dev spec ops/ui-ledger R5, C5); anything else is
/// `neutral`.
const TONES: [&str; 5] = ["success", "info", "warning", "danger", "neutral"];

/// At most this many top-level keys of a JSON object show as rows (R18); the rest are counted.
pub(crate) const JSON_ROWS: usize = 8;

/// A picklist value as a badge: its label, its tone (else `neutral`), its free `color`, which a
/// renderer draws as the dot only (C5), and its `icon` (kn-dev spec p8/14 R11), which a renderer
/// draws before the label in place of the dot.
fn badge(options: Option<&Vec<Value>>, value: &Value) -> Value {
    let option =
        options.and_then(|options| options.iter().find(|option| option["value"] == *value));
    let text = option
        .and_then(|option| str_of(option, "label"))
        .map_or_else(|| as_text(Some(value)), str::to_owned);
    let tone = option
        .and_then(|option| str_of(option, "tone"))
        .filter(|tone| TONES.contains(tone))
        .unwrap_or("neutral");
    let mut badge = object([("text", Value::from(text)), ("tone", Value::from(tone))]);
    if let Some(color) = option
        .and_then(|option| str_of(option, "color"))
        .filter(|color| {
            color.len() == 7
                && color.starts_with('#')
                && color[1..].bytes().all(|b| b.is_ascii_hexdigit())
        })
    {
        badge["color"] = Value::from(color);
    }
    if let Some(icon) = option
        .and_then(|option| str_of(option, "icon"))
        .filter(|icon| !icon.is_empty())
    {
        badge["icon"] = Value::from(icon);
    }
    badge
}

/// A JSON object's top-level keys as rows (R18): each key with its value as one line (a scalar's
/// text, anything else compact JSON), at most `JSON_ROWS`, and how many are left. `None` for
/// anything but a non-empty object.
pub(crate) fn json_rows(value: &Value) -> Option<(Vec<Value>, usize)> {
    let members = value.as_object().filter(|members| !members.is_empty())?;
    let rows = members
        .iter()
        .take(JSON_ROWS)
        .map(|(key, member)| {
            let text = match member {
                Value::Object(_) | Value::Array(_) => member.to_string(),
                other => as_text(Some(other)),
            };
            object([
                ("key", Value::from(key.clone())),
                ("text", Value::from(text)),
            ])
        })
        .collect();
    Some((rows, members.len().saturating_sub(JSON_ROWS)))
}

/// A day's age from today in the view's zone (R18): `today`, `n days ago` up to 44 days, then
/// months up to a year, then years; the future the same way with `in …`. `None` when either day
/// cannot be read or the catalog has no message for it (`@kn/blocks`' `blocks.value.age*` and
/// `blocks.value.in*`).
pub(crate) fn age(env: &Env<'_>, day: jiff::civil::Date) -> Option<String> {
    let zone = crate::daterange::time_zone(env.time_zone).unwrap_or(jiff::tz::TimeZone::UTC);
    let today = env
        .now
        .parse::<jiff::Timestamp>()
        .ok()?
        .to_zoned(zone)
        .date();
    // A civil date's span is in days by default.
    let days = today.since(day).ok()?.get_days();
    let (past, count) = (days >= 0, u64::from(days.unsigned_abs()));
    if count == 0 {
        return env.message("blocks.value.ageToday", &Map::new());
    }
    let (unit, count) = if count < 45 {
        ("Days", count)
    } else if count < 365 {
        ("Months", (count / 30).max(1))
    } else {
        ("Years", count / 365)
    };
    let key = format!("blocks.value.{}{unit}", if past { "age" } else { "in" });
    env.message(
        &key,
        &Map::from_iter([("count".to_owned(), Value::from(count))]),
    )
}

/// A formatted number (R9): tabular figures, aligned right in a table cell.
fn numeric(mut shown: Value) -> Value {
    shown["numeric"] = Value::Bool(true);
    shown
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

/// What a field's value shows as: `{text}`, plus `href` (phone, email, url) and `copy` (email,
/// url), `link` (a reference's `{route, params}`), `unavailable` (a reference that could not be
/// read), `richText` (on a record's detail, the document), `error` (a computed field's formula
/// error), `icon` (a reference's target collection's), `numeric` (numbers), `badges` (picklists), `check` (booleans), `age` (dates), `rows` and `more` (a JSON
/// object), and `multiline` / `code` (textarea, json) for the renderer's layout
/// (`render-models/kn.record-list.v1` `$defs/display`).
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
            let badges: Vec<Value> = values.iter().map(|each| badge(options, each)).collect();
            let labels: Vec<&str> = badges
                .iter()
                .filter_map(|badge| str_of(badge, "text"))
                .collect();
            let mut shown = text(labels.join(", "));
            shown["badges"] = Value::Array(badges);
            shown
        }
        "checkbox" => {
            // R18: true is a check and "Yes"; false a dash, with "No" as its text for assistive
            // technology.
            let yes = value == Value::Bool(true);
            let mut shown = text(message(
                env,
                if yes {
                    "blocks.value.yes"
                } else {
                    "blocks.value.no"
                },
                &[],
            ));
            shown["check"] = Value::Bool(yes);
            shown
        }
        "integer" | "number" => {
            if crate::exact::Decimal::from_json(&value).is_some() {
                numeric(text(number(serde_json::json!({"kind": "number"}))))
            } else {
                text(as_text(Some(&value)))
            }
        }
        "date" => {
            let shown = as_text(Some(&value));
            match shown
                .parse::<jiff::civil::Date>()
                .ok()
                .filter(|_| shown.len() == 10)
            {
                Some(day) => {
                    let mut out = text(env.locale.format(&object([
                        ("kind", Value::from("date")),
                        ("value", Value::from(shown)),
                    ])));
                    if let Some(age) = age(env, day) {
                        out["age"] = Value::from(age);
                    }
                    out
                }
                None => text(shown),
            }
        }
        "datetime" => match crate::format::instant_of(&value) {
            Some(instant) => {
                let mut out = text(number(serde_json::json!({"kind": "datetime"})));
                let zone =
                    crate::daterange::time_zone(env.time_zone).unwrap_or(jiff::tz::TimeZone::UTC);
                if let Some(age) = age(env, instant.to_zoned(zone).date()) {
                    out["age"] = Value::from(age);
                }
                out
            }
            None => text(as_text(Some(&value))),
        },
        "json" => {
            // R18: the raw value stays `text` (the "View raw" toggle); a non-empty object also
            // shows its top-level keys as rows.
            let mut shown = object([
                (
                    "text",
                    Value::from(serde_json::to_string_pretty(&value).unwrap_or_default()),
                ),
                ("code", Value::Bool(true)),
            ]);
            if let Some((rows, more)) = json_rows(&value) {
                shown["rows"] = Value::Array(rows);
                if more > 0 {
                    shown["more"] = Value::from(more);
                }
            }
            shown
        }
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
                    numeric(text(number(
                        serde_json::json!({"kind": "currency", "currency": code, "digits": 2}),
                    )))
                }
                Some(code) => numeric(text(format!("{} {code}", number(two)))),
                None => numeric(text(number(two))),
            }
        }
        "percent" => {
            if crate::exact::Decimal::from_json(&value).is_none() {
                return text(as_text(Some(&value)));
            }
            numeric(text(format!("{}%", number(two))))
        }
        kind @ ("phone" | "email" | "url") => {
            let shown = as_text(Some(&value));
            let href = match kind {
                "phone" => Some(format!("tel:{shown}")),
                "email" => Some(format!("mailto:{shown}")),
                _ => link_target(&shown),
            };
            match href.filter(|_| linked) {
                // R18: an email or URL link has a copy button beside it.
                Some(href) if kind != "phone" => object([
                    ("text", Value::from(shown)),
                    ("href", Value::from(href)),
                    ("copy", Value::Bool(true)),
                ]),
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
            if reference.refused {
                return text(reference.id);
            }
            let label = if is_record_id(&Value::from(reference.label.clone())) {
                message(env, "blocks.reference.open", &[])
            } else {
                reference.label.clone()
            };
            let route = (linked && !reference.label_only)
                .then(|| record_route(env, area, &reference.collection, &reference.id))
                .flatten();
            let mut shown = match route {
                Some(route) => object([("text", Value::from(label)), ("link", route)]),
                None => text(label),
            };
            // Kn-dev spec p8/14 R10: the target collection's icon beside the link or chip.
            if let Some(icon) = reference.icon {
                shown["icon"] = Value::from(icon);
            }
            shown
        }
        _ => text(match &value {
            Value::Object(_) | Value::Array(_) => value.to_string(),
            other => as_text(Some(other)),
        }),
    }
}

#[cfg(test)]
mod tests;
