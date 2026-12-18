//! `kn.defined-values` (kn-dev spec p10/11 R36): the form of a `DEFINED_VALUES` field, drawn from
//! the set the resolution route answered (R35), and the client's copy of the rules that decide
//! what the form asks (R17, R19). The server is the authority (R17, R19, R26); these checks are
//! advisory, so the people editing see a refusal before the save and never a rule the server does
//! not have.
//!
//! The node takes the resolved set as its `definition` prop (the document of
//! `GET /api/<collection>/_defined-fields/<field>`, or a pinned set read with its items, bound by a
//! view source: a `404` leaves the prop empty and the node says no set applies) and writes the
//! field's `values` to the `state` entry it names, as every value input does (kn-dev spec p2/45
//! R5): the whole object, never the pin. A key whose `visibleWhen` is false is not drawn and is
//! dropped from the written object (R19).
//!
//! The model is a render tree of groups and items in `group` then `order` then `key`; each item
//! names the control its type uses elsewhere (`text`, `textarea`, `integer`, `number`, `toggle`,
//! `date`, `datetime`, `select`, `multiselect`), so a renderer draws the control it already has.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::controller::{Controller, Env};
use crate::display::message;
use crate::fields::matches_pattern;
use crate::io::Io;
use crate::json::{object, str_of};

pub(crate) const KEY: &str = "kn.defined-values";

/// The most conditions an `all` or `any` list holds (R19).
const MAX_CONDITIONS: usize = 5;

/// A condition (R19): data, not a formula.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Condition {
    Test { key: String, op: Op, value: Value },
    All(Vec<Condition>),
    Any(Vec<Condition>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Op {
    Eq,
    Neq,
    In,
    NotNull,
}

impl Condition {
    /// A condition's JSON form; `None` when it is malformed (the server refuses it on save, so a
    /// malformed one here only means the item applies).
    pub(crate) fn parse(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        for (name, make) in [
            ("all", Condition::All as fn(Vec<Condition>) -> Condition),
            ("any", Condition::Any),
        ] {
            if let Some(list) = object.get(name) {
                let list = list.as_array()?;
                if list.is_empty() || list.len() > MAX_CONDITIONS {
                    return None;
                }
                return list
                    .iter()
                    .map(Self::parse)
                    .collect::<Option<_>>()
                    .map(make);
            }
        }
        let op = match object.get("op")?.as_str()? {
            "eq" => Op::Eq,
            "neq" => Op::Neq,
            "in" => Op::In,
            "notNull" => Op::NotNull,
            _ => return None,
        };
        let value = object.get("value").cloned().unwrap_or(Value::Null);
        if op == Op::In && !value.is_array() {
            return None;
        }
        Some(Self::Test {
            key: object.get("key")?.as_str()?.to_owned(),
            op,
            value,
        })
    }

    /// Whether it holds over `values` (a missing key is null).
    pub(crate) fn holds(&self, values: &Map<String, Value>) -> bool {
        match self {
            Self::All(list) => list.iter().all(|c| c.holds(values)),
            Self::Any(list) => list.iter().any(|c| c.holds(values)),
            Self::Test { key, op, value } => {
                let found = values.get(key).unwrap_or(&Value::Null);
                match op {
                    Op::Eq => same(found, value),
                    Op::Neq => !same(found, value),
                    Op::In => value
                        .as_array()
                        .is_some_and(|list| list.iter().any(|v| same(found, v))),
                    Op::NotNull => !found.is_null(),
                }
            }
        }
    }
}

/// Numbers compare as numbers, anything else as JSON.
fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) if a.is_number() && b.is_number() => x == y,
        _ => a == b,
    }
}

/// One definition (a `field-definitions` row) as the form reads it.
#[derive(Clone, Debug)]
pub(crate) struct Item {
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) type_key: String,
    pub(crate) required: bool,
    pub(crate) order: i64,
    pub(crate) group: Option<String>,
    pub(crate) help: Option<String>,
    pub(crate) min_length: Option<u64>,
    pub(crate) max_length: Option<u64>,
    pub(crate) min_value: Option<f64>,
    pub(crate) max_value: Option<f64>,
    pub(crate) pattern: Option<String>,
    /// The active options `(value, label)` of a picklist type.
    pub(crate) options: Vec<(String, String)>,
    option_labels: BTreeMap<String, String>,
    pub(crate) visible_when: Option<Condition>,
    pub(crate) required_when: Option<Condition>,
}

impl Item {
    fn of(attributes: &Value) -> Option<Self> {
        let text = |name: &str| str_of(attributes, name).map(str::to_owned);
        let key = text("key")?;
        let options = attributes
            .get("options")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|option| {
                let value = str_of(option, "value")?.to_owned();
                let label = str_of(option, "label").map_or_else(|| value.clone(), str::to_owned);
                Some((
                    value,
                    label,
                    option.get("active") != Some(&Value::Bool(false)),
                ))
            })
            .collect::<Vec<_>>();
        Some(Self {
            label: text("label").unwrap_or_else(|| key.clone()),
            type_key: text("itemType").unwrap_or_else(|| "STRING".to_owned()),
            required: attributes.get("required") == Some(&Value::Bool(true)),
            order: attributes.get("order").and_then(Value::as_i64).unwrap_or(0),
            group: text("group").filter(|g| !g.is_empty()),
            help: text("helpText").filter(|h| !h.is_empty()),
            min_length: attributes.get("minLength").and_then(Value::as_u64),
            max_length: attributes.get("maxLength").and_then(Value::as_u64),
            min_value: attributes.get("minValue").and_then(Value::as_f64),
            max_value: attributes.get("maxValue").and_then(Value::as_f64),
            pattern: text("pattern").filter(|p| !p.is_empty()),
            option_labels: options
                .iter()
                .map(|(value, label, _)| (value.clone(), label.clone()))
                .collect(),
            options: options
                .into_iter()
                .filter_map(|(value, label, active)| active.then_some((value, label)))
                .collect(),
            visible_when: attributes.get("visibleWhen").and_then(Condition::parse),
            required_when: attributes.get("requiredWhen").and_then(Condition::parse),
            key,
        })
    }

    pub(crate) fn visible(&self, values: &Map<String, Value>) -> bool {
        self.visible_when.as_ref().is_none_or(|c| c.holds(values))
    }

    pub(crate) fn is_required(&self, values: &Map<String, Value>) -> bool {
        self.required || self.required_when.as_ref().is_some_and(|c| c.holds(values))
    }

    /// The control the type uses elsewhere.
    pub(crate) fn control(&self) -> &'static str {
        match self.type_key.as_str() {
            "TEXT" => "textarea",
            "INTEGER" | "LONG" => "integer",
            "DOUBLE" | "RATE" | "PERCENT" => "number",
            "BOOLEAN" => "toggle",
            "DATE" => "date",
            "DATETIME" => "datetime",
            "PICKLIST" => "select",
            "MULTI_PICKLIST" => "multiselect",
            _ => "text",
        }
    }
}

/// The items of a resolved set: the `included` `field-definitions` of the document, in `group`
/// then `order` then `key`; `None` when the document is not a set.
pub(crate) fn items_of(definition: &Value) -> Option<Vec<Item>> {
    definition.get("data")?.as_object()?;
    let mut items: Vec<Item> = definition
        .get("included")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|resource| str_of(resource, "type") == Some("field-definitions"))
        .filter_map(|resource| Item::of(resource.get("attributes")?))
        .collect();
    items.sort_by(|a, b| {
        (a.group.as_deref().unwrap_or(""), a.order, &a.key).cmp(&(
            b.group.as_deref().unwrap_or(""),
            b.order,
            &b.key,
        ))
    });
    Some(items)
}

/// A problem with one value (R17's client copy): the message key and its values.
pub(crate) type Problem = (&'static str, Vec<(&'static str, Value)>);

fn number_text(value: f64) -> Value {
    serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
}

/// The problem of `value` for `item` (null or empty is the required check's, not this one's).
pub(crate) fn problem(item: &Item, value: &Value) -> Option<Problem> {
    match item.control() {
        "integer" => {
            let ok = value.is_i64()
                || value.is_u64()
                || value.as_f64().is_some_and(|n| n.fract() == 0.0);
            if !ok {
                return Some(("kn.defined-values.integer", Vec::new()));
            }
        }
        "number" => {
            if !value.is_number() {
                return Some(("kn.defined-values.number", Vec::new()));
            }
        }
        "toggle" => {
            if !value.is_boolean() {
                return Some(("kn.defined-values.invalid", Vec::new()));
            }
        }
        "select" => {
            let found = value
                .as_str()
                .is_some_and(|v| item.options.iter().any(|(o, _)| o == v));
            if !found {
                return Some(("kn.defined-values.option", Vec::new()));
            }
        }
        "multiselect" => {
            let all = value.as_array().is_some_and(|list| {
                list.iter().all(|v| {
                    v.as_str()
                        .is_some_and(|v| item.options.iter().any(|(o, _)| o == v))
                })
            });
            if !all {
                return Some(("kn.defined-values.option", Vec::new()));
            }
        }
        _ => {
            let Some(text) = value.as_str() else {
                return Some(("kn.defined-values.invalid", Vec::new()));
            };
            let length = text.chars().count() as u64;
            if item.min_length.is_some_and(|min| length < min)
                || item.max_length.is_some_and(|max| length > max)
            {
                return Some((
                    "kn.defined-values.length",
                    vec![
                        ("min", item.min_length.map_or(Value::Null, Value::from)),
                        ("max", item.max_length.map_or(Value::Null, Value::from)),
                    ],
                ));
            }
            if item
                .pattern
                .as_deref()
                .is_some_and(|pattern| !matches_pattern(pattern, text))
            {
                return Some(("kn.defined-values.pattern", Vec::new()));
            }
        }
    }
    if let Some(n) = value.as_f64().filter(|_| value.is_number())
        && (item.min_value.is_some_and(|min| n < min) || item.max_value.is_some_and(|max| n > max))
    {
        return Some((
            "kn.defined-values.range",
            vec![
                ("min", item.min_value.map_or(Value::Null, number_text)),
                ("max", item.max_value.map_or(Value::Null, number_text)),
            ],
        ));
    }
    None
}

/// The values the form writes for `values`: a key whose `visibleWhen` is false is dropped (R19),
/// and so is a key the set has no item for.
pub(crate) fn applying(items: &[Item], values: &Map<String, Value>) -> Map<String, Value> {
    items
        .iter()
        .filter(|item| item.visible(values))
        .filter_map(|item| Some((item.key.clone(), values.get(&item.key)?.clone())))
        .collect()
}

/// One error per visible item whose value fails: `required` (R19) or its rules (R17).
pub(crate) fn check(items: &[Item], values: &Map<String, Value>) -> BTreeMap<String, Problem> {
    let mut errors = BTreeMap::new();
    for item in items.iter().filter(|item| item.visible(values)) {
        let value = values.get(&item.key).unwrap_or(&Value::Null);
        let empty = value.is_null()
            || value.as_str().is_some_and(str::is_empty)
            || value.as_array().is_some_and(Vec::is_empty);
        if empty {
            if item.is_required(values) {
                errors.insert(item.key.clone(), ("kn.defined-values.required", Vec::new()));
            }
        } else if let Some(problem) = problem(item, value) {
            errors.insert(item.key.clone(), problem);
        }
    }
    errors
}

fn text_prop(props: &Map<String, Value>, name: &str) -> Option<String> {
    props.get(name).and_then(Value::as_str).map(str::to_owned)
}

fn values_now(controller: &Controller, state: &str) -> Map<String, Value> {
    controller
        .state_value(state)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// The node's model (`render-models/kn.defined-values.v1`).
pub(crate) fn model(controller: &Controller, props: &Map<String, Value>, env: &Env<'_>) -> Value {
    let invalid = |prop: &str| {
        object([
            ("status", Value::from("invalid")),
            ("prop", Value::from(prop)),
            (
                "errorText",
                Value::from(message(env, "kn.defined-values.invalid-node", &[])),
            ),
        ])
    };
    let Some(state) = text_prop(props, "state").filter(|s| !s.is_empty()) else {
        return invalid("state");
    };
    let values = values_now(controller, &state);
    let label = text_prop(props, "label").unwrap_or_default();
    let show_errors = props.get("showErrors") == Some(&Value::Bool(true));
    let read_only = props.get("readOnly") == Some(&Value::Bool(true));
    let disabled = props.get("disabled") == Some(&Value::Bool(true));
    render(
        env,
        props.get("definition"),
        &values,
        &label,
        (show_errors, disabled, read_only),
    )
}

/// Format a stored item using the renderer's locale and the pinned options.
fn display_text(env: &Env<'_>, item: &Item, value: &Value) -> String {
    if value.is_null() || value == "" || value.as_array().is_some_and(Vec::is_empty) {
        return message(env, "blocks.value.empty", &[]);
    }
    let label = |value: &Value| {
        let key = crate::fields::as_text(Some(value));
        item.option_labels.get(&key).cloned().unwrap_or(key)
    };
    let format = |kind| {
        crate::format::format_value(
            value,
            Some(&object([("kind", Value::from(kind))])),
            env.time_zone,
            env.locale,
        )
    };
    match item.control() {
        "select" => label(value),
        "multiselect" => value.as_array().map_or_else(
            || label(value),
            |values| values.iter().map(label).collect::<Vec<_>>().join(", "),
        ),
        "toggle" => message(
            env,
            if *value == Value::Bool(true) {
                "blocks.value.yes"
            } else {
                "blocks.value.no"
            },
            &[],
        ),
        "date" => format("date"),
        "datetime" => format("datetime"),
        "integer" | "number" => format("number"),
        _ => crate::fields::as_text(Some(value)),
    }
}

/// The shared render model for a view or record-form field.
pub(crate) fn render(
    env: &Env<'_>,
    definition: Option<&Value>,
    values: &Map<String, Value>,
    label: &str,
    (show_errors, disabled, read_only): (bool, bool, bool),
) -> Value {
    let Some(definition) = definition.filter(|definition| !definition.is_null()) else {
        return object([
            ("status", Value::from("noSet")),
            (
                "text",
                Value::from(message(env, "kn.defined-values.no-set", &[])),
            ),
        ]);
    };
    let Some(items) = items_of(definition) else {
        return object([
            ("status", Value::from("invalid")),
            ("prop", Value::from("definition")),
            (
                "errorText",
                Value::from(message(env, "kn.defined-values.invalid-node", &[])),
            ),
        ]);
    };
    let errors = if show_errors {
        check(&items, values)
    } else {
        BTreeMap::new()
    };
    let disabled = disabled || read_only;
    let mut groups: Vec<(Option<String>, Vec<Value>)> = Vec::new();
    for item in items.iter().filter(|item| item.visible(values)) {
        let value = values.get(&item.key).cloned().unwrap_or(Value::Null);
        let formatted = read_only.then(|| display_text(env, item, &value));
        let mut shown = object([
            ("key", Value::from(item.key.as_str())),
            ("label", Value::from(item.label.as_str())),
            ("control", Value::from(item.control())),
            ("type", Value::from(item.type_key.as_str())),
            ("required", Value::Bool(item.is_required(values))),
            ("help", item.help.clone().map_or(Value::Null, Value::from)),
            ("value", value),
            (
                "options",
                Value::Array(
                    item.options
                        .iter()
                        .map(|(value, label)| {
                            object([
                                ("value", Value::from(value.as_str())),
                                ("label", Value::from(label.as_str())),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "error",
                errors.get(&item.key).map_or(Value::Null, |(key, values)| {
                    Value::from(message(env, key, values))
                }),
            ),
        ]);
        if let Some(text) = formatted {
            shown["displayText"] = Value::from(text);
        }
        match groups.last_mut() {
            Some((group, entries)) if *group == item.group => entries.push(shown),
            _ => groups.push((item.group.clone(), vec![shown])),
        }
    }
    object([
        ("status", Value::from("ready")),
        ("label", Value::from(label)),
        ("disabled", Value::Bool(disabled)),
        ("readOnly", Value::Bool(read_only)),
        (
            "set",
            definition
                .pointer("/data/id")
                .cloned()
                .unwrap_or(Value::Null),
        ),
        (
            "groups",
            Value::Array(
                groups
                    .into_iter()
                    .map(|(label, items)| {
                        object([
                            ("label", label.map_or(Value::Null, Value::from)),
                            ("items", Value::Array(items)),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}

/// The node's event: `change {key, value}` sets or clears one key and writes the whole object.
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    if name != "change" {
        return false;
    }
    if props.get("disabled") == Some(&Value::Bool(true))
        || props.get("readOnly") == Some(&Value::Bool(true))
    {
        return true;
    }
    let (Some(state), Some(items), Some(key)) = (
        text_prop(props, "state"),
        props.get("definition").and_then(items_of),
        str_of(payload, "key"),
    ) else {
        return true;
    };
    let mut values = values_now(controller, &state);
    if replace(&items, &mut values, key, payload.get("value")) {
        controller.write_state(io, &state, Value::Object(values));
    }
    true
}

pub(crate) fn replace(
    items: &[Item],
    values: &mut Map<String, Value>,
    key: &str,
    value: Option<&Value>,
) -> bool {
    if !items
        .iter()
        .any(|item| item.key == key && item.visible(values))
    {
        return false;
    }
    match value {
        None | Some(Value::Null) => {
            values.remove(key);
        }
        Some(Value::String(text)) if text.is_empty() => {
            values.remove(key);
        }
        Some(value) => {
            values.insert(key.to_owned(), value.clone());
        }
    }
    *values = applying(items, values);
    true
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn set() -> Value {
        let item = |key: &str, kind: &str, extra: Value| {
            let mut attributes = json!({"key": key, "label": key, "itemType": kind});
            attributes
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            json!({"type": "field-definitions", "id": key, "attributes": attributes})
        };
        json!({
            "data": {"type": "field-definition-sets", "id": "set-1"},
            "included": [
                item("note", "TEXT", json!({"order": 2})),
                item("taxId", "STRING", json!({"order": 1, "required": true, "pattern": "[0-9]{3}", "group": "Tax"})),
                item("age", "INTEGER", json!({"order": 1, "minValue": 18, "maxValue": 70})),
                item("married", "BOOLEAN", json!({"order": 2})),
                item("spouse", "STRING", json!({"order": 3, "visibleWhen": {"key": "married", "op": "eq", "value": true},
                                                 "requiredWhen": {"key": "married", "op": "eq", "value": true}})),
                item("grade", "PICKLIST", json!({"order": 4, "options": [
                    {"value": "a", "label": "A", "active": true}, {"value": "z", "label": "Z", "active": false}]})),
                item("start", "DATE", json!({"order": 5})),
            ],
        })
    }

    fn values(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    /// R36: the items are drawn in `group` then `order` then `key`, each as the control its type
    /// uses elsewhere.
    #[test]
    fn render_tree_per_type_group_order() {
        let items = items_of(&set()).unwrap();
        let order: Vec<(&str, &str)> = items
            .iter()
            .map(|i| (i.key.as_str(), i.control()))
            .collect();
        assert_eq!(
            order,
            [
                ("age", "integer"),
                ("married", "toggle"),
                ("note", "textarea"),
                ("spouse", "text"),
                ("grade", "select"),
                ("start", "date"),
                ("taxId", "text"),
            ],
            "ungrouped first by order, the Tax group after"
        );
        assert_eq!(
            items.iter().find(|i| i.key == "grade").unwrap().options,
            [("a".into(), "A".into())]
        );
    }

    /// R19: `visibleWhen` hides a key and drops its value; `requiredWhen` makes one required.
    #[test]
    fn conditions_hide_drop_and_require() {
        let items = items_of(&set()).unwrap();
        let hidden = values(json!({"married": false, "spouse": "x", "taxId": "123"}));
        assert!(
            !items
                .iter()
                .find(|i| i.key == "spouse")
                .unwrap()
                .visible(&hidden)
        );
        assert_eq!(
            applying(&items, &hidden),
            values(json!({"married": false, "taxId": "123"})),
            "the hidden key is dropped"
        );
        let married = values(json!({"married": true, "taxId": "123"}));
        let errors = check(&items, &married);
        assert_eq!(errors["spouse"].0, "kn.defined-values.required");
        assert!(!errors.contains_key("taxId"));
    }

    /// R17: the client's copy of the type rules.
    #[test]
    fn rules_are_checked_per_type() {
        let items = items_of(&set()).unwrap();
        let errors = check(
            &items,
            &values(json!({"taxId": "12", "age": 17, "grade": "z", "married": false})),
        );
        assert_eq!(errors["taxId"].0, "kn.defined-values.pattern");
        assert_eq!(errors["age"].0, "kn.defined-values.range");
        assert_eq!(
            errors["grade"].0, "kn.defined-values.option",
            "an inactive option is not offered"
        );
        assert!(
            check(
                &items,
                &values(json!({"taxId": "123", "age": 30, "grade": "a"}))
            )
            .is_empty()
        );
        let required = check(&items, &values(json!({})));
        assert_eq!(required.keys().collect::<Vec<_>>(), ["taxId"]);
    }

    #[test]
    fn a_malformed_condition_applies_the_item() {
        assert!(Condition::parse(&json!({"key": "a", "op": "in", "value": 1})).is_none());
        assert!(Condition::parse(&json!({"all": []})).is_none());
        let any = Condition::parse(&json!({"any": [
            {"key": "a", "op": "eq", "value": 1}, {"key": "b", "op": "notNull"}]}))
        .unwrap();
        assert!(any.holds(&values(json!({"a": 1.0}))));
        assert!(any.holds(&values(json!({"b": "x"}))));
        assert!(!any.holds(&values(json!({}))));
    }
}
