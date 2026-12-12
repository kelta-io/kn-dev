//! The statements kn-core renders today for one request each (spec §2.3, §2.4), captured from
//! core-query (`sql.rs` page, cursor_page, count, narrow; `aggregate.rs`), core-search
//! (`backend.rs`, `tokenize.rs`) and core-metadata (`store.rs` insert, lock, update), plus the
//! app predicate (design call 3) where core's read scope appends its conditions.

use sqlx::postgres::{PgArguments, PgRow};
use sqlx::query::Query;
use sqlx::{AssertSqlSafe, PgConnection, Postgres, QueryBuilder, Row};
use uuid::Uuid;

use crate::schema::{Reach, records_table};

pub type Qb = QueryBuilder<Postgres>;

/// The app predicate on a statement (§2.1 A1, A2).
#[derive(Clone, Debug)]
pub enum Pred {
    /// No app predicate.
    None,
    /// A1: the reach subquery with the bound tenant and node.
    Sub {
        reach: Reach,
        tenant: Uuid,
        node: Uuid,
    },
    /// A2: the reach as a bound array.
    Arr(Vec<Uuid>),
}

impl Pred {
    pub fn is_none(&self) -> bool {
        matches!(self, Pred::None)
    }

    /// ` AND <predicate on column>`.
    pub fn push(&self, qb: &mut Qb, column: &str) {
        match self {
            Pred::None => {}
            Pred::Sub {
                reach,
                tenant,
                node,
            } => {
                qb.push(" AND ");
                match reach {
                    Reach::E1 => {
                        qb.push(
                            "EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = ",
                        )
                        .push_bind(*tenant)
                        .push(" AND c.ancestor_id = ")
                        .push_bind(*node)
                        .push(format!(" AND c.descendant_id = {column})"));
                    }
                    Reach::E2 => {
                        qb.push(format!(
                            "{column} IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = "
                        ))
                        .push_bind(*tenant)
                        .push(" AND c.ancestor_id = ")
                        .push_bind(*node)
                        .push(")");
                    }
                    Reach::E3 => {
                        qb.push(format!(
                            "{column} = ANY (ARRAY(SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = "
                        ))
                        .push_bind(*tenant)
                        .push(" AND c.ancestor_id = ")
                        .push_bind(*node)
                        .push("))");
                    }
                    Reach::E4 => {
                        qb.push(format!(
                            "{column} = ANY ((SELECT ARRAY(SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = "
                        ))
                        .push_bind(*tenant)
                        .push(" AND c.ancestor_id = ")
                        .push_bind(*node)
                        .push("))::uuid[])");
                    }
                }
            }
            Pred::Arr(ids) => {
                qb.push(format!(" AND {column} = ANY("))
                    .push_bind(ids.clone())
                    .push(")");
            }
        }
    }
}

/// A2's lookup: the reach's node ids, at most `k + 1` of them, read in the transaction.
pub async fn reach_ids(
    conn: &mut PgConnection,
    tenant: Uuid,
    node: Uuid,
    k: i64,
) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar(
        "SELECT descendant_id FROM public.org_node_closure WHERE tenant_id = $1 AND ancestor_id = $2 LIMIT $3",
    )
    .bind(tenant)
    .bind(node)
    .bind(k + 1)
    .fetch_all(conn)
    .await
}

const FIELDS: [&str; 8] = [
    "id",
    "created_at",
    "created_by",
    "updated_at",
    "updated_by",
    "name",
    "status",
    "amount",
];

/// core-query's row: `CAST(jsonb_build_object($k, "t"."col", …) AS text)`, keys bound.
fn push_row(qb: &mut Qb) {
    qb.push("CAST(jsonb_build_object(");
    for (i, f) in FIELDS.iter().enumerate() {
        if i > 0 {
            qb.push(",");
        }
        qb.push_bind(*f);
        if *f == "amount" {
            qb.push(",CAST(\"t\".\"amount\" AS text)");
        } else {
            qb.push(format!(",\"t\".\"{f}\""));
        }
    }
    qb.push(") AS text)");
}

/// core-metadata's returning row: literal keys, unquoted alias `t`.
fn returning_row() -> String {
    let pairs: Vec<String> = FIELDS
        .iter()
        .map(|f| {
            if *f == "amount" {
                format!("'{f}', t.\"{f}\"::text")
            } else {
                format!("'{f}', t.\"{f}\"")
            }
        })
        .collect();
    format!("(jsonb_build_object({}))::text", pairs.join(", "))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// `createdAt, id` ascending: core's default list order (`sql.rs` page).
    Default,
    /// `sort=-amount`: `amount DESC, id DESC`.
    AmountDesc,
}

/// `status eq X` and `name icontains Y` (Q3).
#[derive(Clone, Debug)]
pub struct Filter {
    pub status: String,
    pub contains: String,
}

fn push_filter(qb: &mut Qb, f: &Option<Filter>) {
    if let Some(f) = f {
        qb.push(" AND \"t\".\"status\" = ")
            .push_bind(f.status.clone());
        qb.push(" AND LOWER(\"t\".\"name\") LIKE LOWER(")
            .push_bind(format!("%{}%", like_escape(&f.contains)))
            .push(")");
    }
}

fn like_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn from(qb: &mut Qb, tenant: Uuid) {
    qb.push(format!(
        " FROM {} AS \"t\" WHERE \"t\".\"tenant_id\" = ",
        records_table(tenant)
    ))
    .push_bind(tenant);
}

/// Q1, Q2, Q3: a number page.
pub fn page(
    prefix: &str,
    tenant: Uuid,
    order: Order,
    filter: &Option<Filter>,
    pred: &Pred,
    limit: i64,
    offset: i64,
) -> Qb {
    let mut qb = Qb::new(format!("{prefix}SELECT "));
    push_row(&mut qb);
    from(&mut qb, tenant);
    push_filter(&mut qb, filter);
    pred.push(&mut qb, "\"t\".\"org_node_id\"");
    qb.push(match order {
        Order::Default => " ORDER BY \"t\".\"created_at\" ASC, \"t\".\"id\" ASC LIMIT ",
        Order::AmountDesc => " ORDER BY \"t\".\"amount\" DESC, \"t\".\"id\" DESC LIMIT ",
    });
    qb.push_bind(limit).push(" OFFSET ").push_bind(offset);
    qb
}

/// Q1's cursor page (`page[after]`): keyset after `(created_at, id)`, size + 1 rows.
pub fn cursor_page(
    prefix: &str,
    tenant: Uuid,
    after: &(String, Uuid),
    pred: &Pred,
    limit: i64,
) -> Qb {
    let mut qb = Qb::new(format!("{prefix}SELECT "));
    push_row(&mut qb);
    qb.push(", CAST(\"t\".\"created_at\" AS text)");
    from(&mut qb, tenant);
    qb.push(" AND (\"t\".\"created_at\", \"t\".\"id\") > (CAST(")
        .push_bind(after.0.clone())
        .push(" AS timestamptz), ")
        .push_bind(after.1)
        .push(")");
    pred.push(&mut qb, "\"t\".\"org_node_id\"");
    qb.push(" ORDER BY \"t\".\"created_at\" ASC, \"t\".\"id\" ASC LIMIT ")
        .push_bind(limit);
    qb
}

/// Q4: `meta.page.total`, a statement of its own.
pub fn count(prefix: &str, tenant: Uuid, filter: &Option<Filter>, pred: &Pred) -> Qb {
    let mut qb = Qb::new(format!("{prefix}SELECT COUNT(*)"));
    from(&mut qb, tenant);
    push_filter(&mut qb, filter);
    pred.push(&mut qb, "\"t\".\"org_node_id\"");
    qb
}

/// Q5: `groupBy=status&sumOf=amount`.
pub fn aggregate(prefix: &str, tenant: Uuid, pred: &Pred) -> Qb {
    let mut qb = Qb::new(format!("{prefix}SELECT CAST(jsonb_build_object("));
    qb.push_bind("count")
        .push(", COUNT(*), ")
        .push_bind("k0")
        .push(", \"t\".\"status\", ")
        .push_bind("sum0")
        .push(", CAST(SUM(\"t\".\"amount\") AS text)) AS text)");
    from(&mut qb, tenant);
    pred.push(&mut qb, "\"t\".\"org_node_id\"");
    qb.push(" GROUP BY \"t\".\"status\" ORDER BY COUNT(*) DESC, convert_to(\"t\".\"status\", ")
        .push_bind("UTF8")
        .push(") ASC NULLS LAST LIMIT ")
        .push_bind(1001i64);
    qb
}

/// core-search's query text for "a b": `'a' | 'b':* | 'ab'`.
pub fn tsquery_text(terms: &[&str]) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (i, t) in terms.iter().enumerate() {
        if i + 1 == terms.len() && t.len() >= 3 {
            parts.push(format!("'{t}':*"));
        } else {
            parts.push(format!("'{t}'"));
        }
    }
    if terms.len() > 1 {
        parts.push(format!("'{}'", terms.concat()));
    }
    parts.join(" | ")
}

/// How Q6 confines search (§2.4).
#[derive(Clone, Debug)]
pub enum SearchScope {
    /// Today's whole-tenant search: no subquery (root, or the baseline).
    Tenant,
    /// S1: `record_id IN (SELECT id FROM <records> WHERE tenant AND <pred>)`; the records'
    /// policy applies inside.
    S1(Pred),
    /// S2: `search_document_node`, its own reach policy, the predicate on `d.org_node_id`.
    S2(Pred),
}

pub const SEARCH_PAGE: i64 = 50;
pub const SEARCH_OVERFETCH: i64 = 2;

/// Q6's first statement (core-search `backend.rs`).
pub fn search(prefix: &str, tenant: Uuid, query: &str, scope: &SearchScope) -> Qb {
    let table = match scope {
        SearchScope::S2(_) => "\"kn_data\".\"search_document_node\"",
        _ => "\"kn_data\".\"search_document\"",
    };
    let mut qb = Qb::new(format!(
        "{prefix}SELECT \"d\".\"collection_id\", \"d\".\"record_id\", CAST(ROUND(CAST(SUM(ts_rank(\"d\".\"tsv\", to_tsquery(CAST("
    ));
    qb.push_bind("simple")
        .push(" AS regconfig), ")
        .push_bind(query.to_owned())
        .push(") || to_tsquery(CAST(")
        .push_bind("simple")
        .push(" AS regconfig), ")
        .push_bind(query.to_owned())
        .push("), ")
        .push_bind(0i32)
        .push(")) AS numeric), ")
        .push_bind(6i32)
        .push(") AS float8) AS \"score\"");
    qb.push(format!(
        " FROM {table} AS \"d\" WHERE \"d\".\"tenant_id\" = "
    ))
    .push_bind(tenant)
    .push(" AND \"d\".\"collection_id\" = ")
    .push_bind(crate::schema::COLLECTION_ID)
    .push(" AND \"d\".\"field_id\" = ANY(")
    .push_bind(vec![crate::schema::NAME_FIELD_ID])
    .push(") AND \"d\".\"tsv\" @@ (to_tsquery(CAST(")
    .push_bind("simple")
    .push(" AS regconfig), ")
    .push_bind(query.to_owned())
    .push(") || to_tsquery(CAST(")
    .push_bind("simple")
    .push(" AS regconfig), ")
    .push_bind(query.to_owned())
    .push("))");
    match scope {
        SearchScope::Tenant => {}
        SearchScope::S1(pred) => {
            qb.push(format!(
                " AND \"d\".\"record_id\" IN (SELECT \"t\".\"id\" FROM {} AS \"t\" WHERE \"t\".\"tenant_id\" = ",
                records_table(tenant)
            ))
            .push_bind(tenant);
            pred.push(&mut qb, "\"t\".\"org_node_id\"");
            qb.push(")");
        }
        SearchScope::S2(pred) => pred.push(&mut qb, "\"d\".\"org_node_id\""),
    }
    qb.push(" GROUP BY \"d\".\"collection_id\", \"d\".\"record_id\" ORDER BY \"score\" DESC, \"d\".\"record_id\" ASC LIMIT ")
        .push_bind(SEARCH_PAGE * SEARCH_OVERFETCH);
    qb
}

/// Q6's second statement: the labels and re-check of the hits (core-query `engine.rs`).
pub fn labels(prefix: &str, tenant: Uuid, ids: &[Uuid], pred: &Pred) -> Qb {
    let mut qb = Qb::new(format!(
        "{prefix}SELECT \"t\".\"id\", CAST(to_jsonb(\"t\".\"name\") AS text)"
    ));
    from(&mut qb, tenant);
    pred.push(&mut qb, "\"t\".\"org_node_id\"");
    qb.push(" AND \"t\".\"id\" IN (");
    let mut sep = qb.separated(",");
    for id in ids {
        sep.push_bind(*id);
    }
    qb.push(")");
    qb
}

/// Q7: get by id (`sql.rs` get, then `narrow`).
pub fn get(prefix: &str, tenant: Uuid, id: Uuid, pred: &Pred) -> Qb {
    let mut qb = Qb::new(format!("{prefix}SELECT "));
    push_row(&mut qb);
    from(&mut qb, tenant);
    qb.push(" AND \"t\".\"id\" = ").push_bind(id);
    pred.push(&mut qb, "\"t\".\"org_node_id\"");
    qb
}

/// A record to insert.
#[derive(Clone, Debug)]
pub struct NewRecord {
    pub id: Uuid,
    pub created_at: String,
    pub name: String,
    pub status: String,
    pub amount: String,
    pub node: Uuid,
}

/// Q8 insert (core-metadata `store.rs`), with the record's node.
pub fn insert(tenant: Uuid, r: &NewRecord) -> Qb {
    let mut qb = Qb::new(format!(
        "INSERT INTO {} AS t (\"id\", \"tenant_id\", \"created_at\", \"created_by\", \"updated_at\", \"updated_by\", \"name\", \"status\", \"amount\", \"org_node_id\") VALUES (",
        records_table(tenant)
    ));
    qb.push_bind(r.id)
        .push(", ")
        .push_bind(tenant)
        .push(", ")
        .push_bind(r.created_at.clone())
        .push("::timestamptz, ")
        .push_bind(Option::<Uuid>::None)
        .push(", ")
        .push_bind(r.created_at.clone())
        .push("::timestamptz, ")
        .push_bind(Option::<Uuid>::None)
        .push(", ")
        .push_bind(r.name.clone())
        .push(", ")
        .push_bind(r.status.clone())
        .push(", ")
        .push_bind(r.amount.clone())
        .push("::numeric, ")
        .push_bind(r.node)
        .push(format!(") RETURNING {}", returning_row()));
    qb
}

/// Q8 update's row lock (`store.rs` lock), with the app predicate.
pub fn lock_row(tenant: Uuid, id: Uuid, pred: &Pred) -> Qb {
    let mut qb = Qb::new(format!(
        "SELECT {} FROM {} AS t WHERE TRUE AND t.\"tenant_id\" = ",
        returning_row(),
        records_table(tenant)
    ));
    qb.push_bind(tenant).push(" AND t.\"id\" = ").push_bind(id);
    pred.push(&mut qb, "t.\"org_node_id\"");
    qb.push(" FOR UPDATE");
    qb
}

/// What an update sets.
#[derive(Clone, Debug)]
pub enum Set {
    Amount(String),
    Node(Uuid),
}

/// Q8 update (`store.rs` update): the audit columns, then the field.
pub fn update(tenant: Uuid, id: Uuid, set: &Set, now: &str, pred: &Pred) -> Qb {
    let mut qb = Qb::new(format!(
        "UPDATE {} AS t SET \"updated_at\" = ",
        records_table(tenant)
    ));
    qb.push_bind(now.to_owned())
        .push("::timestamptz, \"updated_by\" = ")
        .push_bind(Option::<Uuid>::None);
    match set {
        Set::Amount(a) => {
            qb.push(", \"amount\" = ")
                .push_bind(a.clone())
                .push("::numeric");
        }
        Set::Node(n) => {
            qb.push(", \"org_node_id\" = ").push_bind(*n);
        }
    }
    qb.push(" WHERE TRUE AND t.\"tenant_id\" = ")
        .push_bind(tenant)
        .push(" AND t.\"id\" = ")
        .push_bind(id);
    pred.push(&mut qb, "t.\"org_node_id\"");
    qb.push(format!(" RETURNING {}", returning_row()));
    qb
}

/// The record id inside a row's JSON (first column).
pub fn row_id(row: &PgRow) -> Uuid {
    let json: String = row.get(0);
    let v: serde_json::Value = serde_json::from_str(&json).expect("row json");
    v["id"].as_str().expect("id").parse().expect("uuid")
}

/// Runs `EXPLAIN (ANALYZE, BUFFERS)` of a statement built with that prefix.
pub async fn explain(conn: &mut PgConnection, mut qb: Qb) -> sqlx::Result<String> {
    let rows: Vec<String> = qb.build_query_scalar().fetch_all(conn).await?;
    Ok(rows.join("\n"))
}

pub const EXPLAIN: &str = "EXPLAIN (ANALYZE, BUFFERS) ";

/// A built query, for callers that want the raw `Query`.
pub fn raw(sql: String) -> Query<'static, Postgres, PgArguments> {
    sqlx::query(AssertSqlSafe(sql))
}
