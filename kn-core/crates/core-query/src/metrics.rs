//! Metrics (kn-dev spec p8/09 R7–R15, R21): a `metrics` row read as a [`Metric`], a query of it
//! compiled into `_aggregate` reads ([`Read`]), and the answers paired, compared and ranked.
//!
//! Nothing here reads a database. [`results`] and [`drivers`] run a query through a [`Reads`]
//! implementation, which kn-core gives one `REPEATABLE READ READ ONLY` `TenantTx`: the
//! functions ask it for **one** access-stage decision of the metric's collection, then every
//! aggregate under that decision, then the labels, so every number and label of an answer comes
//! from one snapshot (R12). `metrics::tests::one_transaction_one_decision` checks it with a
//! recording fake.
//!
//! - [`Metric::visible`]: R7's rule, the collection readable and every named field admitted.
//! - [`ask`]: R9, R10's parameters, refused as `400 INVALID_QUERY` with `source.parameter`.
//! - [`range`]: the presets, the hand-set range, `previous` and `previous-year` (R10, R11).
//! - [`pair`]: R11's pairing of the current and previous groups, by key or by (i-th bucket, key).
//! - [`ratio`], [`delta`], [`delta_ratio`]: R13's exact decimal arithmetic.

use std::collections::{BTreeMap, BTreeSet};

use core_catalogs::StorageType;
use core_model::Collection;
use futures::future::BoxFuture;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use rust_decimal::{Decimal, RoundingStrategy};
use serde_json::{Map, Value, json};

use crate::aggregate::buckets::Unit;
use crate::aggregate::{Group, Measure};
use crate::grammar::query_field;
use crate::scope::ReadScope;

pub mod range;

use range::Window;

/// `query.metrics.max-dimensions` (R20).
pub const MAX_DIMENSIONS: &str = "query.metrics.max-dimensions";
/// `query.metrics.max-driver-dimensions` (R20).
pub const MAX_DRIVER_DIMENSIONS: &str = "query.metrics.max-driver-dimensions";
/// `query.metrics.drivers-top` (R20).
pub const DRIVERS_TOP: &str = "query.metrics.drivers-top";

/// The implementation parameters of `…/results` (R9), beside `filter[…]`.
pub const RESULTS_PARAMETERS: [&str; 7] = [
    "rangePreset",
    "rangeFrom",
    "rangeTo",
    "timeZone",
    "timeBucket",
    "groupBy",
    "compareTo",
];

/// The implementation parameters of `…/drivers` (R15): R9's but `groupBy` and `timeBucket`.
pub const DRIVERS_PARAMETERS: [&str; 5] = ["rangePreset", "rangeFrom", "rangeTo", "timeZone", "compareTo"];

/// The `ui-messages` key of a `true` key's label (R14).
pub const TRUE_KEY: &str = "kn.value.true";
/// The `ui-messages` key of a `false` key's label (R14).
pub const FALSE_KEY: &str = "kn.value.false";
/// The `ui-messages` key of a null key's label (R14).
pub const EMPTY_KEY: &str = "kn.chart.empty-key";

/// The default preset when a stored `defaultRange` is not a preset key (R1's default).
const DEFAULT_RANGE: &str = "30d";

/// A measure's kind (R2), without the ratio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `count`.
    Count,
    /// `sum`.
    Sum,
    /// `avg`.
    Avg,
    /// `min`.
    Min,
    /// `max`.
    Max,
}

impl Kind {
    fn parse(text: &str) -> Option<Kind> {
        Some(match text {
            "count" => Kind::Count,
            "sum" => Kind::Sum,
            "avg" => Kind::Avg,
            "min" => Kind::Min,
            "max" => Kind::Max,
            _ => return None,
        })
    }

    /// The stored value.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Count => "count",
            Kind::Sum => "sum",
            Kind::Avg => "avg",
            Kind::Min => "min",
            Kind::Max => "max",
        }
    }

    /// The `_aggregate` measure; `None` for `count`, which every group carries.
    pub fn measure(self) -> Option<Measure> {
        match self {
            Kind::Count => None,
            Kind::Sum => Some(Measure::Sum),
            Kind::Avg => Some(Measure::Avg),
            Kind::Min => Some(Measure::Min),
            Kind::Max => Some(Measure::Max),
        }
    }
}

/// One non-ratio measure: the metric's own, or one side of a ratio with its own filter.
#[derive(Clone, Debug, PartialEq)]
pub struct Simple {
    /// The kind.
    pub kind: Kind,
    /// The measured field; `None` for `count`.
    pub field: Option<String>,
    /// A ratio side's own filter, which narrows the metric's.
    pub filter: Option<Map<String, Value>>,
}

impl Simple {
    fn parse(value: &Value) -> Option<Simple> {
        let kind = Kind::parse(value.get("kind")?.as_str()?)?;
        let field = value.get("field").and_then(Value::as_str).map(str::to_owned);
        if (kind == Kind::Count) != field.is_none() {
            return None;
        }
        Some(Simple {
            kind,
            field,
            filter: value.get("filter").and_then(Value::as_object).cloned(),
        })
    }

    /// The measure as a reader sees it: `{kind, field?}`, never a filter (R7).
    fn served(&self) -> Value {
        let mut out = Map::new();
        out.insert("kind".into(), json!(self.kind.name()));
        if let Some(field) = &self.field {
            out.insert("field".into(), json!(field));
        }
        Value::Object(out)
    }
}

/// A metric's measure (R2).
#[derive(Clone, Debug, PartialEq)]
pub enum MeasureDef {
    /// A count, sum, avg, min or max.
    Simple(Simple),
    /// A ratio of two of them.
    Ratio {
        /// The numerator.
        numerator: Simple,
        /// The denominator.
        denominator: Simple,
    },
}

impl MeasureDef {
    fn parse(value: &Value) -> Option<MeasureDef> {
        if value.get("kind").and_then(Value::as_str) == Some("ratio") {
            return Some(MeasureDef::Ratio {
                numerator: Simple::parse(value.get("numerator")?)?,
                denominator: Simple::parse(value.get("denominator")?)?,
            });
        }
        let simple = Simple::parse(value)?;
        // A metric's own measure carries no filter of its own: the metric's filter is it.
        Some(MeasureDef::Simple(Simple { filter: None, ..simple }))
    }

    /// The sides a query reads: one, or a ratio's two.
    pub fn sides(&self) -> Vec<&Simple> {
        match self {
            MeasureDef::Simple(simple) => vec![simple],
            MeasureDef::Ratio { numerator, denominator } => vec![numerator, denominator],
        }
    }
}

/// A dimension's label as declared (R3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Label {
    /// Literal text.
    Text(String),
    /// A `core.ui-messages` key.
    Message(String),
}

/// One declared dimension (R3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dimension {
    /// The field.
    pub field: String,
    /// The declared label; `None` is the field's label.
    pub label: Option<Label>,
}

/// One `metrics` row, as the read routes use it (R1).
#[derive(Clone, Debug, PartialEq)]
pub struct Metric {
    /// `name`, the natural key.
    pub name: String,
    /// `displayName`.
    pub display_name: String,
    /// `description`.
    pub description: Option<String>,
    /// `synonyms`.
    pub synonyms: Vec<String>,
    /// `collection`.
    pub collection: String,
    /// `measure`.
    pub measure: MeasureDef,
    /// `filter`, the base filter.
    pub filter: Option<Map<String, Value>>,
    /// `timeField`.
    pub time_field: Option<String>,
    /// `dimensions`.
    pub dimensions: Vec<Dimension>,
    /// `format` as stored; `None` takes R3's default.
    pub format: Option<Value>,
    /// `goodDirection`.
    pub good_direction: String,
    /// `defaultRange`.
    pub default_range: String,
    /// `active`.
    pub active: bool,
}

impl Metric {
    /// The metric a stored row holds; `None` for a row the write check would refuse (its
    /// measure does not parse), which no route serves.
    pub fn from_record(record: &Map<String, Value>) -> Option<Metric> {
        let text = |name: &str| record.get(name).and_then(Value::as_str).map(str::to_owned);
        let dimensions = record
            .get("dimensions")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        let field = item.get("field")?.as_str()?.to_owned();
                        let label = match item.get("label") {
                            Some(Value::String(text)) => Some(Label::Text(text.clone())),
                            Some(Value::Object(map)) => map
                                .get("$message")
                                .and_then(Value::as_str)
                                .map(|key| Label::Message(key.to_owned())),
                            _ => None,
                        };
                        Some(Dimension { field, label })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Metric {
            name: text("name")?,
            display_name: text("displayName").unwrap_or_default(),
            description: text("description"),
            synonyms: record
                .get("synonyms")
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(Value::as_str).map(str::to_owned).collect())
                .unwrap_or_default(),
            collection: text("collection")?,
            measure: MeasureDef::parse(record.get("measure")?)?,
            filter: record.get("filter").and_then(Value::as_object).cloned(),
            time_field: text("timeField"),
            dimensions,
            format: record.get("format").filter(|v| v.is_object()).cloned(),
            good_direction: text("goodDirection").unwrap_or_else(|| "up".to_owned()),
            default_range: text("defaultRange").unwrap_or_else(|| DEFAULT_RANGE.to_owned()),
            active: record.get("active").and_then(Value::as_bool).unwrap_or(true),
        })
    }

    /// Every field the metric names: the measure's (both sides), the filters' (the base and
    /// each side's), `timeField` and the dimensions (R7).
    pub fn named_fields(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let filter_fields = |filter: &Option<Map<String, Value>>, out: &mut BTreeSet<String>| {
            out.extend(filter.iter().flat_map(|f| f.keys().cloned()));
        };
        for side in self.measure.sides() {
            out.extend(side.field.iter().cloned());
            filter_fields(&side.filter, &mut out);
        }
        filter_fields(&self.filter, &mut out);
        out.extend(self.time_field.iter().cloned());
        out.extend(self.dimensions.iter().map(|d| d.field.clone()));
        out
    }

    /// R7: every named field is a served field of `collection` that `scope` admits. The
    /// collection's own read is the decision that made `scope`.
    pub fn visible(&self, collection: &Collection, scope: &ReadScope) -> bool {
        self.named_fields().iter().all(|name| {
            query_field(collection, name).is_some() && scope.admits_field(name) && !scope.hides(collection, name)
        })
    }

    /// `format`, or R3's default: `percent` for a ratio, else `number`.
    pub fn format(&self) -> Value {
        self.format.clone().unwrap_or_else(|| match self.measure {
            MeasureDef::Ratio { .. } => json!({"kind": "percent"}),
            MeasureDef::Simple(_) => json!({"kind": "number"}),
        })
    }

    /// The measure as a reader sees it: a ratio's sides without their filters (R7).
    pub fn served_measure(&self) -> Value {
        match &self.measure {
            MeasureDef::Simple(simple) => simple.served(),
            MeasureDef::Ratio { numerator, denominator } => json!({
                "kind": "ratio",
                "numerator": numerator.served(),
                "denominator": denominator.served(),
            }),
        }
    }

    /// `filter[q]` (R7): `name`, `displayName`, a synonym or `description` contains `q`,
    /// case-insensitively. An empty `q` matches every metric.
    pub fn matches(&self, q: &str) -> bool {
        let q = q.trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        let hit = |text: &str| text.to_lowercase().contains(&q);
        hit(&self.name)
            || hit(&self.display_name)
            || self.synonyms.iter().any(|s| hit(s))
            || self.description.as_deref().is_some_and(hit)
    }

    /// The dimension of `field`.
    pub fn dimension(&self, field: &str) -> Option<&Dimension> {
        self.dimensions.iter().find(|d| d.field == field)
    }

    /// Every `$message` key the dimensions' labels name.
    pub fn message_keys(&self) -> Vec<String> {
        self.dimensions
            .iter()
            .filter_map(|d| match &d.label {
                Some(Label::Message(key)) => Some(key.clone()),
                _ => None,
            })
            .collect()
    }

    /// The served `metric-definitions` attributes (R7): no base filter, no side filter, each
    /// dimension with its resolved label; `messages` holds the caller's texts of
    /// [`Self::message_keys`].
    pub fn definition_attributes(&self, collection: &Collection, messages: &BTreeMap<String, String>) -> Value {
        let dimensions: Vec<Value> = self
            .dimensions
            .iter()
            .map(|d| json!({"field": d.field, "label": dimension_label(d, collection, messages)}))
            .collect();
        json!({
            "displayName": self.display_name,
            "description": self.description,
            "synonyms": self.synonyms,
            "collection": self.collection,
            "measure": self.served_measure(),
            "timeField": self.time_field,
            "dimensions": dimensions,
            "format": self.format(),
            "goodDirection": self.good_direction,
            "defaultRange": self.time_field.as_ref().map(|_| self.default_range.clone()),
        })
    }
}

/// A dimension's label (R7): its text, its `$message` text in the caller's locale (the key
/// itself when no row has it), or the field's label.
pub fn dimension_label(dimension: &Dimension, collection: &Collection, messages: &BTreeMap<String, String>) -> String {
    match &dimension.label {
        Some(Label::Text(text)) => text.clone(),
        Some(Label::Message(key)) => messages.get(key).cloned().unwrap_or_else(|| key.clone()),
        None => collection
            .field(&dimension.field)
            .map_or_else(|| dimension.field.clone(), |f| f.spec.label().to_owned()),
    }
}

/// A typed filter (R4) as list-grammar parameters: `filter[<field>][<op>]=<value>`, a value as
/// the list request sends it (text as is, a number or boolean as its JSON text, `null` empty).
pub fn filter_params(filter: &Map<String, Value>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (field, operations) in filter {
        let Some(operations) = operations.as_object() else {
            continue;
        };
        for (operator, value) in operations {
            let text = match value {
                Value::String(text) => text.clone(),
                Value::Null => String::new(),
                Value::Array(items) => items
                    .iter()
                    .map(|item| item.as_str().map_or_else(|| item.to_string(), str::to_owned))
                    .collect::<Vec<_>>()
                    .join(","),
                other => other.to_string(),
            };
            out.push((format!("filter[{field}][{operator}]"), text));
        }
    }
    out
}

/// Why a metric query is refused before or between its reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// `404 METRIC_NOT_FOUND`: unknown, inactive or not readable by the caller (R7, R8).
    NotFound(String),
    /// `400 INVALID_QUERY`, at `parameter` when one is to blame.
    Invalid {
        /// The parameter, as sent.
        parameter: Option<String>,
        /// What is wrong.
        detail: String,
    },
    /// `400 AGGREGATE_TOO_LARGE`: the answer's union of keys is over `limit` (R11, R12).
    TooLarge {
        /// `query.aggregate.max-groups`.
        limit: u64,
        /// `groupBy` or `timeBucket`.
        parameter: &'static str,
    },
}

fn invalid(parameter: &str, detail: impl Into<String>) -> Refusal {
    Refusal::Invalid {
        parameter: Some(parameter.to_owned()),
        detail: detail.into(),
    }
}

/// `compareTo` (R11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compare {
    /// The previous range of p2/43 R28.
    Previous,
    /// One calendar year back.
    PreviousYear,
}

/// The clock and calendar a query resolves its range with.
#[derive(Clone, Debug)]
pub struct Clock {
    /// Now.
    pub now: Timestamp,
    /// `calendar.week-start`, 1–7.
    pub week_start: i8,
}

/// The time field's type: the range's form (R9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeKind {
    /// A `DATE`: `YYYY-MM-DD` bounds.
    Date,
    /// A `DATETIME`: RFC 3339 instants.
    Datetime,
}

/// A query's resolved range (R10).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ranged {
    /// `[from, to)`.
    pub current: Window,
    /// The preset that chose it, if one did.
    pub preset: Option<String>,
    /// The comparison's range, with `compareTo`.
    pub previous: Option<Window>,
}

/// A query's parameters, checked (R9, R10, R15).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    /// The range; `None` for a metric without a time field.
    pub range: Option<Ranged>,
    /// `timeZone`, `UTC` by default.
    pub time_zone: String,
    /// `timeBucket` as sent (`auto` included).
    pub time_bucket: Option<String>,
    /// `groupBy`'s dimensions, in order.
    pub group_by: Vec<String>,
    /// The dimension filters as sent.
    pub filters: Vec<(String, String)>,
    /// `compareTo`.
    pub compare: Option<Compare>,
    /// The canonical parameters: sorted, defaults written (`timeZone`, a drivers' `compareTo`).
    pub canonical: Vec<(String, String)>,
}

/// `filter[<field>]` or `filter[<field>][<op>]`: the field.
fn filter_field(key: &str) -> Option<&str> {
    let rest = key.strip_prefix("filter[")?;
    let (field, rest) = rest.split_once(']')?;
    (!field.is_empty() && (rest.is_empty() || (rest.starts_with('[') && rest.ends_with(']')))).then_some(field)
}

/// R9, R10, R15: the parameters of a `results` (`drivers: false`) or `drivers` query of
/// `metric`, whose time field has type `time` (`None` without one).
pub fn ask(
    metric: &Metric,
    time: Option<TimeKind>,
    params: &[(String, String)],
    clock: &Clock,
    drivers: bool,
) -> Result<Asked, Refusal> {
    let allowed: &[&str] = if drivers {
        &DRIVERS_PARAMETERS
    } else {
        &RESULTS_PARAMETERS
    };
    let mut last: BTreeMap<&str, &str> = BTreeMap::new();
    let mut filters = Vec::new();
    for (key, value) in params {
        if key == "filter" || key.starts_with("filter[") {
            let field = filter_field(key).ok_or_else(|| {
                invalid(
                    key,
                    "malformed filter parameter; expected filter[field][op]=value | filter[field]=value",
                )
            })?;
            if metric.dimension(field).is_none() {
                return Err(invalid(
                    key,
                    format!("'{field}' is not a dimension of metric {}", metric.name),
                ));
            }
            filters.push((key.clone(), value.clone()));
            continue;
        }
        match allowed.iter().find(|name| **name == key) {
            Some(name) => {
                last.insert(name, value.as_str());
            }
            None => return Err(invalid(key, format!("{key} is not a parameter of this route"))),
        }
    }
    let no_time = |parameter: &str| invalid(parameter, format!("metric {} has no time field", metric.name));
    let time = match time {
        Some(time) => time,
        None => {
            for name in ["rangePreset", "rangeFrom", "rangeTo", "timeBucket", "compareTo"] {
                if last.contains_key(name) {
                    return Err(no_time(name));
                }
            }
            if drivers {
                return Err(Refusal::Invalid {
                    parameter: None,
                    detail: format!("metric {} has no time field", metric.name),
                });
            }
            TimeKind::Datetime
        }
    };
    let has_time = metric.time_field.is_some();
    let time_zone = last.get("timeZone").copied().unwrap_or("UTC").to_owned();
    let zone = if time_zone == "UTC" {
        TimeZone::UTC
    } else {
        TimeZone::get(&time_zone)
            .map_err(|_| invalid("timeZone", format!("timeZone '{time_zone}' is not a known time zone")))?
    };
    let compare = match last.get("compareTo").copied() {
        None if drivers => Some(Compare::Previous),
        None => None,
        Some("previous") => Some(Compare::Previous),
        Some("previous-year") => Some(Compare::PreviousYear),
        Some(other) => {
            return Err(invalid(
                "compareTo",
                format!("compareTo '{other}' is not one of previous, previous-year"),
            ));
        }
    };
    let date = time == TimeKind::Date;
    let range = if has_time {
        let preset = last.get("rangePreset").copied();
        let (from, to) = (last.get("rangeFrom").copied(), last.get("rangeTo").copied());
        let (current, previous, preset) = match (preset, from, to) {
            (Some(_), Some(_), _) => return Err(invalid("rangeFrom", "rangePreset and rangeFrom are exclusive")),
            (Some(_), None, Some(_)) => return Err(invalid("rangeTo", "rangePreset and rangeTo are exclusive")),
            (None, Some(_), None) => return Err(invalid("rangeTo", "rangeFrom needs rangeTo")),
            (None, None, Some(_)) => return Err(invalid("rangeFrom", "rangeTo needs rangeFrom")),
            (None, Some(from), Some(to)) => {
                let (current, previous) = range::resolve_custom(from, to, date).ok_or_else(|| {
                    let form = if date { "YYYY-MM-DD dates" } else { "RFC 3339 instants" };
                    invalid(
                        "rangeFrom",
                        format!("rangeFrom and rangeTo are {form}, rangeFrom first"),
                    )
                })?;
                (current, previous, None)
            }
            (preset, None, None) => {
                let key = match preset {
                    Some(key) => key,
                    None if range::preset(&metric.default_range).is_some() => metric.default_range.as_str(),
                    None => DEFAULT_RANGE,
                };
                let (current, previous) = range::resolve_preset(key, clock.now, &zone, clock.week_start, date)
                    .ok_or_else(|| invalid("rangePreset", format!("rangePreset '{key}' is not a date range preset")))?;
                (current, previous, Some(key.to_owned()))
            }
        };
        let previous = match compare {
            None => None,
            Some(Compare::Previous) => Some(previous),
            Some(Compare::PreviousYear) => Some(
                range::previous_year(&current, &zone, date)
                    .ok_or_else(|| invalid("compareTo", "the range has no previous year"))?,
            ),
        };
        Some(Ranged {
            current,
            preset,
            previous,
        })
    } else {
        None
    };
    let mut group_by = Vec::new();
    if let Some(value) = last.get("groupBy") {
        for name in value.split(',').map(str::trim) {
            if metric.dimension(name).is_none() {
                return Err(invalid(
                    "groupBy",
                    format!("'{name}' is not a dimension of metric {}", metric.name),
                ));
            }
            if !group_by.iter().any(|g: &String| g == name) {
                group_by.push(name.to_owned());
            }
        }
    }
    let time_bucket = last.get("timeBucket").map(|v| (*v).to_owned());
    if let Some(bucket) = &time_bucket
        && bucket != "auto"
        && Unit::parse(bucket).is_none()
    {
        return Err(invalid(
            "timeBucket",
            format!("timeBucket '{bucket}' is not one of minute, hour, day, week, month, quarter, year, auto"),
        ));
    }
    let mut canonical: Vec<(String, String)> = params.to_vec();
    if !last.contains_key("timeZone") {
        canonical.push(("timeZone".into(), time_zone.clone()));
    }
    if drivers && !last.contains_key("compareTo") {
        canonical.push(("compareTo".into(), "previous".into()));
    }
    canonical.sort();
    Ok(Asked {
        range,
        time_zone,
        time_bucket,
        group_by,
        filters,
        compare,
        canonical,
    })
}

/// One `_aggregate` read of the metric's collection (R12): its parameters (the time range
/// filters, `groupBy`, `timeBucket`, `timeZone`, the measure), and the filter sets that narrow
/// it, each parsed on its own and ANDed after the parse, so a repeated parameter can never
/// widen the metric's filter: the metric's, a ratio side's, the query's dimension filters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Read {
    /// The `_aggregate` parameters.
    pub params: Vec<(String, String)>,
    /// The narrowing filter sets, each as list-grammar parameters.
    pub narrowing: Vec<Vec<(String, String)>>,
}

/// What a read answered.
#[derive(Clone, Debug, PartialEq)]
pub struct Aggregated {
    /// The groups, as `Engine::aggregate` orders them.
    pub groups: Vec<Group>,
    /// The bucket unit used (never `auto`), with a time bucket.
    pub unit: Option<Unit>,
}

/// The reads of one query, all in one transaction: kn-core implements it over the request's
/// `TenantTx`, the tests with a recording fake.
pub trait Reads: Send {
    /// An access-stage decision of one collection for the caller.
    type Decision: Send + Sync;
    /// The request's error.
    type Error: From<Refusal> + Send;

    /// The decision for `collection`; `None` when the caller may not read it.
    fn decide<'a>(&'a mut self, collection: &'a str) -> BoxFuture<'a, Result<Option<Self::Decision>, Self::Error>>;

    /// The collection and the scope a decision carries.
    fn subject<'d>(&self, decision: &'d Self::Decision) -> (&'d Collection, &'d ReadScope);

    /// One `_aggregate` read under `decision`.
    fn aggregate<'a>(
        &'a mut self,
        decision: &'a Self::Decision,
        read: &'a Read,
    ) -> BoxFuture<'a, Result<Aggregated, Self::Error>>;

    /// The labels of `keys` of the dimension `field` (R14), one per key, in order: one read per
    /// call at most, under the target collection's own decision for a reference.
    fn labels<'a>(
        &'a mut self,
        decision: &'a Self::Decision,
        field: &'a str,
        keys: &'a [Value],
    ) -> BoxFuture<'a, Result<Vec<String>, Self::Error>>;

    /// The caller's `ui-messages` texts of `keys` (a missing key is left out).
    fn messages<'a>(&'a mut self, keys: &'a [String]) -> BoxFuture<'a, Result<BTreeMap<String, String>, Self::Error>>;
}

/// The settings a query reads.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// `query.aggregate.max-groups`.
    pub max_groups: u64,
    /// `query.aggregate.avg-scale`.
    pub avg_scale: u32,
    /// `query.metrics.max-driver-dimensions`.
    pub max_driver_dimensions: usize,
    /// `query.metrics.drivers-top`.
    pub drivers_top: usize,
}

/// A value as an answer holds it: a decimal string, any other text as is (a date's `min`), or
/// `None` for `null`.
pub type Val = Option<String>;

fn decimal(value: &Val) -> Option<Decimal> {
    let text = value.as_deref()?;
    text.parse::<Decimal>()
        .ok()
        .or_else(|| Decimal::from_scientific(text).ok())
}

fn rounded(value: Decimal, scale: u32) -> String {
    value
        .round_dp_with_strategy(scale, RoundingStrategy::MidpointNearestEven)
        .normalize()
        .to_string()
}

/// A ratio's value (R13): exact, rounded half-even to `scale`; `None` when either side is
/// `null` or the denominator is 0.
pub fn ratio(numerator: &Val, denominator: &Val, scale: u32) -> Val {
    let (n, d) = (decimal(numerator)?, decimal(denominator)?);
    if d.is_zero() {
        return None;
    }
    n.checked_div(d).map(|q| rounded(q, scale))
}

/// `value − previous` (R13); `None` when either is `null` or not a number.
pub fn delta(value: &Val, previous: &Val) -> Val {
    decimal(value)?.checked_sub(decimal(previous)?).map(|d| d.to_string())
}

/// `delta / abs(previous)` (R13, p2/43 R24); `None` when `previous` is 0 or either is `null`.
pub fn delta_ratio(value: &Val, previous: &Val, scale: u32) -> Val {
    let p = decimal(previous)?;
    if p.is_zero() {
        return None;
    }
    let d = decimal(value)?.checked_sub(p)?;
    d.checked_div(p.abs()).map(|q| rounded(q, scale))
}

/// A group's value of `side` (a count, or the measure of its field), rendered as text.
fn value_of(group: &Group, side: &Simple) -> Val {
    let Some(measure) = side.kind.measure() else {
        return Some(group.count.to_string());
    };
    let field = side.field.as_deref()?;
    let value = group
        .measures
        .iter()
        .find(|(m, _)| *m == measure)
        .and_then(|(_, values)| values.get(field))?;
    match value {
        Value::Null => None,
        Value::String(text) => Some(match text.parse::<Decimal>() {
            Ok(d) => d.to_string(),
            Err(_) => text.clone(),
        }),
        other => Some(match decimal(&Some(other.to_string())) {
            Some(d) => d.to_string(),
            None => other.to_string(),
        }),
    }
}

/// One group of one read, ready to pair.
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    /// The i-th time bucket it falls in, with a time bucket.
    pub bucket: Option<usize>,
    /// Its full key: the time field's member first with a bucket, then the dimensions'.
    pub key: Map<String, Value>,
    /// The dimension part of the key, as one text (the pairing key).
    pub dims: String,
    /// Its value.
    pub value: Val,
}

fn dims_of(key: &Map<String, Value>, dims: &[String]) -> String {
    Value::Array(
        dims.iter()
            .map(|d| key.get(d).cloned().unwrap_or(Value::Null))
            .collect(),
    )
    .to_string()
}

/// The groups of a read as cells: the bucket index is the order of the time member's first
/// appearance (`_aggregate` answers bucket by bucket).
fn cells(groups: &[Group], time_field: Option<&str>, dims: &[String], side: &Simple) -> Vec<Cell> {
    let mut starts: Vec<Value> = Vec::new();
    groups
        .iter()
        .map(|group| {
            let bucket = time_field.map(|field| {
                let start = group.key.get(field).cloned().unwrap_or(Value::Null);
                match starts.iter().position(|s| *s == start) {
                    Some(i) => i,
                    None => {
                        starts.push(start);
                        starts.len() - 1
                    }
                }
            });
            Cell {
                bucket,
                key: group.key.clone(),
                dims: dims_of(&group.key, dims),
                value: value_of(group, side),
            }
        })
        .collect()
}

/// A missing side's value: a count of no rows is 0, any other measure of no rows `null`.
fn absent(kind: Kind) -> Val {
    (kind == Kind::Count).then(|| "0".to_owned())
}

/// A ratio's cells: the numerator's and the denominator's paired by (bucket, dimensions), the
/// union of both in the numerator's order, then the denominator's own.
fn ratio_cells(numerator: Vec<Cell>, denominator: Vec<Cell>, kinds: (Kind, Kind), scale: u32) -> Vec<Cell> {
    let mut out: Vec<Cell> = Vec::new();
    let mut den: Vec<Option<Cell>> = denominator.into_iter().map(Some).collect();
    for n in numerator {
        let d = den
            .iter_mut()
            .find(|d| d.as_ref().is_some_and(|d| d.bucket == n.bucket && d.dims == n.dims))
            .and_then(Option::take);
        let d_value = d.map_or_else(|| absent(kinds.1), |d| d.value);
        out.push(Cell {
            value: ratio(&n.value, &d_value, scale),
            ..n
        });
    }
    for d in den.into_iter().flatten() {
        out.push(Cell {
            value: ratio(&absent(kinds.0), &d.value, scale),
            ..d
        });
    }
    out
}

/// One group of an answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Paired {
    /// The key, as the current range's group holds it.
    pub key: Map<String, Value>,
    /// The current value.
    pub value: Val,
    /// With `compareTo`, the previous value (`Some(None)` is `null`).
    pub previous: Option<Val>,
}

/// R11's pairing. Without a time bucket, groups pair by key, the answer holding the union (the
/// current order, then keys of the previous range only). With one, the i-th previous bucket
/// pairs with the i-th current one and each bucket holds the union of its pair's keys; current
/// buckets past the previous range's end have `previous: null`, and the previous range's extra
/// buckets are dropped. `previous` is `None` without a comparison.
pub fn pair(current: Vec<Cell>, previous: Option<Vec<Cell>>, time_field: Option<&str>) -> Vec<Paired> {
    let Some(previous) = previous else {
        return current
            .into_iter()
            .map(|c| Paired {
                key: c.key,
                value: c.value,
                previous: None,
            })
            .collect();
    };
    let mut out = Vec::new();
    let bucketed = current.iter().any(|c| c.bucket.is_some());
    if !bucketed {
        let mut rest: Vec<Option<Cell>> = previous.into_iter().map(Some).collect();
        for c in current {
            let p = rest
                .iter_mut()
                .find(|p| p.as_ref().is_some_and(|p| p.dims == c.dims))
                .and_then(Option::take);
            out.push(Paired {
                key: c.key,
                value: c.value,
                previous: Some(p.and_then(|p| p.value)),
            });
        }
        for p in rest.into_iter().flatten() {
            out.push(Paired {
                key: p.key,
                value: None,
                previous: Some(p.value),
            });
        }
        return out;
    }
    let previous_buckets = previous.iter().filter_map(|p| p.bucket).max().map_or(0, |b| b + 1);
    let current_buckets = current.iter().filter_map(|c| c.bucket).max().map_or(0, |b| b + 1);
    for i in 0..current_buckets {
        let here: Vec<&Cell> = current.iter().filter(|c| c.bucket == Some(i)).collect();
        let Some(start) = time_field.and_then(|f| here.first().and_then(|c| c.key.get(f)).cloned()) else {
            continue;
        };
        if i >= previous_buckets {
            out.extend(here.into_iter().map(|c| Paired {
                key: c.key.clone(),
                value: c.value.clone(),
                previous: Some(None),
            }));
            continue;
        }
        let mut theirs: Vec<Option<&Cell>> = previous.iter().filter(|p| p.bucket == Some(i)).map(Some).collect();
        for c in here {
            let p = theirs
                .iter_mut()
                .find(|p| p.is_some_and(|p| p.dims == c.dims))
                .and_then(Option::take);
            out.push(Paired {
                key: c.key.clone(),
                value: c.value.clone(),
                previous: Some(p.and_then(|p| p.value.clone())),
            });
        }
        for p in theirs.into_iter().flatten() {
            let mut key = p.key.clone();
            if let Some(field) = time_field {
                key.insert(field.to_owned(), start.clone());
            }
            out.push(Paired {
                key,
                value: None,
                previous: Some(p.value.clone()),
            });
        }
    }
    out
}

/// A value object of an answer (R13): `{value, previous?, delta?, deltaRatio?}`.
fn value_object(value: &Val, previous: &Option<Val>, scale: u32) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("value".into(), json!(value));
    if let Some(previous) = previous {
        out.insert("previous".into(), json!(previous));
        out.insert("delta".into(), json!(delta(value, previous)));
        out.insert("deltaRatio".into(), json!(delta_ratio(value, previous, scale)));
    }
    out
}

/// The parameters and narrowing of one read of `side`.
fn read_of(
    metric: &Metric,
    side: &Simple,
    window: Option<&Window>,
    bucket: Option<&str>,
    dims: &[String],
    asked: &Asked,
) -> Read {
    let mut params = Vec::new();
    if let (Some(window), Some(field)) = (window, metric.time_field.as_deref()) {
        params.push((format!("filter[{field}][gte]"), window.from.clone()));
        params.push((format!("filter[{field}][lt]"), window.to.clone()));
    }
    let mut group: Vec<String> = Vec::new();
    if let (Some(_), Some(field)) = (bucket, metric.time_field.as_deref()) {
        group.push(field.to_owned());
    }
    group.extend(dims.iter().cloned());
    if !group.is_empty() {
        params.push(("groupBy".into(), group.join(",")));
    }
    if let Some(bucket) = bucket {
        params.push(("timeBucket".into(), bucket.to_owned()));
        params.push(("timeZone".into(), asked.time_zone.clone()));
    }
    if let (Some(measure), Some(field)) = (side.kind.measure(), side.field.as_deref()) {
        params.push((measure.parameter().into(), field.to_owned()));
    }
    let mut narrowing = Vec::new();
    for filter in [&metric.filter, &side.filter].into_iter().flatten() {
        let set = filter_params(filter);
        if !set.is_empty() {
            narrowing.push(set);
        }
    }
    if !asked.filters.is_empty() {
        narrowing.push(asked.filters.clone());
    }
    Read { params, narrowing }
}

/// The decision of `metric`'s collection, or `404 METRIC_NOT_FOUND` when it is unreadable, the
/// metric is inactive, or a field it names is hidden (R7, R8).
pub async fn decided<R: Reads>(reads: &mut R, metric: &Metric) -> Result<R::Decision, R::Error> {
    let not_found = || R::Error::from(Refusal::NotFound(metric.name.clone()));
    if !metric.active {
        return Err(not_found());
    }
    let decision = reads.decide(&metric.collection).await?.ok_or_else(not_found)?;
    let (collection, scope) = reads.subject(&decision);
    if !metric.visible(collection, scope) {
        return Err(not_found());
    }
    Ok(decision)
}

fn time_kind(collection: &Collection, metric: &Metric) -> Option<TimeKind> {
    let field = collection.field(metric.time_field.as_deref()?)?;
    Some(match field.storage() {
        StorageType::Date => TimeKind::Date,
        _ => TimeKind::Datetime,
    })
}

/// The cells of one grouped read of every side: one per side, a ratio's merged.
#[allow(clippy::too_many_arguments)]
async fn side_cells<R: Reads>(
    reads: &mut R,
    decision: &R::Decision,
    metric: &Metric,
    window: Option<&Window>,
    bucket: Option<&str>,
    dims: &[String],
    asked: &Asked,
    scale: u32,
) -> Result<(Vec<Cell>, Option<Unit>), R::Error> {
    let time_field = bucket.and(metric.time_field.as_deref());
    let mut per_side = Vec::new();
    let mut unit = None;
    let mut bucket = bucket.map(str::to_owned);
    for side in metric.measure.sides() {
        let read = read_of(metric, side, window, bucket.as_deref(), dims, asked);
        let answered = reads.aggregate(decision, &read).await?;
        if let Some(used) = answered.unit {
            unit = Some(used);
            // A ratio's second side uses the unit `auto` chose for the first.
            bucket = Some(used.name().to_owned());
        }
        per_side.push((side.kind, cells(&answered.groups, time_field, dims, side)));
    }
    let cells = match <[_; 2]>::try_from(per_side) {
        Ok([(n_kind, n), (d_kind, d)]) => ratio_cells(n, d, (n_kind, d_kind), scale),
        Err(mut one) => one.pop().map(|(_, c)| c).unwrap_or_default(),
    };
    Ok((cells, unit))
}

fn total_of(cells: Vec<Cell>, metric: &Metric) -> Val {
    cells
        .into_iter()
        .next()
        .and_then(|c| c.value)
        .or_else(|| match &metric.measure {
            MeasureDef::Simple(simple) => absent(simple.kind),
            MeasureDef::Ratio { .. } => None,
        })
}

fn range_object(window: &Window, preset: Option<&str>) -> Value {
    let mut out = json!({"from": window.from, "to": window.to});
    if let Some(preset) = preset {
        out["preset"] = json!(preset);
    }
    out
}

/// The labels of `groups`' dimension keys (R14), one `labels` call per dimension.
async fn label_groups<R: Reads>(
    reads: &mut R,
    decision: &R::Decision,
    dims: &[String],
    keys: &[Map<String, Value>],
) -> Result<Vec<Map<String, Value>>, R::Error> {
    let mut labels: Vec<Map<String, Value>> = keys.iter().map(|_| Map::new()).collect();
    for dim in dims {
        let mut distinct: Vec<Value> = Vec::new();
        for key in keys {
            let value = key.get(dim).cloned().unwrap_or(Value::Null);
            if !distinct.contains(&value) {
                distinct.push(value);
            }
        }
        if distinct.is_empty() {
            continue;
        }
        let texts = reads.labels(decision, dim, &distinct).await?;
        for (key, label) in keys.iter().zip(labels.iter_mut()) {
            let value = key.get(dim).cloned().unwrap_or(Value::Null);
            if let Some(i) = distinct.iter().position(|d| *d == value) {
                label.insert(dim.clone(), json!(texts.get(i).cloned().unwrap_or_default()));
            }
        }
    }
    Ok(labels)
}

/// The zone `name` names (`ask` checked it); UTC otherwise.
fn zone_of(name: &str) -> TimeZone {
    if name == "UTC" {
        return TimeZone::UTC;
    }
    TimeZone::get(name).unwrap_or(TimeZone::UTC)
}

/// R14: a time bucket's key, `_aggregate`'s UTC instant, as an RFC 3339 instant with `zone`'s
/// offset at that instant (`2026-03-01T00:00:00+01:00`); `None` for anything else, such as a
/// `DATE` field's `YYYY-MM-DD`, which stays as it is. A zero offset keeps `Z`.
pub fn bucket_key(text: &str, zone: &TimeZone) -> Option<String> {
    if !text.contains('T') {
        return None;
    }
    let instant = text.parse::<Timestamp>().ok()?;
    let offset = zone.to_offset(instant);
    if offset.seconds() == 0 {
        return Some(instant.to_string());
    }
    Some(instant.display_with_offset(offset).to_string())
}

/// `GET /api/metric-definitions/{name}/results` (R9–R14): the `metric-results` attributes and
/// the canonical parameters of `links.self`.
pub async fn results<R: Reads>(
    reads: &mut R,
    metric: &Metric,
    params: &[(String, String)],
    clock: &Clock,
    limits: &Limits,
) -> Result<(Map<String, Value>, Vec<(String, String)>), R::Error> {
    let decision = decided(reads, metric).await?;
    let time = time_kind(reads.subject(&decision).0, metric);
    let asked = ask(metric, time, params, clock, false)?;
    let scale = limits.avg_scale;
    let current = asked.range.as_ref().map(|r| &r.current);
    let previous = asked.range.as_ref().and_then(|r| r.previous.as_ref());
    // The total, over the whole range.
    let (now, _) = side_cells(reads, &decision, metric, current, None, &[], &asked, scale).await?;
    let mut total_previous = None;
    if let Some(window) = previous {
        let (cells, _) = side_cells(reads, &decision, metric, Some(window), None, &[], &asked, scale).await?;
        total_previous = Some(total_of(cells, metric));
    }
    let total = value_object(&total_of(now, metric), &total_previous, scale);
    // The groups.
    let bucket = asked.time_bucket.as_deref();
    let time_field = bucket.and(metric.time_field.as_deref());
    let mut unit = None;
    let mut paired = Vec::new();
    if bucket.is_some() || !asked.group_by.is_empty() {
        let (cells, used) = side_cells(
            reads,
            &decision,
            metric,
            current,
            bucket,
            &asked.group_by,
            &asked,
            scale,
        )
        .await?;
        unit = used;
        let earlier = match previous {
            Some(window) => {
                let bucket = unit.map(Unit::name).or(bucket);
                Some(
                    side_cells(
                        reads,
                        &decision,
                        metric,
                        Some(window),
                        bucket,
                        &asked.group_by,
                        &asked,
                        scale,
                    )
                    .await?
                    .0,
                )
            }
            None => None,
        };
        paired = pair(cells, earlier, time_field);
        // R14: a bucket's key is its start in `timeZone`, after the pairing matched by position.
        if let Some(field) = time_field {
            let zone = zone_of(&asked.time_zone);
            for p in &mut paired {
                if let Some(Value::String(text)) = p.key.get_mut(field)
                    && let Some(local) = bucket_key(text, &zone)
                {
                    *text = local;
                }
            }
        }
        if paired.len() as u64 > limits.max_groups {
            return Err(Refusal::TooLarge {
                limit: limits.max_groups,
                parameter: if bucket.is_some() { "timeBucket" } else { "groupBy" },
            }
            .into());
        }
    }
    let keys: Vec<Map<String, Value>> = paired.iter().map(|p| p.key.clone()).collect();
    let labels = label_groups(reads, &decision, &asked.group_by, &keys).await?;
    let groups: Vec<Value> = paired
        .iter()
        .zip(labels)
        .map(|(p, label)| {
            let mut object = Map::new();
            object.insert("key".into(), Value::Object(p.key.clone()));
            object.insert("label".into(), Value::Object(label));
            object.extend(value_object(&p.value, &p.previous, scale));
            Value::Object(object)
        })
        .collect();
    let mut group_by: Vec<String> = time_field.map(str::to_owned).into_iter().collect();
    group_by.extend(asked.group_by.iter().cloned());
    let mut attributes = Map::new();
    attributes.insert("metric".into(), json!(metric.name));
    attributes.insert("displayName".into(), json!(metric.display_name));
    attributes.insert("format".into(), metric.format());
    attributes.insert("goodDirection".into(), json!(metric.good_direction));
    if let Some(range) = &asked.range {
        attributes.insert("range".into(), range_object(&range.current, range.preset.as_deref()));
        if let Some(previous) = &range.previous {
            attributes.insert("previousRange".into(), range_object(previous, None));
        }
    }
    attributes.insert("timeZone".into(), json!(asked.time_zone));
    if let Some(unit) = unit {
        attributes.insert("timeBucket".into(), json!(unit.name()));
    }
    attributes.insert("groupBy".into(), json!(group_by));
    attributes.insert("total".into(), Value::Object(total));
    attributes.insert("groups".into(), Value::Array(groups));
    Ok((attributes, asked.canonical))
}

/// The sum of the values of `cells` (an additive measure's total, R15); `None` when every
/// value is `null` or there is none.
fn sum_of(cells: &[Cell]) -> Val {
    let mut total: Option<Decimal> = None;
    for value in cells.iter().filter_map(|c| decimal(&c.value)) {
        total = Some(total.map_or(Some(value), |t| t.checked_add(value))?);
    }
    total.map(|t| t.to_string())
}

/// `GET /api/metric-definitions/{name}/drivers` (R15): the `metric-drivers` attributes and the
/// canonical parameters. For each of the first `max-driver-dimensions` dimensions, one grouped
/// read per range, so at most `2 × max-driver-dimensions` aggregates (R21): the total is the
/// sum of the first dimension's groups (only `count` and `sum` have drivers, and they add up),
/// or, with no dimension, two ungrouped reads.
pub async fn drivers<R: Reads>(
    reads: &mut R,
    metric: &Metric,
    params: &[(String, String)],
    clock: &Clock,
    limits: &Limits,
) -> Result<(Map<String, Value>, Vec<(String, String)>), R::Error> {
    let decision = decided(reads, metric).await?;
    let time = time_kind(reads.subject(&decision).0, metric);
    let asked = ask(metric, time, params, clock, true)?;
    let additive = matches!(&metric.measure, MeasureDef::Simple(s) if matches!(s.kind, Kind::Count | Kind::Sum));
    if !additive {
        return Err(Refusal::Invalid {
            parameter: None,
            detail: "drivers need a count or sum measure".into(),
        }
        .into());
    }
    let scale = limits.avg_scale;
    let range = asked.range.clone().ok_or_else(|| Refusal::Invalid {
        parameter: None,
        detail: format!("metric {} has no time field", metric.name),
    })?;
    let previous = range.previous.clone().unwrap_or_else(|| range.current.clone());
    let chosen: Vec<&Dimension> = metric.dimensions.iter().take(limits.max_driver_dimensions).collect();
    let mut total: Option<(Val, Val)> = None;
    let mut by_dimension = Vec::new();
    for dimension in &chosen {
        let dims = std::slice::from_ref(&dimension.field);
        let (now, _) = side_cells(
            reads,
            &decision,
            metric,
            Some(&range.current),
            None,
            dims,
            &asked,
            scale,
        )
        .await?;
        let (then, _) = side_cells(reads, &decision, metric, Some(&previous), None, dims, &asked, scale).await?;
        if total.is_none() {
            total = Some((sum_of(&now), sum_of(&then)));
        }
        by_dimension.push((dimension, pair(now, Some(then), None)));
    }
    let (value, before) = match total {
        Some(total) => total,
        None => {
            let (now, _) = side_cells(reads, &decision, metric, Some(&range.current), None, &[], &asked, scale).await?;
            let (then, _) = side_cells(reads, &decision, metric, Some(&previous), None, &[], &asked, scale).await?;
            (total_of(now, metric), total_of(then, metric))
        }
    };
    let total_delta = delta(&value, &before);
    let total_object = value_object(&value, &Some(before), scale);
    let keys: Vec<String> = metric.message_keys();
    let messages = if keys.is_empty() {
        BTreeMap::new()
    } else {
        reads.messages(&keys).await?
    };
    let mut dimensions = Vec::new();
    for (dimension, mut paired) in by_dimension {
        let magnitude = |p: &Paired| {
            let previous = p.previous.clone().flatten();
            decimal(&delta(&p.value, &previous)).map(|d| d.abs())
        };
        // Largest |delta| first; a null delta last; ties keep `_aggregate`'s order.
        paired.sort_by(|a, b| match (magnitude(a), magnitude(b)) {
            (Some(a), Some(b)) => b.cmp(&a),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        });
        paired.truncate(limits.drivers_top);
        let keys: Vec<Map<String, Value>> = paired.iter().map(|p| p.key.clone()).collect();
        let labels = label_groups(reads, &decision, std::slice::from_ref(&dimension.field), &keys).await?;
        let values: Vec<Value> = paired
            .iter()
            .zip(labels)
            .map(|(p, label)| {
                let previous = p.previous.clone().flatten();
                let d = delta(&p.value, &previous);
                let share = match decimal(&total_delta) {
                    Some(t) if !t.is_zero() => decimal(&d).and_then(|d| d.checked_div(t)).map(|s| rounded(s, scale)),
                    _ => None,
                };
                json!({
                    "key": p.key.get(&dimension.field).cloned().unwrap_or(Value::Null),
                    "label": label.get(&dimension.field).cloned().unwrap_or_else(|| json!("")),
                    "value": p.value,
                    "previous": previous,
                    "delta": d,
                    "deltaRatio": delta_ratio(&p.value, &previous, scale),
                    "share": share,
                })
            })
            .collect();
        let collection = reads.subject(&decision).0;
        dimensions.push(json!({
            "field": dimension.field,
            "label": dimension_label(dimension, collection, &messages),
            "values": values,
        }));
    }
    let mut attributes = Map::new();
    attributes.insert("metric".into(), json!(metric.name));
    attributes.insert("displayName".into(), json!(metric.display_name));
    attributes.insert("format".into(), metric.format());
    attributes.insert("goodDirection".into(), json!(metric.good_direction));
    attributes.insert("range".into(), range_object(&range.current, range.preset.as_deref()));
    attributes.insert("previousRange".into(), range_object(&previous, None));
    attributes.insert("timeZone".into(), json!(asked.time_zone));
    attributes.insert("total".into(), Value::Object(total_object));
    attributes.insert("dimensions".into(), Value::Array(dimensions));
    Ok((attributes, asked.canonical))
}

#[cfg(test)]
mod tests;
