//! List queries: type-aware partial evaluation (TPE) with the resource unknown, then the
//! residual policies → a SQL `WHERE` predicate (sea-query, PostgreSQL).
//!
//! TPE needs a concrete principal, action, resource *type* and context. The principal's groups
//! (`memberOf`) are part of the principal, so a group share becomes an `IN (<the caller's group
//! ids>)` subquery. Allowed rows = (any permit residual) AND NOT (any forbid residual).

use std::collections::BTreeMap;
use std::str::FromStr;

use cedar_policy::pst::{BinaryOp, Clause, Expr as P, Literal, PatternElem, UnaryOp, Var};
use cedar_policy::{Context, Decision, Effect, Entities, EntityTypeName, PartialEntities, PartialEntityUid, PartialRequest, RestrictedExpression};
use sea_query::{Alias, Expr, ExprTrait, PostgresQueryBuilder, Query, SelectStatement};

use crate::compile::{Compiled, SHARE_EDIT_GROUPS, SHARE_EDIT_USERS, SHARE_READ_GROUPS, SHARE_READ_USERS};
use crate::request::{Clock, action_uid};
use crate::table::PrincipalIn;

/// How a record type maps onto SQL.
#[derive(Debug, Clone)]
pub struct SqlTable {
    pub table: String,
    pub collection: String,
    /// Cedar attribute → column (fields map to themselves by default)
    pub columns: BTreeMap<String, String>,
    /// `record_share(collection, record_id, shared_with_type, shared_with_id, access_level)`
    pub share_table: String,
}

#[derive(Debug)]
pub struct ListPredicate {
    /// `None` = TPE left residuals; `Some` = concrete decision for every row
    pub decision: Option<Decision>,
    pub predicate: Expr,
    /// the residual policies, as Cedar text (for the report)
    pub residuals: Vec<String>,
    pub permits_true: Vec<String>,
}

enum Node {
    E(Expr),
    /// a share set attribute: (access levels, shared_with_type)
    Share(&'static [&'static str], &'static str),
    Set(Vec<Node>),
}

fn as_bool(e: &Expr) -> Option<bool> {
    match e {
        Expr::Value(sea_query::Value::Bool(Some(b))) => Some(*b),
        _ => None,
    }
}

/// `a AND b` with constant folding (TPE leaves `true && x` behind for concretely-true parts).
fn and_s(a: Expr, b: Expr) -> Expr {
    match (as_bool(&a), as_bool(&b)) {
        (Some(false), _) | (_, Some(false)) => Expr::val(false),
        (Some(true), _) => b,
        (_, Some(true)) => a,
        _ => a.and(b),
    }
}

fn or_s(a: Expr, b: Expr) -> Expr {
    match (as_bool(&a), as_bool(&b)) {
        (Some(true), _) | (_, Some(true)) => Expr::val(true),
        (Some(false), _) => b,
        (_, Some(false)) => a,
        _ => a.or(b),
    }
}

fn not_s(a: Expr) -> Expr {
    match as_bool(&a) {
        Some(b) => Expr::val(!b),
        None => a.not(),
    }
}

fn sql_err<T>(msg: impl Into<String>) -> Result<T, String> {
    Err(msg.into())
}

impl SqlTable {
    fn column(&self, attr: &str) -> Result<Node, String> {
        Ok(match attr {
            "$id" => Node::E(Expr::col(Alias::new("id"))),
            "collectionId" => Node::E(Expr::val(self.collection.clone())),
            SHARE_READ_USERS => Node::Share(&["READ", "EDIT"], "USER"),
            SHARE_READ_GROUPS => Node::Share(&["READ", "EDIT"], "GROUP"),
            SHARE_EDIT_USERS => Node::Share(&["EDIT"], "USER"),
            SHARE_EDIT_GROUPS => Node::Share(&["EDIT"], "GROUP"),
            a if a.ends_with("@ts") => {
                let base = a.trim_end_matches("@ts");
                Node::E(Expr::col(Alias::new(self.columns.get(base).cloned().unwrap_or_else(|| base.to_string()))))
            }
            a => Node::E(Expr::col(Alias::new(self.columns.get(a).cloned().unwrap_or_else(|| a.to_string())))),
        })
    }

    fn shared_ids(&self, levels: &[&str], who: &str, ids: Vec<String>) -> Expr {
        let mut sub: SelectStatement = Query::select();
        sub.column(Alias::new("record_id"))
            .from(Alias::new(self.share_table.clone()))
            .and_where(Expr::col(Alias::new("collection")).eq(self.collection.clone()))
            .and_where(Expr::col(Alias::new("shared_with_type")).eq(who))
            .and_where(Expr::col(Alias::new("shared_with_id")).is_in(ids))
            .and_where(Expr::col(Alias::new("access_level")).is_in(levels.iter().map(|s| s.to_string())));
        Expr::col(Alias::new("id")).in_subquery(sub)
    }

    fn like(pattern: &[PatternElem]) -> String {
        let mut s = String::new();
        for p in pattern {
            match p {
                PatternElem::Wildcard => s.push('%'),
                PatternElem::Char(c) => {
                    if matches!(c, '%' | '_' | '\\') {
                        s.push('\\');
                    }
                    s.push(*c);
                }
            }
        }
        s
    }

    fn node(&self, e: &P) -> Result<Node, String> {
        Ok(match e {
            P::Literal(Literal::Bool(b)) => Node::E(Expr::val(*b)),
            P::Literal(Literal::Long(i)) => Node::E(Expr::val(*i)),
            P::Literal(Literal::String(s)) => Node::E(Expr::val(s.to_string())),
            P::GetAttr { expr, attr } => match expr.as_ref() {
                P::Var(Var::Resource) => self.column(attr)?,
                other => return sql_err(format!("attribute of a non-resource value in a residual: {other}")),
            },
            P::HasAttr { expr, attrs } => match expr.as_ref() {
                P::Var(Var::Resource) if attrs.len() == 1 => match self.column(attrs.first())? {
                    // the id, the collection and share sets are always present in SQL
                    Node::Share(..) => Node::E(Expr::val(true)),
                    Node::E(c) if matches!(attrs.first().as_str(), "$id" | "collectionId") => {
                        let _ = c;
                        Node::E(Expr::val(true))
                    }
                    Node::E(c) => Node::E(c.is_not_null()),
                    Node::Set(_) => return sql_err("has on a set"),
                },
                other => return sql_err(format!("has on {other}")),
            },
            P::UnaryOp { op, expr } => match op {
                UnaryOp::Not => Node::E(not_s(self.expr(expr)?)),
                UnaryOp::Neg => Node::E(Expr::val(0).sub(self.expr(expr)?)),
                UnaryOp::Decimal => match expr.as_ref() {
                    P::Literal(Literal::String(s)) => Node::E(Expr::val(s.to_string()).cast_as(Alias::new("numeric"))),
                    _ => return sql_err("decimal() of a non-literal"),
                },
                UnaryOp::Datetime => match expr.as_ref() {
                    P::Literal(Literal::String(s)) => Node::E(Expr::val(s.to_string()).cast_as(Alias::new("timestamptz"))),
                    _ => return sql_err("datetime() of a non-literal"),
                },
                other => return sql_err(format!("unary {other:?}")),
            },
            P::BinaryOp { op, left, right } => {
                let bin = |f: fn(Expr, Expr) -> Expr| -> Result<Node, String> { Ok(Node::E(f(self.expr(left)?, self.expr(right)?))) };
                match op {
                    BinaryOp::And => bin(and_s)?,
                    BinaryOp::Or => bin(or_s)?,
                    BinaryOp::Eq => bin(|a, b| a.eq(b))?,
                    BinaryOp::NotEq => bin(|a, b| a.ne(b))?,
                    BinaryOp::Less | BinaryOp::DecimalLessThan => bin(|a, b| a.lt(b))?,
                    BinaryOp::LessEq | BinaryOp::DecimalLessEq => bin(|a, b| a.lte(b))?,
                    BinaryOp::Greater | BinaryOp::DecimalGreater => bin(|a, b| a.gt(b))?,
                    BinaryOp::GreaterEq | BinaryOp::DecimalGreaterEq => bin(|a, b| a.gte(b))?,
                    BinaryOp::Add => bin(|a, b| a.add(b))?,
                    BinaryOp::Sub => bin(|a, b| a.sub(b))?,
                    BinaryOp::Mul => bin(|a, b| a.mul(b))?,
                    BinaryOp::Contains | BinaryOp::ContainsAny => {
                        let l = self.node(left)?;
                        let r = self.node(right)?;
                        let lits = |n: Node| -> Result<Vec<Expr>, String> {
                            match n {
                                Node::Set(items) => items.into_iter().map(|i| match i {
                                    Node::E(e) => Ok(e),
                                    _ => sql_err("nested set"),
                                }).collect(),
                                Node::E(e) => Ok(vec![e]),
                                Node::Share(..) => sql_err("share set as a member"),
                            }
                        };
                        match (l, r) {
                            (Node::Share(levels, who), r) => {
                                let ids: Vec<String> = lits(r)?
                                    .into_iter()
                                    .map(|e| match e {
                                        Expr::Value(sea_query::Value::String(Some(s))) => Ok(s.to_string()),
                                        other => sql_err(format!("share lookup by a non-literal {other:?}")),
                                    })
                                    .collect::<Result<_, _>>()?;
                                if ids.is_empty() {
                                    Node::E(Expr::val(false))
                                } else {
                                    Node::E(self.shared_ids(levels, who, ids))
                                }
                            }
                            (Node::Set(items), Node::E(x)) if *op == BinaryOp::Contains => {
                                let items = lits(Node::Set(items))?;
                                if items.is_empty() { Node::E(Expr::val(false)) } else { Node::E(x.is_in(items)) }
                            }
                            _ => return sql_err(format!("{op:?} shape")),
                        }
                    }
                    other => return sql_err(format!("binary {other:?}")),
                }
            }
            P::Like { expr, pattern } => Node::E(self.expr(expr)?.like(Self::like(pattern))),
            P::Is { expr, entity_type, in_expr: None } => match expr.as_ref() {
                P::Var(Var::Resource) => Node::E(Expr::val(entity_type.to_string() == crate::compile::rec_type_name(&self.collection))),
                _ => return sql_err("is on a non-resource"),
            },
            P::IfThenElse { cond, then_expr, else_expr } => {
                Node::E(Expr::case(self.expr(cond)?, self.expr(then_expr)?).finally(self.expr(else_expr)?).into())
            }
            P::Set(items) => Node::Set(items.iter().map(|i| self.node(i)).collect::<Result<_, _>>()?),
            P::ResidualError => return sql_err("residual error node"),
            other => return sql_err(format!("unsupported residual node {other}")),
        })
    }

    fn expr(&self, e: &P) -> Result<Expr, String> {
        match self.node(e)? {
            Node::E(x) => Ok(x),
            _ => sql_err(format!("set-valued expression in scalar position: {e}")),
        }
    }
}

fn or_all(items: Vec<Expr>) -> Expr {
    let mut it = items.into_iter();
    match it.next() {
        None => Expr::val(false),
        Some(first) => it.fold(first, or_s),
    }
}

impl Compiled {
    /// The SQL predicate selecting every row of `collection` that `principal` may `action`.
    pub fn list_predicate(&self, principal: &PrincipalIn, action: &str, table: &SqlTable, clock: &Clock) -> Result<ListPredicate, String> {
        let rt = self.host.types.get(&table.collection).ok_or("unknown collection")?;
        let profile = principal.attr.get("profileId").and_then(|v| v.as_str()).unwrap_or("");
        if let Some(fr) = self.host.fallback.iter().find(|fr| {
            fr.profile_id == profile && fr.type_name == rt.type_name && fr.actions.as_ref().is_none_or(|a| a.iter().any(|x| x == action))
        }) {
            return Err(format!("rule {} needs the cel crate per row; no SQL pushdown", fr.id));
        }
        let (puid, pent) = self.principal_entity(principal)?;
        let entities = Entities::from_entities([pent], Some(&self.schema)).map_err(|e| e.to_string())?;
        let pents = PartialEntities::from_concrete(entities, &self.schema).map_err(|e| e.to_string())?;
        let ctx = Context::from_pairs([
            ("now".to_string(), RestrictedExpression::new_datetime(clock.cedar_now.clone())),
            ("celTrue".to_string(), RestrictedExpression::new_set([])),
        ])
        .map_err(|e| e.to_string())?;
        let ty = EntityTypeName::from_str(&rt.type_name).map_err(|e| e.to_string())?;
        let req = PartialRequest::new(PartialEntityUid::from_concrete(puid), action_uid("record", action), PartialEntityUid::new(ty, None), Some(ctx), &self.schema)
            .map_err(|e| e.to_string())?;
        let slice = self.slice(profile, &action_uid("record", action), &rt.type_name);
        let resp = slice.tpe(&req, &pents, &self.schema).map_err(|e| e.to_string())?;
        let permits_true: Vec<String> = resp.true_permits().map(|p| p.to_string()).collect();
        match resp.decision() {
            Some(d) => {
                return Ok(ListPredicate { decision: Some(d), predicate: Expr::val(d == Decision::Allow), residuals: vec![], permits_true });
            }
            None => {}
        }
        let mut permits = Vec::new();
        let mut forbids = Vec::new();
        let mut residuals = Vec::new();
        if !permits_true.is_empty() {
            permits.push(Expr::val(true));
        }
        for policy in resp.residual_policies() {
            residuals.push(format!("// {}\n{}", policy.id(), policy));
            let pst = policy.to_pst().map_err(|e| e.to_string())?;
            let mut cond: Option<Expr> = None;
            for clause in pst.body().clauses() {
                let c = match clause {
                    Clause::When(e) => table.expr(e)?,
                    Clause::Unless(e) => not_s(table.expr(e)?),
                };
                cond = Some(match cond {
                    None => c,
                    Some(prev) => and_s(prev, c),
                });
            }
            let cond = cond.unwrap_or_else(|| Expr::val(true));
            let original = self.policies.policy(policy.id()).ok_or("residual for an unknown policy")?;
            match original.effect() {
                Effect::Permit => permits.push(cond),
                Effect::Forbid => forbids.push(cond),
            }
        }
        let allowed = or_all(permits);
        let predicate = if forbids.is_empty() { allowed } else { and_s(allowed, not_s(or_all(forbids))) };
        Ok(ListPredicate { decision: None, predicate, residuals, permits_true })
    }
}

/// `SELECT id FROM <table> WHERE <predicate> ORDER BY id`, with `$n` binds and inlined.
pub fn select_ids(table: &SqlTable, predicate: &Expr) -> (String, sea_query::Values, String) {
    let mut q = Query::select();
    q.column(Alias::new("id")).from(Alias::new(table.table.clone())).and_where(predicate.clone()).order_by(Alias::new("id"), sea_query::Order::Asc);
    let (sql, values) = q.build(PostgresQueryBuilder);
    let inlined = q.to_string(PostgresQueryBuilder);
    (sql, values, inlined)
}
