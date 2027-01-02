//! How a record's field shows (kn-dev spec p2/46 R25, R33; the port of `FieldValue.tsx`): the
//! display text of a value by its type's `formatter ?? renderer` key, through the host's
//! `format(spec)`, with what a renderer needs beside it (a link, a reference's route, a rich-text
//! document on a record's detail). And a record's route (`recordRouteFor`), from the manifest's
//! routes. What each type shows is decided here, not in a renderer (kn-dev spec ops/ui-ledger
//! R18, R19): a picklist's tone badges, a boolean's check, a date's age, a JSON object's rows, an
//! email's or URL's copy button. A renderer only styles them.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::controller::Env;
use crate::fields::{
    FieldTypes, as_text, companion_attribute, companions_of, field_label, field_value,
    formatter_of, fraction_digits, is_record_id, money_parts, name_of,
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

/// Whether the caller holds the system permission `name`, by the manifest.
pub(crate) fn holds_permission(env: &Env<'_>, name: &str) -> bool {
    env.manifest["principal"]["permissions"]["systemPermissions"][name] == Value::Bool(true)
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
///
/// Kn-dev spec p8/14 R17–R23: a field's `display` (already merged with the narrower places',
/// [`with_display`]) replaces the built-in format with its `format`, and adds `icon` (a rule's,
/// else a picklist value's own, else a flag from the value, else the fixed one), `tone` (the
/// first true rule's; a picklist's badges take it) and `numeric` from `align`. With no display
/// the output is the built-in one (R19). `schema` is the record's collection definition, which
/// types the rules' fields.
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
    schema: Option<&Value>,
) -> Value {
    let display = field
        .get("display")
        .and_then(Value::as_object)
        .filter(|display| !display.is_empty());
    let Some(display) = display else {
        return built_in(env, area, field, record, types, references, detail, linked);
    };
    let value = field_value(record, name_of(field))
        .cloned()
        .unwrap_or(Value::Null);
    let mut shown = match display.get("format").filter(|format| format.is_object()) {
        Some(format) if !value.is_null() && value != "" => {
            formatted(env, field, record, types, format, &value)
        }
        _ => built_in(env, area, field, record, types, references, detail, linked),
    };
    decorate(
        env, &mut shown, display, field, record, types, schema, &value,
    );
    shown
}

/// The kinds whose text is a number: tabular figures, aligned at the end.
const NUMBER_KINDS: [&str; 7] = [
    "number", "integer", "percent", "currency", "unit", "duration", "bytes",
];

/// `value` in the display's `format` (R17, R19): the format replaces the built-in one whole. A
/// currency's code is the record's companion code, else the format's, else the tenant's
/// `formats.currency.default` (R20). A date keeps its age unless `age: false`.
fn formatted(
    env: &Env<'_>,
    field: &Value,
    record: &Value,
    types: &FieldTypes,
    format: &Value,
    value: &Value,
) -> Value {
    let kind = str_of(format, "kind").unwrap_or_default();
    let mut format = format.clone();
    // Spec p10/03 R34: a money value shows its amount in its own currency; the format's
    // `currency` is the value's, never its own, and its `digits` never drop below the amount's
    // (a rounded money would display as exact). The compact notation rounds by design (`€1.2M`,
    // spec p8/14 R14), so it keeps the format's own digits.
    let money = (formatter_of(field, types) == "money")
        .then(|| money_parts(value))
        .flatten();
    if let Some((amount, code)) = money {
        if str_of(&format, "notation") != Some("compact") {
            let own = fraction_digits(amount);
            let digits = format.get("digits").and_then(Value::as_u64).unwrap_or(0) as usize;
            format["digits"] = Value::from(digits.max(own));
        }
        if kind == "currency" {
            format["currency"] = Value::from(code);
        } else if let Some(members) = format.as_object_mut() {
            members.remove("currency");
        }
    }
    let amount_value = money.map(|(amount, _)| Value::from(amount));
    let value = amount_value.as_ref().unwrap_or(value);
    if money.is_none()
        && kind == "currency"
        && let Some(code) = currency_code(env, field, record, types, str_of(&format, "currency"))
    {
        format["currency"] = Value::from(code);
    }
    let mut shown = object([(
        "text",
        Value::from(format_value(
            value,
            Some(&format),
            env.time_zone,
            env.locale,
        )),
    )]);
    if NUMBER_KINDS.contains(&kind) && kn_value_format::Decimal::from_json(value).is_some() {
        shown = numeric(shown);
    }
    if matches!(kind, "date" | "datetime") && format.get("age") != Some(&Value::Bool(false)) {
        let day = match value {
            Value::String(text) if text.len() == 10 => text.parse::<jiff::civil::Date>().ok(),
            other => crate::format::instant_of(other).map(|instant| {
                let zone =
                    crate::daterange::time_zone(env.time_zone).unwrap_or(jiff::tz::TimeZone::UTC);
                instant.to_zoned(zone).date()
            }),
        };
        if let Some(age) = day.and_then(|day| age(env, day)) {
            shown["age"] = Value::from(age);
        }
    }
    shown
}

/// A three-letter code.
fn is_code(code: &str) -> bool {
    code.len() == 3 && code.bytes().all(|b| b.is_ascii_alphabetic())
}

/// The setting that names a tenant's default currency (R30).
pub(crate) const CURRENCY_DEFAULT: &str = "formats.currency.default";

/// R20: the record's companion code, else `given` (the format's), else the tenant's default.
fn currency_code(
    env: &Env<'_>,
    field: &Value,
    record: &Value,
    types: &FieldTypes,
    given: Option<&str>,
) -> Option<String> {
    companion_code(field, record, types)
        .filter(|code| is_code(code))
        .or_else(|| given.filter(|code| is_code(code)).map(str::to_owned))
        .or_else(|| default_currency(env))
}

/// R30: `kn.stat`'s `format` and each `kn.chart` measure's `format` with the tenant's
/// `formats.currency.default` as the code of a currency format that names none. `None` when
/// nothing changes, so the caller keeps its props.
pub(crate) fn with_currency_default(
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Option<Map<String, Value>> {
    fn lacks_code(format: &Value) -> bool {
        format["kind"] == "currency" && format.get("currency").is_none_or(Value::is_null)
    }
    let stat = props.get("format").is_some_and(lacks_code);
    let chart = props
        .get("measures")
        .and_then(Value::as_array)
        .is_some_and(|measures| {
            measures
                .iter()
                .any(|measure| measure.get("format").is_some_and(lacks_code))
        });
    if !stat && !chart {
        return None;
    }
    let code = Value::from(default_currency(env)?);
    let mut out = props.clone();
    if let Some(format) = out.get_mut("format").filter(|format| lacks_code(format)) {
        format["currency"] = code.clone();
    }
    if let Some(measures) = out.get_mut("measures").and_then(Value::as_array_mut) {
        for measure in measures {
            if let Some(format) = measure
                .get_mut("format")
                .filter(|format| lacks_code(format))
            {
                format["currency"] = code.clone();
            }
        }
    }
    Some(out)
}

/// The tenant's `formats.currency.default`, when it is a code.
fn default_currency(env: &Env<'_>) -> Option<String> {
    env.setting(CURRENCY_DEFAULT)
        .and_then(Value::as_str)
        .filter(|code| is_code(code))
        .map(str::to_owned)
}

/// A currency field's companion code on the record, when it has one.
fn companion_code(field: &Value, record: &Value, types: &FieldTypes) -> Option<String> {
    companions_of(field, types)
        .first()
        .and_then(|suffix| {
            record["attributes"]
                .get(companion_attribute(field, suffix))
                .and_then(Value::as_str)
        })
        .filter(|code| !code.is_empty())
        .map(str::to_owned)
}

/// Kn-dev spec p8/14 R26: the text beside a currency, percent or `unit` control's input, as the
/// host's locale places it: a zero formatted in the field's kind, split at its digits. A currency
/// takes the control's own companion code (the code being typed), else the display format's, else
/// the tenant's default; with no code it has none. `control` is the control's value. A money
/// field's code is its fixed one, else the typed one (spec p10/03 R33).
pub(crate) fn affix(
    env: &Env<'_>,
    field: &Value,
    types: &FieldTypes,
    control: &Value,
) -> Option<Value> {
    let format = field["display"]
        .get("format")
        .filter(|format| format.is_object());
    let renderer = crate::fields::renderer_of(field, types);
    let kind = format
        .and_then(|format| str_of(format, "kind"))
        .unwrap_or(renderer);
    let spec = match kind {
        "currency" | "money" => {
            // A money field's code is the fixed one, else the one being typed; no other.
            let code = if renderer == "money" {
                crate::fields::money_code(field, control).filter(|c| is_code(c))?
            } else {
                format
                    .and_then(|f| str_of(f, "currency"))
                    .filter(|c| is_code(c))
                    .map(str::to_owned)
                    .or_else(|| default_currency(env))?
            };
            let mut spec = object([
                ("kind", Value::from("currency")),
                ("value", Value::from("0")),
                ("currency", Value::from(code)),
                ("digits", Value::from(0)),
            ]);
            if let Some(display) = format.and_then(|f| f.get("currencyDisplay")) {
                spec["currencyDisplay"] = display.clone();
            }
            spec
        }
        "percent" => object([
            ("kind", Value::from("percent")),
            ("value", Value::from("0")),
            ("digits", Value::from(0)),
        ]),
        "unit" => {
            let unit = format.and_then(|f| str_of(f, "unit"))?;
            object([
                ("kind", Value::from("unit")),
                ("value", Value::from("0")),
                ("unit", Value::from(unit)),
                ("digits", Value::from(0)),
                ("unitDisplay", Value::from("short")),
            ])
        }
        _ => return None,
    };
    let text = env.locale.format(&spec);
    let first = text.find(|c: char| c.is_numeric())?;
    let last = text.rfind(|c: char| c.is_numeric())?;
    let last_end = last + text[last..].chars().next().map_or(1, char::len_utf8);
    let side = |part: &str, most: usize| -> Option<String> {
        let part: String = part.trim().chars().take(most).collect();
        (!part.is_empty()).then_some(part)
    };
    let mut out = Map::new();
    if let Some(start) = side(&text[..first], 16) {
        out.insert("start".to_owned(), Value::from(start));
    }
    if let Some(end) = side(&text[last_end..], 32) {
        out.insert("end".to_owned(), Value::from(end));
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// `flag:<code>` for an ISO 3166-1 alpha-2 code the icon set lists (R21), any case.
pub(crate) fn flag_of(value: &Value) -> Option<String> {
    let code = value.as_str()?.trim();
    if code.len() != 2 || !code.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let icon = format!("flag:{}", code.to_ascii_lowercase());
    core_views::icons::is_valid(&icon).then_some(icon)
}

/// R21–R23: the icon, the tone and the alignment of a display on `shown`.
#[allow(clippy::too_many_arguments)]
fn decorate(
    env: &Env<'_>,
    shown: &mut Value,
    display: &Map<String, Value>,
    field: &Value,
    record: &Value,
    types: &FieldTypes,
    schema: Option<&Value>,
    value: &Value,
) {
    let ruled = display
        .get("rules")
        .and_then(Value::as_array)
        .filter(|rules| !rules.is_empty())
        .and_then(|rules| first_rule(env, field, record, types, schema, rules));
    let plain = shown.get("empty").is_none()
        && shown.get("error").is_none()
        && shown.get("unavailable").is_none();
    let flags = display.get("valueIcon").and_then(Value::as_str) == Some("flag");
    if let Some(Value::Array(badges)) = shown.get_mut("badges") {
        let values = match value {
            Value::Array(values) => values.clone(),
            other => vec![other.clone()],
        };
        for (badge, each) in badges.iter_mut().zip(values.iter()) {
            if flags
                && badge.get("icon").is_none()
                && let Some(flag) = flag_of(each)
            {
                badge["icon"] = Value::from(flag);
            }
            if let Some(tone) = ruled.as_ref().and_then(|rule| rule.tone.as_deref()) {
                badge["tone"] = Value::from(tone);
            }
        }
    }
    let rule_icon = ruled.as_ref().and_then(|rule| rule.icon.clone());
    let icon = rule_icon.or_else(|| {
        if !plain || shown.get("badges").is_some() {
            return None;
        }
        flags
            .then(|| flag_of(value))
            .flatten()
            .or_else(|| str_of(&Value::Object(display.clone()), "icon").map(str::to_owned))
    });
    if let Some(icon) = icon.filter(|icon| !icon.is_empty()) {
        shown["icon"] = Value::from(icon);
    }
    if let Some(tone) = ruled
        .and_then(|rule| rule.tone)
        .filter(|tone| TONES.contains(&tone.as_str()))
    {
        shown["tone"] = Value::from(tone);
    }
    match display.get("align").and_then(Value::as_str) {
        Some("end") => shown["numeric"] = Value::Bool(true),
        Some("start") => {
            if let Value::Object(members) = shown {
                members.remove("numeric");
            }
        }
        _ => {}
    }
}

/// What the first true rule sets.
struct Ruled {
    icon: Option<String>,
    tone: Option<String>,
}

/// The first rule whose `when` is true on `record` (R22, R23), in the user's zone. A rule that
/// does not compile, is not BOOLEAN or fails to evaluate is false. Each rule compiles once per
/// field per session ([`crate::models::data_table::CellMemo::rule`]).
fn first_rule(
    env: &Env<'_>,
    field: &Value,
    record: &Value,
    types: &FieldTypes,
    schema: Option<&Value>,
    rules: &[Value],
) -> Option<Ruled> {
    let schema = schema?;
    let environment = core_formula::Environment::new(env.now, env.time_zone).ok()?;
    let fields = crate::fields::fields_of(schema);
    let values: Map<String, Value> = fields
        .iter()
        .map(|each| {
            let name = name_of(each);
            (
                name.to_owned(),
                field_value(record, name).cloned().unwrap_or(Value::Null),
            )
        })
        .collect();
    let collection = str_of(schema, "name").unwrap_or_default();
    let engine = core_formula::Engine::default();
    rules.iter().find_map(|rule| {
        let when = str_of(rule, "when")?;
        let key = format!("{collection}\u{0}{}\u{0}{when}", name_of(field));
        let compiled = env.cells.rule(&key, || {
            engine
                .compile(
                    when,
                    Some(&crate::models::record_form::formula_schema(schema, types)),
                    core_formula::Limits::default(),
                )
                .ok()
                .filter(|compiled| compiled.inferred_type() == core_formula::ValueType::Boolean)
        })?;
        let result = engine
            .evaluate(
                &compiled,
                &values,
                &environment,
                core_formula::Limits::default(),
            )
            .ok()?;
        (result == Value::Bool(true)).then(|| Ruled {
            icon: str_of(rule, "icon").map(str::to_owned),
            tone: str_of(rule, "tone").map(str::to_owned),
        })
    })
}

/// `field` with the narrower `display` laid over its own (R24): each top-level member of the
/// narrower one replaces the wider one's, `rules` whole. `None` or an empty object leaves it.
pub(crate) fn with_display<'a>(field: &'a Value, narrower: Option<&Value>) -> Cow<'a, Value> {
    let Some(narrower) = narrower
        .and_then(Value::as_object)
        .filter(|n| !n.is_empty())
    else {
        return Cow::Borrowed(field);
    };
    let mut merged = field
        .get("display")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (member, value) in narrower {
        merged.insert(member.clone(), value.clone());
    }
    let mut field = field.clone();
    field["display"] = Value::Object(merged);
    Cow::Owned(field)
}

/// The built-in display of a field's value (R19): what a field with no `display` shows.
#[allow(clippy::too_many_arguments)]
fn built_in(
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
            if kn_value_format::Decimal::from_json(&value).is_some() {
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
        "money" => {
            // Spec p10/03 R34: the amount in the value's own currency, its digits those of the
            // amount's text; a value that is not the wire object shows as text.
            let Some((amount, code)) = money_parts(&value) else {
                return text(as_text(Some(&value)));
            };
            let spec = serde_json::json!({
                "kind": "currency",
                "currency": code,
                "digits": fraction_digits(amount),
            });
            let amount = Value::from(amount);
            numeric(text(format_value(
                &amount,
                Some(&spec),
                env.time_zone,
                env.locale,
            )))
        }
        "percent" => {
            if kn_value_format::Decimal::from_json(&value).is_none() {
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
