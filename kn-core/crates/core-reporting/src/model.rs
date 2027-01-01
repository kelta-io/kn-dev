//! The definition (kn-dev spec p11/01 R1–R17): `report.v1` read from JSON into types, every
//! format problem at its pointer. The schema `report.v1.schema.json` is the format's reference;
//! `model::tests` checks that this reader and the schema admit the same documents.
//!
//! The reader knows no collection: names are judged by [`crate::check`].

use std::collections::{BTreeMap, BTreeSet};

use core_query::aggregate::buckets::Unit;
use core_query::report::Function;
use serde_json::{Map, Value};

use crate::problem::{Problem, token};

/// The most datasets, parameters, keys and so on (the schema's bounds).
mod most {
    pub(super) const DATASETS: usize = 8;
    pub(super) const PARAMETERS: usize = 20;
    pub(super) const OPTIONS: usize = 100;
    pub(super) const ROWS: usize = 4;
    pub(super) const COLUMNS: usize = 2;
    pub(super) const VALUES: usize = 20;
    pub(super) const FIELDS: usize = 30;
    pub(super) const SORT: usize = 5;
    pub(super) const EDGES: usize = 50;
    pub(super) const IN: usize = 200;
    pub(super) const MEMBERS: usize = 4;
    pub(super) const DEPTH: usize = 3;
    pub(super) const CONDITIONS: usize = 50;
    pub(super) const BLOCKS: usize = 60;
}

/// A definition as far as it could be read.
#[derive(Clone, Debug, Default)]
pub struct Definition {
    /// The parameters.
    pub parameters: Vec<Parameter>,
    /// The datasets.
    pub datasets: Vec<Dataset>,
    /// The keys of parameters that could not be read, so a use of one is no second problem.
    pub broken_parameters: BTreeSet<String>,
    /// The keys of datasets that could not be read.
    pub broken_datasets: BTreeSet<String>,
    /// How the page is drawn (kn-dev spec p11/02 R24); `None` when the core decides.
    pub layout: Option<Vec<Node>>,
    /// A few sentences about the figures (kn-dev spec p11/03 R29); `None` when the report has none.
    pub summary: Option<Summary>,
    /// How it is printed (kn-dev spec p11/05 R1); `None` when the report does not say.
    pub paper: Option<Paper>,
}

/// How a report is printed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Paper {
    /// `A4`, `LETTER`, `A3` or `LEGAL`; `None` for the workspace's.
    pub size: Option<String>,
    /// Lying down.
    pub landscape: bool,
    /// The blocks that start a page.
    pub break_before: Vec<String>,
}

/// The sheets a report is printed on.
pub const SIZES: [&str; 4] = ["A4", "LETTER", "A3", "LEGAL"];

impl Node {
    /// Whether the block `id` is this one or stands in it.
    fn holds(&self, id: &str) -> bool {
        self.id == id || self.slots.values().flatten().any(|node| node.holds(id))
    }
}

/// What a report says about its summary.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// Whether it wants one.
    pub enabled: bool,
    /// What to look at, in the author's words.
    pub instructions: Option<String>,
    /// Only these datasets; every one for `None`.
    pub datasets: Option<Vec<String>>,
}

/// One block of the layout.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// Its pointer.
    pub pointer: String,
    /// Its id.
    pub id: String,
    /// The block.
    pub kind: String,
    /// The block's version.
    pub version: String,
    /// Its properties, as written.
    pub props: Map<String, Value>,
    /// What it holds.
    pub slots: BTreeMap<String, Vec<Node>>,
}

/// A label: text, a `$message` key, or a field's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Label {
    /// Text.
    Text(String),
    /// A `core.ui-messages` key.
    Message(String),
}

/// A parameter's type (R10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParameterType {
    /// `dateRange`.
    DateRange,
    /// `date`.
    Date,
    /// `number`.
    Number,
    /// `text`.
    Text,
    /// `boolean`.
    Boolean,
    /// `choice`.
    Choice,
    /// `reference`.
    Reference,
}

/// What a reader may choose.
#[derive(Clone, Debug)]
pub struct Parameter {
    /// Its pointer.
    pub pointer: String,
    /// Its key.
    pub key: String,
    /// Its type.
    pub kind: ParameterType,
    /// Its label.
    pub label: Label,
    /// A run needs a value.
    pub required: bool,
    /// It takes a list.
    pub multiple: bool,
    /// A `choice`'s own options.
    pub options: Vec<(String, Option<Label>)>,
    /// A `choice`'s picklist: the collection and the field.
    pub field: Option<(String, String)>,
    /// A `reference`'s collection.
    pub collection: Option<String>,
    /// The value used when the reader gives none.
    pub default: Option<Value>,
}

/// One table asked for.
#[derive(Clone, Debug)]
pub struct Dataset {
    /// Its pointer.
    pub pointer: String,
    /// Its key.
    pub key: String,
    /// Its title.
    pub title: Option<String>,
    /// What it is.
    pub body: Body,
}

/// A dataset's kind.
#[derive(Clone, Debug)]
pub enum Body {
    /// Records counted and measured per group.
    Groups(Groups),
    /// Rows of one collection.
    Records(Records),
    /// Datasets put side by side.
    Blend(Blend),
}

/// R3.
#[derive(Clone, Debug)]
pub struct Groups {
    /// The root.
    pub collection: String,
    /// The filter.
    pub filter: Option<Filter>,
    /// The row keys, outermost first.
    pub rows: Vec<Key>,
    /// The column keys.
    pub columns: Vec<Key>,
    /// The values.
    pub values: Vec<ValueDef>,
    /// The comparison.
    pub compare: Option<Compare>,
    /// The order.
    pub sort: Vec<Sort>,
    /// The limit.
    pub limit: Option<Limit>,
    /// The totals.
    pub totals: Totals,
    /// The columns of the records behind a figure (kn-dev spec p11/02 R30), each with its pointer.
    pub drill: Option<Vec<(String, String)>>,
}

/// R14.
#[derive(Clone, Debug)]
pub struct Records {
    /// The root.
    pub collection: String,
    /// The filter.
    pub filter: Option<Filter>,
    /// The fields.
    pub fields: Vec<Key>,
    /// The order, by field key.
    pub sort: Vec<Sort>,
    /// The most rows.
    pub limit: Option<u64>,
}

/// R15.
#[derive(Clone, Debug)]
pub struct Blend {
    /// The member datasets.
    pub of: Vec<String>,
    /// The matched row keys, one per member each.
    pub on: Vec<Vec<String>>,
    /// Only the rows of the first member.
    pub first_only: bool,
    /// The values.
    pub values: Vec<ValueDef>,
}

/// One key, or one field of a detail list.
#[derive(Clone, Debug)]
pub struct Key {
    /// Its pointer.
    pub pointer: String,
    /// Its key.
    pub key: String,
    /// The path.
    pub field: String,
    /// Its label.
    pub label: Option<Label>,
    /// Its format.
    pub format: Option<Value>,
    /// Its bucket.
    pub bucket: Option<Bucket>,
}

/// How a key is cut (R5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bucket {
    /// A calendar unit.
    Unit(Unit),
    /// The smallest unit that fits.
    Auto,
    /// Rising numbers, as canonical text.
    Edges(Vec<String>),
}

/// One value (R6).
#[derive(Clone, Debug)]
pub struct ValueDef {
    /// Its pointer.
    pub pointer: String,
    /// Its key.
    pub key: String,
    /// Its label.
    pub label: Option<Label>,
    /// Its format.
    pub format: Option<Value>,
    /// What it is.
    pub what: What,
}

/// What a value is.
#[derive(Clone, Debug)]
pub enum What {
    /// A function of the records.
    Function {
        /// The function.
        function: Function,
        /// The measured path; `None` for a count.
        field: Option<String>,
        /// The value's own filter.
        filter: Option<Filter>,
    },
    /// A metric's name.
    Metric(String),
    /// A calculation.
    Calc(Calc),
    /// A blend's value: a member dataset and its value.
    From {
        /// The member.
        dataset: String,
        /// Its value.
        value: String,
    },
}

/// A calculation (R12).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Calc {
    /// A formula over the other values' keys.
    Expression(String),
    /// A part of the row, the column or the table.
    ShareOf(String, Of),
    /// The sum so far.
    RunningTotal(String),
    /// The value less its comparison value.
    Change(String),
    /// The change as a part of the comparison value.
    ChangeRatio(String),
    /// The place among the row's siblings.
    Rank(String),
    /// The average of this and the cells before it.
    MovingAverage(String, usize),
}

impl Calc {
    /// The function's name; `expression` for a formula.
    pub fn name(&self) -> &'static str {
        match self {
            Calc::Expression(_) => "expression",
            Calc::ShareOf(..) => "shareOf",
            Calc::RunningTotal(_) => "runningTotal",
            Calc::Change(_) => "change",
            Calc::ChangeRatio(_) => "changeRatio",
            Calc::Rank(_) => "rank",
            Calc::MovingAverage(..) => "movingAverage",
        }
    }

    /// The value a function reads; `None` for a formula.
    pub fn operand(&self) -> Option<&str> {
        match self {
            Calc::Expression(_) => None,
            Calc::ShareOf(value, _)
            | Calc::RunningTotal(value)
            | Calc::Change(value)
            | Calc::ChangeRatio(value)
            | Calc::Rank(value)
            | Calc::MovingAverage(value, _) => Some(value),
        }
    }

    /// Whether the answer depends on the order of the rows or columns.
    pub fn follows_order(&self) -> bool {
        matches!(self, Calc::RunningTotal(_) | Calc::MovingAverage(..))
    }
}

/// What a share is a share of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Of {
    /// The row.
    Row,
    /// The column.
    Column,
    /// The table.
    Total,
}

/// A comparison (R11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compare {
    /// The range before.
    Previous,
    /// A year before.
    PreviousYear,
}

/// One order term.
#[derive(Clone, Debug)]
pub struct Sort {
    /// Its pointer.
    pub pointer: String,
    /// A row key, a value, or a detail list's field key.
    pub by: String,
    /// Largest first.
    pub descending: bool,
}

/// R16.
#[derive(Clone, Copy, Debug)]
pub struct Limit {
    /// How many groups of the outermost row key.
    pub rows: u64,
    /// One more row for the rest.
    pub other: bool,
}

/// R17.
#[derive(Clone, Copy, Debug, Default)]
pub struct Totals {
    /// A last row.
    pub rows: bool,
    /// A last column.
    pub columns: bool,
    /// A row after each outer group.
    pub subtotals: bool,
}

/// R9.
#[derive(Clone, Debug)]
pub enum Filter {
    /// Every part.
    All(Vec<Filter>),
    /// One part.
    Any(Vec<Filter>),
    /// One condition.
    Condition(Condition),
}

/// One condition.
#[derive(Clone, Debug)]
pub struct Condition {
    /// Its pointer.
    pub pointer: String,
    /// The path.
    pub field: String,
    /// The operator, as written; `within` too.
    pub op: String,
    /// The value.
    pub value: Operand,
}

/// A condition's value.
#[derive(Clone, Debug, PartialEq)]
pub enum Operand {
    /// Text, a number or a boolean.
    One(Value),
    /// A list of them.
    Many(Vec<Value>),
    /// A date range.
    Range(DateRange),
    /// A parameter's value.
    Param(String),
    /// A relative value (`relative-value.v1`).
    Relative(Value),
}

/// A range of dates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DateRange {
    /// A key of `date-range-presets.json`.
    Preset(String),
    /// `[from, to)`.
    Custom {
        /// The start.
        from: String,
        /// The exclusive end.
        to: String,
    },
}

impl DateRange {
    /// The range `value` holds; `None` when it is none.
    pub fn read(value: &Value) -> Option<DateRange> {
        let map = value.as_object()?;
        let text = |name: &str| map.get(name).and_then(Value::as_str);
        match (map.len(), text("preset"), text("from"), text("to")) {
            (1, Some(preset), _, _) => {
                core_query::metrics::range::preset(preset).map(|_| DateRange::Preset(preset.to_owned()))
            }
            (2, _, Some(from), Some(to)) => {
                let (start, end) = (moment(from)?, moment(to)?);
                (start < end).then(|| DateRange::Custom {
                    from: from.to_owned(),
                    to: to.to_owned(),
                })
            }
            _ => None,
        }
    }
}

/// A date or an instant, comparable: a date is its midnight in UTC.
fn moment(text: &str) -> Option<jiff::Timestamp> {
    if let Ok(instant) = text.parse::<jiff::Timestamp>() {
        return Some(instant);
    }
    // A strict `YYYY-MM-DD`: jiff also reads a date out of a longer text.
    let date: jiff::civil::Date = text.parse().ok().filter(|_| text.len() == 10)?;
    date.to_zoned(jiff::tz::TimeZone::UTC).ok().map(|z| z.timestamp())
}

/// Reads a definition, and every problem of its format.
pub fn read(definition: &Value) -> (Definition, Vec<Problem>) {
    let mut reader = Reader { problems: Vec::new() };
    let definition = reader.definition(definition);
    (definition, reader.problems)
}

struct Reader {
    problems: Vec<Problem>,
}

/// An object being read: its members and where it is.
struct At<'v> {
    map: &'v Map<String, Value>,
    pointer: String,
}

impl At<'_> {
    fn to(&self, name: &str) -> String {
        format!("{}/{}", self.pointer, token(name))
    }
}

/// `^[a-z][A-Za-z0-9_]{0,39}$`.
fn is_key(text: &str) -> bool {
    text.len() <= 40
        && text.starts_with(|c: char| c.is_ascii_lowercase())
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `^[a-zA-Z][a-zA-Z0-9_]*(\.[a-zA-Z][a-zA-Z0-9_]*)*$`.
fn is_path(text: &str) -> bool {
    text.len() <= 400
        && text.split('.').all(|part| {
            part.starts_with(|c: char| c.is_ascii_alphabetic())
                && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}

/// `<major>.<minor>.<patch>`, no leading zero.
fn is_version(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|part| {
            !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) && (*part == "0" || !part.starts_with('0'))
        })
}

/// `$message` keys: `^[a-z][a-zA-Z0-9]*(\.[a-zA-Z0-9-]+)+$`.
fn is_message(text: &str) -> bool {
    let mut parts = text.split('.');
    let first = parts.next().unwrap_or_default();
    let rest: Vec<&str> = parts.collect();
    text.len() <= 120
        && first.starts_with(|c: char| c.is_ascii_lowercase())
        && first.chars().all(|c| c.is_ascii_alphanumeric())
        && !rest.is_empty()
        && rest
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
}

fn scalar(value: &Value) -> bool {
    matches!(value, Value::String(_) | Value::Number(_) | Value::Bool(_))
}

fn length(text: &str) -> usize {
    text.chars().count()
}

impl Reader {
    fn report(&mut self, pointer: impl Into<String>, code: &'static str, names: &[(&str, &str)]) {
        self.problems.push(Problem::new(pointer, code, names));
    }

    fn invalid(&mut self, pointer: impl Into<String>, expected: &str) {
        self.report(pointer, "REPORT_MEMBER_INVALID", &[("expected", expected)]);
    }

    /// `value` as an object with only `allowed` members and every one of `required`.
    fn object<'v>(&mut self, value: &'v Value, pointer: &str, allowed: &[&str], required: &[&str]) -> Option<At<'v>> {
        let Some(map) = value.as_object() else {
            self.invalid(pointer, "an object");
            return None;
        };
        for name in map.keys().filter(|name| !allowed.contains(&name.as_str())) {
            self.report(
                format!("{pointer}/{}", token(name)),
                "REPORT_MEMBER_UNKNOWN",
                &[("name", name)],
            );
        }
        let mut whole = true;
        for name in required.iter().filter(|name| !map.contains_key(**name)) {
            self.report(pointer, "REPORT_MEMBER_REQUIRED", &[("name", name)]);
            whole = false;
        }
        whole.then(|| At {
            map,
            pointer: pointer.to_owned(),
        })
    }

    /// A list of `min` to `max` items; `None` when it is absent or is none.
    fn list<'v>(&mut self, at: &At<'v>, name: &str, min: usize, max: usize, things: &str) -> Option<&'v [Value]> {
        let value = at.map.get(name)?;
        let Some(items) = value.as_array().filter(|items| items.len() >= min) else {
            self.invalid(
                at.to(name),
                if min == 0 {
                    "a list"
                } else {
                    "a list with at least one entry"
                },
            );
            return None;
        };
        if items.len() > max {
            self.report(
                at.to(name),
                "REPORT_LIMIT_EXCEEDED",
                &[("limit", &max.to_string()), ("things", things)],
            );
            return None;
        }
        Some(items)
    }

    /// The text member `name` that `valid` admits. `Err` when it is there and is not.
    fn text(
        &mut self,
        at: &At<'_>,
        name: &str,
        expected: &str,
        valid: impl Fn(&str) -> bool,
    ) -> Result<Option<String>, ()> {
        match at.map.get(name) {
            None => Ok(None),
            Some(Value::String(text)) if valid(text) => Ok(Some(text.clone())),
            Some(_) => {
                self.invalid(at.to(name), expected);
                Err(())
            }
        }
    }

    fn key(&mut self, at: &At<'_>, name: &str) -> Result<Option<String>, ()> {
        self.text(at, name, "a key: a small letter, then letters, digits or _", is_key)
    }

    fn path(&mut self, at: &At<'_>, name: &str) -> Result<Option<String>, ()> {
        self.text(at, name, "a field, or a path of fields joined by points", is_path)
    }

    fn collection(&mut self, at: &At<'_>) -> Result<Option<String>, ()> {
        self.text(at, "collection", "the name of a collection", |t| length(t) <= 100)
    }

    fn flag(&mut self, at: &At<'_>, name: &str) -> Result<bool, ()> {
        match at.map.get(name) {
            None => Ok(false),
            Some(Value::Bool(flag)) => Ok(*flag),
            Some(_) => {
                self.invalid(at.to(name), "true or false");
                Err(())
            }
        }
    }

    fn whole(&mut self, at: &At<'_>, name: &str, min: u64, max: u64) -> Result<Option<u64>, ()> {
        match at.map.get(name) {
            None => Ok(None),
            Some(value) => match value.as_u64().filter(|n| (min..=max).contains(n)) {
                Some(n) => Ok(Some(n)),
                None => {
                    self.invalid(at.to(name), &format!("a whole number from {min} to {max}"));
                    Err(())
                }
            },
        }
    }

    fn label(&mut self, at: &At<'_>) -> Result<Option<Label>, ()> {
        match at.map.get("label") {
            None => Ok(None),
            Some(Value::String(text)) if (1..=255).contains(&length(text)) => Ok(Some(Label::Text(text.clone()))),
            Some(Value::Object(map))
                if map.len() == 1 && map.get("$message").and_then(Value::as_str).is_some_and(is_message) =>
            {
                Ok(map
                    .get("$message")
                    .and_then(Value::as_str)
                    .map(|k| Label::Message(k.to_owned())))
            }
            Some(_) => {
                self.invalid(at.to("label"), "a text of at most 255 characters, or a message key");
                Err(())
            }
        }
    }

    fn format(&mut self, at: &At<'_>) -> Result<Option<Value>, ()> {
        match at.map.get("format") {
            None => Ok(None),
            Some(value) if crate::format::valid(value) => Ok(Some(value.clone())),
            Some(_) => {
                self.invalid(at.to("format"), "a value format");
                Err(())
            }
        }
    }

    /// The keys already used, and whether `key` is a new one.
    fn unique(&mut self, seen: &mut BTreeSet<String>, at: &At<'_>, key: &str) -> bool {
        if seen.insert(key.to_owned()) {
            return true;
        }
        self.report(at.to("key"), "REPORT_KEY_DUPLICATE", &[("name", key)]);
        false
    }

    fn definition(&mut self, value: &Value) -> Definition {
        let mut out = Definition::default();
        let Some(at) = self.object(
            value,
            "",
            &["schemaVersion", "parameters", "datasets", "layout", "summary", "paper"],
            &["schemaVersion", "datasets"],
        ) else {
            return out;
        };
        if at.map.get("schemaVersion").and_then(Value::as_u64) != Some(1) {
            self.invalid("/schemaVersion", "1");
        }
        let raw_key = |value: &Value| value.get("key").and_then(Value::as_str).unwrap_or_default().to_owned();
        let mut seen = BTreeSet::new();
        for (i, item) in self
            .list(&at, "parameters", 0, most::PARAMETERS, "parameters")
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            match self.parameter(item, &format!("/parameters/{i}"), &mut seen) {
                Some(parameter) => out.parameters.push(parameter),
                None => {
                    out.broken_parameters.insert(raw_key(item));
                }
            }
        }
        let mut seen = BTreeSet::new();
        for (i, item) in self
            .list(&at, "datasets", 1, most::DATASETS, "datasets")
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            let before = self.problems.len();
            let dataset = self.dataset(item, &format!("/datasets/{i}"), &mut seen);
            match dataset.filter(|_| self.problems.len() == before) {
                Some(dataset) => out.datasets.push(dataset),
                None => {
                    out.broken_datasets.insert(raw_key(item));
                }
            }
        }
        out.layout = self.layout(&at);
        out.summary = self.summary(&at, &out);
        out.paper = self.paper(&at, &out);
        out
    }

    fn summary(&mut self, at: &At<'_>, read: &Definition) -> Option<Summary> {
        let summary = self.object(
            at.map.get("summary")?,
            "/summary",
            &["enabled", "instructions", "datasets"],
            &["enabled"],
        )?;
        let enabled = self.flag(&summary, "enabled").ok()?;
        let instructions = self
            .text(&summary, "instructions", "1 to 500 characters", |text| {
                (1..=500).contains(&length(text))
            })
            .ok()?;
        let datasets = self
            .list(&summary, "datasets", 1, most::DATASETS, "datasets")
            .map(|items| {
                let mut out: Vec<String> = Vec::new();
                for (i, item) in items.iter().enumerate() {
                    let pointer = format!("/summary/datasets/{i}");
                    let key = item.as_str().unwrap_or_default();
                    if !is_key(key) || out.iter().any(|known| known == key) {
                        self.invalid(pointer, "the key of a dataset, once");
                    } else if !read.datasets.iter().any(|d| d.key == key) && !read.broken_datasets.contains(key) {
                        self.report(pointer, "REPORT_KEY_UNKNOWN", &[("thing", "dataset"), ("name", key)]);
                    } else {
                        out.push(key.to_owned());
                    }
                }
                out
            });
        Some(Summary {
            enabled,
            instructions,
            datasets,
        })
    }

    fn paper(&mut self, at: &At<'_>, read: &Definition) -> Option<Paper> {
        let paper = self.object(
            at.map.get("paper")?,
            "/paper",
            &["size", "orientation", "breakBefore"],
            &[],
        )?;
        let size = self
            .text(&paper, "size", "A4, LETTER, A3 or LEGAL", |text| SIZES.contains(&text))
            .ok()?;
        let orientation = self
            .text(&paper, "orientation", "portrait or landscape", |text| {
                matches!(text, "portrait" | "landscape")
            })
            .ok()?;
        let mut blocks = Vec::new();
        let named = self.list(&paper, "breakBefore", 0, most::BLOCKS, "blocks");
        for (i, item) in named.unwrap_or_default().iter().enumerate() {
            let pointer = format!("/paper/breakBefore/{i}");
            let id = item.as_str().unwrap_or_default();
            if id.is_empty() || blocks.iter().any(|known| known == id) {
                self.invalid(pointer, "the id of a block, once");
                continue;
            }
            if !read.layout.iter().flatten().any(|node| node.holds(id)) {
                self.report(pointer, "REPORT_PAGE_BREAK_UNUSED", &[("name", id)]);
            }
            blocks.push(id.to_owned());
        }
        Some(Paper {
            size,
            landscape: orientation.as_deref() == Some("landscape"),
            break_before: blocks,
        })
    }

    fn layout(&mut self, at: &At<'_>) -> Option<Vec<Node>> {
        let layout = self.object(at.map.get("layout")?, "/layout", &["nodes"], &["nodes"])?;
        let before = self.problems.len();
        let mut seen = BTreeSet::new();
        let nodes = self.nodes(&layout, "nodes", &mut seen);
        if seen.len() > most::BLOCKS {
            self.report(
                layout.to("nodes"),
                "REPORT_LIMIT_EXCEEDED",
                &[("limit", &most::BLOCKS.to_string()), ("things", "blocks")],
            );
        }
        (self.problems.len() == before).then_some(nodes)
    }

    fn nodes(&mut self, at: &At<'_>, name: &str, seen: &mut BTreeSet<String>) -> Vec<Node> {
        let items = self.list(at, name, 1, most::BLOCKS, "blocks").unwrap_or_default();
        items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| self.node(item, format!("{}/{i}", at.to(name)), seen))
            .collect()
    }

    fn node(&mut self, value: &Value, pointer: String, seen: &mut BTreeSet<String>) -> Option<Node> {
        let at = self.object(
            value,
            &pointer,
            &["kind", "id", "type", "componentVersion", "props", "slots"],
            &["kind", "id", "type", "componentVersion", "props"],
        )?;
        if at.map.get("kind").and_then(Value::as_str) != Some("component") {
            self.invalid(at.to("kind"), "component");
        }
        let id = self.text(&at, "id", "an id: a small letter, then letters, digits, _ or -", |t| {
            t.len() <= 64
                && t.starts_with(|c: char| c.is_ascii_lowercase())
                && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        });
        if let Ok(Some(id)) = &id
            && !seen.insert(id.clone())
        {
            self.report(at.to("id"), "REPORT_KEY_DUPLICATE", &[("name", id)]);
        }
        let kind = self.text(&at, "type", "the name of a block", |_| true);
        if let Ok(Some(kind)) = &kind
            && !crate::layout::allowed(kind)
        {
            self.report(at.to("type"), "REPORT_BLOCK_NOT_ALLOWED", &[("name", kind)]);
        }
        let version = self.text(&at, "componentVersion", "a version such as 1.0.0", is_version);
        let props = at.map.get("props").and_then(Value::as_object);
        if props.is_none() {
            self.invalid(at.to("props"), "an object");
        }
        let mut slots = BTreeMap::new();
        match at.map.get("slots") {
            None => {}
            Some(Value::Object(map)) => {
                let held = At {
                    map,
                    pointer: at.to("slots"),
                };
                for name in map.keys() {
                    slots.insert(name.clone(), self.nodes(&held, name, seen));
                }
            }
            Some(_) => self.invalid(at.to("slots"), "an object"),
        }
        Some(Node {
            id: id.ok()??,
            kind: kind.ok()??,
            version: version.ok()??,
            props: props?.clone(),
            slots,
            pointer,
        })
    }

    fn parameter(&mut self, value: &Value, pointer: &str, seen: &mut BTreeSet<String>) -> Option<Parameter> {
        let before = self.problems.len();
        let at = self.object(
            value,
            pointer,
            &[
                "key",
                "type",
                "label",
                "required",
                "multiple",
                "options",
                "field",
                "collection",
                "default",
            ],
            &["key", "type", "label"],
        )?;
        let key = self.key(&at, "key").ok().flatten()?;
        let fresh = self.unique(seen, &at, &key);
        let kind = match at.map.get("type").and_then(Value::as_str) {
            Some("dateRange") => ParameterType::DateRange,
            Some("date") => ParameterType::Date,
            Some("number") => ParameterType::Number,
            Some("text") => ParameterType::Text,
            Some("boolean") => ParameterType::Boolean,
            Some("choice") => ParameterType::Choice,
            Some("reference") => ParameterType::Reference,
            _ => {
                self.invalid(
                    at.to("type"),
                    "one of dateRange, date, number, text, boolean, choice, reference",
                );
                return None;
            }
        };
        let label = self.label(&at).ok().flatten()?;
        let required = self.flag(&at, "required").ok()?;
        let multiple = self.flag(&at, "multiple").ok()?;
        if multiple && matches!(kind, ParameterType::DateRange | ParameterType::Boolean) {
            self.invalid(at.to("multiple"), "left out for a date range or a yes-or-no choice");
        }
        for (name, only) in [
            ("options", ParameterType::Choice),
            ("field", ParameterType::Choice),
            ("collection", ParameterType::Reference),
        ] {
            if at.map.contains_key(name) && kind != only {
                self.report(at.to(name), "REPORT_MEMBER_UNKNOWN", &[("name", name)]);
            }
        }
        let options = self.options(&at);
        let field = self.option_field(&at);
        if kind == ParameterType::Choice && at.map.contains_key("options") == at.map.contains_key("field") {
            self.report(pointer, "REPORT_MEMBER_REQUIRED", &[("name", "options")]);
        }
        let collection = self.collection(&at).ok()?;
        if kind == ParameterType::Reference && collection.is_none() {
            self.report(pointer, "REPORT_MEMBER_REQUIRED", &[("name", "collection")]);
        }
        let mut parameter = Parameter {
            pointer: pointer.to_owned(),
            key,
            kind,
            label,
            required,
            multiple,
            options,
            field,
            collection,
            default: None,
        };
        if let Some(default) = at.map.get("default") {
            match crate::params::accepts(&parameter, default) {
                true => parameter.default = Some(default.clone()),
                false => self.invalid(at.to("default"), "a value of the parameter's type"),
            }
        }
        (fresh && self.problems.len() == before).then_some(parameter)
    }

    fn options(&mut self, at: &At<'_>) -> Vec<(String, Option<Label>)> {
        let mut out = Vec::new();
        for (i, item) in self
            .list(at, "options", 1, most::OPTIONS, "options")
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            let pointer = format!("{}/{i}", at.to("options"));
            let Some(option) = self.object(item, &pointer, &["value", "label"], &["value"]) else {
                continue;
            };
            let label = self.label(&option).ok().flatten();
            if let Ok(Some(value)) = self.text(&option, "value", "a text of at most 255 characters", |t| {
                (1..=255).contains(&length(t))
            }) {
                out.push((value, label));
            }
        }
        out
    }

    fn option_field(&mut self, at: &At<'_>) -> Option<(String, String)> {
        let field = self.object(
            at.map.get("field")?,
            &at.to("field"),
            &["collection", "field"],
            &["collection", "field"],
        )?;
        let collection = self.collection(&field).ok().flatten()?;
        let name = self.path(&field, "field").ok().flatten()?;
        Some((collection, name))
    }

    fn dataset(&mut self, value: &Value, pointer: &str, seen: &mut BTreeSet<String>) -> Option<Dataset> {
        const GROUPS: [&str; 13] = [
            "key",
            "title",
            "kind",
            "collection",
            "filter",
            "rows",
            "columns",
            "values",
            "compare",
            "sort",
            "limit",
            "totals",
            "drill",
        ];
        const RECORDS: [&str; 8] = [
            "key",
            "title",
            "kind",
            "collection",
            "filter",
            "fields",
            "sort",
            "limit",
        ];
        const BLEND: [&str; 7] = ["key", "title", "kind", "of", "on", "join", "values"];
        let kind = value.get("kind").map_or(Some("groups"), Value::as_str);
        let (allowed, required): (&[&str], &[&str]) = match kind {
            Some("groups") => (&GROUPS, &["key", "collection", "values"]),
            Some("records") => (&RECORDS, &["key", "collection", "fields"]),
            Some("blend") => (&BLEND, &["key", "of", "on", "values"]),
            _ => {
                self.invalid(format!("{pointer}/kind"), "one of groups, records, blend");
                return None;
            }
        };
        let at = self.object(value, pointer, allowed, required)?;
        let key = self.key(&at, "key").ok().flatten()?;
        self.unique(seen, &at, &key);
        let title = self
            .text(&at, "title", "a text of at most 255 characters", |t| {
                (1..=255).contains(&length(t))
            })
            .ok()?;
        let body = match kind {
            Some("records") => Body::Records(self.records(&at)?),
            Some("blend") => Body::Blend(self.blend(&at)?),
            _ => Body::Groups(self.groups(&at)?),
        };
        Some(Dataset {
            pointer: pointer.to_owned(),
            key,
            title,
            body,
        })
    }

    fn groups(&mut self, at: &At<'_>) -> Option<Groups> {
        let collection = self.collection(at).ok().flatten();
        let filter = self.filter(at);
        let mut seen = BTreeSet::new();
        let rows = self.keys(at, "rows", 0, most::ROWS, "row keys", true, &mut seen);
        let columns = self.keys(at, "columns", 0, most::COLUMNS, "column keys", true, &mut seen);
        let values = self.values(at, &mut seen, false);
        let compare = match at.map.get("compare").map(Value::as_str) {
            None => None,
            Some(Some("previous")) => Some(Compare::Previous),
            Some(Some("previous-year")) => Some(Compare::PreviousYear),
            Some(_) => {
                self.invalid(at.to("compare"), "previous or previous-year");
                None
            }
        };
        let sort = self.sort(at);
        let limit = at.map.get("limit").and_then(|limit| {
            let limit = self.object(limit, &at.to("limit"), &["rows", "other"], &["rows"])?;
            Some(Limit {
                rows: self.whole(&limit, "rows", 1, 1000).ok().flatten()?,
                other: self.flag(&limit, "other").ok()?,
            })
        });
        let totals = self.totals(at);
        let drill = self.drill(at);
        Some(Groups {
            collection: collection?,
            filter,
            rows,
            columns,
            values,
            compare,
            sort,
            limit,
            totals,
            drill,
        })
    }

    fn drill(&mut self, at: &At<'_>) -> Option<Vec<(String, String)>> {
        let drill = self.object(at.map.get("drill")?, &at.to("drill"), &["fields"], &["fields"])?;
        let items = self.list(&drill, "fields", 1, most::FIELDS, "fields")?;
        let mut out: Vec<(String, String)> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let pointer = format!("{}/{i}", drill.to("fields"));
            match item.as_str().filter(|text| is_path(text)) {
                Some(path) if out.iter().any(|(_, known)| known == path) => self.invalid(pointer, "named once"),
                Some(path) => out.push((pointer, path.to_owned())),
                None => self.invalid(pointer, "a field, or a path of fields joined by points"),
            }
        }
        Some(out)
    }

    fn totals(&mut self, at: &At<'_>) -> Totals {
        let mut out = Totals::default();
        for (i, item) in self
            .list(at, "totals", 0, 3, "totals")
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            let flag = match item.as_str() {
                Some("rows") => &mut out.rows,
                Some("columns") => &mut out.columns,
                Some("subtotals") => &mut out.subtotals,
                _ => {
                    self.invalid(format!("{}/{i}", at.to("totals")), "rows, columns or subtotals");
                    continue;
                }
            };
            if std::mem::replace(flag, true) {
                self.invalid(format!("{}/{i}", at.to("totals")), "named once");
            }
        }
        out
    }

    fn records(&mut self, at: &At<'_>) -> Option<Records> {
        let collection = self.collection(at).ok().flatten();
        let filter = self.filter(at);
        let mut seen = BTreeSet::new();
        let fields = self.keys(at, "fields", 1, most::FIELDS, "fields", false, &mut seen);
        let sort = self.sort(at);
        let limit = at.map.get("limit").and_then(|limit| {
            let limit = self.object(limit, &at.to("limit"), &["rows"], &["rows"])?;
            self.whole(&limit, "rows", 1, 10_000).ok().flatten()
        });
        Some(Records {
            collection: collection?,
            filter,
            fields,
            sort,
            limit,
        })
    }

    fn blend(&mut self, at: &At<'_>) -> Option<Blend> {
        let names = |reader: &mut Self, items: &[Value], pointer: &str| -> Vec<String> {
            items
                .iter()
                .enumerate()
                .filter_map(|(i, item)| match item.as_str().filter(|t| is_key(t)) {
                    Some(key) => Some(key.to_owned()),
                    None => {
                        reader.invalid(format!("{pointer}/{i}"), "a key");
                        None
                    }
                })
                .collect()
        };
        let of = self
            .list(at, "of", 1, most::MEMBERS, "datasets")
            .map(|items| names(self, items, &at.to("of")))
            .unwrap_or_default();
        if of.len() == 1 {
            self.invalid(at.to("of"), "two datasets or more");
        }
        for (i, key) in of.iter().enumerate().filter(|(i, key)| of[..*i].contains(key)) {
            self.report(format!("{}/{i}", at.to("of")), "REPORT_KEY_DUPLICATE", &[("name", key)]);
        }
        let mut on = Vec::new();
        for (i, item) in self
            .list(at, "on", 1, most::ROWS, "matches")
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            let pointer = format!("{}/{i}", at.to("on"));
            match item.as_array().filter(|items| items.len() == of.len()) {
                Some(items) => on.push(names(self, items, &pointer)),
                None => self.invalid(pointer, "one row key for each dataset of \"of\""),
            }
        }
        let first_only = match at.map.get("join").map(Value::as_str) {
            None | Some(Some("all")) => false,
            Some(Some("first")) => true,
            Some(_) => {
                self.invalid(at.to("join"), "all or first");
                false
            }
        };
        let mut seen = BTreeSet::new();
        let values = self.values(at, &mut seen, true);
        Some(Blend {
            of,
            on,
            first_only,
            values,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn keys(
        &mut self,
        at: &At<'_>,
        name: &str,
        min: usize,
        max: usize,
        things: &str,
        bucketed: bool,
        seen: &mut BTreeSet<String>,
    ) -> Vec<Key> {
        let allowed: &[&str] = if bucketed {
            &["key", "field", "label", "format", "bucket"]
        } else {
            &["key", "field", "label", "format"]
        };
        let items = self.list(at, name, min, max, things).unwrap_or_default();
        let mut out = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let pointer = format!("{}/{i}", at.to(name));
            let Some(entry) = self.object(item, &pointer, allowed, &["key", "field"]) else {
                continue;
            };
            let (key, field) = (self.key(&entry, "key"), self.path(&entry, "field"));
            let (label, format) = (self.label(&entry), self.format(&entry));
            let bucket = if bucketed { self.bucket(&entry) } else { None };
            if let (Ok(Some(key)), Ok(Some(field)), Ok(label), Ok(format)) = (key, field, label, format)
                && self.unique(seen, &entry, &key)
            {
                out.push(Key {
                    pointer,
                    key,
                    field,
                    label,
                    format,
                    bucket,
                });
            }
        }
        out
    }

    fn bucket(&mut self, at: &At<'_>) -> Option<Bucket> {
        let pointer = at.to("bucket");
        match at.map.get("bucket")? {
            Value::String(name) if name == "auto" => Some(Bucket::Auto),
            Value::String(name) => match Unit::parse(name) {
                Some(unit) => Some(Bucket::Unit(unit)),
                None => {
                    self.invalid(pointer, "a calendar unit from minute to year, or auto");
                    None
                }
            },
            value => {
                let edges = self.object(value, &pointer, &["edges"], &["edges"])?;
                let items = self.list(&edges, "edges", 1, most::EDGES, "edges")?;
                let mut numbers = Vec::new();
                for (i, item) in items.iter().enumerate() {
                    let number = decimal(item);
                    if number.is_none_or(|n| numbers.last().is_some_and(|last| *last >= n)) {
                        self.invalid(format!("{pointer}/edges/{i}"), "a number larger than the one before it");
                        return None;
                    }
                    numbers.extend(number);
                }
                Some(Bucket::Edges(
                    numbers.iter().map(|n| n.normalize().to_string()).collect(),
                ))
            }
        }
    }

    fn sort(&mut self, at: &At<'_>) -> Vec<Sort> {
        let mut out = Vec::new();
        for (i, item) in self
            .list(at, "sort", 1, most::SORT, "order terms")
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            let pointer = format!("{}/{i}", at.to("sort"));
            let Some(entry) = self.object(item, &pointer, &["by", "dir"], &["by"]) else {
                continue;
            };
            let descending = match entry.map.get("dir").map(Value::as_str) {
                None | Some(Some("asc")) => false,
                Some(Some("desc")) => true,
                Some(_) => {
                    self.invalid(entry.to("dir"), "asc or desc");
                    continue;
                }
            };
            if let Ok(Some(by)) = self.key(&entry, "by") {
                out.push(Sort {
                    pointer: entry.to("by"),
                    by,
                    descending,
                });
            }
        }
        out
    }

    fn values(&mut self, at: &At<'_>, seen: &mut BTreeSet<String>, blend: bool) -> Vec<ValueDef> {
        let items = self.list(at, "values", 1, most::VALUES, "values").unwrap_or_default();
        let mut out = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let pointer = format!("{}/{i}", at.to("values"));
            let has = |name: &str| item.get(name).is_some();
            let (allowed, required): (&[&str], &[&str]) = if has("calc") {
                (&["key", "label", "format", "calc"], &["key", "calc"])
            } else if blend {
                (&["key", "label", "format", "from"], &["key", "from"])
            } else if has("metric") {
                (&["key", "label", "format", "metric"], &["key", "metric"])
            } else {
                (
                    &["key", "label", "format", "fn", "field", "p", "filter"],
                    &["key", "fn"],
                )
            };
            let Some(entry) = self.object(item, &pointer, allowed, required) else {
                continue;
            };
            let (key, label, format) = (self.key(&entry, "key"), self.label(&entry), self.format(&entry));
            let what = if has("calc") {
                self.calc(&entry).map(What::Calc)
            } else if blend {
                self.from(&entry)
            } else if has("metric") {
                self.text(&entry, "metric", "the name of a metric", |t| {
                    (1..=100).contains(&length(t))
                })
                .ok()
                .flatten()
                .map(What::Metric)
            } else {
                self.function(&entry)
            };
            if let (Ok(Some(key)), Ok(label), Ok(format), Some(what)) = (key, label, format, what)
                && self.unique(seen, &entry, &key)
            {
                out.push(ValueDef {
                    pointer,
                    key,
                    label,
                    format,
                    what,
                });
            }
        }
        out
    }

    fn from(&mut self, at: &At<'_>) -> Option<What> {
        let from = self.object(
            at.map.get("from")?,
            &at.to("from"),
            &["dataset", "value"],
            &["dataset", "value"],
        )?;
        Some(What::From {
            dataset: self.key(&from, "dataset").ok().flatten()?,
            value: self.key(&from, "value").ok().flatten()?,
        })
    }

    fn function(&mut self, at: &At<'_>) -> Option<What> {
        let filter = self.filter(at);
        let function = match at.map.get("fn").and_then(Value::as_str) {
            Some("count") => Function::Count,
            Some("countDistinct") => Function::CountDistinct,
            Some("sum") => Function::Sum,
            Some("avg") => Function::Avg,
            Some("min") => Function::Min,
            Some("max") => Function::Max,
            Some("median") => Function::Median,
            Some("percentile") => {
                if !at.map.contains_key("p") {
                    self.report(at.pointer.clone(), "REPORT_MEMBER_REQUIRED", &[("name", "p")]);
                }
                let p = self.whole(at, "p", 1, 99).ok().flatten()?;
                Function::Percentile(u8::try_from(p).ok()?)
            }
            _ => {
                self.invalid(
                    at.to("fn"),
                    "one of count, countDistinct, sum, avg, min, max, median, percentile",
                );
                return None;
            }
        };
        if at.map.contains_key("p") && !matches!(function, Function::Percentile(_)) {
            self.report(at.to("p"), "REPORT_MEMBER_UNKNOWN", &[("name", "p")]);
        }
        let field = self.path(at, "field").ok()?;
        match (function, &field) {
            (Function::Count, Some(_)) => {
                self.report(at.to("field"), "REPORT_MEMBER_UNKNOWN", &[("name", "field")]);
            }
            (Function::Count, None) | (_, Some(_)) => {}
            (_, None) => self.report(at.pointer.clone(), "REPORT_MEMBER_REQUIRED", &[("name", "field")]),
        }
        Some(What::Function {
            function,
            field,
            filter,
        })
    }

    fn calc(&mut self, at: &At<'_>) -> Option<Calc> {
        let value = at.map.get("calc")?;
        let pointer = at.to("calc");
        if value.get("expression").is_some() {
            let calc = self.object(value, &pointer, &["expression"], &["expression"])?;
            return self
                .text(&calc, "expression", "a formula of at most 2000 characters", |t| {
                    (1..=2000).contains(&length(t))
                })
                .ok()
                .flatten()
                .map(Calc::Expression);
        }
        let name = value.get("fn").and_then(Value::as_str);
        let (allowed, required): (&[&str], &[&str]) = match name {
            Some("shareOf") => (&["fn", "value", "of"], &["fn", "value", "of"]),
            Some("movingAverage") => (&["fn", "value", "window"], &["fn", "value", "window"]),
            Some("runningTotal" | "change" | "changeRatio" | "rank") => (&["fn", "value"], &["fn", "value"]),
            _ => {
                self.invalid(
                    if value.get("fn").is_some() {
                        format!("{pointer}/fn")
                    } else {
                        pointer
                    },
                    "a formula, or one of shareOf, runningTotal, change, changeRatio, rank, movingAverage",
                );
                return None;
            }
        };
        let calc = self.object(value, &pointer, allowed, required)?;
        let operand = self.key(&calc, "value").ok().flatten()?;
        Some(match name {
            Some("shareOf") => {
                let of = match calc.map.get("of").and_then(Value::as_str) {
                    Some("row") => Of::Row,
                    Some("column") => Of::Column,
                    Some("total") => Of::Total,
                    _ => {
                        self.invalid(calc.to("of"), "row, column or total");
                        return None;
                    }
                };
                Calc::ShareOf(operand, of)
            }
            Some("movingAverage") => {
                let window = self.whole(&calc, "window", 2, 24).ok().flatten()?;
                Calc::MovingAverage(operand, usize::try_from(window).ok()?)
            }
            Some("runningTotal") => Calc::RunningTotal(operand),
            Some("change") => Calc::Change(operand),
            Some("changeRatio") => Calc::ChangeRatio(operand),
            _ => Calc::Rank(operand),
        })
    }

    fn filter(&mut self, at: &At<'_>) -> Option<Filter> {
        let value = at.map.get("filter")?;
        let pointer = at.to("filter");
        let mut conditions = 0;
        let filter = self.filter_part(value, &pointer, 1, &mut conditions);
        if conditions > most::CONDITIONS {
            self.report(
                pointer,
                "REPORT_LIMIT_EXCEEDED",
                &[("limit", &most::CONDITIONS.to_string()), ("things", "conditions")],
            );
        }
        filter
    }

    fn filter_part(&mut self, value: &Value, pointer: &str, depth: usize, conditions: &mut usize) -> Option<Filter> {
        let name = if value.get("all").is_some() {
            "all"
        } else if value.get("any").is_some() {
            "any"
        } else if depth == 1 {
            self.object(value, pointer, &["all"], &["all"])?;
            return None;
        } else {
            return self.condition(value, pointer, conditions).map(Filter::Condition);
        };
        if depth > most::DEPTH {
            self.report(
                pointer,
                "REPORT_LIMIT_EXCEEDED",
                &[
                    ("limit", &most::DEPTH.to_string()),
                    ("things", "levels of \"all\" and \"any\""),
                ],
            );
            return None;
        }
        let at = self.object(value, pointer, &[name], &[name])?;
        let items = self.list(&at, name, 1, most::CONDITIONS, "conditions")?;
        let parts: Vec<Filter> = items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| self.filter_part(item, &format!("{pointer}/{name}/{i}"), depth + 1, conditions))
            .collect();
        Some(if name == "all" {
            Filter::All(parts)
        } else {
            Filter::Any(parts)
        })
    }

    fn condition(&mut self, value: &Value, pointer: &str, conditions: &mut usize) -> Option<Condition> {
        *conditions += 1;
        let at = self.object(value, pointer, &["field", "op", "value"], &["field", "op", "value"])?;
        let field = self.path(&at, "field").ok().flatten();
        let op = self
            .text(&at, "op", "an operator", |t| {
                t == "within" || core_query::Operator::parse(t).is_some_and(|op| op.as_str() == t)
            })
            .ok()
            .flatten();
        let operand = self.operand(at.map.get("value")?, &at.to("value"));
        Some(Condition {
            pointer: pointer.to_owned(),
            field: field?,
            op: op?,
            value: operand?,
        })
    }

    fn operand(&mut self, value: &Value, pointer: &str) -> Option<Operand> {
        if scalar(value) {
            return Some(Operand::One(value.clone()));
        }
        if let Some(items) = value.as_array() {
            if items.is_empty() || !items.iter().all(scalar) {
                self.invalid(pointer, "a list of texts, numbers or booleans, with at least one entry");
                return None;
            }
            if items.len() > most::IN {
                self.report(
                    pointer,
                    "REPORT_LIMIT_EXCEEDED",
                    &[("limit", &most::IN.to_string()), ("things", "values")],
                );
                return None;
            }
            return Some(Operand::Many(items.clone()));
        }
        if let Some(key) = value
            .as_object()
            .filter(|map| map.len() == 1)
            .and_then(|map| map.get("param"))
        {
            return match key.as_str().filter(|k| is_key(k)) {
                Some(key) => Some(Operand::Param(key.to_owned())),
                None => {
                    self.invalid(format!("{pointer}/param"), "a parameter's key");
                    None
                }
            };
        }
        if core_views::relative::is_tagged(value) {
            return Some(Operand::Relative(value.clone()));
        }
        match DateRange::read(value) {
            Some(range) => Some(Operand::Range(range)),
            None => {
                self.invalid(
                    pointer,
                    "a value, a list, a parameter, a relative value or a date range with its start before its end",
                );
                None
            }
        }
    }
}

/// A number, or its text, as an exact decimal.
pub(crate) fn decimal(value: &Value) -> Option<rust_decimal::Decimal> {
    let text = match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    text.parse()
        .ok()
        .or_else(|| rust_decimal::Decimal::from_scientific(&text).ok())
}

#[cfg(test)]
mod tests;
