//! A saved report's page as data (kn-dev spec p11/02 R29, R34, R41; pure, no requests): the
//! resource `GET /api/reports/{id}` serves becomes a local `view.v1` definition, its parameters
//! become inputs with a state entry each and the `p.<key>` members of the address, and a run's
//! `report-result.v1` becomes what the page's `report` sources answer: the block form
//! `{rows, total}`. The page's own work (runs, dialogs, the drawer) is `models/report_page.rs`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::check::walk_nodes;
use crate::controller::{Controller, Env};
use crate::daterange::{preset, preset_keys};
use crate::display::message;
use crate::format::{Locale, format_value};
use crate::json::{empty_object, object, str_of};
use kn_value_format::Decimal;

/// The page's one top node.
pub(crate) const KEY: &str = "kn.report-page";
/// The longest text a parameter takes (`core-reporting` `params`).
const TEXT_MAX: u64 = 1000;
/// The options a choice input holds; more are a tag input's.
const CHOICE_MAX: usize = 50;
/// The values of a `multiple` parameter an input holds.
const LIST_MAX: u64 = 100;
/// The address members a report page owns.
pub(crate) const PREFIX: &str = "p.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    DateRange,
    Date,
    Number,
    Text,
    Boolean,
    Choice,
    Reference,
}

/// One parameter of the page with the input and the state entries it is drawn by.
#[derive(Debug, Clone)]
pub(crate) struct Param {
    pub(crate) key: String,
    pub(crate) kind: Kind,
    pub(crate) label: String,
    pub(crate) required: bool,
    pub(crate) multiple: bool,
    pub(crate) options: Vec<(String, String)>,
    pub(crate) default: Value,
    /// The input's node.
    pub(crate) node: String,
    /// Its state entry; a date range has three: the preset, `from` and `to`.
    pub(crate) state: String,
    /// The value is kept as a list of texts.
    list: bool,
}

/// A value no input or address may give (R29).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Unusable;

/// What a report's page was opened from (kn-dev specs p11/02 R34, p11/03 R7, R41).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    /// The saved report `id`.
    Saved,
    /// The caller's draft `id`, which the model writes and the caller changes and saves.
    Draft,
    /// A page the host was given with its report or its definition: nothing of it is read.
    Given,
}

/// A report drawn inside another page (kn-dev spec p11/07 R1): what its session was opened with,
/// and its place among the runs of such reports.
#[derive(Debug, Clone, Default)]
pub(crate) struct Embed {
    /// A kept result this young will do (R5); none asks for a run of its own.
    pub(crate) max_age: Option<u64>,
    /// The rows it shows of a table, when not all.
    pub(crate) rows: Option<usize>,
    /// Its run waits for a place since this turn (R4).
    pub(crate) turn: Option<u64>,
    /// The report does not take a value the page gives it, so nothing runs: it would answer for
    /// everything (R1).
    pub(crate) misfit: bool,
}

/// The open report of a session.
pub(crate) struct ReportState {
    pub(crate) origin: Origin,
    /// It stands on another page.
    pub(crate) embed: Option<Embed>,
    /// The saved report's or the draft's; empty for a given definition.
    pub(crate) id: String,
    /// The definition the page runs when it names no saved report.
    pub(crate) definition: Option<Value>,
    /// The values a given page starts with, by parameter.
    pub(crate) first: Map<String, Value>,
    /// What `report-options` says the caller can do; none until it answered.
    pub(crate) options: Option<Value>,
    /// Whether the last run also asked for the summary.
    pub(crate) summarized: bool,
    /// The saved report a draft changes: `None` until it answered, null when it is not the
    /// caller's to change.
    pub(crate) base: Option<Value>,
    /// The draft as it ended, to open with its page in place of this one.
    pub(crate) next: Option<Value>,
    /// The `reports` resource as last read.
    pub(crate) resource: Value,
    /// The page node.
    pub(crate) node: String,
    pub(crate) params: Vec<Param>,
    /// The last run's result, and when it came.
    pub(crate) result: Option<Value>,
    pub(crate) received: Option<jiff::Timestamp>,
    /// Each dataset's block form.
    forms: BTreeMap<String, Value>,
    /// Why nothing could be built, in words, until a run answers.
    pub(crate) failed: Option<String>,
    /// The values the last run was asked for.
    pub(crate) sent: Option<Map<String, Value>>,
    /// The values the pause before the next run is for.
    pub(crate) waiting: Option<Map<String, Value>>,
    /// The values of the run whose result is shown.
    pub(crate) shown: Map<String, Value>,
    /// The rows a reader opened in each pivot's outline, by node.
    pub(crate) opened: BTreeMap<String, BTreeSet<String>>,
}

/// The part of a definition that decides its figures.
fn data_of(definition: &Option<Value>) -> Option<Value> {
    let mut data = definition.clone()?;
    data.as_object_mut()?.remove("layout");
    Some(data)
}

fn attribute<'a>(resource: &'a Value, name: &str) -> &'a Value {
    &resource["attributes"][name]
}

pub(crate) fn list_of<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    value
        .get(name)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

impl ReportState {
    pub(crate) fn page(&self) -> &Value {
        attribute(&self.resource, "page")
    }

    pub(crate) fn may(&self, action: &str) -> bool {
        list_of(self.page(), "actions")
            .iter()
            .any(|each| each == action)
    }

    pub(crate) fn text(&self, name: &str) -> Option<&str> {
        str_of(&self.resource["attributes"], name).filter(|text| !text.is_empty())
    }

    /// The report as a request names it: the definition the page runs, or the saved report.
    pub(crate) fn named(&self) -> (Option<Value>, Value) {
        match &self.definition {
            Some(definition) => (Some(definition.clone()), empty_object()),
            None => (
                None,
                object([(
                    "report",
                    crate::models::report_page::linkage("reports", &self.id),
                )]),
            ),
        }
    }

    /// Whether `report-options` says the caller may use `name` (`ask`, `summaries`).
    pub(crate) fn offers(&self, name: &str) -> bool {
        self.options
            .as_ref()
            .is_some_and(|options| options[name] == true)
    }

    /// The dataset of the result by its key.
    pub(crate) fn dataset(&self, key: &str) -> Option<&Value> {
        list_of(self.result.as_ref()?, "datasets")
            .iter()
            .find(|dataset| str_of(dataset, "key") == Some(key))
    }

    /// The page's entry of a dataset.
    pub(crate) fn listed(&self, key: &str) -> Option<&Value> {
        list_of(self.page(), "datasets")
            .iter()
            .find(|dataset| str_of(dataset, "key") == Some(key))
    }

    /// What a `report` source of `dataset` answers (R41): `Ok(None)` before the first run.
    pub(crate) fn form(&self, dataset: &str) -> Result<Option<&Value>, ()> {
        if self.failed.is_some() && self.result.is_none() {
            return Err(());
        }
        match self.forms.get(dataset) {
            Some(form) => Ok(Some(form)),
            None if self.result.is_none() => Ok(None),
            None => Err(()),
        }
    }

    /// Takes over what the page showed before its author changed it (kn-dev spec p11/04 R20): the
    /// opened rows, and the figures when the data part is the same.
    pub(crate) fn keep(&mut self, before: Self) {
        self.opened = before.opened;
        if before.result.is_some() && data_of(&before.definition) == data_of(&self.definition) {
            self.result = before.result;
            self.forms = before.forms;
            self.received = before.received;
            // A run that was still out is asked for again.
            self.sent = Some(before.shown.clone());
            self.shown = before.shown;
        }
    }

    /// Takes a run's answer.
    pub(crate) fn answered(
        &mut self,
        mut result: Value,
        parameters: Map<String, Value>,
        at: Option<jiff::Timestamp>,
        env: &Env<'_>,
    ) {
        self.forms = list_of(&result, "datasets")
            .iter()
            .filter(|dataset| str_of(dataset, "status") == Some("ok"))
            .filter_map(|dataset| {
                Some((str_of(dataset, "key")?.to_owned(), block_form(dataset, env)))
            })
            .collect();
        if let Some(rows) = self.embed.as_ref().and_then(|embed| embed.rows) {
            self.cut(&mut result, rows);
        }
        self.received = at;
        self.result = Some(result);
        self.failed = None;
        self.shown = parameters;
    }

    /// Only the first `rows` of every table (kn-dev spec p11/07 R9).
    fn cut(&mut self, result: &mut Value, rows: usize) {
        for form in self.forms.values_mut() {
            if let Some(all) = form["rows"].as_array_mut() {
                all.truncate(rows);
            }
        }
        for dataset in result["datasets"].as_array_mut().into_iter().flatten() {
            if list_of(dataset, "rows").len() > rows {
                dataset["more"] = Value::Bool(true);
            }
            for part in ["rows", "cells"] {
                if let Some(all) = dataset.get_mut(part).and_then(Value::as_array_mut) {
                    all.truncate(rows);
                }
            }
        }
    }

    pub(crate) fn param(&self, key: &str) -> Option<&Param> {
        self.params.iter().find(|param| param.key == key)
    }
}

// ---- the definition ----

/// A name with this ending taken by none of `taken`.
fn free(base: &str, taken: &BTreeSet<String>) -> String {
    let mut name = base.to_owned();
    while taken.contains(&name) {
        name.push('x');
    }
    name
}

fn component(
    id: &str,
    key: &str,
    props: Value,
    slots: Value,
    catalog: &BTreeMap<String, Value>,
) -> Value {
    let version = catalog
        .get(key)
        .and_then(|entry| entry.get("version"))
        .filter(|version| version.is_string())
        .cloned()
        .unwrap_or_else(|| Value::from("1.0.0"));
    object([
        ("id", Value::from(id)),
        ("componentVersion", version),
        ("kind", Value::from("component")),
        ("type", Value::from(key)),
        ("props", props),
        ("slots", slots),
        ("events", empty_object()),
    ])
}

fn text_state(max: u64) -> Value {
    serde_json::json!({"schema": {"type": ["string", "null"], "maxLength": max}, "default": null})
}

impl Param {
    fn of(value: &Value, index: usize, states: &str, ids: &BTreeSet<String>) -> Option<Self> {
        let kind = match str_of(value, "type")? {
            "dateRange" => Kind::DateRange,
            "date" => Kind::Date,
            "number" => Kind::Number,
            "text" => Kind::Text,
            "boolean" => Kind::Boolean,
            "choice" => Kind::Choice,
            "reference" => Kind::Reference,
            _ => return None,
        };
        let multiple =
            value["multiple"] == true && kind != Kind::DateRange && kind != Kind::Boolean;
        let options: Vec<(String, String)> = list_of(value, "options")
            .iter()
            .filter_map(|option| {
                let value = str_of(option, "value")?;
                Some((
                    value.to_owned(),
                    str_of(option, "label").unwrap_or(value).to_owned(),
                ))
            })
            .collect();
        Some(Self {
            key: str_of(value, "key")?.to_owned(),
            kind,
            label: str_of(value, "label").unwrap_or_default().to_owned(),
            required: value["required"] == true,
            multiple,
            list: multiple || (kind == Kind::Choice && options.len() > CHOICE_MAX),
            options,
            default: value.get("default").cloned().unwrap_or(Value::Null),
            node: free(&format!("report-param-{index}"), ids),
            state: format!("{states}{index}"),
        })
    }

    fn part(&self, name: &str) -> String {
        format!("{}{name}", self.state)
    }

    fn states(&self) -> Vec<(String, Value)> {
        if self.kind == Kind::DateRange {
            return vec![
                (self.part("From"), text_state(64)),
                (self.part("To"), text_state(64)),
                (self.part("Preset"), text_state(32)),
            ];
        }
        let entry = if self.list {
            serde_json::json!({
                "schema": {
                    "type": "array",
                    "maxItems": LIST_MAX,
                    "items": {"type": "string", "maxLength": TEXT_MAX},
                },
                "default": [],
            })
        } else {
            text_state(TEXT_MAX)
        };
        vec![(self.state.clone(), entry)]
    }

    /// The input (the parameter's `collection` and `displayField` are `value`'s).
    fn input(&self, value: &Value, catalog: &BTreeMap<String, Value>, words: &Words) -> Value {
        let mut props = Map::from_iter([("label".to_owned(), Value::from(self.label.as_str()))]);
        let mut put = |name: &str, value: Value| {
            props.insert(name.to_owned(), value);
        };
        let options = |pairs: &[(String, String)]| {
            Value::Array(
                pairs
                    .iter()
                    .map(|(value, label)| {
                        object([
                            ("value", Value::from(value.as_str())),
                            ("label", Value::from(label.as_str())),
                        ])
                    })
                    .collect(),
            )
        };
        let collection = value.get("collection").cloned().unwrap_or(Value::Null);
        let shown = str_of(value, "displayField");
        let key = if self.kind == Kind::DateRange {
            let chosen = str_of(&self.default, "preset")
                .and_then(preset)
                .and_then(|p| str_of(p, "key"));
            // Whole days: a preset of hours is offered only when the report starts on it.
            let offered: Vec<Value> = preset_keys()
                .filter(|key| !key.ends_with('h') || Some(*key) == chosen)
                .map(Value::from)
                .collect();
            put("fromState", Value::from(self.part("From")));
            put("toState", Value::from(self.part("To")));
            put("presetState", Value::from(self.part("Preset")));
            put(
                "defaultPreset",
                chosen
                    .map(Value::from)
                    .or_else(|| offered.first().cloned())
                    .unwrap_or(Value::Null),
            );
            put("presets", Value::Array(offered));
            put("granularity", Value::from("date"));
            put("inlinePresets", Value::from(0));
            "kn.date-range-input"
        } else {
            put("state", Value::from(self.state.as_str()));
            put("required", Value::Bool(self.required));
            if self.list {
                put(
                    "maxItems",
                    Value::from(if self.multiple { LIST_MAX } else { 1 }),
                );
                match (self.kind, shown) {
                    (Kind::Choice, _) => put("options", options(&self.options)),
                    (Kind::Reference, Some(field)) => {
                        put("collection", collection);
                        put("displayFields", serde_json::json!([field]));
                    }
                    _ => put("free", Value::Bool(true)),
                }
                "kn.tag-input"
            } else {
                match (self.kind, shown) {
                    (Kind::Choice, _) => {
                        put("options", options(&self.options));
                        "kn.choice-input"
                    }
                    (Kind::Boolean, _) => {
                        put(
                            "options",
                            options(&[
                                ("true".to_owned(), words.yes.clone()),
                                ("false".to_owned(), words.no.clone()),
                            ]),
                        );
                        "kn.choice-input"
                    }
                    (Kind::Reference, Some(field)) => {
                        put("collection", collection);
                        put("displayFields", serde_json::json!([field]));
                        "kn.record-input"
                    }
                    (kind, _) => {
                        put("maxLength", Value::from(TEXT_MAX));
                        if kind == Kind::Date {
                            put("placeholder", Value::from(words.date.as_str()));
                        }
                        "kn.text-input"
                    }
                }
            }
        };
        component(
            &self.node,
            key,
            Value::Object(props),
            empty_object(),
            catalog,
        )
    }

    /// The value in state now: `null` for none, [`Unusable`] for one the parameter does not take.
    pub(crate) fn value(&self, controller: &Controller) -> Result<Value, Unusable> {
        let state = |name: &str| controller.state_value(name).cloned().unwrap_or(Value::Null);
        if self.kind == Kind::DateRange {
            if let Value::String(key) = state(&self.part("Preset")) {
                return Ok(object([("preset", Value::from(key))]));
            }
            let (from, to) = (state(&self.part("From")), state(&self.part("To")));
            return Ok(if from.is_string() && to.is_string() {
                object([("from", from), ("to", to)])
            } else {
                Value::Null
            });
        }
        let one = |text: &str| self.one(text);
        match state(&self.state) {
            Value::Array(items) => {
                let values: Vec<Value> = items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(one)
                    .collect::<Result<_, _>>()?;
                Ok(if self.multiple {
                    if values.is_empty() {
                        Value::Null
                    } else {
                        Value::Array(values)
                    }
                } else {
                    values.into_iter().next().unwrap_or(Value::Null)
                })
            }
            Value::String(text) if !text.trim().is_empty() => one(&text),
            _ => Ok(Value::Null),
        }
    }

    /// One value from its text.
    fn one(&self, text: &str) -> Result<Value, Unusable> {
        let text = text.trim();
        if text.is_empty() || text.chars().count() as u64 > TEXT_MAX {
            return Err(Unusable);
        }
        match self.kind {
            Kind::Number => Decimal::parse(text).map(|number| Value::from(number.text())),
            Kind::Date => day(text).map(Value::from),
            Kind::Boolean => match text {
                "true" => Some(Value::Bool(true)),
                "false" => Some(Value::Bool(false)),
                _ => None,
            },
            Kind::Choice => self
                .options
                .iter()
                .any(|(value, _)| value == text)
                .then(|| Value::from(text)),
            Kind::Text | Kind::Reference => Some(Value::from(text)),
            Kind::DateRange => None,
        }
        .ok_or(Unusable)
    }

    /// The state entries that hold `value` (a parameter's value as a run takes it).
    pub(crate) fn writes(&self, value: &Value, env: &Env<'_>) -> Vec<(String, Value)> {
        if self.kind == Kind::DateRange {
            let key = str_of(value, "preset").and_then(preset);
            let (from, to) = match key {
                Some(preset) => crate::daterange::resolve_range(
                    &crate::daterange::Choice::Preset(preset),
                    env.now,
                    env.time_zone,
                    env.week_start,
                    true,
                )
                .map_or((Value::Null, Value::Null), |range| {
                    (Value::from(range.from), Value::from(range.to))
                }),
                None => (
                    value.get("from").cloned().unwrap_or(Value::Null),
                    value.get("to").cloned().unwrap_or(Value::Null),
                ),
            };
            return vec![
                (self.part("From"), from),
                (self.part("To"), to),
                (
                    self.part("Preset"),
                    key.and_then(|preset| preset.get("key"))
                        .cloned()
                        .unwrap_or(Value::Null),
                ),
            ];
        }
        let text = |value: &Value| match value {
            Value::String(text) => Some(text.clone()),
            Value::Bool(flag) => Some(flag.to_string()),
            Value::Number(_) => Decimal::from_json(value).map(|number| number.text()),
            _ => None,
        };
        let state = if self.list {
            Value::Array(match value {
                Value::Array(items) => items.iter().filter_map(text).map(Value::from).collect(),
                one => text(one).map(Value::from).into_iter().collect(),
            })
        } else {
            text(value).map_or(Value::Null, Value::from)
        };
        vec![(self.state.clone(), state)]
    }

    /// The value as its `p.<key>` text (R29); none is the empty text.
    pub(crate) fn address(&self, value: &Value) -> String {
        address_text(value)
    }

    /// The value a `p.<key>` text names.
    pub(crate) fn addressed(&self, text: &str) -> Result<Value, Unusable> {
        if text.is_empty() {
            return if self.required {
                Err(Unusable)
            } else {
                Ok(Value::Null)
            };
        }
        if self.kind == Kind::DateRange {
            if let Some((from, to)) = text.split_once("..") {
                let (from, to) = (day(from).ok_or(Unusable)?, day(to).ok_or(Unusable)?);
                return if from < to {
                    Ok(object([
                        ("from", Value::from(from)),
                        ("to", Value::from(to)),
                    ]))
                } else {
                    Err(Unusable)
                };
            }
            return preset(text)
                .map(|_| object([("preset", Value::from(text))]))
                .ok_or(Unusable);
        }
        if self.multiple {
            let items: Vec<Value> = text
                .split(',')
                .map(|item| self.one(&item.replace("%2C", ",").replace("%25", "%")))
                .collect::<Result<_, _>>()?;
            return if items.len() as u64 <= LIST_MAX {
                Ok(Value::Array(items))
            } else {
                Err(Unusable)
            };
        }
        self.one(text)
    }

    /// The default, so an unchanged value is told from a change.
    pub(crate) fn start(&self) -> Value {
        self.read(&self.default)
    }

    /// A value of the definition or of a run, as [`Param::value`] writes it.
    pub(crate) fn read(&self, value: &Value) -> Value {
        match value {
            Value::Object(range) => match range.get("preset").filter(|key| key.is_string()) {
                Some(key) => object([("preset", key.clone())]),
                None => object([
                    ("from", range.get("from").cloned().unwrap_or(Value::Null)),
                    ("to", range.get("to").cloned().unwrap_or(Value::Null)),
                ]),
            },
            Value::Null | Value::Array(_) if !self.multiple => match value {
                Value::Array(items) => items.first().cloned().unwrap_or(Value::Null),
                _ => Value::Null,
            },
            Value::Null => Value::Null,
            Value::Array(items) => Value::Array(items.iter().map(plain).collect()),
            one if self.multiple => Value::Array(vec![plain(one)]),
            one => plain_of(self.kind, one),
        }
    }
}

/// A `YYYY-MM-DD` that is a day.
fn day(text: &str) -> Option<String> {
    text.parse::<jiff::civil::Date>()
        .ok()
        .map(|day| day.to_string())
        .filter(|day| day == text)
}

/// A literal as [`Param::value`] writes it: a number as its text.
fn plain(value: &Value) -> Value {
    match value {
        Value::Number(_) => {
            Decimal::from_json(value).map_or(Value::Null, |number| Value::from(number.text()))
        }
        other => other.clone(),
    }
}

fn plain_of(kind: Kind, value: &Value) -> Value {
    match (kind, value) {
        (Kind::Number, Value::String(text)) => {
            Decimal::parse(text).map_or(Value::Null, |number| Value::from(number.text()))
        }
        _ => plain(value),
    }
}

/// The inputs' own words.
struct Words {
    yes: String,
    no: String,
    date: String,
}

/// The definition a report's page is drawn from: its layout under one [`KEY`] node, with an input
/// per parameter; and the open report. `None` for a page that is not one.
pub(crate) fn open(
    resource: &Value,
    catalog: &BTreeMap<String, Value>,
    env: &Env<'_>,
) -> Option<(Value, ReportState)> {
    let page = attribute(resource, "page");
    let layout = page.get("layout").filter(|layout| layout.is_object())?;
    let ids: BTreeSet<String> = walk_nodes(layout.get("nodes"))
        .iter()
        .filter_map(|node| str_of(node, "id").map(str::to_owned))
        .collect();
    let kept = layout
        .get("state")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut states = "p".to_owned();
    while kept.keys().any(|name| name.starts_with(&states)) {
        states.push('p');
    }
    let words = Words {
        yes: message(env, "blocks.report.yes", &[]),
        no: message(env, "blocks.report.no", &[]),
        date: message(env, "blocks.report.dateHint", &[]),
    };
    let mut state = kept;
    let mut params = Vec::new();
    let mut inputs = Vec::new();
    for (index, value) in list_of(page, "parameters").iter().enumerate() {
        let param = Param::of(value, index, &states, &ids)?;
        state.extend(param.states());
        inputs.push(param.input(value, catalog, &words));
        params.push(param);
    }
    let node = free("report-page", &ids);
    let root = component(
        &node,
        KEY,
        empty_object(),
        object([
            ("parameters", Value::Array(inputs)),
            (
                "children",
                layout
                    .get("nodes")
                    .cloned()
                    .unwrap_or_else(|| Value::Array(Vec::new())),
            ),
        ]),
        catalog,
    );
    let definition = object([
        ("schemaVersion", Value::from(1)),
        ("nodes", Value::Array(vec![root])),
        ("state", Value::Object(state)),
        (
            "sources",
            layout.get("sources").cloned().unwrap_or_else(empty_object),
        ),
        ("actions", empty_object()),
    ]);
    let state = ReportState {
        origin: Origin::Saved,
        embed: None,
        id: str_of(resource, "id")?.to_owned(),
        definition: None,
        first: Map::new(),
        options: None,
        summarized: false,
        base: None,
        next: None,
        resource: resource.clone(),
        node,
        params,
        result: None,
        received: None,
        forms: BTreeMap::new(),
        failed: None,
        sent: None,
        waiting: None,
        shown: Map::new(),
        opened: BTreeMap::new(),
    };
    Some((definition, state))
}

/// [`open`] for a page the host was given with its report's id or its definition (kn-dev spec p11/03
/// R7): nothing of it is read, and it starts with the values it came with.
pub(crate) fn given(
    given: &Value,
    catalog: &BTreeMap<String, Value>,
    env: &Env<'_>,
) -> Option<(Value, ReportState)> {
    let definition = given.get("definition").filter(|one| one.is_object());
    let id = str_of(given, "id").filter(|id| !id.is_empty());
    if id.is_some() == definition.is_some() {
        return None;
    }
    let resource = object([
        ("type", Value::from("reports")),
        ("id", Value::from(id.unwrap_or_default())),
        ("attributes", object([("page", given["page"].clone())])),
    ]);
    let (view, mut report) = open(&resource, catalog, env)?;
    report.origin = Origin::Given;
    report.definition = definition.cloned();
    report.first = given["parameters"].as_object().cloned().unwrap_or_default();
    Some((view, report))
}

/// The rows a card shows of a report's table.
const CARD_ROWS: usize = 5;

/// The nodes `named`, each with what it holds.
fn named_blocks(nodes: &[Value], named: &[Value], out: &mut Vec<Value>) {
    for node in nodes {
        if named.contains(&node["id"]) {
            out.push(node.clone());
        } else {
            for slot in node["slots"].as_object().into_iter().flat_map(Map::values) {
                named_blocks(slot.as_array().map_or(&[], Vec::as_slice), named, out);
            }
        }
    }
}

/// What a card shows of a layout (kn-dev spec p11/07 R9): its first figures with its first chart;
/// with neither its first table, which is then the `true`.
fn card_blocks(layout: &Value) -> (Vec<Value>, bool) {
    let nodes = walk_nodes(layout.get("nodes"));
    let is = |node: &&&Value, kind: &str| node["type"] == kind;
    let mut kept: Vec<Value> = nodes
        .iter()
        .skip_while(|node| !is(node, "kn.stat"))
        .take_while(|node| is(node, "kn.stat"))
        .chain(nodes.iter().find(|node| is(node, "kn.chart")))
        .map(|node| (*node).clone())
        .collect();
    let table = kept.is_empty();
    if table {
        kept.extend(
            nodes
                .iter()
                .find(|node| is(node, "kn.data-table") || is(node, "kn.pivot"))
                .map(|node| (*node).clone()),
        );
    }
    (kept, table)
}

/// [`open`] for a report on another page (kn-dev spec p11/07 R1): `{id, parameters, blocks?,
/// compact?, inputs?, maxAgeSeconds?}`. It starts with the values it came with.
pub(crate) fn embedded(
    resource: &Value,
    embed: &Value,
    catalog: &BTreeMap<String, Value>,
    env: &Env<'_>,
) -> Option<(Value, ReportState)> {
    let mut resource = resource.clone();
    let layout = &mut resource["attributes"]["page"]["layout"];
    let mut cut = None;
    if let Some(named) = embed.get("blocks").and_then(Value::as_array) {
        let mut kept = Vec::new();
        named_blocks(list_of(layout, "nodes"), named, &mut kept);
        layout["nodes"] = Value::Array(kept);
    } else if embed["compact"] == true && layout.is_object() {
        let (kept, table) = card_blocks(layout);
        layout["nodes"] = Value::Array(kept);
        cut = table.then_some(CARD_ROWS);
    }
    let (mut view, mut report) = open(&resource, catalog, env)?;
    if embed["inputs"] != true {
        view["nodes"][0]["slots"]["parameters"] = Value::Array(Vec::new());
    }
    report.first = embed["parameters"].as_object().cloned().unwrap_or_default();
    report.embed = Some(Embed {
        max_age: embed["maxAgeSeconds"].as_u64(),
        rows: cut,
        ..Embed::default()
    });
    Some((view, report))
}

// ---- a result's texts ----

/// A key's value in words: the server's label, a time bucket by its unit, else by its type.
pub(crate) fn key_label(column: &Value, key: &Value, env: &Env<'_>) -> String {
    let say = |key: &str, values: &[(&str, Value)]| message(env, key, values);
    DataWords::new(&say, env.time_zone, env.locale).key_label(column, key)
}

/// A message by its key, with its values.
type Say<'a> = dyn Fn(&str, &[(&str, Value)]) -> String + 'a;

/// What a dataset's texts need: the messages, the zone and the host's formatter.
pub(crate) struct DataWords<'a> {
    say: &'a Say<'a>,
    time_zone: &'a str,
    locale: &'a dyn Locale,
}

impl<'a> DataWords<'a> {
    pub(crate) fn new(say: &'a Say<'a>, time_zone: &'a str, locale: &'a dyn Locale) -> Self {
        Self {
            say,
            time_zone,
            locale,
        }
    }

    pub(crate) fn key_label(&self, column: &Value, key: &Value) -> String {
        if str_of(key, "state") == Some("noAccess") {
            return (self.say)("blocks.report.key.noAccess", &[]);
        }
        if let Some(label) = str_of(key, "label") {
            return label.to_owned();
        }
        let value = &key["value"];
        if value.is_null() {
            return (self.say)("blocks.report.key.empty", &[]);
        }
        if let Some(unit) = column.get("bucket").and_then(Value::as_str) {
            let text = value.as_str().unwrap_or_default();
            // The key is the period's start where the run cut it, which may be another zone than
            // the page's: a day or longer is named by the date it is written with.
            let start = match unit {
                "minute" | "hour" => text,
                _ => text.split_once('T').map_or(text, |(day, _)| day),
            };
            return crate::normalize::bucket_label(start, unit, self.time_zone, self.locale);
        }
        self.datum_text(column, value)
    }

    fn datum_text(&self, column: &Value, datum: &Value) -> String {
        match datum {
            Value::Null => format_value(&Value::Null, None, self.time_zone, self.locale),
            Value::Bool(true) => (self.say)("blocks.report.yes", &[]),
            Value::Bool(false) => (self.say)("blocks.report.no", &[]),
            Value::Array(items) => items
                .iter()
                .map(|item| item.as_str().unwrap_or_default())
                .collect::<Vec<_>>()
                .join(", "),
            _ => format_value(
                &number_of(datum),
                format_of(column, datum)
                    .or_else(|| Some(object([("kind", Value::from("text"))])))
                    .as_ref(),
                self.time_zone,
                self.locale,
            ),
        }
    }

    /// What a finished dataset says about itself: what was hidden, and its notes.
    pub(crate) fn notes(&self, found: &Value) -> Vec<String> {
        let mut lines = Vec::new();
        for (name, key) in [
            ("rows", "blocks.report.hidden.rows"),
            ("columns", "blocks.report.hidden.columns"),
            ("values", "blocks.report.hidden.values"),
        ] {
            let count = found["hidden"][name].as_u64().unwrap_or(0);
            if count > 0 {
                lines.push((self.say)(key, &[("count", Value::from(count))]));
            }
        }
        for note in list_of(found, "notes").iter().filter_map(Value::as_str) {
            let key = match note {
                "RELATED_RECORDS_NOT_ALL_READABLE" => "blocks.report.note.related",
                "COMPARISON_LEFT_OUT" => "blocks.report.note.comparison",
                "CURRENCIES_MIXED" => "blocks.report.note.currencies",
                _ => continue,
            };
            lines.push((self.say)(key, &[]));
        }
        if found["more"] == true {
            lines.push((self.say)(
                "blocks.report.note.more",
                &[("count", Value::from(list_of(found, "rows").len()))],
            ));
        }
        lines
    }

    /// Why a dataset did not run; `None` when it did.
    pub(crate) fn stopped(&self, found: &Value) -> Option<String> {
        let key = match str_of(found, "status") {
            Some("ok") => return None,
            Some("timedOut") => "blocks.report.stopped.timedOut",
            Some("noAccess") => "blocks.report.stopped.noAccess",
            Some("tooLarge") => "blocks.report.stopped.tooLarge",
            _ => "blocks.report.stopped.refused",
        };
        Some((self.say)(key, &[]))
    }
}

/// A figure's format: its column's own, with the amount's currency.
fn format_of(column: &Value, datum: &Value) -> Option<Value> {
    let mut format = column
        .get("format")
        .filter(|format| format.is_object())
        .cloned();
    match str_of(column, "type") {
        Some("money") => {
            let mut money = format.unwrap_or_else(|| object([("kind", Value::from("currency"))]));
            if let Some(currency) = str_of(datum, "currency") {
                money["currency"] = Value::from(currency);
            }
            // An amount without its currency is a plain number.
            if str_of(&money, "kind") == Some("currency") && str_of(&money, "currency").is_none() {
                money = object([("kind", Value::from("number"))]);
            }
            format = Some(money);
        }
        Some(kind @ ("date" | "datetime")) if format.is_none() => {
            format = Some(object([("kind", Value::from(kind))]));
        }
        Some("number") if format.is_none() => {
            format = Some(object([("kind", Value::from("number"))]));
        }
        _ => {}
    }
    format
}

/// A figure as a number a block reads: an amount's text, else the datum itself.
pub(crate) fn number_of(datum: &Value) -> Value {
    datum
        .get("amount")
        .cloned()
        .unwrap_or_else(|| datum.clone())
}

/// A figure in words.
pub(crate) fn datum_text(column: &Value, datum: &Value, env: &Env<'_>) -> String {
    let say = |key: &str, values: &[(&str, Value)]| message(env, key, values);
    DataWords::new(&say, env.time_zone, env.locale).datum_text(column, datum)
}

/// `value` against what it was, in words with its direction (R37, R39): the percent, or the
/// difference when there was nothing before. `None` when one is no number.
pub(crate) fn change(column: &Value, now: &Value, before: &Value, env: &Env<'_>) -> Option<Value> {
    if str_of(now, "currency") != str_of(before, "currency") {
        return None;
    }
    let (value, previous) = (number_of(now), number_of(before));
    let delta = crate::models::stat::stat_delta(&value, &previous, "percent", "none");
    let trend = str_of(&delta, "trend")?.to_owned();
    let sign = if trend == "up" { "+" } else { "" };
    let text = match str_of(&delta, "percentText") {
        Some(percent) => {
            let format = serde_json::json!({"kind": "percent", "scale": "points", "digits": 1});
            format_value(
                &Value::from(percent),
                Some(&format),
                env.time_zone,
                env.locale,
            )
        }
        None => format_value(
            &delta["absolute"],
            format_of(column, now).as_ref(),
            env.time_zone,
            env.locale,
        ),
    };
    Some(object([
        ("text", Value::from(format!("{sign}{text}"))),
        ("trend", Value::from(trend)),
        ("tone", Value::from("neutral")),
    ]))
}

// ---- the block form (R41) ----

fn keys_of(columns: &[Value], member: &Value, env: &Env<'_>, out: &mut Map<String, Value>) {
    let keys = list_of(member, "keys");
    let other = str_of(member, "kind") == Some("other");
    for (index, column) in columns.iter().enumerate() {
        let Some(name) = str_of(column, "key") else {
            continue;
        };
        let entry = match keys.get(index) {
            Some(key) => {
                let state = str_of(key, "state");
                let mut entry = object([
                    ("value", number_of(&key["value"])),
                    ("label", Value::from(key_label(column, key, env))),
                ]);
                if let Some(state) = state {
                    entry["value"] = Value::from(format!("${state}"));
                    entry["state"] = Value::from(state);
                }
                entry
            }
            // The one group that stands for the rest: its key is no record's value.
            None if other && index == keys.len() => object([
                ("value", Value::from("$other")),
                (
                    "label",
                    Value::from(message(env, "blocks.report.key.other", &[])),
                ),
                ("state", Value::from("other")),
            ]),
            None => object([("value", Value::Null), ("label", Value::from(""))]),
        };
        out.insert(name.to_owned(), entry);
    }
}

fn values_of(values: &[Value], cells: &[Value], out: &mut Map<String, Value>) {
    let mut previous = Map::new();
    for (index, column) in values.iter().enumerate() {
        let Some(name) = str_of(column, "key") else {
            continue;
        };
        let cell = cells.get(index).unwrap_or(&Value::Null);
        out.insert(name.to_owned(), number_of(&cell["value"]));
        if let Some(before) = cell.get("previous") {
            previous.insert(name.to_owned(), number_of(before));
        }
    }
    out.insert("previous".to_owned(), Value::Object(previous));
}

/// Whether a row or column is a group at the last key: what a block reads (no subtotal, no total;
/// with no key at all, the one there is).
fn whole(member: &Value, depth: usize) -> bool {
    match str_of(member, "kind") {
        Some("group") => list_of(member, "keys").len() == depth,
        Some("other") => depth > 0,
        Some("total") => depth == 0,
        _ => false,
    }
}

/// A dataset as a block reads it: `{rows, total}`.
pub(crate) fn block_form(dataset: &Value, env: &Env<'_>) -> Value {
    if str_of(dataset, "kind") == Some("records") {
        let fields = list_of(dataset, "fields");
        let rows = list_of(dataset, "rows")
            .iter()
            .map(|row| {
                let member = object([
                    ("kind", Value::from("group")),
                    ("keys", row.get("cells").cloned().unwrap_or(Value::Null)),
                ]);
                let mut out = Map::new();
                keys_of(fields, &member, env, &mut out);
                out.entry("id").or_insert_with(|| row["id"].clone());
                Value::Object(out)
            })
            .collect();
        return object([("rows", Value::Array(rows)), ("total", empty_object())]);
    }
    let (row_keys, column_keys, values) = (
        list_of(dataset, "rowKeys"),
        list_of(dataset, "columnKeys"),
        list_of(dataset, "values"),
    );
    let columns = list_of(dataset, "columns");
    let cells = list_of(dataset, "cells");
    let at = |row: usize, column: usize| -> &[Value] {
        cells
            .get(row)
            .and_then(|row| row.get(column))
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    };
    let mut rows = Vec::new();
    let mut total = empty_object();
    for (r, row) in list_of(dataset, "rows").iter().enumerate() {
        for (c, column) in columns.iter().enumerate() {
            if str_of(row, "kind") == Some("total") && str_of(column, "kind") == Some("total") {
                let mut out = Map::new();
                values_of(values, at(r, c), &mut out);
                total = Value::Object(out);
            }
            if !whole(row, row_keys.len()) || !whole(column, column_keys.len()) {
                continue;
            }
            // A pair the data never had is no group.
            if at(r, c).iter().all(Value::is_null)
                && !(row_keys.is_empty() && column_keys.is_empty())
            {
                continue;
            }
            let mut out = Map::new();
            keys_of(row_keys, row, env, &mut out);
            keys_of(column_keys, column, env, &mut out);
            values_of(values, at(r, c), &mut out);
            out.entry("id")
                .or_insert_with(|| Value::from(format!("{r}-{c}")));
            rows.push(Value::Object(out));
        }
    }
    object([("rows", Value::Array(rows)), ("total", total)])
}

// ---- what a block of the page shows ----

/// The dataset a source of kind `report` names.
pub(crate) fn dataset_of<'a>(controller: &'a Controller, source: &str) -> Option<&'a str> {
    controller
        .source_map()
        .get(source)
        .filter(|source| str_of(source, "kind") == Some("report"))
        .and_then(|source| str_of(source, "dataset"))
}

/// What a block says about its data (R36, `render-tree.v1` `report`): `None` when there is
/// nothing to say. The words name no field.
pub(crate) fn said(controller: &Controller, env: &Env<'_>, sources: &[String]) -> Option<Value> {
    let report = controller.report.as_ref()?;
    let dataset = sources
        .iter()
        .find_map(|name| dataset_of(controller, name))?;
    let stopped = |text: String, action: Option<String>| {
        object([
            ("lines", Value::Array(Vec::new())),
            (
                "stopped",
                object([
                    ("text", Value::from(text)),
                    ("action", action.map_or(Value::Null, Value::from)),
                ]),
            ),
        ])
    };
    if report.result.is_none() {
        return report
            .failed
            .is_some()
            .then(|| stopped(message(env, "blocks.report.stopped.failed", &[]), None));
    }
    let Some(found) = report.dataset(dataset) else {
        return Some(stopped(
            message(env, "blocks.report.stopped.failed", &[]),
            None,
        ));
    };
    let say = |key: &str, values: &[(&str, Value)]| message(env, key, values);
    let words = DataWords::new(&say, env.time_zone, env.locale);
    if let Some(text) = words.stopped(found) {
        // Only a saved report runs in the background.
        let again = str_of(found, "status") == Some("timedOut")
            && !env.read_only
            && report.definition.is_none();
        let action = again.then(|| message(env, "blocks.report.background", &[]));
        return Some(stopped(text, action));
    }
    let lines: Vec<Value> = words.notes(found).into_iter().map(Value::from).collect();
    // A report on another page says it once, under its blocks (kn-dev spec p11/07 R1).
    if lines.is_empty() || report.embed.is_some() {
        return None;
    }
    Some(object([
        ("lines", Value::Array(lines)),
        ("stopped", Value::Null),
    ]))
}

/// What the data sets of the drawn blocks say of themselves, each line once (kn-dev spec p11/07
/// R1): what was hidden is added up.
pub(crate) fn said_once(controller: &Controller, env: &Env<'_>) -> Vec<String> {
    let Some(report) = controller.report.as_ref() else {
        return Vec::new();
    };
    let mut read = BTreeSet::new();
    for node in walk_nodes(controller.definition.get("nodes")) {
        let own = str_of(&node["props"], "source").map(str::to_owned);
        for source in controller.sources_of(node).into_iter().chain(own) {
            read.extend(dataset_of(controller, &source).map(str::to_owned));
        }
    }
    let mut all = object([("notes", Value::Array(Vec::new())), ("rows", Value::Null)]);
    for dataset in read.iter().filter_map(|key| report.dataset(key)) {
        for name in ["rows", "columns", "values"] {
            let count = |from: &Value| from["hidden"][name].as_u64().unwrap_or(0);
            let sum = count(&all) + count(dataset);
            all["hidden"][name] = Value::from(sum);
        }
        for note in list_of(dataset, "notes") {
            if let Some(notes) = all["notes"].as_array_mut()
                && !notes.contains(note)
            {
                notes.push(note.clone());
            }
        }
        if dataset["more"] == true {
            all["more"] = Value::Bool(true);
        }
    }
    let say = |key: &str, values: &[(&str, Value)]| message(env, key, values);
    DataWords::new(&say, env.time_zone, env.locale).notes(&all)
}

/// A value column of a dataset with the currency its figures share, as a block's `format`.
fn value_format(dataset: &Value, key: &str) -> Option<Value> {
    let index = list_of(dataset, "values")
        .iter()
        .position(|column| str_of(column, "key") == Some(key))?;
    let column = &list_of(dataset, "values")[index];
    let sample = list_of(dataset, "cells")
        .iter()
        .flat_map(|row| row.as_array().into_iter().flatten())
        .filter_map(|cell| cell.get(index).map(|cell| &cell["value"]))
        .find(|value| !value.is_null())
        .unwrap_or(&Value::Null);
    format_of(column, sample)
}

fn key_column<'a>(dataset: &'a Value, key: &str) -> Option<&'a Value> {
    ["rowKeys", "columnKeys", "fields"]
        .iter()
        .flat_map(|name| list_of(dataset, name))
        .find(|column| str_of(column, "key") == Some(key))
}

/// Whether the first value a chart draws adds up (kn-dev spec p11/04 R27): the server says so of a
/// report's; `None` over any other source.
pub(crate) fn additive_of(controller: &Controller, props: &Map<String, Value>) -> Option<bool> {
    let dataset = dataset_of(controller, props.get("source")?.as_str()?)?;
    let dataset = controller.report.as_ref()?.dataset(dataset)?;
    let value = props.get("measures")?.get(0)?["value"].as_array()?.last()?;
    let column = list_of(dataset, "values")
        .iter()
        .find(|column| &column["key"] == value)?;
    Some(column["additive"] == true)
}

/// The bucket of the key a chart's `x` reads, when it is one of time.
pub(crate) fn bucket_of(controller: &Controller, props: &Map<String, Value>) -> Option<String> {
    let dataset = dataset_of(controller, props.get("source")?.as_str()?)?;
    let key = props.get("x")?.get(0)?.as_str()?;
    key_column(controller.report.as_ref()?.dataset(dataset)?, key)?["bucket"]
        .as_str()
        .map(str::to_owned)
}

/// A block's props with what its report's columns say and its author did not: each figure's
/// format (with its currency) and each key's label. `None` when nothing is added.
pub(crate) fn with_columns(
    controller: &Controller,
    node: &Value,
    key: &str,
    props: &Map<String, Value>,
) -> Option<Map<String, Value>> {
    let report = controller.report.as_ref()?;
    let first = |path: &Value| path.get(0).and_then(Value::as_str).map(str::to_owned);
    let mut out = props.clone();
    if key == "kn.stat" {
        let bound = &node["props"]["value"];
        let dataset = report.dataset(dataset_of(controller, str_of(bound, "$source")?)?)?;
        if props.contains_key("format") {
            return None;
        }
        let value = bound["path"].as_array()?.last()?.as_str()?;
        out.insert("format".to_owned(), value_format(dataset, value)?);
        return Some(out);
    }
    let dataset = report.dataset(dataset_of(controller, props.get("source")?.as_str()?)?)?;
    match key {
        "kn.chart" => {
            for (path, label) in [("x", "xLabel"), ("seriesBy", "seriesLabel")] {
                if !out.contains_key(label)
                    && let Some(name) = props.get(path).and_then(first)
                    && !(path == "x" && props.get("xType").and_then(Value::as_str) == Some("time"))
                {
                    out.insert(label.to_owned(), serde_json::json!([name, "label"]));
                }
            }
            for measure in out.get_mut("measures")?.as_array_mut()? {
                if measure.get("format").is_none()
                    && let Some(name) = measure["value"]
                        .as_array()
                        .and_then(|path| path.last())
                        .and_then(Value::as_str)
                    && let Some(format) = value_format(dataset, name)
                {
                    measure["format"] = format;
                }
            }
        }
        "kn.data-table" => {
            for column in out.get_mut("columns")?.as_array_mut()? {
                let Some(name) = first(&column["path"]) else {
                    continue;
                };
                let read = column["path"].as_array().map_or(0, Vec::len);
                if column.get("format").is_some() {
                    continue;
                }
                let format = match key_column(dataset, &name) {
                    // A label is already words.
                    Some(_) if column["path"][1] == "label" || read < 2 => {
                        if read < 2 {
                            column["path"] = serde_json::json!([name, "label"]);
                        }
                        Some(object([("kind", Value::from("text"))]))
                    }
                    Some(own) => format_of(own, &Value::Null),
                    None => {
                        let value = column["path"]
                            .as_array()
                            .and_then(|path| path.last())
                            .and_then(Value::as_str);
                        value.and_then(|value| value_format(dataset, value))
                    }
                };
                if let Some(format) = format {
                    column["format"] = format;
                }
            }
        }
        _ => return None,
    }
    Some(out)
}

/// A chosen value as the text the report's address holds (R29).
pub fn address_text(value: &Value) -> String {
    match value {
        Value::Object(range) => match range.get("preset").and_then(Value::as_str) {
            Some(key) => key.to_owned(),
            None => format!(
                "{}..{}",
                range
                    .get("from")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
                range.get("to").and_then(Value::as_str).unwrap_or_default()
            ),
        },
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .map(|item| item.replace('%', "%25").replace(',', "%2C"))
            .collect::<Vec<_>>()
            .join(","),
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        _ => String::new(),
    }
}

/// The `p.` members of a query.
pub(crate) fn addressed(query: &Map<String, Value>) -> impl Iterator<Item = (&str, &str)> {
    query
        .iter()
        .filter_map(|(name, value)| Some((name.strip_prefix(PREFIX)?, value.as_str()?)))
}

#[cfg(test)]
#[path = "report_tests.rs"]
mod tests;
