//! A ledger list's running balance (kn-dev spec p10/04 R22, R23): the sum of the amounts of the
//! entries a request's filter matches, in the fixed total order `(effectiveDate, postedAt,
//! entryGroup, line)`, up to and including each entry. One window over the filtered set, bounded
//! by `ledger.running-balance.max-rows`; the page's entries are picked out of it.

use std::collections::BTreeMap;

use core_model::{Collection, Ledger, ledger};
use sea_query::{Alias, Asterisk, Expr, ExprTrait as _, Func, Order, Query, SelectExprTrait as _, WindowStatement};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::error::{EngineError, QueryError};
use crate::grammar::{self, Condition, ListQuery, SortKey};
use crate::operator::Operator;
use crate::scope::ReadScope;
use crate::sql::{self, Source};

/// The request parameter.
pub const PARAMETER: &str = "runningBalance";
/// `ledger.running-balance.max-rows`.
pub const MAX_ROWS: &str = "ledger.running-balance.max-rows";
/// The seeded bound.
pub const DEFAULT_MAX_ROWS: u64 = 50_000;

/// `400 ledgerRunningScope`: the filter does not pin the account and every dimension with `eq`.
const SCOPE: &str = "ledgerRunningScope";
/// `400 ledgerRunningTooLarge`.
const TOO_LARGE: &str = "ledgerRunningTooLarge";

/// The order of an entry list, as sort keys (R23): the fixed total order, ascending.
pub fn order(collection: &Collection, spec: &Ledger) -> Result<Vec<SortKey>, QueryError> {
    [
        spec.effective_date.as_str(),
        ledger::POSTED_AT,
        ledger::ENTRY_GROUP,
        ledger::LINE,
    ]
    .into_iter()
    .map(|name| {
        grammar::query_field(collection, name)
            .map(|field| SortKey {
                field,
                descending: false,
                related: None,
                options: Vec::new(),
            })
            .ok_or_else(|| QueryError::new("sort", format!("'{name}' is not served")))
    })
    .collect()
}

/// The request's checks (R22), before any row is read: no `sort`, the account and every dimension
/// pinned with `eq`, the amount currency-closed. Returns the closed currency's code.
pub fn check(
    collection: &Collection,
    spec: &Ledger,
    params: &[(String, String)],
    query: &ListQuery,
) -> Result<String, QueryError> {
    if params.iter().any(|(key, _)| key == "sort") {
        return Err(QueryError::new(
            "sort",
            "A running balance is in the ledger's own order: effective date, posted time, group, line; send no sort",
        ));
    }
    for name in spec.key_fields() {
        let pinned = query.filters.iter().any(
            |condition| matches!(condition, Condition::Compare { field, op: Operator::Eq, .. } if field.name == name),
        );
        if !pinned {
            return Err(QueryError::new(
                PARAMETER,
                format!("A running balance needs filter[{name}][eq]: the balance of a mixed set sums unlike things"),
            )
            .coded(SCOPE)
            .at(name));
        }
    }
    let amount = collection
        .field(&spec.amount)
        .ok_or_else(|| QueryError::new(PARAMETER, "The ledger's amount field is not served"))?;
    grammar::closed_currency(amount, &grammar::request_pins(params, collection))
        .ok_or_else(|| grammar::currency_open(PARAMETER, &spec.amount))
}

/// The running balance in minor units, as decimal text, of each of `ids` (entry ids) among the
/// entries `filters` match under `scope`.
pub async fn balances(
    tx: &mut kn_db::TenantTx<'_>,
    collection: &Collection,
    spec: &Ledger,
    filters: &[Condition],
    scope: &ReadScope,
    ids: &[String],
    max_rows: u64,
) -> Result<BTreeMap<String, String>, EngineError> {
    let internal = |e: &dyn std::fmt::Display| EngineError::internal(e);
    let source = Source::of(tx, collection).map_err(|e| crate::engine::read_error(collection, e))?;
    let column = |name: &str| -> Result<String, EngineError> {
        collection
            .field(name)
            .map(|f| f.column.clone())
            .ok_or_else(|| EngineError::internal(format!("ledger field '{name}' is missing")))
    };
    // The window is bounded before it is built.
    let mut count = sql::filtered_by(&source, filters);
    sql::narrow(&mut count, scope);
    count.expr(Func::cast_as(Func::count(Expr::col(Asterisk)), Alias::new("text")));
    let counted = crate::engine::rows(tx, collection, &count)
        .await
        .map_err(|e| crate::engine::read_error(collection, e))?;
    let matched: u64 = counted.first().and_then(|n| n.parse().ok()).unwrap_or(0);
    if matched > max_rows {
        return Err(QueryError::new(
            PARAMETER,
            format!("{matched} entries match, more than the {max_rows} a running balance may span: narrow the dates"),
        )
        .coded(TOO_LARGE)
        .into());
    }
    let col = |name: &str| -> Result<Expr, EngineError> { Ok(Expr::col((Alias::new("t"), Alias::new(column(name)?)))) };
    let window = WindowStatement::new()
        .order_by_expr(col(&spec.effective_date)?, Order::Asc)
        .order_by_expr(col(ledger::POSTED_AT)?, Order::Asc)
        .order_by_expr(col(ledger::ENTRY_GROUP)?, Order::Asc)
        .order_by_expr(col(ledger::LINE)?, Order::Asc)
        .to_owned();
    let running = Func::sum(col(&spec.amount)?).over(window).alias(Alias::new("running"));
    let mut inner = sql::filtered_by(&source, filters);
    sql::narrow(&mut inner, scope);
    inner.expr_as(Expr::col((Alias::new("t"), Alias::new("id"))), Alias::new("id"));
    inner.expr(running);
    let wanted: Vec<Uuid> = ids.iter().filter_map(|id| Uuid::parse_str(id).ok()).collect();
    let mut outer = Query::select()
        .from_subquery(inner, Alias::new("w"))
        .expr(Func::cast_as(
            Func::cust(Alias::new("jsonb_build_object")).args([
                Expr::val("id"),
                Func::cast_as(Expr::col((Alias::new("w"), Alias::new("id"))), Alias::new("text")).into(),
                Expr::val("running"),
                Func::cast_as(Expr::col((Alias::new("w"), Alias::new("running"))), Alias::new("text")).into(),
            ]),
            Alias::new("text"),
        ))
        .to_owned();
    outer.and_where(Expr::col((Alias::new("w"), Alias::new("id"))).is_in(wanted));
    let found = crate::engine::rows(tx, collection, &outer)
        .await
        .map_err(|e| crate::engine::read_error(collection, e))?;
    let mut out = BTreeMap::new();
    for row in found {
        let object: Map<String, Value> = serde_json::from_str(&row).map_err(|e| internal(&e))?;
        if let (Some(Value::String(id)), Some(Value::String(running))) = (object.get("id"), object.get("running")) {
            out.insert(id.clone(), running.clone());
        }
    }
    Ok(out)
}

/// `minor` units of `code` as the wire money object, at the currency's `exponent`.
pub fn money_object(minor: i128, exponent: u8, code: &str) -> Value {
    let sign = if minor < 0 { "-" } else { "" };
    let exponent = usize::from(exponent);
    let digits = format!("{:0>width$}", minor.unsigned_abs(), width = exponent + 1);
    let (whole, fraction) = digits.split_at(digits.len() - exponent);
    let amount = if exponent == 0 {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{fraction}")
    };
    serde_json::json!({"amount": amount, "currency": code})
}
