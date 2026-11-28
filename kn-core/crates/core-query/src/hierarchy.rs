//! The tree operators (kn-dev spec p2/42 R11–R14): `filter[<ref>][ancestorsOf]=<id>` and
//! `filter[<ref>][descendantOf]=<id>` on a self lookup marked `hierarchical`.
//!
//! Each is one recursive CTE over the collection's own table, inside the caller's `TenantTx`, so
//! row-level security applies to every step. The read scope's conditions ([`Bound::step`]) join
//! every step too: a step the caller cannot read ends the walk there, and the walk never starts
//! from a record the caller cannot read. Recursion stops at `query.hierarchy.max-depth`
//! ([`Bound::max_depth`]); deeper rows are left out and [`truncated`] says so. A cycle already in
//! the data ends the walk: the `CYCLE` clause marks the row that closes it, and the walk never
//! returns to its start.
//!
//! The grammar parses a walk unbound ([`Walk::bound`] `None`); the list and the aggregate bind it
//! with their scope and depth ([`bind`]). An unbound walk matches no row, so a read path that
//! forgets to bind fails closed.

use sea_query::{
    Alias, CommonTableExpression, Cycle, Expr, ExprTrait as _, IntoIden as _, Query, SelectStatement, TableName,
    TableRef, UnionType, WithClause, WithQuery,
};
use uuid::Uuid;

use crate::grammar::{Condition, QueryField};
use crate::sql::{self, Source, T};

/// The CTE's name.
const WALK: &str = "kn_walk";
/// The CTE's alias where a step joins it.
const W: &str = "w";
/// The `CYCLE` clause's mark column.
const CYCLE_MARK: &str = "kn_cycle";
/// The `CYCLE` clause's path column.
const CYCLE_PATH: &str = "kn_path";

/// Which way a walk goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// `ancestorsOf`: from the start's parent up to the root.
    Ancestors,
    /// `descendantOf`: from the start's children down.
    Descendants,
}

/// What binding adds to a parsed walk: the read scope every step meets, and the depth cap.
#[derive(Clone, Debug, PartialEq)]
pub struct Bound {
    /// The read scope's row conditions, applied to every step (R11).
    pub step: Vec<Condition>,
    /// `query.hierarchy.max-depth` (R14): at least 1.
    pub max_depth: u32,
}

/// One `ancestorsOf` or `descendantOf` condition.
#[derive(Clone, Debug, PartialEq)]
pub struct Walk {
    /// The hierarchical self lookup.
    pub field: QueryField,
    /// The direction.
    pub direction: Direction,
    /// The record the walk starts from (never in the answer).
    pub start: Uuid,
    /// The scope and depth; `None` until [`bind`] runs, and then the walk matches no row.
    pub bound: Option<Bound>,
}

/// The seeded default of `query.hierarchy.max-depth` (R14; kn-dev spec p2/42 §5 answer 3).
pub const DEFAULT_MAX_DEPTH: u64 = 32;

/// Binds every top-level walk of `filters` (R11, R14): `step` is the read scope's conditions,
/// `max_depth` the tenant's `query.hierarchy.max-depth` (clamped to at least 1).
pub fn bind(filters: &mut [Condition], step: &[Condition], max_depth: u64) {
    let max_depth = u32::try_from(Ord::max(max_depth, 1)).unwrap_or(u32::MAX);
    for condition in filters {
        if let Condition::Hierarchy(walk) = condition {
            walk.bound = Some(Bound {
                step: step.to_vec(),
                max_depth,
            });
        }
    }
}

/// The bound walks of `filters`.
pub fn walks(filters: &[Condition]) -> impl Iterator<Item = (&Walk, &Bound)> {
    filters.iter().filter_map(|condition| match condition {
        Condition::Hierarchy(walk) => walk.bound.as_ref().map(|bound| (walk, bound)),
        _ => None,
    })
}

/// `"<alias>"."<column>"`.
fn col(alias: &str, column: &str) -> Expr {
    Expr::col((Alias::new(alias), Alias::new(column)))
}

/// The source table with its tenant predicate and the scope on its row (alias `t`).
fn step_select(source: &Source, bound: &Bound) -> SelectStatement {
    sql::filtered_by(source, &bound.step)
}

/// `JOIN kn_walk AS w ON <on>`.
fn join_walk(select: &mut SelectStatement, on: Expr) {
    select.inner_join(
        TableRef::Table(
            TableName(None, Alias::new(WALK).into_iden()),
            Some(Alias::new(W).into_iden()),
        ),
        on,
    );
}

/// The recursive CTE `kn_walk(id, parent, depth)` of `walk`, with its `CYCLE` clause.
fn with_clause(source: &Source, walk: &Walk, bound: &Bound) -> WithClause {
    let parent = walk.field.column.as_str();
    // The start, readable: its id (descendants) or its parent (ancestors).
    let mut start = step_select(source, bound);
    start.and_where(col(T, "id").eq(walk.start));
    let mut anchor = step_select(source, bound);
    match walk.direction {
        Direction::Descendants => {
            start.expr(col(T, "id"));
            anchor.and_where(col(T, parent).in_subquery(start));
        }
        Direction::Ancestors => {
            start.expr(col(T, parent));
            anchor.and_where(col(T, "id").in_subquery(start));
        }
    }
    anchor
        .expr_as(col(T, "id"), Alias::new("id"))
        .expr_as(col(T, parent), Alias::new("parent"))
        .expr_as(Expr::val(1), Alias::new("depth"));
    let mut step = step_select(source, bound);
    let on = match walk.direction {
        Direction::Descendants => col(T, parent).equals((Alias::new(W), Alias::new("id"))),
        Direction::Ancestors => col(T, "id").equals((Alias::new(W), Alias::new("parent"))),
    };
    join_walk(&mut step, on);
    step.expr(col(T, "id"))
        .expr(col(T, parent))
        .expr(col(W, "depth").add(1))
        .and_where(col(W, "depth").lt(i64::from(bound.max_depth)))
        // A cycle through the start ends at the start: it is never its own relative.
        .and_where(col(T, "id").ne(walk.start));
    anchor.union(UnionType::All, step);
    let mut cte = CommonTableExpression::new();
    cte.table_name(Alias::new(WALK))
        .columns([Alias::new("id"), Alias::new("parent"), Alias::new("depth")])
        .query(anchor);
    let mut with = WithClause::new();
    with.recursive(true).cte(cte).cycle(Cycle::new_from_expr_set_using(
        Expr::col(Alias::new("id")),
        Alias::new(CYCLE_MARK),
        Alias::new(CYCLE_PATH),
    ));
    with
}

/// `WITH RECURSIVE kn_walk … <select>`, `select` reading `kn_walk`.
fn with(source: &Source, walk: &Walk, bound: &Bound, select: SelectStatement) -> WithQuery {
    with_clause(source, walk, bound).query(select)
}

/// The rows of the walk that do not close a cycle, selecting nothing yet.
fn walked() -> SelectStatement {
    let mut select = Query::select();
    select
        .from(Alias::new(WALK))
        .and_where(Expr::col((Alias::new(WALK), Alias::new(CYCLE_MARK))).not());
    select
}

/// The `WHERE` term of a walk on the list's `source`: `"t"."id" IN (WITH RECURSIVE …)`. An unbound
/// walk matches no row.
pub(crate) fn member(source: &Source, walk: &Walk) -> Expr {
    let Some(bound) = &walk.bound else {
        return Expr::val(false);
    };
    let mut ids = walked();
    ids.column((Alias::new(WALK), Alias::new("id")));
    let query = with(source, walk, bound, ids);
    col(T, "id").binary(sea_query::BinOper::In, Expr::SubQuery(None, Box::new(query.into())))
}

/// The depth of the row `t` on an ancestor walk, for its root-first order (R11): the root has the
/// largest.
pub(crate) fn depth(source: &Source, walk: &Walk, bound: &Bound) -> Expr {
    let mut select = walked();
    select
        .column((Alias::new(WALK), Alias::new("depth")))
        .and_where(Expr::col((Alias::new(WALK), Alias::new("id"))).equals((Alias::new(T), Alias::new("id"))))
        .limit(1);
    let query = with(source, walk, bound, select);
    Expr::SubQuery(None, Box::new(query.into()))
}

/// `SELECT EXISTS (…)`: whether the walk stopped at the depth cap with a readable row beyond it
/// (R14's `meta.truncated`).
pub fn truncated(source: &Source, walk: &Walk, bound: &Bound) -> WithQuery {
    let parent = walk.field.column.as_str();
    let mut beyond = step_select(source, bound);
    let on = match walk.direction {
        Direction::Descendants => col(T, parent).equals((Alias::new(W), Alias::new("id"))),
        Direction::Ancestors => col(T, "id").equals((Alias::new(W), Alias::new("parent"))),
    };
    join_walk(&mut beyond, on);
    beyond
        .expr(Expr::val(1))
        .and_where(col(W, "depth").gte(i64::from(bound.max_depth)))
        .and_where(col(W, CYCLE_MARK).not())
        .and_where(col(T, "id").ne(walk.start))
        .limit(1);
    let mut select = Query::select();
    select.expr(Expr::exists(beyond));
    with(source, walk, bound, select)
}

/// The SQL text and bound values of a walk statement.
pub fn build(query: &WithQuery) -> (String, sea_query_sqlx::SqlxValues) {
    use sea_query_sqlx::SqlxBinder as _;
    query.build_sqlx(sea_query::PostgresQueryBuilder)
}

#[cfg(test)]
mod tests;
