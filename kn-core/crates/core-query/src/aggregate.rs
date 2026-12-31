//! `GET /api/{collection}/_aggregate` (spec p2/03 → Aggregate contract): counts and measures per
//! group over every row a list with the same filters would return, in one `SELECT … GROUP BY`
//! in the request's read snapshot (C15), never in memory.
//!
//! - [`parse`]: `filter[…]` (the list grammar), `groupBy`, `sumOf`, `avgOf`, `minOf`, `maxOf`;
//!   each named field served, in the read scope's field set, and of a type the parameter takes.
//! - [`select`]: the statement, its values bound, the read scope's predicate in `WHERE`, groups
//!   ordered by `count` descending then the keys ascending (byte order, nulls last), at most
//!   `max_groups + 1` of them.
//! - [`groups`]: the rows as groups, each value rendered as the field's record values are; `avg`
//!   exact, rounded half-even to `query.aggregate.avg-scale` digits (C18).
//! - kn-dev spec p2/43: `timeBucket` and `timeZone` bucket the first `groupBy` field by a
//!   calendar unit ([`buckets`]); the statement bins rows by the buckets' starts, and [`groups`]
//!   fills the answer with every bucket × every other key combination that occurs (R5).

use std::cmp::Ordering;
use std::collections::BTreeMap;

use core_catalogs::StorageType;
use core_catalogs::money::RoundingMode;
use core_metadata::store::decimal_column;
use core_model::Collection;
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use rust_decimal::{Decimal, RoundingStrategy};
use sea_query::extension::postgres::PgExpr as _;
use sea_query::{Alias, Asterisk, Expr, Func, NullOrdering, Order, Query, SelectStatement};
use serde_json::{Map, Number, Value};
use sha2::{Digest as _, Sha256};

use crate::error::QueryError;
use crate::grammar::{self, Condition, QueryField, query_field};
use crate::operator::Operator;
use crate::scope::ReadScope;
use crate::sql::{self, Source};

/// `query.aggregate.max-group-by`.
pub const MAX_GROUP_BY: &str = "query.aggregate.max-group-by";
/// `query.aggregate.max-groups`.
pub const MAX_GROUPS: &str = "query.aggregate.max-groups";
/// `query.aggregate.money-rounding` (kn-dev spec p10/03 R28).
pub const MONEY_ROUNDING: &str = "query.aggregate.money-rounding";
/// `query.aggregate.avg-scale`.
pub const AVG_SCALE: &str = "query.aggregate.avg-scale";

/// `query.aggregate.auto-max-buckets` (kn-dev spec p2/43 R8).
pub const AUTO_MAX_BUCKETS: &str = "query.aggregate.auto-max-buckets";
/// `calendar.week-start` (kn-dev spec p2/43 R8).
pub const WEEK_START: &str = "calendar.week-start";

/// The implementation parameters of the route that name fields (spec p2/40 rule 2.3).
pub const PARAMETERS: [&str; 5] = ["groupBy", "sumOf", "avgOf", "minOf", "maxOf"];

/// The bucket parameters of the route (kn-dev spec p2/43 R1, R2).
pub const BUCKET_PARAMETERS: [&str; 2] = ["timeBucket", "timeZone"];

/// Every implementation parameter of the route.
pub const ALL_PARAMETERS: [&str; 7] = ["groupBy", "sumOf", "avgOf", "minOf", "maxOf", "timeBucket", "timeZone"];

pub mod buckets;

use buckets::{Bounds, Calendar, Point, Unit};

/// A measure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Measure {
    /// `sumOf`.
    Sum,
    /// `avgOf`.
    Avg,
    /// `minOf`.
    Min,
    /// `maxOf`.
    Max,
}

impl Measure {
    /// Every measure, in answer order.
    pub const ALL: [Measure; 4] = [Measure::Sum, Measure::Avg, Measure::Min, Measure::Max];

    /// The request parameter.
    pub fn parameter(self) -> &'static str {
        match self {
            Measure::Sum => "sumOf",
            Measure::Avg => "avgOf",
            Measure::Min => "minOf",
            Measure::Max => "maxOf",
        }
    }

    /// The group member.
    pub fn member(self) -> &'static str {
        match self {
            Measure::Sum => "sum",
            Measure::Avg => "avg",
            Measure::Min => "min",
            Measure::Max => "max",
        }
    }

    fn admits(self, storage: StorageType) -> bool {
        match self {
            Measure::Sum | Measure::Avg => {
                matches!(
                    storage,
                    StorageType::Integer | StorageType::Float | StorageType::Decimal
                )
            }
            Measure::Min | Measure::Max => Operator::Gt.applies_to(storage),
        }
    }
}

/// A parsed aggregate request.
#[derive(Clone, Debug, PartialEq)]
pub struct AggregateQuery {
    /// The list's filters, ANDed.
    pub filters: Vec<Condition>,
    /// The grouping fields, in request order.
    pub group_by: Vec<QueryField>,
    /// The measured fields of each measure, in request order.
    pub measures: Vec<(Measure, Vec<QueryField>)>,
    /// The canonical parameters: sorted by name, each value as parsed (spec → Identity).
    pub canonical: Vec<(String, String)>,
    /// The time bucket of the first `groupBy` field (kn-dev spec p2/43).
    pub bucket: Option<Bucket>,
    /// The currency of each measured `MONEY` amount that is not grouped by it: the field's fixed
    /// code or the request's pin, by the money field's name (kn-dev spec p10/03 R28).
    pub money_codes: BTreeMap<String, String>,
    /// How `avgOf` over money rounds its exact quotient once (`query.aggregate.money-rounding`).
    pub money_rounding: RoundingMode,
}

/// The time bucket of an aggregate (kn-dev spec p2/43 R1–R6).
#[derive(Clone, Debug, PartialEq)]
pub struct Bucket {
    /// The unit used (never `auto`).
    pub unit: Unit,
    /// The zone the answer echoes: `None` for a `DATE` field (R2).
    pub zone: Option<String>,
    /// The bucket starts plus the end of the last one; `None` when there are more than
    /// `query.aggregate.max-groups` buckets (R7: refused before any row is read).
    pub thresholds: Option<Vec<Point>>,
}

impl Bucket {
    /// The number of buckets.
    pub fn len(&self) -> usize {
        self.thresholds.as_ref().map_or(0, |t| t.len().saturating_sub(1))
    }

    /// Whether there is no bucket.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The aggregate's limits, from the settings.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// `query.filter.in-max-values`.
    pub in_max: usize,
    /// `query.aggregate.max-group-by`.
    pub max_group_by: usize,
    /// `query.aggregate.max-groups`.
    pub max_groups: u64,
    /// `query.aggregate.auto-max-buckets`.
    pub auto_max_buckets: u64,
    /// `calendar.week-start`, 1–7.
    pub week_start: i8,
    /// `query.aggregate.money-rounding` (kn-dev spec p10/03 R28).
    pub money_rounding: RoundingMode,
}

impl Limits {
    /// The limits with the seeded defaults past `in_max` and `max_group_by`.
    pub fn new(in_max: usize, max_group_by: usize) -> Self {
        Self {
            in_max,
            max_group_by,
            max_groups: 1000,
            auto_max_buckets: 100,
            week_start: 1,
            money_rounding: RoundingMode::HalfEven,
        }
    }
}

/// A bound of the bucketed field in `filters`: the tightest `gte`/`gt` and `lt`/`lte` (R3).
pub fn bounds_of(filters: &[Condition], field: &QueryField) -> Option<Bounds> {
    let point = |value: &grammar::Typed| match value {
        grammar::Typed::Instant(text) => text.parse::<Timestamp>().ok().map(Point::Instant),
        grammar::Typed::Date(text) => text.parse::<Date>().ok().map(Point::Date),
        _ => None,
    };
    let mut lower: Option<Point> = None;
    let mut upper: Option<(Point, bool)> = None;
    for condition in filters {
        let Condition::Compare { field: f, op, value } = condition else {
            continue;
        };
        if f.name != field.name {
            continue;
        }
        let Some(p) = point(value) else { continue };
        match op {
            Operator::Gte | Operator::Gt => lower = Some(lower.map_or(p, |l| l.max(p))),
            Operator::Lt | Operator::Lte => {
                let inclusive = *op == Operator::Lte;
                upper = Some(match upper {
                    Some((u, i)) if u < p || (u == p && !i) => (u, i),
                    _ => (p, inclusive),
                });
            }
            _ => {}
        }
    }
    let (upper, upper_inclusive) = upper?;
    Some(Bounds {
        lower: lower?,
        upper,
        upper_inclusive,
    })
}

/// `timeBucket` and `timeZone` (R1–R3, R6).
fn bucket_of(
    params: &[(String, String)],
    filters: &[Condition],
    group_by: &[QueryField],
    limits: Limits,
) -> Result<Option<Bucket>, QueryError> {
    let last = |name: &str| params.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    let Some(value) = last("timeBucket") else {
        if last("timeZone").is_some() {
            return Err(QueryError::new("timeZone", "timeZone needs timeBucket"));
        }
        return Ok(None);
    };
    let unit = match value {
        "auto" => None,
        other => Some(Unit::parse(other).ok_or_else(|| {
            QueryError::new(
                "timeBucket",
                format!("timeBucket '{other}' is not one of minute, hour, day, week, month, quarter, year, auto"),
            )
        })?),
    };
    let first = group_by
        .first()
        .filter(|f| matches!(f.storage, StorageType::Date | StorageType::Datetime))
        .ok_or_else(|| {
            QueryError::new(
                "timeBucket",
                "timeBucket needs a date or date-time field first in groupBy",
            )
        })?;
    let dated = first.storage == StorageType::Date;
    if let Some(unit) = unit
        && dated
        && !unit.applies_to_date()
    {
        return Err(QueryError::new(
            "timeBucket",
            format!(
                "timeBucket '{}' does not apply to field '{}' of type {}",
                unit.name(),
                first.name,
                first.type_name
            ),
        )
        .at(&first.name));
    }
    let zone_name = last("timeZone").unwrap_or("UTC");
    let zone = TimeZone::get(zone_name)
        .map_err(|_| QueryError::new("timeZone", format!("timeZone '{zone_name}' is not a known time zone")))?;
    let bounds = bounds_of(filters, first).ok_or_else(|| {
        QueryError::new(
            "timeBucket",
            format!("timeBucket needs filter[{0}][gte] and filter[{0}][lt]", first.name),
        )
    })?;
    let calendar = Calendar {
        zone: if dated { TimeZone::UTC } else { zone },
        week_start: limits.week_start.clamp(1, 7),
    };
    let unit = unit.unwrap_or_else(|| buckets::auto(&bounds, &calendar, limits.auto_max_buckets));
    Ok(Some(Bucket {
        unit,
        zone: (!dated).then(|| zone_name.to_owned()),
        thresholds: buckets::thresholds(&bounds, unit, &calendar, limits.max_groups),
    }))
}

/// The field names of a list parameter, distinct, in request order; an empty value or name is
/// `400`.
fn names<'p>(parameter: &str, value: &'p str) -> Result<Vec<&'p str>, QueryError> {
    let mut out: Vec<&str> = Vec::new();
    for name in value.split(',').map(str::trim) {
        if name.is_empty() {
            return Err(QueryError::new(
                parameter,
                format!("{parameter} needs at least one field name"),
            ));
        }
        if !out.contains(&name) {
            out.push(name);
        }
    }
    Ok(out)
}

/// The field `name` a parameter names: served, in the scope's field set, of a type `admits`.
fn field(
    parameter: &str,
    name: &str,
    collection: &Collection,
    scope: &ReadScope,
    admits: impl Fn(&QueryField) -> bool,
) -> Result<QueryField, QueryError> {
    let unknown = || format!("Field '{name}' does not exist in collection '{}'", collection.name());
    if !scope.admits_field(grammar::base_name(collection, name)) {
        return Err(QueryError::new(parameter, unknown()).at(name));
    }
    let field =
        query_field(collection, name).ok_or_else(|| grammar::refused_field(collection, parameter, name, unknown()))?;
    if !admits(&field) || field.config.many {
        return Err(QueryError::new(
            parameter,
            format!(
                "{parameter} does not apply to field '{name}' of type {}",
                field.type_name
            ),
        )
        .at(name));
    }
    Ok(field)
}

/// The parameters of an aggregate that name fields, beside `filter`: what
/// [`crate::grammar::hidden_names`] scans.
pub fn naming_parameters() -> Vec<&'static str> {
    let mut names = vec!["groupBy"];
    names.extend(Measure::ALL.iter().map(|measure| measure.parameter()));
    names
}

/// Parses an aggregate request on `collection` read through `scope`. A repeated parameter keeps
/// its last value (as the list's `sort` does).
pub fn parse(
    params: &[(String, String)],
    collection: &Collection,
    scope: &ReadScope,
    limits: Limits,
) -> Result<AggregateQuery, QueryError> {
    let filters = grammar::filters(params, collection, limits.in_max)?;
    let last = |name: &str| params.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    let mut canonical: Vec<(String, String)> = params
        .iter()
        .filter(|(k, _)| k == "filter" || k.starts_with("filter["))
        .cloned()
        .collect();
    let mut group_by = Vec::new();
    if let Some(value) = last("groupBy") {
        let fields = names("groupBy", value)?;
        if fields.len() > limits.max_group_by {
            return Err(QueryError::new(
                "groupBy",
                format!("groupBy names more than {} fields", limits.max_group_by),
            ));
        }
        for name in &fields {
            // Spec p10/03 R28: a money amount is grouped only by its currency, never alone.
            group_by.push(field("groupBy", name, collection, scope, |f| {
                Operator::Eq.applies_to(f.storage)
                    && f.storage != core_catalogs::StorageType::Money
                    && f.money != Some(grammar::MoneyPart::Amount)
            })?);
        }
        canonical.push(("groupBy".into(), fields.join(",")));
    }
    let mut measures = Vec::new();
    let mut money_codes = BTreeMap::new();
    for measure in Measure::ALL {
        let Some(value) = last(measure.parameter()) else {
            continue;
        };
        let fields = names(measure.parameter(), value)?;
        let mut parsed = Vec::with_capacity(fields.len());
        for name in &fields {
            parsed.push(field(measure.parameter(), name, collection, scope, |f| {
                measure.admits(f.storage)
            })?);
        }
        canonical.push((measure.parameter().into(), fields.join(",")));
        // Spec p10/03 R25, R28: a sum, minimum or maximum of an amount is currency-closed.
        for measured in parsed.iter().filter(|f| f.money == Some(grammar::MoneyPart::Amount)) {
            let base = grammar::base_name(collection, &measured.name);
            let grouped = group_by.iter().any(|g| g.name == format!("{base}.currency"));
            let code = collection
                .field(base)
                .and_then(|f| grammar::closed_currency(f, &grammar::request_pins(params, collection)));
            if !grouped && code.is_none() {
                return Err(grammar::currency_open(measure.parameter(), base));
            }
            if let Some(code) = code {
                money_codes.insert(base.to_owned(), code);
            }
        }
        measures.push((measure, parsed));
    }
    let bucket = bucket_of(params, &filters, &group_by, limits)?;
    if let Some(value) = last("timeBucket") {
        canonical.push(("timeBucket".into(), value.to_owned()));
        canonical.push(("timeZone".into(), last("timeZone").unwrap_or("UTC").to_owned()));
    }
    canonical.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(AggregateQuery {
        filters,
        group_by,
        measures,
        canonical,
        bucket,
        money_codes,
        money_rounding: limits.money_rounding,
    })
}

/// The resource id of a question: the lowercase hex of the first 16 bytes of the SHA-256 of its
/// canonical `links.self` (spec → Identity).
pub fn id_of(self_link: &str) -> String {
    let digest = Sha256::digest(self_link.as_bytes());
    digest[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// `"t"."<column>"`.
fn column(name: &str) -> Expr {
    Expr::col((Alias::new("t"), Alias::new(name)))
}

/// A value as the row JSON carries it: a decimal column as its text (spec p2/05 D9).
pub(crate) fn as_json_value(collection: &Collection, field: &QueryField, expr: Expr) -> Expr {
    // A defined key's column is the whole stored object, so its own type says what it is.
    let defined_decimal = field.defined.is_some() && field.storage == StorageType::Decimal;
    if defined_decimal || decimal_column(collection, &field.column) {
        Func::cast_as(expr, Alias::new("text")).into()
    } else {
        expr
    }
}

/// The JSON member of key `i`, measure `m` of field `j`.
fn key_member(i: usize) -> String {
    format!("k{i}")
}

fn measure_member(measure: Measure, j: usize) -> String {
    format!("{}{j}", measure.member())
}

/// The statement: one row per group (at most `max_groups + 1`), each one JSON text with `count`,
/// the keys and the measures.
pub fn select(
    source: &Source,
    collection: &Collection,
    query: &AggregateQuery,
    scope: &ReadScope,
    max_groups: u64,
) -> SelectStatement {
    let mut pairs: Vec<(String, Expr)> = vec![("count".into(), Func::count(Expr::col(Asterisk)).into())];
    // Kn-dev spec p2/43: the bucket index is a column of an inner select, so the grouping names
    // one expression (two copies of a bound threshold array are different expressions to SQL).
    let binned = bucket_expr(query).map(|bin| (bin, column(BUCKET_COLUMN)));
    let bucket_key = binned.as_ref().map(|(_, key)| key.clone());
    for (i, key) in query.group_by.iter().enumerate() {
        let value = match (&bucket_key, i) {
            (Some(bin), 0) => bin.clone(),
            _ => as_json_value(collection, key, sql::field_expr(key)),
        };
        pairs.push((key_member(i), value));
    }
    for (measure, fields) in &query.measures {
        for (j, field) in fields.iter().enumerate() {
            let value = sql::field_expr(field);
            let expr: Expr = match measure {
                Measure::Sum => as_json_value(collection, field, Func::sum(value).into()),
                // The exact average as text: `numeric`, rounded by the caller (C18).
                Measure::Avg => Func::cast_as(
                    Func::avg(Func::cast_as(value, Alias::new("numeric"))),
                    Alias::new("text"),
                )
                .into(),
                Measure::Min => as_json_value(collection, field, Func::min(value).into()),
                Measure::Max => as_json_value(collection, field, Func::max(value).into()),
            };
            pairs.push((measure_member(*measure, j), expr));
        }
    }
    let objects: Vec<Expr> = pairs
        .chunks(50)
        .map(|chunk| {
            Func::cust(Alias::new("jsonb_build_object"))
                .args(chunk.iter().flat_map(|(k, v)| [Expr::val(k.clone()), v.clone()]))
                .into()
        })
        .collect();
    let mut objects = objects.into_iter();
    let first = objects.next().unwrap_or_else(|| Expr::val("{}"));
    let object = objects.fold(first, |all, next| all.concat(next));
    let mut select = sql::filtered_by(source, &query.filters);
    sql::narrow(&mut select, scope);
    if let Some((bin, _)) = &binned {
        select.column((Alias::new("t"), Asterisk));
        select.expr_as(bin.clone(), Alias::new(BUCKET_COLUMN));
        select = Query::select().from_subquery(select, Alias::new("t")).to_owned();
    }
    let binned = bucket_key;
    select.expr(Func::cast_as(object, Alias::new("text")));
    if !query.group_by.is_empty() {
        let keys: Vec<Expr> = query
            .group_by
            .iter()
            .enumerate()
            .map(|(i, k)| match (&binned, i) {
                (Some(bin), 0) => bin.clone(),
                _ => sql::field_expr(k),
            })
            .collect();
        select.add_group_by(keys);
        if let Some(bin) = &binned {
            select.order_by_expr(bin.clone(), Order::Asc);
        } else {
            select.order_by_expr(Func::count(Expr::col(Asterisk)).into(), Order::Desc);
        }
        for key in query.group_by.iter().skip(usize::from(binned.is_some())) {
            // Text keys in byte order (collation `C`), whatever the database's collation.
            let order: Expr = if matches!(key.storage, StorageType::String | StorageType::Text) {
                Func::cust(Alias::new("convert_to"))
                    .args([sql::field_expr(key), Expr::val("UTF8")])
                    .into()
            } else {
                sql::field_expr(key)
            };
            select.order_by_expr_with_nulls(order, Order::Asc, NullOrdering::Last);
        }
        select.limit(max_groups + 1);
    }
    select
}

/// The inner select's bucket index column: no field's column (those start with a letter).
const BUCKET_COLUMN: &str = "_kn_bucket";

/// The bucket index of a row (`width_bucket` over the thresholds, 1-based): the bucket is
/// decided by [`buckets`], never by SQL date arithmetic.
fn bucket_expr(query: &AggregateQuery) -> Option<Expr> {
    let bucket = query.bucket.as_ref()?;
    let thresholds = bucket.thresholds.as_ref()?;
    let field = query.group_by.first()?;
    let array = format!(
        "{{{}}}",
        thresholds.iter().map(|p| p.text()).collect::<Vec<_>>().join(",")
    );
    let kind = if field.storage == StorageType::Date {
        "date[]"
    } else {
        "timestamptz[]"
    };
    Some(
        Func::cust(Alias::new("width_bucket"))
            .args([
                sql::field_expr(field),
                Func::cast_as(Expr::val(array), Alias::new(kind)).into(),
            ])
            .into(),
    )
}

/// One group of the answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// The key: one member per `groupBy` field.
    pub key: Map<String, Value>,
    /// The rows of the group.
    pub count: u64,
    /// Each requested measure: one member per field.
    pub measures: Vec<(Measure, Map<String, Value>)>,
}

/// A value of `field` as its record values are rendered.
pub(crate) fn rendered(collection: &Collection, field: &QueryField, value: Value) -> Value {
    if value.is_null() {
        return value;
    }
    // Kn-dev spec p10/09 R19: a group on `id` or a reference field serves wire ids.
    if field.name == "id"
        && let Value::String(id) = &value
    {
        return Value::String(collection.prefixes.wire(collection.name(), id));
    }
    match collection.field(&field.name) {
        Some(f) => match (f.target(), f.storage().normalize(&f.config(), &value)) {
            (Some(target), Value::String(id)) => Value::String(collection.prefixes.wire(target, &id)),
            (_, other) => other,
        },
        None => value,
    }
}

/// A measure of a money amount as a money object in the group's currency (kn-dev spec p10/03
/// R28): the exact `bigint` sum, minimum or maximum, or the exact average rounded once to the
/// currency's exponent by the setting's mode. Null stays null; a currency the table lacks leaves
/// the minor-unit number as it is.
fn money_value(
    collection: &Collection,
    query: &AggregateQuery,
    measure: Measure,
    field: &QueryField,
    key: &Map<String, Value>,
    value: &Value,
) -> Value {
    let base = grammar::base_name(collection, &field.name);
    let code = key
        .get(&format!("{base}.currency"))
        .and_then(Value::as_str)
        .or_else(|| query.money_codes.get(base).map(String::as_str));
    let (Some(code), false) = (code, value.is_null()) else {
        return Value::Null;
    };
    let Some(exponent) = collection.field(base).and_then(|f| f.currency_table().exponent(code)) else {
        return value.clone();
    };
    let text = match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let Ok(exact) = text.parse::<Decimal>() else {
        return Value::Null;
    };
    let minor = if measure == Measure::Avg {
        let scale = exact.scale();
        let denominator = 10i128.checked_pow(scale);
        denominator.and_then(|d| query.money_rounding.divide(exact.mantissa(), d))
    } else {
        exact.trunc().to_string().parse::<i128>().ok()
    };
    let Some(minor) = minor else {
        return Value::Null;
    };
    crate::running::money_object(minor, exponent, code)
}

/// The exact average text rounded half-even to `scale` digits, as a JSON number.
fn average(value: &Value, scale: u32) -> Value {
    let Some(text) = value.as_str() else {
        return Value::Null;
    };
    let Ok(exact) = text.parse::<Decimal>() else {
        return Value::Null;
    };
    let rounded = exact
        .round_dp_with_strategy(scale, RoundingStrategy::MidpointNearestEven)
        .normalize();
    rounded.to_string().parse::<Number>().map_or(Value::Null, Value::Number)
}

/// The rows of [`select`] as groups; `None` when there are more than `max_groups`.
pub fn groups(
    collection: &Collection,
    query: &AggregateQuery,
    rows: &[String],
    max_groups: u64,
    avg_scale: u32,
) -> Result<Option<Vec<Group>>, serde_json::Error> {
    if !query.group_by.is_empty() && rows.len() as u64 > max_groups {
        return Ok(None);
    }
    let bucketed = query.bucket.as_ref().and_then(|b| b.thresholds.as_ref());
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let mut row: Map<String, Value> = serde_json::from_str(row)?;
        let count = row.get("count").and_then(Value::as_u64).unwrap_or_default();
        let mut key = Map::new();
        for (i, field) in query.group_by.iter().enumerate() {
            let value = row.remove(&key_member(i)).unwrap_or(Value::Null);
            let value = match (bucketed, i) {
                // The bucket's index, 1-based; anything else is outside the bounds.
                (Some(thresholds), 0) => value
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|n| (1..thresholds.len()).contains(n))
                    .map_or(Value::Null, |n| Value::from(n - 1)),
                _ => rendered(collection, field, value),
            };
            key.insert(field.name.clone(), value);
        }
        let mut measures = Vec::new();
        for (measure, fields) in &query.measures {
            let mut values = Map::new();
            for (j, field) in fields.iter().enumerate() {
                let value = row.remove(&measure_member(*measure, j)).unwrap_or(Value::Null);
                let value = if field.money == Some(grammar::MoneyPart::Amount) {
                    money_value(collection, query, *measure, field, &key, &value)
                } else {
                    match measure {
                        Measure::Avg => average(&value, avg_scale),
                        _ => rendered(collection, field, value),
                    }
                };
                values.insert(field.name.clone(), value);
            }
            measures.push((*measure, values));
        }
        out.push(Group { key, count, measures });
    }
    match bucketed {
        Some(thresholds) => Ok(filled(collection, query, thresholds, out, max_groups)),
        None => Ok(Some(out)),
    }
}

/// Two keys of `field` in the statement's order: ascending, text in byte order, nulls last.
fn compare_keys(field: &QueryField, a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Null, Value::Null) => Ordering::Equal,
        (Value::Null, _) => Ordering::Greater,
        (_, Value::Null) => Ordering::Less,
        (Value::Bool(a), Value::Bool(b)) => a.cmp(b),
        (Value::Number(a), Value::Number(b)) => a.as_f64().partial_cmp(&b.as_f64()).unwrap_or(Ordering::Equal),
        (Value::String(a), Value::String(b)) if field.storage == StorageType::Decimal => {
            match (a.parse::<Decimal>(), b.parse::<Decimal>()) {
                (Ok(a), Ok(b)) => a.cmp(&b),
                _ => a.as_bytes().cmp(b.as_bytes()),
            }
        }
        (Value::String(a), Value::String(b)) => a.as_bytes().cmp(b.as_bytes()),
        _ => a.to_string().cmp(&b.to_string()),
    }
}

/// The filled answer (R5): every bucket, once per combination of the other keys that occurs,
/// ordered by bucket, then by those keys; an empty one has `count` 0 and null measures. `None`
/// when that is more than `max_groups` (R7).
fn filled(
    collection: &Collection,
    query: &AggregateQuery,
    thresholds: &[Point],
    found: Vec<Group>,
    max_groups: u64,
) -> Option<Vec<Group>> {
    let Some(first) = query.group_by.first() else {
        return Some(found);
    };
    let others = &query.group_by[1..];
    let combo = |group: &Group| -> Vec<Value> {
        others
            .iter()
            .map(|f| group.key.get(&f.name).cloned().unwrap_or(Value::Null))
            .collect()
    };
    let compare = |a: &Vec<Value>, b: &Vec<Value>| {
        others
            .iter()
            .zip(a.iter().zip(b))
            .map(|(f, (a, b))| compare_keys(f, a, b))
            .find(|o| o.is_ne())
            .unwrap_or(Ordering::Equal)
    };
    let mut combos: Vec<Vec<Value>> = Vec::new();
    let mut by_cell: BTreeMap<(usize, String), Group> = BTreeMap::new();
    for group in found {
        let Some(index) = group.key.get(&first.name).and_then(Value::as_u64) else {
            continue;
        };
        let values = combo(&group);
        let id = Value::Array(values.clone()).to_string();
        if !combos.contains(&values) {
            combos.push(values);
        }
        by_cell.insert((usize::try_from(index).unwrap_or(usize::MAX), id), group);
    }
    if others.is_empty() && combos.is_empty() {
        combos.push(Vec::new());
    }
    combos.sort_by(compare);
    let buckets = thresholds.len().saturating_sub(1);
    if (buckets as u64).saturating_mul(combos.len() as u64) > max_groups {
        return None;
    }
    let mut out = Vec::with_capacity(buckets * combos.len());
    for (index, start) in thresholds.iter().take(buckets).enumerate() {
        let start_value = rendered(collection, first, Value::String(start.text()));
        for values in &combos {
            let id = Value::Array(values.clone()).to_string();
            let mut group = by_cell.remove(&(index, id)).unwrap_or_else(|| Group {
                key: Map::new(),
                count: 0,
                measures: query
                    .measures
                    .iter()
                    .map(|(measure, fields)| (*measure, fields.iter().map(|f| (f.name.clone(), Value::Null)).collect()))
                    .collect(),
            });
            let mut key = Map::new();
            key.insert(first.name.clone(), start_value.clone());
            for (field, value) in others.iter().zip(values) {
                key.insert(field.name.clone(), value.clone());
            }
            group.key = key;
            out.push(group);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests;
