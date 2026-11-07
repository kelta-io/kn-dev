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

use core_catalogs::StorageType;
use core_metadata::store::decimal_column;
use core_model::Collection;
use rust_decimal::{Decimal, RoundingStrategy};
use sea_query::extension::postgres::PgExpr as _;
use sea_query::{Alias, Asterisk, Expr, Func, NullOrdering, Order, SelectStatement};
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
/// `query.aggregate.avg-scale`.
pub const AVG_SCALE: &str = "query.aggregate.avg-scale";

/// The implementation parameters of the route (spec p2/40 rule 2.3).
pub const PARAMETERS: [&str; 5] = ["groupBy", "sumOf", "avgOf", "minOf", "maxOf"];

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
}

/// The aggregate's limits, from the settings.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// `query.filter.in-max-values`.
    pub in_max: usize,
    /// `query.aggregate.max-group-by`.
    pub max_group_by: usize,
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
    if !scope.admits_field(name) {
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
            group_by.push(field("groupBy", name, collection, scope, |f| {
                Operator::Eq.applies_to(f.storage)
            })?);
        }
        canonical.push(("groupBy".into(), fields.join(",")));
    }
    let mut measures = Vec::new();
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
        measures.push((measure, parsed));
    }
    canonical.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(AggregateQuery {
        filters,
        group_by,
        measures,
        canonical,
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
fn as_json_value(collection: &Collection, field: &QueryField, expr: Expr) -> Expr {
    if decimal_column(collection, &field.column) {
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
    for (i, key) in query.group_by.iter().enumerate() {
        pairs.push((key_member(i), as_json_value(collection, key, column(&key.column))));
    }
    for (measure, fields) in &query.measures {
        for (j, field) in fields.iter().enumerate() {
            let value = column(&field.column);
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
    select.expr(Func::cast_as(object, Alias::new("text")));
    if !query.group_by.is_empty() {
        select.add_group_by(query.group_by.iter().map(|k| column(&k.column)));
        select.order_by_expr(Func::count(Expr::col(Asterisk)).into(), Order::Desc);
        for key in &query.group_by {
            // Text keys in byte order (collation `C`), whatever the database's collation.
            let order: Expr = if matches!(key.storage, StorageType::String | StorageType::Text) {
                Func::cust(Alias::new("convert_to"))
                    .args([column(&key.column), Expr::val("UTF8")])
                    .into()
            } else {
                column(&key.column)
            };
            select.order_by_expr_with_nulls(order, Order::Asc, NullOrdering::Last);
        }
        select.limit(max_groups + 1);
    }
    select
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
fn rendered(collection: &Collection, field: &QueryField, value: Value) -> Value {
    if value.is_null() {
        return value;
    }
    match collection.field(&field.name) {
        Some(f) => f.storage().normalize(&f.config(), &value),
        None => value,
    }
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
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let mut row: Map<String, Value> = serde_json::from_str(row)?;
        let count = row.get("count").and_then(Value::as_u64).unwrap_or_default();
        let mut key = Map::new();
        for (i, field) in query.group_by.iter().enumerate() {
            let value = row.remove(&key_member(i)).unwrap_or(Value::Null);
            key.insert(field.name.clone(), rendered(collection, field, value));
        }
        let mut measures = Vec::new();
        for (measure, fields) in &query.measures {
            let mut values = Map::new();
            for (j, field) in fields.iter().enumerate() {
                let value = row.remove(&measure_member(*measure, j)).unwrap_or(Value::Null);
                let value = match measure {
                    Measure::Avg => average(&value, avg_scale),
                    _ => rendered(collection, field, value),
                };
                values.insert(field.name.clone(), value);
            }
            measures.push((*measure, values));
        }
        out.push(Group { key, count, measures });
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests;
