//! The statements of the report engine (kn-dev spec p11/01 R26–R29, R36, R37): one relation of a
//! root collection and the collections its to-one paths read, grouped, measured or listed.
//!
//! **Security path.** A collection's table is named in one place, [`scoped`], which puts the
//! caller's [`ReadScope`] on it: the root and every target are subselects with their own row
//! conditions, and targets are left-joined on `id`. Report filters stand outside those subselects,
//! so they only narrow. A [`Relation`] holds [`Scoped`] collections, and a scope is made by the
//! access stage only, so there is no way to write a statement that reads a table without one.
//!
//! The layers, each under the alias `t`, so the list grammar's conditions render as they do for a
//! list ([`crate::sql`]):
//!
//! 1. the joined parts: `c<n>` a column the statement reads, `n<p>` whether part `p` is a record
//!    the caller cannot open;
//! 2. the rows the filter admits: `k<i>` and `a<i>` a key and its "no access" mark, `v<i>` what a
//!    measure measures, `u<i>` its currency;
//! 3. the groups, by `GROUPING SETS`, so a total is computed from the records (R17).

use std::sync::Arc;

use core_catalogs::StorageType;
use core_model::Collection;
use kn_db::{DbError, TenantTx};
use sea_query::extension::postgres::PgExpr as _;
use sea_query::{Alias, Expr, ExprTrait as _, Func, JoinType, NullOrdering, Order, Query, SelectStatement};
use serde_json::{Map, Value};

use crate::aggregate::{as_json_value, rendered};
use crate::engine::read_error;
use crate::error::EngineError;
use crate::grammar::{Condition, MoneyPart, QueryField};
use crate::hierarchy;
use crate::scope::ReadScope;
use crate::sql::{self, Source, T};

/// A `jsonb_build_object` call takes at most 100 arguments.
const PAIRS: usize = 50;

/// A collection with the caller's scope on it.
#[derive(Clone, Debug)]
pub struct Scoped {
    /// The collection.
    pub collection: Arc<Collection>,
    /// What the caller may read of it.
    pub scope: ReadScope,
}

/// One to-one reference followed: part `i + 1` of a relation is its join `i`.
#[derive(Clone, Debug)]
pub struct Join {
    /// The part that holds the reference; 0 is the root.
    pub from: usize,
    /// The reference field.
    pub reference: QueryField,
    /// Its target; `None` when the caller may not read that collection at all, so every record it
    /// names is one they cannot open.
    pub target: Option<Scoped>,
}

/// A field of one part.
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    /// The part; 0 is the root.
    pub part: usize,
    /// The field.
    pub field: QueryField,
}

/// A report's filter (R9), which the list grammar has no form for.
#[derive(Clone, Debug, PartialEq)]
pub enum Filter {
    /// Every part holds; an empty list holds.
    All(Vec<Filter>),
    /// One part holds; an empty list does not.
    Any(Vec<Filter>),
    /// The list grammar's condition on a field of one part. It never holds on a record the caller
    /// cannot open, whatever the operator (R29).
    Is {
        /// The part.
        part: usize,
        /// The condition, on the part's own field.
        condition: Condition,
    },
    /// The row is in one of these groups of a key, named as a statement of groups names them: what
    /// one cell of a table holds (kn-dev spec p11/03 R39).
    Grouped(Box<Key>, Outer),
}

/// The rows a dataset reads.
#[derive(Clone, Debug)]
pub struct Relation {
    /// The root.
    pub root: Scoped,
    /// The references followed.
    pub joins: Vec<Join>,
    /// The filter.
    pub filter: Option<Filter>,
    /// `query.hierarchy.max-depth`, for `ancestorsOf` and `descendantOf`.
    pub max_walk: u64,
}

impl Relation {
    /// The collection of part `part`.
    pub fn collection(&self, part: usize) -> Option<&Arc<Collection>> {
        match part.checked_sub(1) {
            None => Some(&self.root.collection),
            Some(join) => self.joins.get(join)?.target.as_ref().map(|t| &t.collection),
        }
    }

    /// The tables of the parts, in part order.
    pub fn sources(&self, tx: &TenantTx<'_>) -> Result<Sources, DbError> {
        let mut out = vec![Some(Source::of(tx, &self.root.collection)?)];
        for join in &self.joins {
            out.push(match &join.target {
                Some(target) => Some(Source::of(tx, &target.collection)?),
                None => None,
            });
        }
        Ok(Sources(out))
    }
}

/// The tables of a relation's parts; `None` for a collection the caller may not read.
#[derive(Clone, Debug)]
pub struct Sources(Vec<Option<Source>>);

impl Sources {
    /// Sources for tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn for_test(sources: Vec<Option<Source>>) -> Self {
        Self(sources)
    }
}

/// What the rows or columns are split by.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    /// The field.
    pub column: Column,
    /// For a reference: the join that follows it, so a record the caller cannot open is "no
    /// access" here too and not a bare id (R28).
    pub follows: Option<usize>,
    /// Rising edges, as text: the group is the edge's place ([`Bins`]).
    pub bins: Option<Bins>,
    /// A picklist's options, in order; empty for any other field.
    pub options: Vec<String>,
}

/// The edges a key is cut at, for `width_bucket`: 0 below the first, `i` from the `i`-th up.
#[derive(Clone, Debug, PartialEq)]
pub struct Bins {
    /// The array's type.
    pub kind: BinKind,
    /// The edges.
    pub edges: Vec<String>,
}

/// The type of a bin's edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinKind {
    /// `numeric`.
    Number,
    /// `date`.
    Date,
    /// `timestamptz`.
    Instant,
}

/// A measure's function (R6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Function {
    /// The records.
    Count,
    /// The different values.
    CountDistinct,
    /// The sum.
    Sum,
    /// The average: the statement answers the sum and the count.
    Avg,
    /// The smallest.
    Min,
    /// The largest.
    Max,
    /// The median: the statement answers the two middle values.
    Median,
    /// The nearest-rank percentile, 1–99.
    Percentile(u8),
}

/// One number per group, before rounding.
#[derive(Clone, Debug)]
pub struct Measure {
    /// The function.
    pub function: Function,
    /// The measured field; `None` for `Count`.
    pub column: Option<Column>,
    /// For a distinct count of a reference: the join that follows it.
    pub follows: Option<usize>,
    /// The filter of this measure alone.
    pub filter: Option<Filter>,
    /// The currency of a measured amount whose field has no fixed one.
    pub currency: Option<Column>,
}

/// One outermost group, named again in a later statement of the same transaction.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Pick {
    /// A value, as the statement answered it ([`Atom::Value`] `raw`).
    Raw(String),
    /// The empty group.
    Empty,
    /// The records the caller cannot open.
    NoAccess,
}

/// Which outermost groups (of `keys[0]`) a statement reads.
#[derive(Clone, Debug, PartialEq)]
pub enum Outer {
    /// Every one.
    All,
    /// These; a set without the outermost key still covers every record (R17).
    Only(Vec<Pick>),
    /// All but these: the rest ("Other").
    Except(Vec<Pick>),
}

/// The groups of a dataset (R36).
#[derive(Clone, Debug)]
pub struct Groups {
    /// The rows.
    pub relation: Relation,
    /// The keys: the row keys, then the column keys.
    pub keys: Vec<Key>,
    /// The measures.
    pub measures: Vec<Measure>,
    /// The grouping sets: indexes of `keys`.
    pub sets: Vec<Vec<usize>>,
    /// The outermost groups.
    pub outer: Outer,
    /// The most rows to answer.
    pub limit: u64,
}

/// What orders the outermost groups.
#[derive(Clone, Debug, PartialEq)]
pub struct TopOrder {
    /// The measure; `None` for the key itself.
    pub measure: Option<usize>,
    /// Largest first.
    pub descending: bool,
}

/// The first groups of the outermost row key (R37).
#[derive(Clone, Debug)]
pub struct Top {
    /// The rows.
    pub relation: Relation,
    /// The outermost row key, without bins.
    pub key: Key,
    /// The measures `order` names.
    pub measures: Vec<Measure>,
    /// The order.
    pub order: Vec<TopOrder>,
    /// How many.
    pub limit: u64,
}

/// The smallest and largest value of the dates a dataset cuts without a range (R36).
#[derive(Clone, Debug)]
pub struct Extent {
    /// The rows.
    pub relation: Relation,
    /// The fields.
    pub columns: Vec<Column>,
}

/// One column of a detail list.
#[derive(Clone, Debug)]
pub struct Listed {
    /// The field; a whole `MONEY` field is its amount.
    pub column: Column,
    /// For a reference: the join that follows it.
    pub follows: Option<usize>,
    /// A `MONEY` field's currency.
    pub currency: Option<Column>,
    /// A picklist's options, in order.
    pub options: Vec<String>,
}

/// The rows of a detail list (R14).
#[derive(Clone, Debug)]
pub struct Records {
    /// The rows.
    pub relation: Relation,
    /// Only the rows of these groups, each key as a groups statement cuts it: the records behind
    /// one cell (kn-dev spec p11/02 R30).
    pub within: Vec<(Key, Outer)>,
    /// The columns.
    pub fields: Vec<Listed>,
    /// The order: indexes of `fields`, `true` for largest first. Then newest first.
    pub order: Vec<(usize, bool)>,
    /// The most rows to answer.
    pub limit: u64,
}

/// One key's value in an answer.
#[derive(Clone, Debug, PartialEq)]
pub enum Atom {
    /// A record the caller cannot open.
    NoAccess,
    /// A value; `null` is the empty group.
    Value {
        /// The database's own text, for a later [`Pick`]; empty for null.
        raw: String,
        /// The value as a record serves it, a number as its canonical text; a bin's place for a
        /// key with bins.
        value: Value,
    },
}

impl Atom {
    /// The group's name in a later statement.
    pub fn pick(&self) -> Pick {
        match self {
            Atom::NoAccess => Pick::NoAccess,
            Atom::Value { value: Value::Null, .. } => Pick::Empty,
            Atom::Value { raw, .. } => Pick::Raw(raw.clone()),
        }
    }
}

/// The currency of a measure's amounts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Currency {
    /// No amount was read, or the field's currency is fixed.
    Unread,
    /// One currency.
    One(String),
    /// More than one: the amounts are not one number (K3).
    Mixed,
}

/// A measure's answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Measured {
    /// The records (or the different values) counted.
    pub count: u64,
    /// The sum, smallest, largest, percentile or lower middle value: a number as its canonical
    /// text, `null` for none.
    pub a: Value,
    /// The upper middle value of a median.
    pub b: Value,
    /// The currency.
    pub currency: Currency,
}

/// One group of an answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// The grouping set: an index of [`Groups::sets`].
    pub set: usize,
    /// The set's keys, in its order.
    pub keys: Vec<Atom>,
    /// The measures.
    pub measured: Vec<Measured>,
}

/// One row of a detail list.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// The record's wire id.
    pub id: String,
    /// The cells: the value and, for an amount, its currency.
    pub cells: Vec<(Atom, Option<String>)>,
}

/// `"t"."<name>"`.
fn col(name: &str) -> Expr {
    Expr::col((Alias::new(T), Alias::new(name)))
}

fn text(expr: Expr) -> Expr {
    Func::cast_as(expr, Alias::new("text")).into()
}

/// **The one place a table is named**: the collection's rows the caller may read.
fn scoped(source: &Source, scope: &ReadScope) -> SelectStatement {
    sql::filtered_by(source, scope.conditions())
}

/// The columns a statement reads, each once: `c<n>`.
#[derive(Default)]
struct Columns(Vec<Column>);

impl Columns {
    fn name(&mut self, column: &Column) -> String {
        let place = self.0.iter().position(|c| c == column).unwrap_or_else(|| {
            self.0.push(column.clone());
            self.0.len() - 1
        });
        format!("c{place}")
    }

    /// `field` of `part` as the layers above the join name it.
    fn field(&mut self, part: usize, field: &QueryField) -> QueryField {
        QueryField {
            column: self.name(&Column {
                part,
                field: field.clone(),
            }),
            // The join layer already took the member out of the stored object.
            defined: None,
            ..field.clone()
        }
    }
}

/// A field by its layer-1 column.
fn renamed(condition: &Condition, part: usize, columns: &mut Columns) -> Condition {
    let mut condition = condition.clone();
    match &mut condition {
        Condition::Compare { field, .. }
        | Condition::Array { field, .. }
        | Condition::In { field, .. }
        | Condition::IsNull { field, .. } => *field = columns.field(part, field),
        _ => {}
    }
    condition
}

/// The filter over layer 1. `sources` and the scope are the root's, for a walk (R9: the root's own
/// field only), whose steps read the same scoped rows.
fn filter(filter: &Filter, relation: &Relation, sources: &Sources, columns: &mut Columns) -> Expr {
    match filter {
        Filter::All(parts) => parts
            .iter()
            .map(|part| self::filter(part, relation, sources, columns))
            .reduce(|all, next| all.and(next))
            .unwrap_or_else(|| Expr::val(true)),
        Filter::Any(parts) => parts
            .iter()
            .map(|part| self::filter(part, relation, sources, columns))
            .reduce(|any, next| any.or(next))
            .unwrap_or_else(|| Expr::val(false)),
        Filter::Is {
            part: 0,
            condition: Condition::Hierarchy(walk),
        } => {
            let mut bound = [Condition::Hierarchy(walk.clone())];
            hierarchy::bind(&mut bound, relation.root.scope.conditions(), relation.max_walk);
            match (&bound, sources.0.first()) {
                ([Condition::Hierarchy(walk)], Some(Some(source))) => hierarchy::member(source, walk),
                _ => Expr::val(false),
            }
        }
        Filter::Is { part, condition } => {
            let holds = sql::condition(&renamed(condition, *part, columns));
            if *part == 0 {
                holds
            } else {
                holds.and(col(&closed(*part)).not())
            }
        }
        Filter::Grouped(key, groups) => grouped(key, groups, columns),
    }
}

/// Whether a row of layer 1 is in one of `groups` of `key`.
fn grouped(key: &Key, groups: &Outer, columns: &mut Columns) -> Expr {
    let closed = mark(key.column.part, key.follows);
    let value = col(&columns.name(&key.column));
    let value = match &key.bins {
        Some(bins) => binned(value, bins),
        None => value,
    };
    let value = unless(closed.clone(), value);
    let closed = closed.unwrap_or_else(|| Expr::val(false));
    match groups {
        Outer::All => Expr::val(true),
        Outer::Only(picks) => one_of(key, value, closed, picks),
        Outer::Except(picks) => one_of(key, value, closed, picks).not(),
    }
}

/// The mark of part `part`: the row names a record there that the caller cannot open.
fn closed(part: usize) -> String {
    format!("n{part}")
}

/// Layer 1: the parts, joined. `columns` are every column the layers above named.
fn joined(relation: &Relation, sources: &Sources, columns: &Columns) -> SelectStatement {
    let part_alias = |part: usize| Alias::new(format!("p{part}"));
    let at = |part: usize, name: String| Expr::col((part_alias(part), Alias::new(name)));
    let subselect = |part: usize| -> Option<SelectStatement> {
        let source = sources.0.get(part)?.as_ref()?;
        let scope = match part.checked_sub(1) {
            None => &relation.root.scope,
            Some(join) => &relation.joins.get(join)?.target.as_ref()?.scope,
        };
        let mut select = scoped(source, scope);
        select.expr_as(col("id"), Alias::new("id"));
        for (n, column) in columns.0.iter().enumerate().filter(|(_, c)| c.part == part) {
            select.expr_as(sql::field_expr(&column.field), Alias::new(format!("c{n}")));
        }
        for (j, join) in relation.joins.iter().enumerate().filter(|(_, j)| j.from == part) {
            select.expr_as(sql::field_expr(&join.reference), Alias::new(format!("r{}", j + 1)));
        }
        Some(select)
    };
    let mut out = Query::select();
    // A relation always has its root's source; without one the statement would not parse, so
    // nothing is read.
    if let Some(root) = subselect(0) {
        out.from_subquery(root, part_alias(0));
    }
    out.expr_as(at(0, "id".into()), Alias::new("id"));
    let mut readable = vec![true];
    let mut marks: Vec<Option<Expr>> = vec![None];
    for (j, join) in relation.joins.iter().enumerate() {
        let part = j + 1;
        let named = at(join.from, format!("r{part}"));
        let from_readable = readable.get(join.from).copied().unwrap_or(false);
        let open = from_readable
            .then(|| subselect(part))
            .flatten()
            .map(|select| {
                out.join_subquery(
                    JoinType::LeftJoin,
                    select,
                    part_alias(part),
                    at(part, "id".into()).eq(named.clone()),
                );
            })
            .is_some();
        let own = match (from_readable, open) {
            (false, _) => Expr::val(false),
            (true, true) => named.is_not_null().and(at(part, "id".into()).is_null()),
            (true, false) => named.is_not_null(),
        };
        let mark = match marks.get(join.from).cloned().flatten() {
            Some(before) => before.or(own),
            None => own,
        };
        out.expr_as(mark.clone(), Alias::new(closed(part)));
        marks.push(Some(mark));
        readable.push(open);
    }
    for (n, column) in columns.0.iter().enumerate() {
        let value = if readable.get(column.part).copied().unwrap_or(false) {
            at(column.part, format!("c{n}"))
        } else {
            null()
        };
        out.expr_as(value, Alias::new(format!("c{n}")));
    }
    out
}

/// `NULL`: a column of a part the caller may not read.
fn null() -> Expr {
    Expr::val(Option::<String>::None)
}

/// The mark that closes a value of `part` that itself follows join `follows`.
fn mark(part: usize, follows: Option<usize>) -> Option<Expr> {
    match (follows, part) {
        (Some(join), _) => Some(col(&closed(join + 1))),
        (None, 0) => None,
        (None, part) => Some(col(&closed(part))),
    }
}

fn unless(mark: Option<Expr>, value: Expr) -> Expr {
    match mark {
        Some(mark) => Expr::case(mark.not(), value).into(),
        None => value,
    }
}

/// `value` where `filter` holds.
fn when(holds: Option<Expr>, value: Expr) -> Expr {
    match holds {
        Some(holds) => Expr::case(holds, value).into(),
        None => value,
    }
}

fn numeric(storage: StorageType) -> bool {
    matches!(
        storage,
        StorageType::Integer | StorageType::Float | StorageType::Decimal
    )
}

/// A number as `numeric`: a binary float too, so a sum does not depend on the order it is added in
/// and nothing passes through one (K6).
fn number(expr: Expr) -> Expr {
    Func::cast_as(expr, Alias::new("numeric")).into()
}

/// Layer 2: the admitted rows with their keys and what the measures measure.
fn admitted(relation: &Relation, sources: &Sources, keys: &[Key], measures: &[Measure]) -> SelectStatement {
    let mut columns = Columns::default();
    let mut select = Query::select();
    let mut any = false;
    for (i, key) in keys.iter().enumerate() {
        any = true;
        let closed = mark(key.column.part, key.follows);
        let value = col(&columns.name(&key.column));
        let value = match &key.bins {
            Some(bins) => binned(value, bins),
            None => value,
        };
        select.expr_as(unless(closed.clone(), value), Alias::new(format!("k{i}")));
        select.expr_as(closed.unwrap_or_else(|| Expr::val(false)), Alias::new(format!("a{i}")));
    }
    for (i, measure) in measures.iter().enumerate() {
        any = true;
        let holds = measure
            .filter
            .as_ref()
            .map(|f| filter(f, relation, sources, &mut columns));
        let value = match &measure.column {
            None => Expr::val(1),
            Some(column) => {
                let value = unless(mark(column.part, measure.follows), col(&columns.name(column)));
                let as_number = numeric(column.field.storage)
                    && matches!(
                        measure.function,
                        Function::Sum | Function::Avg | Function::Median | Function::Percentile(_)
                    );
                if as_number { number(value) } else { value }
            }
        };
        select.expr_as(when(holds.clone(), value), Alias::new(format!("v{i}")));
        if let Some(currency) = &measure.currency {
            let code = col(&columns.name(currency));
            select.expr_as(when(holds, code), Alias::new(format!("u{i}")));
        }
    }
    if !any {
        select.expr(Expr::val(1));
    }
    if let Some(f) = &relation.filter {
        select.and_where(filter(f, relation, sources, &mut columns));
    }
    select.from_subquery(joined(relation, sources, &columns), Alias::new(T));
    select
}

/// The place of `value` among the edges. The calendar decides them in Rust (K4), never SQL.
fn binned(value: Expr, bins: &Bins) -> Expr {
    let (value, kind) = match bins.kind {
        BinKind::Number => (number(value), "numeric[]"),
        BinKind::Date => (value, "date[]"),
        BinKind::Instant => (value, "timestamptz[]"),
    };
    let array = format!("{{{}}}", bins.edges.join(","));
    Func::cust(Alias::new("width_bucket"))
        .args([value, Func::cast_as(Expr::val(array), Alias::new(kind)).into()])
        .into()
}

/// `percentile_disc(<fraction>) WITHIN GROUP (ORDER BY <value>)`: a value that occurs, never an
/// interpolated binary float (R7).
fn at_fraction(value: Expr, fraction: f64, descending: bool) -> Expr {
    // The reviewed raw-SQL site (spec p1/08 C19a): sea-query has no `WITHIN GROUP`. The two texts
    // are constants; the fraction is bound and the value is one of this file's own columns.
    let text = if descending {
        "percentile_disc($1) WITHIN GROUP (ORDER BY $2 DESC)"
    } else {
        "percentile_disc($1) WITHIN GROUP (ORDER BY $2)"
    };
    #[allow(clippy::disallowed_methods)]
    Expr::cust_with_exprs(text, [Expr::val(fraction), value])
}

/// The fraction whose `ceil(fraction * n)` is the nearest rank `ceil(p * n / 100)`: Postgres
/// multiplies binary floats, so `0.07 * 100` would be rank 8. The step down is far below the
/// smallest gap between a rank and its product (1/100) for any count under 10^10.
fn fraction(p: u8) -> f64 {
    f64::from(p) / 100.0 - 1e-12
}

/// The exact expressions of measure `i` over layer 2: the first and the second value.
fn measured(function: Function, i: usize) -> (Option<Expr>, Option<Expr>) {
    let value = || col(&format!("v{i}"));
    match function {
        Function::Count | Function::CountDistinct => (None, None),
        Function::Sum | Function::Avg => (Some(Func::sum(value()).into()), None),
        Function::Min => (Some(Func::min(value()).into()), None),
        Function::Max => (Some(Func::max(value()).into()), None),
        Function::Median => (
            Some(at_fraction(value(), 0.5, false)),
            Some(at_fraction(value(), 0.5, true)),
        ),
        Function::Percentile(p) => (Some(at_fraction(value(), fraction(p), false)), None),
    }
}

fn counted(function: Function, i: usize) -> Expr {
    let value = col(&format!("v{i}"));
    if function == Function::CountDistinct {
        Func::count_distinct(value).into()
    } else {
        Func::count(value).into()
    }
}

/// One JSON text per row.
fn object(pairs: Vec<(String, Expr)>) -> Expr {
    let mut calls = pairs.chunks(PAIRS).map(|chunk| -> Expr {
        Func::cust(Alias::new("jsonb_build_object"))
            .args(chunk.iter().flat_map(|(k, v)| [Expr::val(k.clone()), v.clone()]))
            .into()
    });
    let first = calls.next().unwrap_or_else(|| Expr::val("{}"));
    text(calls.fold(first, |all, next| all.concat(next)))
}

/// The value of a measure or a key as JSON: a number as its text.
fn json_of(relation: &Relation, column: &Column, expr: Expr) -> Expr {
    if numeric(column.field.storage) {
        return text(expr);
    }
    match relation.collection(column.part) {
        Some(collection) => as_json_value(collection, &column.field, expr),
        None => text(expr),
    }
}

/// Whether the outermost key of a row of layer 2 is one of `picks`.
fn picked(key_of: &Key, picks: &[Pick]) -> Expr {
    one_of(key_of, col("k0"), col("a0"), picks)
}

/// Whether `key`, closed where `closed` holds, is one of `picks`. A number is compared as one: a
/// stored key of a `DEFINED_VALUES` field may spell the same number in two ways.
fn one_of(key_of: &Key, key: Expr, closed: Expr, picks: &[Pick]) -> Expr {
    let values: Vec<&str> = picks
        .iter()
        .filter_map(|pick| match pick {
            Pick::Raw(raw) => Some(raw.as_str()),
            _ => None,
        })
        .collect();
    let mut any = Expr::val(false);
    if !values.is_empty() {
        let one_of = if key_of.bins.is_none() && numeric(key_of.column.field.storage) {
            number(key.clone()).is_in(values.into_iter().map(|v| number(Expr::val(v))))
        } else {
            text(key.clone()).is_in(values)
        };
        any = any.or(key.clone().is_not_null().and(one_of));
    }
    if picks.contains(&Pick::Empty) {
        any = any.or(key.is_null().and(closed.clone().not()));
    }
    if picks.contains(&Pick::NoAccess) {
        any = any.or(closed);
    }
    any
}

impl Groups {
    /// The keys some set groups by.
    fn used(&self) -> Vec<usize> {
        (0..self.keys.len())
            .filter(|k| self.sets.iter().any(|set| set.contains(k)))
            .collect()
    }

    /// The statement.
    pub fn select(&self, sources: &Sources) -> SelectStatement {
        let used = self.used();
        let mut pairs: Vec<(String, Expr)> = Vec::new();
        let grouping = |keys: &[usize]| -> Expr {
            Func::cust(Alias::new("GROUPING"))
                .args(keys.iter().map(|k| col(&format!("k{k}"))))
                .into()
        };
        if !used.is_empty() {
            pairs.push(("g".into(), grouping(&used)));
        }
        for &i in &used {
            let key = &self.keys[i];
            let value = col(&format!("k{i}"));
            pairs.push((format!("r{i}"), text(value.clone())));
            pairs.push((format!("a{i}"), col(&format!("a{i}"))));
            if key.bins.is_none() {
                pairs.push((format!("k{i}"), json_of(&self.relation, &key.column, value)));
            }
        }
        for (i, measure) in self.measures.iter().enumerate() {
            pairs.push((format!("n{i}"), counted(measure.function, i)));
            let (a, b) = measured(measure.function, i);
            if let Some(column) = &measure.column {
                for (name, value) in [("x", a), ("y", b)] {
                    if let Some(value) = value {
                        pairs.push((format!("{name}{i}"), json_of(&self.relation, column, value)));
                    }
                }
            }
            if measure.currency.is_some() {
                let code = col(&format!("u{i}"));
                pairs.push((format!("p{i}"), Func::min(code.clone()).into()));
                pairs.push((format!("q{i}"), Func::max(code).into()));
            }
        }
        let mut select = Query::select();
        select.expr(object(pairs)).from_subquery(
            admitted(&self.relation, sources, &self.keys, &self.measures),
            Alias::new(T),
        );
        if !used.is_empty() {
            let sets: Vec<Expr> = self
                .sets
                .iter()
                .map(|set| Expr::tuple(set.iter().flat_map(|k| [col(&format!("k{k}")), col(&format!("a{k}"))])))
                .collect();
            select.add_group_by([Func::cust(Alias::new("GROUPING SETS")).args(sets).into()]);
        }
        match (&self.outer, self.keys.first()) {
            (Outer::Only(picks), Some(key)) if used.contains(&0) => {
                select.and_having(grouping(&[0]).eq(1).or(picked(key, picks)));
            }
            (Outer::Only(picks), Some(key)) => {
                select.and_where(picked(key, picks));
            }
            (Outer::Except(picks), Some(key)) => {
                select.and_where(picked(key, picks).not());
            }
            _ => {}
        }
        select.limit(self.limit);
        select
    }

    /// The groups of the statement's rows.
    pub fn read(&self, rows: &[String]) -> Result<Vec<Group>, serde_json::Error> {
        let used = self.used();
        rows.iter()
            .map(|row| {
                let mut row: Map<String, Value> = serde_json::from_str(row)?;
                // `GROUPING`'s bits, the first key's the highest: 1 where the key is totalled.
                let bits = row.get("g").and_then(Value::as_u64).unwrap_or(0);
                let grouped: Vec<usize> = used
                    .iter()
                    .enumerate()
                    .filter(|(place, _)| (bits >> (used.len() - 1 - place)) & 1 == 0)
                    .map(|(_, k)| *k)
                    .collect();
                let set = self
                    .sets
                    .iter()
                    .position(|set| set.len() == grouped.len() && grouped.iter().all(|k| set.contains(k)))
                    .unwrap_or_default();
                let keys = self.sets[set]
                    .iter()
                    .map(|&k| {
                        let raw = row.remove(&format!("r{k}")).unwrap_or(Value::Null);
                        let value = row.remove(&format!("k{k}")).unwrap_or(Value::Null);
                        let closed = row.get(&format!("a{k}")).and_then(Value::as_bool) == Some(true);
                        self.atom(k, closed, raw, value)
                    })
                    .collect();
                let measured = self
                    .measures
                    .iter()
                    .enumerate()
                    .map(|(i, measure)| {
                        let mut take = |name: &str| row.remove(&format!("{name}{i}")).unwrap_or(Value::Null);
                        let of = |value: Value| match &measure.column {
                            Some(column) => served(&self.relation, column, value),
                            None => Value::Null,
                        };
                        Measured {
                            count: take("n").as_u64().unwrap_or_default(),
                            a: of(take("x")),
                            b: of(take("y")),
                            currency: currency(&take("p"), &take("q")),
                        }
                    })
                    .collect();
                Ok(Group { set, keys, measured })
            })
            .collect()
    }

    fn atom(&self, key: usize, closed: bool, raw: Value, value: Value) -> Atom {
        atom(&self.relation, &self.keys[key], closed, raw, value)
    }
}

/// A currency from the smallest and largest code read.
fn currency(low: &Value, high: &Value) -> Currency {
    match (low.as_str(), high.as_str()) {
        (Some(low), Some(high)) if low == high => Currency::One(low.to_owned()),
        (Some(_), Some(_)) => Currency::Mixed,
        _ => Currency::Unread,
    }
}

fn atom(relation: &Relation, key: &Key, closed: bool, raw: Value, value: Value) -> Atom {
    if closed {
        return Atom::NoAccess;
    }
    let raw = raw.as_str().unwrap_or_default().to_owned();
    let value = if raw.is_empty() && value.is_null() {
        Value::Null
    } else if key.bins.is_some() {
        raw.parse::<u64>().map_or(Value::Null, Value::from)
    } else {
        served(relation, &key.column, value)
    };
    Atom::Value { raw, value }
}

/// A value as a record serves it, a number as its canonical text (K6).
pub fn served(relation: &Relation, column: &Column, value: Value) -> Value {
    match value {
        Value::Null => Value::Null,
        Value::String(text) if numeric(column.field.storage) => Value::String(canonical(&text)),
        Value::Number(number) => Value::String(canonical(&number.to_string())),
        value if column.field.money == Some(MoneyPart::Currency) || column.field.defined.is_some() => value,
        value => match relation.collection(column.part) {
            Some(collection) => rendered(collection, &column.field, value),
            None => Value::Null,
        },
    }
}

/// A number's text without an exponent, a trailing zero or a negative zero. A number past 28
/// digits keeps the database's own text.
pub fn canonical(text: &str) -> String {
    let parsed = text
        .parse::<rust_decimal::Decimal>()
        .or_else(|_| rust_decimal::Decimal::from_scientific(text));
    match parsed {
        Ok(number) => number.normalize().to_string(),
        Err(_) => text.to_owned(),
    }
}

/// `value` in the order of a key: a picklist by its options, text in byte order whatever the
/// database's collation, null last.
fn order_by(select: &mut SelectStatement, value: &Expr, field: &QueryField, options: &[String], order: &Order) {
    if !options.is_empty() {
        select.order_by_expr_with_nulls(
            sql::option_place(value.clone(), options),
            order.clone(),
            NullOrdering::Last,
        );
    }
    let place = if matches!(field.storage, StorageType::String | StorageType::Text) {
        Func::cust(Alias::new("convert_to"))
            .args([value.clone(), Expr::val("UTF8")])
            .into()
    } else {
        value.clone()
    };
    select.order_by_expr_with_nulls(place, order.clone(), NullOrdering::Last);
}

fn direction(descending: bool) -> Order {
    if descending { Order::Desc } else { Order::Asc }
}

impl Top {
    /// The statement: "no access" and then the empty group come after every value (R16).
    pub fn select(&self, sources: &Sources) -> SelectStatement {
        let (key, closed) = (col("k0"), col("a0"));
        let mut select = Query::select();
        select
            .expr(object(vec![
                ("r0".into(), text(key.clone())),
                ("a0".into(), closed.clone()),
            ]))
            .from_subquery(
                admitted(&self.relation, sources, std::slice::from_ref(&self.key), &self.measures),
                Alias::new(T),
            )
            .add_group_by([key.clone(), closed.clone()])
            .order_by_expr(key.clone().is_null(), Order::Asc)
            .order_by_expr(closed, Order::Desc);
        for by in &self.order {
            match by.measure {
                None => order_by(
                    &mut select,
                    &key,
                    &self.key.column.field,
                    &self.key.options,
                    &direction(by.descending),
                ),
                Some(i) => {
                    let measure = &self.measures[i];
                    let value = compared(measure.function, i);
                    if measure.currency.is_some() {
                        let code = col(&format!("u{i}"));
                        let (low, high): (Expr, Expr) = (Func::min(code.clone()).into(), Func::max(code).into());
                        // An amount across currencies is no number: empty, so last (K3).
                        let one: Expr = Expr::case(low.clone().eq(high), value).into();
                        select
                            .order_by_expr(one.clone().is_null(), Order::Asc)
                            .order_by_expr(low, Order::Asc)
                            .order_by_expr(one, direction(by.descending));
                    } else {
                        select.order_by_expr_with_nulls(value, direction(by.descending), NullOrdering::Last);
                    }
                }
            }
        }
        order_by(
            &mut select,
            &key,
            &self.key.column.field,
            &self.key.options,
            &Order::Asc,
        );
        select.limit(self.limit);
        select
    }

    /// The groups, in order.
    pub fn read(&self, rows: &[String]) -> Result<Vec<Pick>, serde_json::Error> {
        rows.iter()
            .map(|row| {
                let row: Map<String, Value> = serde_json::from_str(row)?;
                Ok(if row.get("a0").and_then(Value::as_bool) == Some(true) {
                    Pick::NoAccess
                } else {
                    match row.get("r0").and_then(Value::as_str) {
                        Some(raw) => Pick::Raw(raw.to_owned()),
                        None => Pick::Empty,
                    }
                })
            })
            .collect()
    }
}

/// A measure as an order term.
fn compared(function: Function, i: usize) -> Expr {
    let value = || col(&format!("v{i}"));
    match function {
        Function::Count | Function::CountDistinct => counted(function, i),
        Function::Avg => Func::avg(value()).into(),
        Function::Median => at_fraction(value(), 0.5, false).add(at_fraction(value(), 0.5, true)),
        _ => measured(function, i).0.unwrap_or_else(value),
    }
}

impl Extent {
    /// The statement.
    pub fn select(&self, sources: &Sources) -> SelectStatement {
        let measure = |column: &Column, function| Measure {
            function,
            column: Some(column.clone()),
            follows: None,
            filter: None,
            currency: None,
        };
        let measures: Vec<Measure> = self
            .columns
            .iter()
            .flat_map(|column| [measure(column, Function::Min), measure(column, Function::Max)])
            .collect();
        let pairs = measures
            .iter()
            .enumerate()
            .filter_map(|(i, m)| {
                let value = measured(m.function, i).0?;
                Some((format!("x{i}"), json_of(&self.relation, m.column.as_ref()?, value)))
            })
            .collect();
        let mut select = Query::select();
        select
            .expr(object(pairs))
            .from_subquery(admitted(&self.relation, sources, &[], &measures), Alias::new(T));
        select
    }

    /// The two values of each field; `None` when no row has one.
    pub fn read(&self, rows: &[String]) -> Result<Vec<Option<(String, String)>>, serde_json::Error> {
        let mut row: Map<String, Value> = match rows.first() {
            Some(row) => serde_json::from_str(row)?,
            None => Map::new(),
        };
        Ok(self
            .columns
            .iter()
            .enumerate()
            .map(|(i, column)| {
                let mut take = |place: usize| {
                    let value = row.remove(&format!("x{place}")).unwrap_or(Value::Null);
                    served(&self.relation, column, value)
                };
                match (take(2 * i), take(2 * i + 1)) {
                    (Value::String(low), Value::String(high)) => Some((low, high)),
                    _ => None,
                }
            })
            .collect())
    }
}

impl Records {
    /// The statement.
    pub fn select(&self, sources: &Sources) -> SelectStatement {
        let mut columns = Columns::default();
        let mut pairs: Vec<(String, Expr)> = vec![("id".into(), text(col("id")))];
        let mut values = Vec::new();
        for (i, listed) in self.fields.iter().enumerate() {
            let closed = mark(listed.column.part, listed.follows);
            let value = unless(closed.clone(), col(&columns.name(&listed.column)));
            pairs.push((format!("k{i}"), json_of(&self.relation, &listed.column, value.clone())));
            pairs.push((format!("a{i}"), closed.clone().unwrap_or_else(|| Expr::val(false))));
            let code = listed.currency.as_ref().map(|c| col(&columns.name(c)));
            if let Some(code) = &code {
                pairs.push((format!("u{i}"), code.clone()));
            }
            values.push((closed, value, code));
        }
        let created = self.relation.root.collection.field("createdAt").and_then(|field| {
            let field = crate::grammar::query_field(&self.relation.root.collection, field.name())?;
            Some(col(&columns.name(&Column { part: 0, field })))
        });
        let mut select = Query::select();
        select.expr(object(pairs));
        if let Some(f) = &self.relation.filter {
            select.and_where(filter(f, &self.relation, sources, &mut columns));
        }
        for (key, groups) in &self.within {
            select.and_where(grouped(key, groups, &mut columns));
        }
        select.from_subquery(joined(&self.relation, sources, &columns), Alias::new(T));
        for (i, descending) in &self.order {
            let (closed, value, code) = &values[*i];
            select.order_by_expr(value.clone().is_null(), Order::Asc);
            if let Some(closed) = closed {
                select.order_by_expr(closed.clone(), Order::Desc);
            }
            if let Some(code) = code {
                select.order_by_expr_with_nulls(code.clone(), Order::Asc, NullOrdering::Last);
            }
            let listed = &self.fields[*i];
            order_by(
                &mut select,
                value,
                &listed.column.field,
                &listed.options,
                &direction(*descending),
            );
        }
        if let Some(created) = created {
            select.order_by_expr(created, Order::Desc);
        }
        select.order_by_expr(col("id"), Order::Desc).limit(self.limit);
        select
    }

    /// The rows.
    pub fn read(&self, rows: &[String]) -> Result<Vec<Row>, serde_json::Error> {
        let root = &self.relation.root.collection;
        rows.iter()
            .map(|row| {
                let mut row: Map<String, Value> = serde_json::from_str(row)?;
                let id = row.remove("id");
                let id = id.as_ref().and_then(Value::as_str).unwrap_or_default();
                let cells = self
                    .fields
                    .iter()
                    .enumerate()
                    .map(|(i, listed)| {
                        let closed = row.get(&format!("a{i}")).and_then(Value::as_bool) == Some(true);
                        let value = row.remove(&format!("k{i}")).unwrap_or(Value::Null);
                        let code = row.get(&format!("u{i}")).and_then(Value::as_str).map(str::to_owned);
                        let atom = if closed {
                            Atom::NoAccess
                        } else {
                            Atom::Value {
                                raw: String::new(),
                                value: served(&self.relation, &listed.column, value),
                            }
                        };
                        (atom, code)
                    })
                    .collect();
                Ok(Row {
                    id: root.prefixes.wire(root.name(), id),
                    cells,
                })
            })
            .collect()
    }
}

/// Runs one statement in the caller's transaction, sent unnamed: a report's statement is as good
/// as never sent twice, and a plan for one reach is no plan for another (kn-dev spec p9/03 R22).
async fn answer(
    tx: &mut TenantTx<'_>,
    relation: &Relation,
    select: &SelectStatement,
) -> Result<Vec<String>, EngineError> {
    let failed = |error| read_error(&relation.root.collection, error);
    let (text, values) = sql::build(select);
    sqlx::QueryBuilder::<sqlx::Postgres>::with_arguments(text, values)
        .build_query_scalar::<String>()
        .persistent(false)
        .fetch_all(tx.conn())
        .await
        .map_err(|error| failed(DbError::from(error)))
}

/// Each statement's run: its tables from `tx`, its rows read back.
macro_rules! runs {
    ($($statement:ty => $answer:ty),+ $(,)?) => {$(
        impl $statement {
            /// Runs the statement in `tx`, the caller's own snapshot.
            pub async fn run(&self, tx: &mut TenantTx<'_>) -> Result<$answer, EngineError> {
                let sources = self
                    .relation
                    .sources(tx)
                    .map_err(|error| read_error(&self.relation.root.collection, error))?;
                let rows = answer(tx, &self.relation, &self.select(&sources)).await?;
                self.read(&rows).map_err(EngineError::internal)
            }
        }
    )+};
}

runs! {
    Extent => Vec<Option<(String, String)>>,
    Top => Vec<Pick>,
    Groups => Vec<Group>,
    Records => Vec<Row>,
}

#[cfg(test)]
mod tests;
