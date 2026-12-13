//! The index (spec p2/32 §9.3, §9.4): `kn_data.search_document`, one row per indexable,
//! non-blank field value, behind [`SearchBackend`]. Every method takes a `TenantTx`; static
//! statements carry the tenant predicate, and RLS isolates the rest.
//!
//! A query's candidates come from one statement per branch: one for every collection whose
//! scope admits all rows (its admitted field ids), one per collection with row conditions (its
//! admitted field ids and its conditions on the live table, through core-query's SQL builder, so
//! they mean what they mean on a list). Each branch is cut at the candidate count and the merge
//! keeps the same order a single `UNION ALL … ORDER BY score DESC, collection_id, record_id`
//! would: the top of each branch contains its part of the global top.

use std::cmp::Ordering;

use core_model::Collection;
use core_query::ReadScope;
use core_query::sql::{Source, filtered_by};
use futures::future::BoxFuture;
use kn_db::{DbError, TableTenancy, TenantTx};
use sea_query::extension::postgres::PgExpr as _;
use sea_query::{Alias, BinOper, Expr, ExprTrait as _, Func, Order, PostgresQueryBuilder, Query, SelectStatement};
use sea_query_sqlx::SqlxBinder as _;
use sqlx::{Postgres, QueryBuilder, Row as _};
use uuid::Uuid;

/// One field row to write: the field, its text configuration and the text `to_tsvector` reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldRow {
    /// The field.
    pub field: Uuid,
    /// `simple` for an `exact` field, else the tenant's `search.text-config`.
    pub config: String,
    /// The tokens, from `tokenize::index_text`.
    pub text: String,
}

/// One branch of a query: a collection, the field ids it admits, and its scope.
#[derive(Clone, Debug)]
pub struct Branch {
    /// The resolved collection (its table, for row conditions).
    pub collection: Collection,
    /// Its id.
    pub id: Uuid,
    /// Indexable fields ∩ the scope's readable fields, by id.
    pub fields: Vec<Uuid>,
    /// The caller's scope on it.
    pub scope: ReadScope,
}

/// A query: what was admitted, collection by collection. It is built only from
/// `(Collection, ReadScope)` pairs, so nothing reaches the statement the access stage did not
/// admit.
#[derive(Clone, Debug)]
pub struct SearchPlan {
    branches: Vec<Branch>,
    config: String,
    query: String,
}

impl SearchPlan {
    /// A plan over `branches` (those with no admitted field are dropped), for the tsquery text
    /// `query` compiled with `config` and `simple`.
    pub fn new(branches: Vec<Branch>, config: String, query: String) -> Self {
        Self {
            branches: branches.into_iter().filter(|b| !b.fields.is_empty()).collect(),
            config,
            query,
        }
    }

    /// Whether nothing is admitted.
    pub fn is_empty(&self) -> bool {
        self.branches.is_empty()
    }

    /// The branches.
    pub fn branches(&self) -> &[Branch] {
        &self.branches
    }
}

/// One candidate hit, in rank order.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    /// The collection.
    pub collection: Uuid,
    /// The record.
    pub record: Uuid,
    /// The sum of `ts_rank` over its matched, admitted fields, rounded to 5 places.
    pub score: f64,
}

/// The search index (spike k item 3).
pub trait SearchBackend: Send + Sync {
    /// Makes `rows` the record's index rows: upserts each, removes its other rows.
    fn replace_record<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: Uuid,
        record: Uuid,
        rows: &'a [FieldRow],
    ) -> BoxFuture<'a, Result<u64, DbError>>;

    /// Removes the record's rows.
    fn remove_record<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: Uuid,
        record: Uuid,
    ) -> BoxFuture<'a, Result<u64, DbError>>;

    /// Removes the rows of `fields` of `collection`.
    fn purge_fields<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: Uuid,
        fields: &'a [Uuid],
    ) -> BoxFuture<'a, Result<u64, DbError>>;

    /// Removes every row of `collection`, and its retries, coverage and active jobs.
    fn purge_collection<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: Uuid,
    ) -> BoxFuture<'a, Result<u64, DbError>>;

    /// The top `limit` candidates of `plan`.
    fn query<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        plan: &'a SearchPlan,
        limit: u64,
    ) -> BoxFuture<'a, Result<Vec<Candidate>, DbError>>;
}

/// [`SearchBackend`] on PostgreSQL `tsvector`s.
#[derive(Clone, Copy, Debug, Default)]
pub struct PgBackend;

const UPSERT: &str = "INSERT INTO kn_data.search_document \
     (id, tenant_id, collection_id, record_id, field_id, config, tsv, updated_at) \
     SELECT u.id, $1, $2, $3, u.field_id, u.config, to_tsvector(u.config::regconfig, u.text), now() \
     FROM unnest($4::uuid[], $5::uuid[], $6::text[], $7::text[]) AS u (id, field_id, config, text) \
     ON CONFLICT (tenant_id, collection_id, record_id, field_id) \
     DO UPDATE SET config = EXCLUDED.config, tsv = EXCLUDED.tsv, updated_at = now()";

const REMOVE_OTHERS: &str = "DELETE FROM kn_data.search_document \
     WHERE tenant_id = $1 AND collection_id = $2 AND record_id = $3 AND NOT (field_id = ANY($4))";

const REMOVE: &str =
    "DELETE FROM kn_data.search_document WHERE tenant_id = $1 AND collection_id = $2 AND record_id = $3";

fn tenant(tx: &TenantTx<'_>) -> Uuid {
    tx.tenant_predicate(TableTenancy::Tenant).value()
}

const D: &str = "d";

fn doc(column: &str) -> Expr {
    Expr::col((Alias::new(D), Alias::new(column)))
}

/// `to_tsquery($config::regconfig, $q) || to_tsquery('simple', $q)`.
fn tsquery(config: &str, query: &str) -> Expr {
    let stemmed = Func::cust(Alias::new("to_tsquery"))
        .arg(Expr::val(config).cast_as(Alias::new("regconfig")))
        .arg(Expr::val(query));
    let simple = Func::cust(Alias::new("to_tsquery"))
        .arg(Expr::val("simple").cast_as(Alias::new("regconfig")))
        .arg(Expr::val(query));
    Expr::from(stemmed).binary(BinOper::Custom("||"), Expr::from(simple))
}

/// One branch's statement: its candidates, ranked, cut at `limit`.
fn branch_statement(
    tx: &TenantTx<'_>,
    plan: &SearchPlan,
    branch: &Branch,
    limit: u64,
) -> Result<SelectStatement, DbError> {
    let source = if branch.scope.is_all() {
        None
    } else {
        Some(Source::of(tx, &branch.collection)?)
    };
    Ok(branch_select(
        tenant(tx),
        plan,
        branch.id,
        &branch.fields,
        &branch.scope,
        source.as_ref(),
        limit,
    ))
}

/// [`branch_statement`]'s text, from the tenant and, for a narrowed scope, the live table.
fn branch_select(
    tenant: Uuid,
    plan: &SearchPlan,
    collection: Uuid,
    fields: &[Uuid],
    scope: &ReadScope,
    source: Option<&Source>,
    limit: u64,
) -> SelectStatement {
    let q = || tsquery(&plan.config, &plan.query);
    let rank = Func::cust(Alias::new("ts_rank")).arg(doc("tsv")).arg(q()).arg(1);
    let score = Func::cast_as(
        Func::round_with_precision(Func::cast_as(Func::sum(rank), Alias::new("numeric")), 5),
        Alias::new("float8"),
    );
    let mut select = Query::select();
    select
        .expr(doc("collection_id"))
        .expr(doc("record_id"))
        .expr_as(score, Alias::new("score"))
        .from_as((Alias::new("kn_data"), Alias::new("search_document")), Alias::new(D))
        .and_where(doc("tenant_id").eq(tenant))
        .and_where(doc("collection_id").eq(collection))
        .and_where(doc("field_id").eq(sea_query::extension::postgres::PgFunc::any(Expr::val(fields.to_vec()))))
        .and_where(doc("tsv").matches(q()));
    if let (false, Some(source)) = (scope.is_all(), source) {
        // The scope's conditions on the live table: rows the caller cannot read are never in
        // this branch's result (C6). A binding below the root always has a reach here (kn-dev
        // spec p9/03 R20, p9/05 R6), so the restriction is always rendered at a node; the
        // document carries no node (R7) and the live record decides.
        let mut readable = filtered_by(source, scope.conditions());
        readable.expr(Expr::col((Alias::new("t"), Alias::new("id"))));
        select.and_where(doc("record_id").in_subquery(readable));
    }
    select
        .group_by_col((Alias::new(D), Alias::new("collection_id")))
        .group_by_col((Alias::new(D), Alias::new("record_id")))
        .order_by(Alias::new("score"), Order::Desc)
        .order_by((Alias::new(D), Alias::new("record_id")), Order::Asc)
        .limit(limit);
    select
}

/// The rank order: score, then collection, then record (R2).
pub fn rank_order(a: &Candidate, b: &Candidate) -> Ordering {
    b.score
        .total_cmp(&a.score)
        .then(a.collection.cmp(&b.collection))
        .then(a.record.cmp(&b.record))
}

impl SearchBackend for PgBackend {
    fn replace_record<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: Uuid,
        record: Uuid,
        rows: &'a [FieldRow],
    ) -> BoxFuture<'a, Result<u64, DbError>> {
        Box::pin(async move {
            let tenant = tenant(tx);
            let fields: Vec<Uuid> = rows.iter().map(|r| r.field).collect();
            sqlx::query(REMOVE_OTHERS)
                .bind(tenant)
                .bind(collection)
                .bind(record)
                .bind(&fields)
                .execute(tx.conn())
                .await?;
            if rows.is_empty() {
                return Ok(0);
            }
            let ids: Vec<Uuid> = rows.iter().map(|_| Uuid::now_v7()).collect();
            let configs: Vec<&str> = rows.iter().map(|r| r.config.as_str()).collect();
            let texts: Vec<&str> = rows.iter().map(|r| r.text.as_str()).collect();
            let done = sqlx::query(UPSERT)
                .bind(tenant)
                .bind(collection)
                .bind(record)
                .bind(&ids)
                .bind(&fields)
                .bind(&configs)
                .bind(&texts)
                .execute(tx.conn())
                .await?;
            Ok(done.rows_affected())
        })
    }

    fn remove_record<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: Uuid,
        record: Uuid,
    ) -> BoxFuture<'a, Result<u64, DbError>> {
        Box::pin(async move {
            let tenant = tenant(tx);
            let done = sqlx::query(REMOVE)
                .bind(tenant)
                .bind(collection)
                .bind(record)
                .execute(tx.conn())
                .await?;
            Ok(done.rows_affected())
        })
    }

    fn purge_fields<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: Uuid,
        fields: &'a [Uuid],
    ) -> BoxFuture<'a, Result<u64, DbError>> {
        Box::pin(core_storage::search::purge_fields(tx, collection, fields))
    }

    fn purge_collection<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        collection: Uuid,
    ) -> BoxFuture<'a, Result<u64, DbError>> {
        Box::pin(core_storage::search::purge_collection(tx, collection))
    }

    fn query<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        plan: &'a SearchPlan,
        limit: u64,
    ) -> BoxFuture<'a, Result<Vec<Candidate>, DbError>> {
        Box::pin(async move {
            let mut candidates = Vec::new();
            for branch in &plan.branches {
                let statement = branch_statement(tx, plan, branch, limit)?;
                let (text, values) = statement.build_sqlx(PostgresQueryBuilder);
                // Kn-dev spec p9/05 R3: unnamed for every binding: a cached generic plan would
                // freeze one reach's estimate for every other.
                let rows = QueryBuilder::<Postgres>::with_arguments(text, values)
                    .build()
                    .persistent(false)
                    .fetch_all(tx.conn())
                    .await?;
                for row in rows {
                    candidates.push(Candidate {
                        collection: row.try_get(0)?,
                        record: row.try_get(1)?,
                        score: row.try_get(2)?,
                    });
                }
            }
            candidates.sort_by(rank_order);
            candidates.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
            Ok(candidates)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kn-dev spec p9/05 R6: a scope below the root carries a reach (p9/03 R20), is never
    /// `is_all()`, and so always renders the live table's restriction with the reach in it; a
    /// root binding's scope renders none, as before.
    #[test]
    fn non_root_scope_renders_the_restriction() {
        let tenant = Uuid::now_v7();
        let plan = SearchPlan::new(Vec::new(), "english".into(), "word:*".into());
        let source = Source::for_test("t_widgets", tenant);
        let node = Uuid::now_v7();
        let at_node = ReadScope::testing_all().with_reach(core_query::grammar::Reach::Nodes(vec![node].into()));
        assert!(!at_node.is_all());
        let (text, _) = branch_select(tenant, &plan, Uuid::now_v7(), &[], &at_node, Some(&source), 10)
            .build_sqlx(PostgresQueryBuilder);
        assert!(str::contains(&text, r#""record_id" IN (SELECT"#), "{text}");
        assert!(
            str::contains(&text, r#""org_node_id" = ANY("#),
            "the reach is in the restriction: {text}"
        );
        let root = ReadScope::testing_all();
        let (text, _) = branch_select(tenant, &plan, Uuid::now_v7(), &[], &root, Some(&source), 10)
            .build_sqlx(PostgresQueryBuilder);
        assert!(
            !str::contains(&text, "IN (SELECT"),
            "the root reads every document: {text}"
        );
    }
}
